//! Commands for exporting / saving to user-chosen paths.
//!
//! Trust boundary (INFRA-5 / HOR-3, "frontend parameters are untrusted"): a path
//! string crossing the IPC boundary is NOT proof of user intent. The privileged
//! write commands here only accept paths that the user picked through
//! [`pick_save_path`] in this session — the native dialog runs backend-side
//! (tauri-plugin-dialog Rust API), the chosen path is recorded in a session set,
//! and `save_binary_file` / `memory_export_file` refuse everything else.
//!
//! Copy source paths are additionally restricted to the app attachments
//! directory to prevent arbitrary file reads.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

use crate::ierr;

// ====== Session-approved dialog paths ======

/// Paths approved by the user via the backend save dialog in this session.
fn approved_save_paths() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Paths approved by the user via the backend open dialog in this session.
fn approved_read_paths() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Record a save path chosen through the backend dialog (exact string form).
pub(crate) fn approve_save_path(path: &str) {
    approved_save_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.to_string());
}

/// Whether the exact path string was chosen through the backend save dialog.
pub(crate) fn is_approved_save_path(path: &str) -> bool {
    approved_save_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(path)
}

/// Canonical spelling used by the session-approved read set.
///
/// The native dialog returns a normal drive path while attachment commands
/// canonicalize before the lookup (and Windows canonicalize adds a `\\?\`
/// prefix). Recording and checking through this helper makes both sides
/// spelling-invariant without weakening the exact-path gesture gate.
fn approved_read_key(path: &str) -> String {
    let canonical = std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string());
    crate::utils::file_tools::strip_windows_extended_prefix(&canonical)
}

/// Record a read path chosen through the backend open dialog.
pub(crate) fn approve_read_path(path: &str) {
    approved_read_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(approved_read_key(path));
}

/// Whether the path was chosen through the backend open dialog.
pub(crate) fn is_approved_read_path(path: &str) -> bool {
    approved_read_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&approved_read_key(path))
}

// ====== OS drag-and-drop gesture (plan 025) ======

/// Paths observed by the backend DragDrop window event, with receipt time.
/// The JS drop listener and the IPC command race by design; a short claim
/// window lets the attachment command verify that the OS actually dropped the
/// exact path the renderer asks to read. A renderer that fabricates a path
/// can never produce the OS event.
fn dropped_paths() -> &'static Mutex<Vec<(String, std::time::Instant)>> {
    static S: OnceLock<Mutex<Vec<(String, std::time::Instant)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

/// How long a recorded drop remains claimable by an attachment command.
const DROP_APPROVAL_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// Records paths dropped onto any window (canonicalized when possible; the
/// prune keeps the queue bounded).
pub(crate) fn record_dropped_paths(paths: &[std::path::PathBuf]) {
    let now = std::time::Instant::now();
    let mut queue = dropped_paths().lock().unwrap_or_else(|e| e.into_inner());
    queue.retain(|(_, at)| now.duration_since(*at) < DROP_APPROVAL_TTL);
    for p in paths {
        let canonical = std::fs::canonicalize(p)
            .map(|c| c.to_string_lossy().into_owned())
            .unwrap_or_else(|_| p.to_string_lossy().into_owned());
        queue.push((canonical, now));
    }
}

/// Polls for an OS-observed drop of exactly `path` (canonical form) until the
/// deadline; on a hit records it in the approved-read set and returns true.
/// The queue lock is taken only inside the synchronous probe (never held
/// across an await — the command futures must stay Send).
pub(crate) async fn approve_dropped_path(path: &str, timeout: std::time::Duration) -> bool {
    let canonical = std::fs::canonicalize(path)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string());

    fn probe_drop_queue(canonical: &str, path: &str) -> Option<String> {
        let now = std::time::Instant::now();
        let mut queue = dropped_paths().lock().unwrap_or_else(|e| e.into_inner());
        queue.retain(|(_, at)| now.duration_since(*at) < DROP_APPROVAL_TTL);
        let idx = queue
            .iter()
            .position(|(p, _)| p == canonical || p == path)?;
        let claimed = queue.remove(idx).0;
        Some(claimed)
    }

    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(claimed) = probe_drop_queue(&canonical, path) {
            approve_read_path(&claimed);
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// Open the native **save** dialog (backend-side) and return the chosen path.
/// The returned path is recorded as session-approved for the privileged write
/// commands; `None` means the user cancelled.
///
/// # Parameters
/// - `default_name` — suggested file name
/// - `filter_name` / `extensions` — optional single file-type filter (e.g. "PDF" / ["pdf"])
#[tauri::command]
pub async fn pick_save_path(
    app: tauri::AppHandle,
    default_name: String,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app.dialog().file().set_file_name(default_name);
        if let Some(exts) = extensions.as_deref() {
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                builder = builder.add_filter(
                    filter_name.unwrap_or_else(|| "Files".to_string()).as_str(),
                    &refs,
                );
            }
        }
        builder.blocking_save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(picked.and_then(|fp| {
        fp.into_path().ok().map(|p| {
            let s = p.to_string_lossy().into_owned();
            approve_save_path(&s);
            s
        })
    }))
}

/// Open the native **open** dialog (backend-side) and return the chosen file path.
/// The returned path is recorded as session-approved for read commands
/// (e.g. `memory_import_file`); `None` means the user cancelled.
///
/// # Parameters
/// - `filter_name` / `extensions` — optional single file-type filter (e.g. "JSON" / ["json"])
#[tauri::command]
pub async fn pick_open_path(
    app: tauri::AppHandle,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app.dialog().file();
        if let Some(exts) = extensions.as_deref() {
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                builder = builder.add_filter(
                    filter_name.unwrap_or_else(|| "Files".to_string()).as_str(),
                    &refs,
                );
            }
        }
        builder.blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(picked.and_then(|fp| {
        fp.into_path().ok().map(|p| {
            let s = p.to_string_lossy().into_owned();
            approve_read_path(&s);
            s
        })
    }))
}

/// Open the native **open** dialog with multi-select and return the chosen
/// paths. Every returned path is recorded as session-approved (plan 025:
/// attachment reads require a dialog or drop gesture).
///
/// # Parameters
/// - `filter_name` / `extensions` — optional single file-type filter
#[tauri::command]
pub async fn pick_open_paths(
    app: tauri::AppHandle,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Vec<String>, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app.dialog().file();
        if let Some(exts) = extensions.as_deref() {
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                builder = builder.add_filter(
                    filter_name.unwrap_or_else(|| "Files".to_string()).as_str(),
                    &refs,
                );
            }
        }
        builder.blocking_pick_files()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(picked
        .unwrap_or_default()
        .into_iter()
        .filter_map(|fp| {
            fp.into_path().ok().map(|p| {
                let s = p.to_string_lossy().into_owned();
                approve_read_path(&s);
                s
            })
        })
        .collect())
}

/// Validate a save path: non-empty, absolute, and with a creatable parent directory.
fn validate_save_path(path: &str) -> Result<std::path::PathBuf, String> {
    if path.trim().is_empty() {
        return Err(ierr!("保存路径不能为空", "Save path must not be empty"));
    }
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err(ierr!(
            "保存路径必须是绝对路径",
            "Save path must be absolute"
        ));
    }
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ierr!("无法创建目录: {}", "Failed to create directory: {}", e))?;
        }
    }
    Ok(p.to_path_buf())
}

/// Write bytes to a path chosen by the user via the backend save dialog
/// (HTML/PDF export, image save-as, etc.).
///
/// # Parameters
/// - `path` — target absolute path (**must** be a path returned by `pick_save_path`
///   in this session; a bare IPC string is refused — INFRA-5)
/// - `bytes` — byte content to write
#[tauri::command]
pub fn save_binary_file(path: String, bytes: Vec<u8>) -> Result<(), String> {
    if !is_approved_save_path(&path) {
        return Err(ierr!(
            "保存路径未经过系统保存对话框确认，已拒绝写入",
            "Save path was not confirmed through the system save dialog; write refused"
        ));
    }
    let p = validate_save_path(&path)?;
    crate::core::fs_util::atomic_write(&p, &bytes).map_err(|e| e.to_string())
}

/// Copy a stored attachment image to a path chosen by the user via the backend save dialog.
///
/// The source path must be inside the app attachments directory (`app_data/attachments`)
/// to prevent arbitrary file reads. The destination path must have been returned by
/// `pick_save_path` in this session.
///
/// # Parameters
/// - `src` — source absolute path (must be inside `app_data/attachments`)
/// - `dest` — target absolute path (session-approved via `pick_save_path`)
#[tauri::command]
pub fn copy_stored_image(app: tauri::AppHandle, src: String, dest: String) -> Result<(), String> {
    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let allowed_root = app_data.join("attachments");
    let allowed_root = std::fs::canonicalize(&allowed_root).map_err(|e| e.to_string())?;

    let src_abs = std::fs::canonicalize(std::path::Path::new(&src)).map_err(|e| e.to_string())?;
    if !src_abs.starts_with(&allowed_root) {
        return Err(ierr!(
            "源文件不在允许的附件目录内",
            "Source file is not inside the allowed attachments directory"
        ));
    }

    if !is_approved_save_path(&dest) {
        return Err(ierr!(
            "保存路径未经过系统保存对话框确认，已拒绝写入",
            "Save path was not confirmed through the system save dialog; write refused"
        ));
    }
    let dest_p = validate_save_path(&dest)?;
    std::fs::copy(&src_abs, &dest_p).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_read_path_matches_raw_and_canonical_spellings() {
        let dir = std::env::temp_dir().join(format!(
            "aio-approval-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("picked.txt");
        std::fs::write(&file, "x").expect("file");

        let raw = file.to_string_lossy().into_owned();
        let canonical = std::fs::canonicalize(&file)
            .expect("canonicalize")
            .to_string_lossy()
            .into_owned();

        approve_read_path(&raw);
        assert!(
            is_approved_read_path(&raw),
            "the dialog-shaped spelling must remain approved"
        );
        assert!(
            is_approved_read_path(&canonical),
            "the canonicalized spelling used by attachment commands must match"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn dropped_path_is_claimable_exactly_once() {
        let dir = std::env::temp_dir().join(format!(
            "aio-drop-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("dropped.txt");
        std::fs::write(&file, "x").expect("file");

        let path = file.to_string_lossy().into_owned();
        record_dropped_paths(std::slice::from_ref(&file));
        assert!(
            approve_dropped_path(&path, std::time::Duration::from_millis(200)).await,
            "a just-recorded drop must be claimable"
        );
        // Claim consumed it: a second claim must fail (fast timeout).
        assert!(
            !approve_dropped_path(&path, std::time::Duration::from_millis(50)).await,
            "a claimed drop must not be claimable twice"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unknown_path_is_not_claimable() {
        let dir = std::env::temp_dir().join(format!(
            "aio-drop-none-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("never-dropped.txt");
        std::fs::write(&file, "x").expect("file");
        // Nothing recorded for this path.
        let path = file.to_string_lossy().into_owned();
        assert!(
            !approve_dropped_path(&path, std::time::Duration::from_millis(80)).await,
            "an unrecorded path must never be claimable"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_dropped_entries_are_pruned() {
        let dir = std::env::temp_dir().join(format!(
            "aio-drop-stale-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("stale.txt");
        std::fs::write(&file, "x").expect("file");

        record_dropped_paths(std::slice::from_ref(&file));
        // Age ONLY this test's entry past the TTL (the queue is a shared
        // global — backdating every entry would race the parallel tests that
        // are mid-claim). The prune happens on the next record call.
        {
            let mut queue = dropped_paths().lock().unwrap_or_else(|e| e.into_inner());
            let now = std::time::Instant::now();
            for entry in queue.iter_mut() {
                if entry.0.ends_with("stale.txt") {
                    entry.1 = now - DROP_APPROVAL_TTL - std::time::Duration::from_secs(1);
                }
            }
        }
        let other = dir.join("fresh.txt");
        std::fs::write(&other, "y").expect("file");
        record_dropped_paths(std::slice::from_ref(&other));
        {
            let queue = dropped_paths().lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                !queue.iter().any(|(p, _)| p.ends_with("stale.txt")),
                "stale entries must be pruned on the next record"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
