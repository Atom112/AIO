//! Project CRUD commands.
//!
//! A project is a logical grouping unit bound to a filesystem directory; each project
//! stores its own skills.json and mcp-servers.json under `<project_dir>/.aio/`.

use crate::core::models::{AgentMode, Project, ProjectsFile};
use crate::core::state::DbState;
use crate::utils::file_tools::strip_windows_extended_prefix;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

use crate::core::permission::{
    load_permissions, load_permissions_ungated, save_permissions, PermissionAction, PermissionRule,
    PermissionsFile,
};
use crate::ierr;

const AIO_DIR: &str = ".aio";

/// Cap on files returned by `list_project_files` (the composer's @ picker filters
/// client-side; a huge tree must not flood the IPC payload).
const PROJECT_FILE_LIMIT: usize = 5000;
/// Directory depth cap for the @ picker walk; deeper trees are skipped.
const PROJECT_FILE_MAX_DEPTH: usize = 16;
/// Directories never listed as @ references: VCS metadata, dependency caches and
/// build output would bury real sources.
const PROJECT_FILE_IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "__pycache__",
    ".next",
    "dist",
    "build",
    ".venv",
    "venv",
    ".idea",
    ".vscode",
];

// projects.json path and reads are provided solely by utils::project_index (single source of truth repo-wide)
use crate::utils::project_index::{load_projects_file, projects_file_path};

fn save_projects_file(app: &AppHandle, file: &ProjectsFile) -> Result<(), String> {
    let path = projects_file_path(app)?;
    let json = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    crate::core::fs_util::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())
}

fn now_timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

/// Initialize the project's .aio/ directory structure.
fn init_project_dir(project_path: &str) -> Result<(), String> {
    let aio_dir = PathBuf::from(project_path).join(AIO_DIR);
    std::fs::create_dir_all(&aio_dir).map_err(|e| {
        ierr!(
            "创建 .aio 目录失败: {}",
            "Failed to create .aio directory: {}",
            e
        )
    })?;

    // Project metadata file
    let _project_json = aio_dir.join("project.json");

    // Initialize an empty skills.json
    let skills_path = aio_dir.join("skills.json");
    if !skills_path.exists() {
        let empty_skills = serde_json::json!({
            "version": 1,
            "updatedAt": "",
            "skills": {}
        });
        crate::core::fs_util::atomic_write(
            &skills_path,
            serde_json::to_string_pretty(&empty_skills)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
        .map_err(|e| {
            ierr!(
                "创建 skills.json 失败: {}",
                "Failed to create skills.json: {}",
                e
            )
        })?;
    }

    // Initialize mcp-servers.json (includes the built-in filesystem MCP server)
    let mcp_path = aio_dir.join("mcp-servers.json");
    if !mcp_path.exists() {
        // Use the current executable path as the --fs-server command
        let exe_path = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "aio".to_string());

        // Built-in server id comes from a constant (historical aliases live in core::ids; never change the string value)
        let fs_id = crate::core::ids::BUILTIN_FS_SERVER_ID;
        let mut servers = serde_json::Map::new();
        servers.insert(
            fs_id.to_string(),
            serde_json::json!({
                "id": fs_id,
                "displayName": "项目文件系统 (AIO 内置)",
                "transport": {
                    "transport": "stdio",
                    "command": exe_path,
                    "args": ["--fs-server", project_path],
                    "env": {}
                },
                "enabledTools": [],
                "autoStart": true,
                "hasStoredSecret": false
            }),
        );
        let mcp_config = serde_json::json!({
            "version": 1,
            "updatedAt": "",
            "servers": servers,
        });
        crate::core::fs_util::atomic_write(
            &mcp_path,
            serde_json::to_string_pretty(&mcp_config)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
        .map_err(|e| {
            ierr!(
                "创建 mcp-servers.json 失败: {}",
                "Failed to create mcp-servers.json: {}",
                e
            )
        })?;
    }

    // Every project is a working tree: initialize git when the directory has no
    // repository of its own (an enclosing repository is reused instead of nesting
    // one — the app's git commands resolve through the parent repo). Best-effort:
    // a machine without git still gets a usable project.
    match ensure_project_git_repo(project_path) {
        Ok(true) => tracing::info!("[project] git 仓库已初始化: {project_path}"),
        Ok(false) => {}
        Err(e) => tracing::warn!("[project] git 仓库初始化失败（忽略）: {e}"),
    }

    // Keep the agent's runtime metadata out of `git status`: when the directory is
    // a git repo, ensure .gitignore covers `.aio/` (best-effort — a read-only or
    // unusual repo must never break adding the project).
    if let Err(e) = ensure_aio_gitignored(project_path) {
        tracing::warn!("[project] .gitignore 维护失败（忽略）: {e}");
    }

    Ok(())
}

/// Ensures the project root is a git repository (`git init` when missing).
///
/// Returns `Ok(true)` when a repository was created, `Ok(false)` when one is
/// already reachable (the root itself or any ancestor directory — `git` resolves
/// a project inside an existing checkout without a nested `.git`). Spawns git
/// PATH-only with the console hidden (SEC-06 / Windows console rule); callers
/// treat failures as non-fatal.
pub(crate) fn ensure_project_git_repo(project_path: &str) -> Result<bool, String> {
    let root = std::path::Path::new(project_path);
    if is_inside_git_repo(root) {
        return Ok(false);
    }
    let git = crate::utils::exec_resolve::resolve_executable("git").ok_or_else(|| {
        ierr!(
            "未在 PATH 中找到 git，跳过仓库初始化",
            "git not found on PATH; skipping repository initialization"
        )
    })?;
    use crate::utils::exec_resolve::HiddenConsole;
    let output = std::process::Command::new(git)
        .arg("init")
        .current_dir(root)
        .hidden_console()
        .output()
        .map_err(|e| ierr!("执行 git init 失败: {}", "Failed to run git init: {}", e))?;
    if output.status.success() {
        Ok(true)
    } else {
        Err(ierr!(
            "git init 失败: {}",
            "git init failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Whether `start` or any ancestor directory is a git repository.
///
/// `.git` may be a directory (normal repo) or a file (worktree/submodule
/// pointer), so both are accepted.
fn is_inside_git_repo(start: &std::path::Path) -> bool {
    start.ancestors().any(|dir| dir.join(".git").exists())
}

/// Ensures the project's `.gitignore` lists `.aio/` (the agent's runtime metadata
/// dir: memory DB, MCP config, skills). Creates the file when the repo has none;
/// appends when the entry is missing; no-op otherwise. Only acts inside a git
/// repository (a `.git` entry is present). Pure-enough helper: unit-tested on
/// temp dirs (create/append/idempotent/non-git no-op cases).
pub(crate) fn ensure_aio_gitignored(project_path: &str) -> Result<bool, String> {
    let root = std::path::Path::new(project_path);
    if !root.join(".git").exists() {
        return Ok(false); // not a git repo — nothing to do
    }
    const ENTRY: &str = ".aio/";
    let gi = root.join(".gitignore");
    let existing = std::fs::read_to_string(&gi).unwrap_or_default();
    for line in existing.lines() {
        let t = line.trim();
        if t == ENTRY || t == ".aio" || t == "/.aio/" || t == "/.aio" {
            return Ok(false); // already covered
        }
    }
    let addition = if existing.is_empty() {
        format!("# AIO agent runtime metadata (memory DB, MCP/skill config)\n{ENTRY}\n")
    } else {
        let sep = if existing.ends_with('\n') { "" } else { "\n" };
        format!("{sep}\n# AIO agent runtime metadata (memory DB, MCP/skill config)\n{ENTRY}\n")
    };
    std::fs::write(&gi, format!("{existing}{addition}")).map_err(|e| {
        ierr!(
            ".gitignore 写入失败: {}",
            "Failed to write .gitignore: {}",
            e
        )
    })?;
    Ok(true)
}

/// Folder name of a project path (the fixed project name).
fn project_folder_name(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

/// Create a new project.
///
/// # Parameters
/// - `name` — accepted for IPC compatibility; ignored, the directory's folder name is the project name
/// - `path` — existing directory to bind (canonicalized)
///
/// # Behavior
/// Initializes `<path>/.aio/` (skills.json, mcp-servers.json), initializes a git
/// repository when the directory has none, inserts the project assistant row and
/// persists projects.json. Filesystem and git work run on the blocking pool.
#[tauri::command]
pub async fn create_project(app: AppHandle, name: String, path: String) -> Result<Project, String> {
    tokio::task::spawn_blocking(move || create_project_blocking(&app, &name, &path))
        .await
        .map_err(|e| e.to_string())?
}

fn create_project_blocking(app: &AppHandle, _name: &str, path: &str) -> Result<Project, String> {
    let path_clean = path.trim().to_string();
    if path_clean.is_empty() {
        return Err(ierr!("项目路径不能为空", "Project path must not be empty"));
    }
    let canonical = std::fs::canonicalize(&path_clean)
        .map_err(|e| ierr!("路径无效: {}", "Invalid path: {}", e))?;
    let canonical_str = strip_windows_extended_prefix(&canonical.to_string_lossy());
    let folder_name = project_folder_name(&canonical_str).ok_or_else(|| {
        ierr!(
            "项目目录必须具有文件夹名称",
            "Project directory must have a folder name"
        )
    })?;

    // Check whether the path is already used by another project
    let mut file = load_projects_file(app);
    if file.projects.values().any(|p| p.path == canonical_str) {
        return Err(ierr!(
            "该目录已绑定到其他项目",
            "This directory is already bound to another project"
        ));
    }

    // Initialize the .aio/ directory
    init_project_dir(&canonical_str)?;

    let id = uuid::Uuid::new_v4().to_string();
    let assistant_id = format!("asst-{}", id);
    let ts = now_timestamp();
    let project = Project {
        id: id.clone(),
        name: folder_name,
        path: canonical_str,
        created_at: ts.clone(),
        updated_at: ts.clone(),
        assistant_id: assistant_id.clone(),
    };

    // Create the corresponding assistant record
    {
        let state = app.state::<DbState>();
        let conn = state.0.lock();
        let agent_mode_str = serde_json::to_string(&AgentMode::Normal)
            .unwrap_or_else(|_| "\"normal\"".to_string())
            .trim_matches('"')
            .to_string();
        // mcp_server_ids is pre-seeded with the built-in filesystem server (id from a constant, avoiding magic strings)
        let default_mcp_ids = serde_json::to_string(&vec![crate::core::ids::BUILTIN_FS_SERVER_ID])
            .unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT INTO assistants (id, name, prompt, model_id, mcp_server_ids, skill_ids, project_id, agent_mode, assistant_type) VALUES (?1, ?2, '', NULL, ?5, '[]', ?3, ?4, 'project')",
            rusqlite::params![assistant_id, project.name, project.id, agent_mode_str, default_mcp_ids],
        ).map_err(|e| ierr!("创建项目助理失败: {}", "Failed to create project assistant: {}", e))?;
    }

    file.projects.insert(id, project.clone());
    file.updated_at = now_timestamp();
    save_projects_file(app, &file)?;

    Ok(project)
}

/// List all projects.
///
/// Project names are fixed to the bound directory's folder name; records created
/// before that rule are normalized here (projects.json + the assistant label).
#[tauri::command]
pub fn list_projects(app: AppHandle) -> Result<Vec<Project>, String> {
    let mut file = load_projects_file(&app);
    let mut changed = false;
    {
        let state = app.state::<DbState>();
        let conn = state.0.lock();
        for project in file.projects.values_mut() {
            let Some(folder) = project_folder_name(&project.path) else {
                continue;
            };
            if project.name == folder {
                continue;
            }
            project.name = folder;
            // Best-effort reconciliation (the loop re-runs on every list call
            // and self-heals), but leave a trace for the next investigation.
            if let Err(e) = conn.execute(
                "UPDATE assistants SET name = ?1 WHERE project_id = ?2",
                rusqlite::params![project.name, project.id],
            ) {
                tracing::warn!("[project] 名称回写失败 ({}): {e}", project.id);
            }
            changed = true;
        }
    }
    if changed {
        file.updated_at = now_timestamp();
        save_projects_file(&app, &file)?;
    }
    let mut projects: Vec<Project> = file.projects.into_values().collect();
    projects.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.name.cmp(&b.name))
    });
    Ok(projects)
}

/// Re-assert a project's fixed name (its bound directory's folder name).
///
/// Project names are not user-editable; the `name` argument is accepted for IPC
/// compatibility and ignored.
#[tauri::command]
pub fn update_project(app: AppHandle, id: String, _name: String) -> Result<(), String> {
    let mut file = load_projects_file(&app);
    match file.projects.get_mut(&id) {
        Some(project) => {
            let Some(folder) = project_folder_name(&project.path) else {
                return Err(ierr!(
                    "无法从目录名解析项目名称",
                    "Cannot derive the project name from the directory"
                ));
            };
            if project.name != folder {
                project.name = folder;
                let state = app.state::<DbState>();
                let conn = state.0.lock();
                // User-initiated one-shot command: a failed rename must fail
                // loudly instead of presenting as "rename didn't work".
                conn.execute(
                    "UPDATE assistants SET name = ?1 WHERE project_id = ?2",
                    rusqlite::params![project.name, project.id],
                )
                .map_err(|e| e.to_string())?;
            }
            project.updated_at = now_timestamp();
            file.updated_at = now_timestamp();
            save_projects_file(&app, &file)
        }
        None => Err(ierr!("项目不存在", "Project not found")),
    }
}

/// Delete a project record (the .aio/ directory is kept to protect user data).
#[tauri::command]
pub fn delete_project(app: AppHandle, id: String) -> Result<(), String> {
    let mut file = load_projects_file(&app);
    if let Some(project) = file.projects.remove(&id) {
        file.updated_at = now_timestamp();
        // Persist FIRST: revoke_project_grants rewrites the project root's DACL,
        // and when the project is the repo hosting `tauri dev`, the watcher sees
        // the propagated ACL churn as source changes and kills the app mid-delete
        // — the removal never reaches disk and the project resurrects on restart.
        // Untracking is the user-visible contract; reclaim is best-effort cleanup.
        save_projects_file(&app, &file)?;
        // Evict the memory store connection cache when a project is deleted (cascade directory deletion is left to the user)
        app.state::<crate::services::memory::MemoryStoreManager>()
            .remove(&project.path);
        // SEC-14: best-effort reclaim of the project's AppContainer artifacts
        // (registry profile + granted ACEs + AC temp dir) — the historic code
        // created them per project but never revoked on deletion, leaking forever.
        #[cfg(windows)]
        crate::utils::sandbox::revoke_project_grants(&project.path);
        Ok(())
    } else {
        Err(ierr!("项目不存在", "Project not found"))
    }
}

/// Open the project directory in the system file manager.
#[tauri::command]
pub fn open_project_directory(_app: AppHandle, path: String) -> Result<(), String> {
    // SEC-06: resolve the file-manager binary PATH-only (bare-name spawns consult the
    // process cwd before PATH on Windows).
    let opener_name = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let opener = crate::utils::exec_resolve::resolve_executable(opener_name).ok_or_else(|| {
        ierr!(
            "未找到系统文件管理器命令（PATH 中无 {}）",
            "System file-manager command not found ({} is not on PATH)",
            opener_name
        )
    })?;
    // hidden_console: harmless for a GUI binary, and keeps the rule "every spawn hides
    // its console" uniform (see utils::exec_resolve::HiddenConsole).
    use crate::utils::exec_resolve::HiddenConsole;
    std::process::Command::new(opener)
        .arg(&path)
        .hidden_console()
        .spawn()
        .map_err(|e| ierr!("打开目录失败: {}", "Failed to open directory: {}", e))?;
    Ok(())
}

/// Find a project by path (used to reverse-locate a project from its .aio/ directory).
#[tauri::command]
pub fn get_project_by_path(app: AppHandle, path: String) -> Result<Option<Project>, String> {
    let canonical =
        std::fs::canonicalize(&path).map_err(|e| ierr!("路径无效: {}", "Invalid path: {}", e))?;
    let canonical_str = strip_windows_extended_prefix(&canonical.to_string_lossy());
    let file = load_projects_file(&app);
    Ok(file
        .projects
        .into_values()
        .find(|p| p.path == canonical_str))
}

/// Check whether a directory can be bound as a project (must exist and not be already bound).
#[tauri::command]
pub fn validate_project_path(app: AppHandle, path: String) -> Result<serde_json::Value, String> {
    let canonical = match std::fs::canonicalize(&path) {
        Ok(c) => strip_windows_extended_prefix(&c.to_string_lossy()),
        Err(e) => {
            return Ok(serde_json::json!({
                "valid": false,
                "reason": ierr!("路径无效: {}", "Invalid path: {}", e)
            }));
        }
    };
    let is_dir = std::path::Path::new(&canonical).is_dir();
    if !is_dir {
        return Ok(serde_json::json!({
            "valid": false,
            "reason": ierr!("路径不是目录", "Path is not a directory")
        }));
    }
    let file = load_projects_file(&app);
    let existing = file.projects.values().find(|p| p.path == canonical);
    Ok(serde_json::json!({
        "valid": existing.is_none(),
        "reason": existing.map(|p| ierr!("该目录已绑定到项目: {}", "This directory is already bound to project: {}", p.name)).unwrap_or_default(),
        "canonicalPath": canonical,
    }))
}

/// Return the skill file path under the .aio/ directory (used by skill.rs).
pub fn project_skills_path(project_path: &str) -> PathBuf {
    PathBuf::from(project_path)
        .join(AIO_DIR)
        .join("skills.json")
}

/// List workspace-relative file paths for the composer's `@` file references.
///
/// The walk runs on the blocking pool (filesystem traversal), skips hidden entries
/// and common VCS/dependency/build directories, and stops at `PROJECT_FILE_LIMIT`
/// files / `PROJECT_FILE_MAX_DEPTH` levels. Returned paths always use `/`
/// separators so the inserted mention reads the same on every platform.
///
/// # Parameters
/// - `project_path` — absolute root of the project bound to the active conversation
///
/// # Returns
/// Sorted workspace-relative file paths (empty when the directory has no files).
#[tauri::command]
pub async fn list_project_files(project_path: String) -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(move || {
        let root = PathBuf::from(&project_path);
        if !root.is_dir() {
            return Err(ierr!(
                "项目目录不存在: {}",
                "Project directory not found: {}",
                project_path
            ));
        }
        let mut files = Vec::new();
        collect_project_files(&root, &root, 0, &mut files);
        files.sort();
        Ok(files)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Recursively collect workspace-relative file paths under `dir`.
///
/// Hidden entries (dot files/dirs) are skipped wholesale: they are neither useful
/// @ targets nor safe to surface (e.g. `.env`, `.git`). Symlinks are skipped too
/// (`file_type()` reports them as neither file nor directory), which also rules
/// out directory cycles.
fn collect_project_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > PROJECT_FILE_MAX_DEPTH || out.len() >= PROJECT_FILE_LIMIT {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        if out.len() >= PROJECT_FILE_LIMIT {
            return;
        }
        let name = entry.file_name();
        let name_lossy = name.to_string_lossy();
        if name_lossy.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let name_ref: &str = &name_lossy;
            if PROJECT_FILE_IGNORED_DIRS.contains(&name_ref) {
                continue;
            }
            collect_project_files(root, &entry.path(), depth + 1, out);
        } else if file_type.is_file() {
            let entry_path = entry.path();
            let Ok(relative) = entry_path.strip_prefix(root) else {
                continue;
            };
            let path = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if !path.is_empty() {
                out.push(path);
            }
        }
    }
}

/// Cap on directories returned by `list_project_dirs` (trust-directory autocomplete).
const PROJECT_DIR_LIMIT: usize = 2000;

/// List workspace-relative directory paths for the trust-directory autocomplete.
///
/// Same bounded walk as `list_project_files`: hidden entries and dependency/build
/// directories are skipped, depth and count are capped, and paths use `/`.
///
/// # Parameters
/// - `project_path` — absolute root of the project
///
/// # Returns
/// Sorted workspace-relative directory paths (the root itself is excluded).
#[tauri::command]
pub async fn list_project_dirs(project_path: String) -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(move || {
        let root = PathBuf::from(&project_path);
        if !root.is_dir() {
            return Err(ierr!(
                "项目目录不存在: {}",
                "Project directory not found: {}",
                project_path
            ));
        }
        let mut dirs = Vec::new();
        collect_project_dirs(&root, &root, 0, &mut dirs);
        dirs.sort();
        Ok(dirs)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Recursively collect workspace-relative directories under `dir`.
fn collect_project_dirs(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > PROJECT_FILE_MAX_DEPTH || out.len() >= PROJECT_DIR_LIMIT {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        if out.len() >= PROJECT_DIR_LIMIT {
            return;
        }
        let name = entry.file_name();
        let name_lossy = name.to_string_lossy();
        if name_lossy.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name_ref: &str = &name_lossy;
        if PROJECT_FILE_IGNORED_DIRS.contains(&name_ref) {
            continue;
        }
        let entry_path = entry.path();
        if let Ok(relative) = entry_path.strip_prefix(root) {
            let path = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if !path.is_empty() {
                out.push(path);
            }
        }
        collect_project_dirs(root, &entry_path, depth + 1, out);
    }
}

/// Pending-confirmation view of the project's repo-shipped `.aio/permissions.json`:
/// the rules a host confirmation would activate. `confirmed` mirrors the trust
/// store; `pendingAllowRules` counts Allow rules excluded until then. Deny/Ask
/// rules always apply and are not part of the confirmation surface.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPermissionsStatus {
    /// The file ships rules at all (absent → nothing to confirm).
    pub has_rules: bool,
    /// The file's fingerprint is recorded in the out-of-repo trust store.
    pub confirmed: bool,
    /// Allow rules excluded from evaluation until the host confirms.
    pub pending_allow_rules: Vec<PermissionRule>,
    /// Deny/Ask rules active regardless of confirmation (read-only view).
    pub active_restrictions: Vec<PermissionRule>,
}

/// Resolve a project id to its root path (mirrors the mcp.rs helper; project
/// commands live here).
fn resolve_project_path_project(app: &AppHandle, project_id: &str) -> Result<String, String> {
    crate::utils::project_index::project_path(app, project_id)
}

/// Report the project's repo-shipped permission rules and whether their Allow
/// rules are host-confirmed (the frontend renders the confirmation row from this).
///
/// # Parameters
/// - `project_id` — project ID
#[tauri::command]
pub fn get_project_permissions_status(
    app: AppHandle,
    project_id: String,
) -> Result<ProjectPermissionsStatus, String> {
    let project_path = resolve_project_path_project(&app, &project_id)?;
    let gated = crate::core::permission::load_permissions(Some(&project_path));
    let ungated = crate::core::permission::load_permissions_ungated(Some(&project_path));
    // No file / no rules → nothing to confirm (both loads return empty).
    if ungated.rules.is_empty() {
        return Ok(ProjectPermissionsStatus {
            has_rules: false,
            confirmed: false,
            pending_allow_rules: Vec::new(),
            active_restrictions: Vec::new(),
        });
    }
    // Confirmed ⇔ the gated read kept every Allow rule (the gate is a no-op then).
    let confirmed = ungated
        .rules
        .iter()
        .filter(|r| r.action == PermissionAction::Allow)
        .count()
        == gated
            .rules
            .iter()
            .filter(|r| r.action == PermissionAction::Allow)
            .count();
    Ok(ProjectPermissionsStatus {
        has_rules: true,
        confirmed,
        pending_allow_rules: ungated
            .rules
            .iter()
            .filter(|r| r.action == PermissionAction::Allow)
            .cloned()
            .collect(),
        active_restrictions: ungated
            .rules
            .iter()
            .filter(|r| r.action != PermissionAction::Allow)
            .cloned()
            .collect(),
    })
}

/// Confirm the project's repo-shipped `.aio/permissions.json` (records the
/// current rules fingerprint in the out-of-repo trust store — a later repo
/// change revokes it). Mirrors `trust_project_mcp_server`'s shape.
///
/// # Parameters
/// - `project_id` — project ID
///
/// # Returns
/// The now-active rules (Allow rules included).
#[tauri::command]
pub fn confirm_project_permissions(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<PermissionRule>, String> {
    let project_path = resolve_project_path_project(&app, &project_id)?;
    crate::core::permission::confirm_permissions_rules(&project_path)
}

/// Full editable view of the project's custom permission rules.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPermissionsConfig {
    /// `.aio/permissions.json` exists on disk.
    pub has_file: bool,
    /// The rules fingerprint is host-confirmed (Allow rules active).
    pub confirmed: bool,
    /// File `updatedAt` timestamp (empty when the file is absent).
    pub updated_at: String,
    /// Every persisted custom rule, including confirmed Allow rules.
    pub rules: Vec<PermissionRule>,
}

/// Build the editable permission view for a project root.
fn permissions_config_for(project_path: &str) -> ProjectPermissionsConfig {
    let ungated = load_permissions_ungated(Some(project_path));
    let gated = load_permissions(Some(project_path));
    let allow_count = |file: &PermissionsFile| {
        file.rules
            .iter()
            .filter(|rule| rule.action == PermissionAction::Allow)
            .count()
    };
    ProjectPermissionsConfig {
        has_file: std::path::Path::new(project_path)
            .join(".aio")
            .join("permissions.json")
            .exists(),
        // The gate strips unconfirmed Allow rules; equal counts mean everything
        // currently in the file is active.
        confirmed: allow_count(&ungated) == allow_count(&gated),
        updated_at: ungated.updated_at.clone(),
        rules: ungated.rules,
    }
}

/// Read the project's custom permission rules for the settings editor.
///
/// # Parameters
/// - `project_id` — project ID (resolved to its filesystem root)
#[tauri::command]
pub async fn get_project_permissions_config(
    app: AppHandle,
    project_id: String,
) -> Result<ProjectPermissionsConfig, String> {
    let project_path = resolve_project_path_project(&app, &project_id)?;
    tokio::task::spawn_blocking(move || Ok(permissions_config_for(&project_path)))
        .await
        .map_err(|error| error.to_string())?
}

/// Normalize rules authored in the settings UI before persisting them.
///
/// - drops empty tool patterns and duplicate IDs; generates IDs when missing;
/// - trims optional path/server/command fields and clamps priority;
/// - never persists session rules;
/// - command-prefix rules keep the SEC-02 chain-operator guard (auto marker) so a
///   trusted first token cannot auto-allow `cmd && …`.
fn sanitize_custom_rules(rules: Vec<PermissionRule>) -> Vec<PermissionRule> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (index, mut rule) in rules.into_iter().enumerate() {
        rule.tool_pattern = rule.tool_pattern.trim().to_string();
        if rule.tool_pattern.is_empty() {
            continue;
        }
        rule.id = rule.id.trim().to_string();
        if rule.id.is_empty() {
            rule.id = format!("custom-{}-{index}", crate::utils::time::now_unix_secs());
        }
        if !seen.insert(rule.id.clone()) {
            continue;
        }
        rule.server_id = rule
            .server_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        rule.path_pattern = rule
            .path_pattern
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        rule.command_prefix = rule
            .command_prefix
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        rule.session = false;
        // UI-authored command rules must stay chain-operator free; directory/tool
        // rules have no command semantics, so the flag is irrelevant there.
        rule.auto = rule.command_prefix.is_some();
        rule.priority = rule.priority.clamp(-1000, 1000);
        out.push(rule);
    }
    out
}

/// Persist the rules edited in the settings UI and return the now-active view.
///
/// Host-authored write: `save_permissions` records the rules fingerprint in the
/// out-of-repo trust store, so the saved Allow rules take effect immediately.
///
/// # Parameters
/// - `project_id` — project ID (resolved to its filesystem root)
/// - `rules` — full replacement rule list from the editor
#[tauri::command]
pub async fn save_project_permissions_config(
    app: AppHandle,
    project_id: String,
    rules: Vec<PermissionRule>,
) -> Result<ProjectPermissionsConfig, String> {
    let project_path = resolve_project_path_project(&app, &project_id)?;
    tokio::task::spawn_blocking(move || {
        let file = PermissionsFile {
            version: 1,
            updated_at: crate::utils::time::now_iso(),
            rules: sanitize_custom_rules(rules),
        };
        save_permissions(&project_path, &file)?;
        // Rules saved through the project settings are user-authored: record
        // the fingerprint so the Allow rules become effective immediately and
        // the sandbox can grant the trusted command's toolchain directory.
        if let Err(error) = crate::core::permission::confirm_permissions_rules(&project_path) {
            tracing::warn!("[permissions] 自动确认 UI 规则失败: {error}");
        }
        Ok(permissions_config_for(&project_path))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod permission_rules_tests {
    use super::sanitize_custom_rules;
    use crate::core::models::AgentMode;
    use crate::core::permission::{PermissionAction, PermissionRule};

    fn rule(id: &str, tool: &str) -> PermissionRule {
        PermissionRule {
            id: id.into(),
            tool_pattern: tool.into(),
            server_id: None,
            modes: vec![AgentMode::Auto],
            action: PermissionAction::Allow,
            path_pattern: None,
            command_prefix: None,
            session: true,
            auto: false,
            priority: 10,
        }
    }

    #[test]
    fn sanitizes_ui_rules() {
        let mut command = rule("cmd", " execute_command ");
        command.command_prefix = Some("  git  ".into());
        command.session = true;
        let mut dir = rule("dir", "read_file");
        dir.path_pattern = Some("  src/**  ".into());
        dir.priority = 99_999;
        let mut empty = rule("empty", "   ");
        empty.tool_pattern = "  ".into();
        let mut duplicate = rule("dir", "write_file");
        duplicate.path_pattern = Some("src/**".into());

        let out = sanitize_custom_rules(vec![command, dir, empty, duplicate]);
        assert_eq!(out.len(), 2, "empty and duplicate rules are dropped");
        assert_eq!(out[0].tool_pattern, "execute_command");
        assert_eq!(out[0].command_prefix.as_deref(), Some("git"));
        assert!(out[0].auto, "command rules keep chain-operator safety");
        assert!(!out[0].session, "session rules are never persisted");
        assert_eq!(out[1].path_pattern.as_deref(), Some("src/**"));
        assert_eq!(out[1].priority, 1000, "priority is clamped");
        assert!(!out[1].auto);
    }

    #[test]
    fn generates_missing_ids_and_clears_empty_optionals() {
        let mut rule = rule("", "write_file");
        rule.server_id = Some("   ".into());
        rule.path_pattern = Some("".into());
        let out = sanitize_custom_rules(vec![rule]);
        assert_eq!(out.len(), 1);
        assert!(!out[0].id.is_empty());
        assert!(out[0].server_id.is_none());
        assert!(out[0].path_pattern.is_none());
    }
}

#[cfg(test)]
mod project_files_tests {
    use super::{collect_project_dirs, collect_project_files, project_folder_name};

    #[test]
    fn project_name_uses_the_bound_folder_name() {
        let path = std::env::temp_dir().join("AIO-Folder-Name-Test");
        assert_eq!(
            project_folder_name(&path.to_string_lossy()).as_deref(),
            Some("AIO-Folder-Name-Test")
        );
        assert_eq!(project_folder_name(""), None);
    }

    #[test]
    fn lists_relative_files_and_skips_hidden_and_ignored_dirs() {
        let root =
            std::env::temp_dir().join(format!("aio-project-files-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/nested")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("README.md"), "x").unwrap();
        std::fs::write(root.join("src/main.rs"), "x").unwrap();
        std::fs::write(root.join("src/nested/mod.ts"), "x").unwrap();
        std::fs::write(root.join(".env"), "SECRET=1").unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();

        let mut files = Vec::new();
        collect_project_files(&root, &root, 0, &mut files);
        files.sort();
        assert_eq!(files, vec!["README.md", "src/main.rs", "src/nested/mod.ts"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_relative_directories_and_skips_hidden_and_ignored_dirs() {
        let root =
            std::env::temp_dir().join(format!("aio-project-dirs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/nested")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("src/main.rs"), "x").unwrap();

        let mut dirs = Vec::new();
        collect_project_dirs(&root, &root, 0, &mut dirs);
        dirs.sort();
        assert_eq!(dirs, vec!["src", "src/nested"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod gitignore_tests {
    use super::{ensure_aio_gitignored, ensure_project_git_repo, is_inside_git_repo};

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aio-gitignore-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Git repo without .gitignore → the file is created with the .aio/ entry.
    #[test]
    fn creates_gitignore_in_git_repo() {
        let dir = temp_root("create");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert!(ensure_aio_gitignored(dir.to_str().unwrap()).unwrap());
        let content = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(content.lines().any(|l| l.trim() == ".aio/"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Existing .gitignore without the entry → appended exactly once.
    #[test]
    fn appends_entry_to_existing_gitignore() {
        let dir = temp_root("append");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
        assert!(ensure_aio_gitignored(dir.to_str().unwrap()).unwrap());
        let content = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(content.starts_with("target/\nnode_modules/\n"));
        assert_eq!(content.matches(".aio/").count(), 1, "不得重复追加");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Entry already present (any common spelling) → no-op, content untouched.
    #[test]
    fn idempotent_when_entry_present() {
        for spelling in [".aio/", ".aio", "/.aio/", "/.aio"] {
            let dir = temp_root("idem");
            std::fs::create_dir_all(dir.join(".git")).unwrap();
            let original = format!("target/\n{spelling}\n");
            std::fs::write(dir.join(".gitignore"), &original).unwrap();
            assert!(!ensure_aio_gitignored(dir.to_str().unwrap()).unwrap());
            assert_eq!(
                std::fs::read_to_string(dir.join(".gitignore")).unwrap(),
                original,
                "{spelling} 已覆盖时不得改动"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Not a git repo → no-op, no file created.
    #[test]
    fn non_git_repo_is_noop() {
        let dir = temp_root("nogit");
        assert!(!ensure_aio_gitignored(dir.to_str().unwrap()).unwrap());
        assert!(!dir.join(".gitignore").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Repository detection walks ancestors and accepts both a `.git` directory
    /// (normal repo) and a `.git` file (worktree/submodule pointer).
    #[test]
    fn detects_own_and_enclosing_repositories() {
        let root = temp_root("repo-detect");
        let nested = root.join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        assert!(!is_inside_git_repo(&nested), "普通目录不应判定为仓库");

        std::fs::create_dir_all(root.join(".git")).unwrap();
        assert!(is_inside_git_repo(&nested), "祖先目录的 .git 必须被识别");
        let _ = std::fs::remove_dir_all(&root);

        let worktree = temp_root("repo-worktree");
        std::fs::write(worktree.join(".git"), "gitdir: ../real/.git/worktrees/x\n").unwrap();
        assert!(
            is_inside_git_repo(&worktree),
            ".git 文件（worktree）必须被识别"
        );
        let _ = std::fs::remove_dir_all(&worktree);
    }

    /// `ensure_project_git_repo` initializes a real repository on a plain
    /// directory and is idempotent. Skips when git is unavailable (the helper is
    /// intentionally best-effort).
    #[test]
    fn initializes_git_repository_once() {
        if crate::utils::exec_resolve::resolve_executable("git").is_none() {
            return;
        }
        let dir = temp_root("git-init");
        if is_inside_git_repo(&dir) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let path = dir.to_str().unwrap();
        assert!(ensure_project_git_repo(path).unwrap(), "首次应创建仓库");
        assert!(dir.join(".git").exists());
        assert!(
            !ensure_project_git_repo(path).unwrap(),
            "已有仓库时不得重复初始化"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
