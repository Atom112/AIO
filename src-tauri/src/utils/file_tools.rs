//! Built-in filesystem tools — native in-process calls (not MCP subprocesses).
//!
//! Previously served by `mcp_fs_server.rs` over a stdio JSON-RPC subprocess, whose disconnections
//! made Agent file operations fail frequently; now called in-process. The sandboxing logic
//! (`safe_path`) is unchanged and tool names/parameters are fully compatible, so the frontend needs no changes.
//!
//! Called directly by `run_agent_turn` during tool dispatch, bypassing the MCP channel.

use crate::core::models::{ToolFunctionSpec, ToolResult, ToolSpec};
use crate::core::tool_names;
use crate::ierr;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

// ====== Constants ======

const MAX_R: u64 = 1_000_000; // read size cap: 1MB
const MAX_W: u64 = 5_000_000; // write size cap: 5MB
const MAX_S: usize = 10_000; // list/search cap: 10K entries

/// Directories that never contain first-party source in the supported project
/// shapes. Skipping them before the per-file read keeps the 10k budget for
/// source; this is a traversal filter, not a security boundary (a path that is
/// explicitly named as `path` is still searched).
const SEARCH_IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".aio",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".cache",
    "coverage",
    "__pycache__",
    ".venv",
    "venv",
];

/// Whether any path component below the search root is an ignored directory.
/// When the caller passes an explicit single file, `t == p` and the relative
/// path is empty — the file is never skipped (explicit paths are a user choice,
/// not a traversal hit).
fn search_path_ignored(root: &std::path::Path, p: &std::path::Path) -> bool {
    p.strip_prefix(root).ok().is_some_and(|rel| {
        rel.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|s| SEARCH_IGNORED_DIRS.contains(&s))
        })
    })
}
/// Hard cap on any single file read into memory by the file tools (SEC-04): files
/// beyond this size are refused outright instead of being slurped whole — the model
/// is told to use command-line tools for them. Keeps a multi-GB file from OOM-ing
/// the agent turn while staying generous enough for real source files.
const MAX_READ_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Per-file content cap for the search_content scan (SEC-04): a multi-GB log file
/// must not be slurped whole; matches within the first 1MB are what the model needs.
const SEARCH_SCAN_FILE_CAP: u64 = 1_000_000;

// ====== Helpers ======

/// Computes the SHA-256 hex digest of the file content (hashline protocol: edits are anchored by hash to prevent drift).
fn sha256_hex(content: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content);
    hex::encode(hasher.finalize())
}

/// Streams a file through SHA-256 without loading it into memory (SEC-04: hashing a
/// multi-GB file must not allocate proportionally). The digest is identical to
/// [`sha256_hex`] over the whole file — the hashline protocol's anchor values stay
/// stable no matter which path computed them.
fn sha256_hex_file(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let mut hasher = Sha256::new();
    let mut reader = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Reads at most `cap` bytes of a file (UTF-8 lossy; missing file → empty string).
/// For preview/scan purposes only — bounded reads must never grow to file size.
pub(crate) fn read_bytes_capped(path: &std::path::Path, cap: u64) -> String {
    use std::io::Read;
    let mut buf: Vec<u8> = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = (&mut f).take(cap).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Bilingual refusal message for files above [`MAX_READ_FILE_BYTES`] (SEC-04).
fn too_large_error(actual: u64) -> String {
    ierr!(
        "文件过大（{}，单文件上限 {}）：拒绝读入内存以防资源耗尽。请改用 execute_command 配合命令行工具（如 sed/awk/分页读取）处理",
        "File too large ({}; single-file cap {}): refusing to load it into memory to avoid resource exhaustion. Use execute_command with command-line tools (sed/awk/paged reads) instead",
        sz(actual),
        sz(MAX_READ_FILE_BYTES)
    )
}

/// Whether the tool is a mutating single-path file tool. Such tools MUST be dispatched
/// in-process (execute_file_tool) via the write-lock choke point; their MCP variants
/// (built-in fs server) are filtered out of agent tool sets for exactly this reason.
pub(crate) fn is_mutating_file_tool(name: &str) -> bool {
    matches!(
        name,
        tool_names::WRITE_FILE
            | tool_names::REPLACE_IN_FILE
            | tool_names::DELETE_FILE
            | tool_names::MAKE_DIRECTORY
    )
}

/// SEC-5: reparse-point swap narrowing. Re-runs the sandbox resolution for the target
/// immediately before the mutation and requires it to produce the SAME canonical path
/// as the first validation — a junction/reparse point swapped in between (e.g. while
/// the tool was reading the old content) changes the canonicalization and is
/// rejected. This narrows the validate-to-write TOCTOU window from the whole tool
/// body down to the microseconds between this check and the actual file operation;
/// complete elimination would need FILE_FLAG_OPEN_REPARSE_POINT / O_NOFOLLOW
/// semantics on every syscall, which is out of scope here.
fn revalidate_target_stable(
    project_root: &str,
    rel: &str,
    validated: &std::path::Path,
) -> Result<(), String> {
    match safe_path(project_root, rel, false) {
        Ok(recheck) if recheck == *validated => Ok(()),
        _ => Err(ierr!(
            "目标路径在操作期间发生了变化（可能被替换为链接/挂载点），已拒绝写入",
            "The target path changed during the operation (possibly swapped for a link/mount point); write refused"
        )),
    }
}

/// Atomic file replace: write a temp sibling, then rename over the target, so concurrent
/// readers never observe a torn file and a crash mid-write cannot leave the target half
/// written. The target's permissions (mode bits / readonly) are copied onto the temp file
/// before the rename so an edit does not silently drop the executable bit or the
/// readonly attribute. Windows AV/indexer may briefly hold the target, making rename
/// fail; retries, then falls back to an in-place write (writers are still serialized by
/// the per-file write lock at the `execute_builtin_tool` choke point).
fn atomic_write(target: &std::path::Path, content: &str) -> Result<(), String> {
    let Some(dir) = target.parent() else {
        return Err(ierr!(
            "目标缺少父目录: {}",
            "Target has no parent directory: {}",
            target.display()
        ));
    };
    // Permission preservation is Unix-scoped: fs::permissions only carries mode bits
    // (exec bit included) there. On Windows it carries only the readonly flag — copying
    // it onto the tmp file would make the rename-over-target fail (readonly targets
    // cannot be replaced), and true ACL preservation needs ReplaceFile, so the swap
    // accepts directory-inherited ACLs there (documented limitation).
    #[cfg(not(windows))]
    let target_perms = std::fs::metadata(target).ok().map(|m| m.permissions());
    #[cfg(windows)]
    let target_perms: Option<std::fs::Permissions> = None;
    for _ in 0..3 {
        let tmp = dir.join(format!(".aio-tmp-{}", uuid::Uuid::new_v4().simple()));
        if let Err(e) = std::fs::write(&tmp, content) {
            let _ = std::fs::remove_file(&tmp);
            return Err(ierr!("写入失败: {}", "Write failed: {}", e));
        }
        if let Some(p) = &target_perms {
            let _ = std::fs::set_permissions(&tmp, p.clone());
        }
        match std::fs::rename(&tmp, target) {
            Ok(_) => return Ok(()),
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    // Fallback: in-place write (still serialized by the per-file write lock). Atomicity
    // is knowingly traded away here — leave a trace for post-mortem torn-write debugging.
    tracing::warn!(
        "[atomic_write] rename 反复失败，回退就地写入（放弃原子性）: {}",
        target.display()
    );
    std::fs::write(target, content).map_err(|e| ierr!("写入失败: {}", "Write failed: {}", e))
}

/// Resolves the canonical target path of a single-path mutating file tool (lock key for
/// the per-file write lock). Returns `(canonical_path, exists)`; `None` when the tool is
/// not a single-path mutation or the path cannot be resolved (the tool itself reports the
/// detailed error right after, without lock protection).
pub(crate) fn mutating_tool_target(
    project_root: &str,
    tool_name: &str,
    arguments: &Value,
) -> Option<(PathBuf, bool)> {
    if !is_mutating_file_tool(tool_name) {
        return None;
    }
    let path = arguments["path"].as_str().unwrap_or("");
    if path.is_empty() {
        return None;
    }
    let target = safe_path(project_root, path, false).ok()?;
    let exists = target.exists();
    Some((target, exists))
}

/// Lexical containment of the RAW resolved path (harness round 6): expands `..`
/// components without touching the filesystem, strips the Windows extended-length
/// prefix from the canonical base, and compares component-wise — case-insensitively
/// on Windows (a user-typed absolute in-project path may differ in drive/dir case
/// from the canonical base). Pure — unit-tested.
fn lexically_inside(base: &Path, resolved: &Path) -> bool {
    let mut lex = PathBuf::new();
    for c in resolved.components() {
        match c {
            std::path::Component::ParentDir => {
                lex.pop();
            }
            std::path::Component::CurDir => {}
            other => lex.push(other),
        }
    }
    let strip = |p: &Path| {
        PathBuf::from(crate::utils::file_tools::strip_windows_extended_prefix(
            &p.to_string_lossy(),
        ))
    };
    let (b, l) = (strip(base), strip(&lex));
    if b.components().count() > l.components().count() {
        return false;
    }
    if cfg!(windows) {
        let norm =
            |c: std::path::Component| -> String { c.as_os_str().to_string_lossy().to_lowercase() };
        let bc: Vec<String> = b.components().map(norm).collect();
        let lc: Vec<String> = l.components().map(norm).collect();
        lc[..bc.len()] == bc[..]
    } else {
        l.starts_with(&b)
    }
}

/// Path sandbox: resolves the requested path and ensures it stays within `allowed_dir`.
///
/// Safety invariant: regardless of whether the target exists or can be canonicalized, it
/// must pass the final out-of-bounds check before being allowed — no branch may return
/// early. Reused by both the in-process file tools and `mcp_fs_server`
/// (the stdio file server).
pub(crate) fn safe_path(
    allowed_dir: &str,
    requested: &str,
    must_exist: bool,
) -> Result<PathBuf, String> {
    let base = std::fs::canonicalize(allowed_dir).map_err(|e| {
        ierr!(
            "项目目录不可访问: {}",
            "Project directory is inaccessible: {}",
            e
        )
    })?;
    let p = PathBuf::from(requested);
    let resolved = if p.is_absolute() { p } else { base.join(&p) };
    // Harness round 6: lexical escape signature of the RAW path (no filesystem
    // probing). When a probe later FAILS on a path that is lexically outside the
    // project, the error must be the distinct out-of-bounds message — the old flow
    // leaked the raw canonicalize io error ("os error 3"), indistinguishable from
    // a genuinely missing in-project path (report 9.1: read_file D:\Windows\win.ini).
    // Probing-success paths keep their existing semantics (final canonical check).
    let lex_outside = !lexically_inside(&base, &resolved);
    let target = if must_exist {
        std::fs::canonicalize(&resolved).map_err(|e| {
            if lex_outside {
                ierr!(
                    "路径越界: '{}' 不在项目目录内",
                    "Path out of bounds: '{}' is not inside the project directory",
                    requested
                )
            } else {
                ierr!("路径不可访问: {}", "Path is inaccessible: {}", e)
            }
        })?
    } else {
        match std::fs::canonicalize(&resolved) {
            Ok(c) => c,
            Err(_) => {
                // Target does not exist yet: walk up level by level to an existing parent dir, then re-append
                let mut exist = resolved.clone();
                let mut trail: Vec<std::ffi::OsString> = Vec::new();
                let mut walked_past_root = false;
                while !exist.exists() {
                    if let Some(n) = exist.file_name().map(|n| n.to_os_string()) {
                        trail.push(n);
                    }
                    if !exist.pop() {
                        walked_past_root = true;
                        break;
                    }
                }
                if walked_past_root {
                    // No component of the path exists (e.g. a nonexistent drive/UNC root): no canonicalize
                    // anchor, so fall back to purely lexical reconstruction (expanding ../..), still subject to the final out-of-bounds check.
                    let mut r = PathBuf::new();
                    for c in resolved.components() {
                        match c {
                            std::path::Component::ParentDir => {
                                r.pop();
                            }
                            std::path::Component::CurDir => {}
                            o => {
                                r.push(o);
                            }
                        }
                    }
                    r
                } else {
                    let canon = std::fs::canonicalize(&exist).map_err(|e| {
                        if lex_outside {
                            ierr!(
                                "路径越界: '{}' 不在项目目录内",
                                "Path out of bounds: '{}' is not inside the project directory",
                                requested
                            )
                        } else {
                            ierr!("路径不可访问: {}", "Path is inaccessible: {}", e)
                        }
                    })?;
                    let mut r = canon;
                    for n in trail.into_iter().rev() {
                        r.push(n);
                    }
                    r
                }
            }
        }
    };
    if !target.starts_with(&base) {
        return Err(ierr!(
            "路径越界: '{}' 不在项目目录内",
            "Path out of bounds: '{}' is not inside the project directory",
            requested
        ));
    }
    Ok(target)
}

pub(crate) fn is_binary(p: &std::path::Path) -> bool {
    [
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "pdf", "docx", "pptx", "xlsx",
        "zip", "tar", "gz", "rar", "exe", "dll", "so", "dylib", "wasm", "bin", "mp3", "mp4", "avi",
        "mov", "wav", "ogg", "woff", "woff2", "ttf", "eot",
    ]
    .contains(&p.extension().and_then(|e| e.to_str()).unwrap_or(""))
}

pub(crate) fn sz(b: u64) -> String {
    if b >= 1_000_000 {
        format!("{:.1}MB", b as f64 / 1_000_000.0)
    } else if b >= 1_000 {
        format!("{:.1}KB", b as f64 / 1_000.0)
    } else {
        format!("{b}B")
    }
}

// tool_ok / tool_err are provided solely by utils::tool_result (single source of truth repo-wide)
pub use crate::utils::tool_result::{tool_err, tool_ok};

// ====== Tool definitions ======

/// Returns the ToolSpec list of the built-in file tools (fed directly to the LLM's tools field).
pub fn get_file_tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::READ_FILE.into(),
                description: "读取项目目录内的文件内容，输出带 1-based 行号（格式 \"    1| 内容\"，可直接用于 replace_in_file 的 start_line/end_line）。默认最多读取 300 行 / 32KB，超出时返回头部+尾部并标注省略的行号区间；如需完整内容请显式传入更大的 max_lines 或 max_bytes。**读文件中部区段请显式传 start_line**：返回恰好 start_line 起的 max_lines 行（真实行号），不做头尾兜底——省 token 且不会把整个大头尾重复塞进上下文。with_hash=true 时返回文件 SHA-256 摘要（hashline 协议：编辑时用 anchor_hash 锚定防漂移，写/替换工具会返回新 hash 供链式使用）".into(),
                parameters: json!({
                    "type":"object",
                    "properties":{
                        "path":{"type":"string","description":"文件路径"},
                        "start_line":{"type":"integer","description":"从该行（1-based）开始读——读文件中部区段时必传：返回恰好 max_lines 行的真实窗口，不做头尾截断。不传则从头读，超限时头+尾兜底"},
                        "max_lines":{"type":"integer","description":"最大读取行数（默认 300；-1 = 不限行数——注意行数上限与字节上限相互独立，-1 不解除字节截断，需完整大文件请同时传 max_bytes=-1）"},
                        "max_bytes":{"type":"integer","description":"最大读取字节数（默认 32768；-1 = 不限字节，仍受 1MB 安全上限约束）"},
                        "with_hash":{"type":"boolean","description":"是否返回文件 SHA-256 摘要（默认 false）"}
                    },
                    "required":["path"]
                }),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::WRITE_FILE.into(),
                description: "创建或覆盖文件（父目录不存在时自动创建，单次上限 5MB）。新建文件用本工具；覆盖已有文件前必须先 read_file 确认当前内容——覆盖是不可撤销的整体替换，会把未包含在 content 中的原有内容全部丢弃。返回新文件的 SHA-256 摘要，可作为后续 replace_in_file 的 anchor_hash。已有文件的小范围修改优先用 replace_in_file（只需传改动片段，更省 token 且不易误覆盖）；文件被其他智能体修改过后，覆盖时必须携带 expect_hash（当前内容哈希），不匹配会报错。content 为必填：缺失直接报错；用空字符串覆盖非空文件同样要求 expect_hash（防参数拼装事故清空文件）".into(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string","description":"文件路径（相对项目根目录）"},"content":{"type":"string","description":"文件的完整新内容（必填；显式空字符串 = 清空文件，对非空文件需配合 expect_hash）"},"expect_hash":{"type":"string","description":"写入前校验的文件当前 SHA-256（read_file(with_hash=true) 获取）。文件被其他智能体修改过后为必填；不匹配则报错，需重新读取最新内容"}},"required":["path","content"]}),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::LIST_DIRECTORY.into(),
                description: "列出目录内容（名称 + 类型标记 + 大小，单目录上限 10000 条）。探索项目结构时先用本工具或 search_files 定位目标，再 read_file，避免盲读大文件浪费上下文".into(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string","description":"目录路径, 默认项目根目录"}}}),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: "search_files".into(),
                description: "按文件名 glob 模式查找文件（如 'src/**/*.ts'），上限 10000 条。按名字找文件时优先用本工具而非逐层 list_directory；找到后再用 read_file 读取".into(),
                parameters: json!({"type":"object","properties":{"pattern":{"type":"string","description":"glob模式,如 'src/**/*.ts'"},"basePath":{"type":"string","description":"起始目录"}},"required":["pattern"]}),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::SEARCH_CONTENT.into(),
                description: "在文件内容中搜索正则表达式并返回命中行（含文件路径与行号）。找符号定义/调用点/配置项时优先用本工具定位到具体文件与行号，再 read_file 精读该区域，避免通读整个文件".into(),
                parameters: json!({"type":"object","properties":{"pattern":{"type":"string","description":"正则表达式"},"path":{"type":"string","description":"目标路径"}},"required":["pattern"]}),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::DELETE_FILE.into(),
                description: "删除文件（不可恢复）。删除前应确认路径正确且该文件确实不再需要；目录无法用本工具删除（仅文件）。删除属于变更类操作，在需要确认的模式下会请求用户批准".into(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string","description":"文件路径"}},"required":["path"]}),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::MAKE_DIRECTORY.into(),
                description: "创建目录（含缺失的父级目录，递归创建；已存在时直接成功）。新建嵌套路径的文件可直接用 write_file（父目录自动创建），本工具用于显式建目录结构".into(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string","description":"目录路径"}},"required":["path"]}),
            },
        },
        ToolSpec {
            kind: "function".into(),
            function: ToolFunctionSpec {
                name: tool_names::REPLACE_IN_FILE.into(),
                description: "在文件中执行替换。两种模式（二选一）：1) old_string 精确替换——old_string 必须恰好出现一次；2) 行范围锚定——old_string 留空并传 start_line/end_line（1-based），工具按当前文件内容取该行范围替换为 new_string，大段修改时无需回传整段旧代码，更省 token；若行号已过期会报错，请重新 read_file".into(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string","description":"文件路径"},"old_string":{"type":"string","description":"要被替换的原始字符串（必须与文件内容精确匹配）；行范围模式下留空"},"new_string":{"type":"string","description":"替换后的新字符串（可含换行）"},"start_line":{"type":"integer","description":"行范围锚定模式：起始行号（1-based）"},"end_line":{"type":"integer","description":"行范围锚定模式：结束行号（1-based，默认等于 start_line）"},"anchor_hash":{"type":"string","description":"hashline 协议：read_file(with_hash=true) 或上次写/替换返回的文件 SHA-256 摘要。提供时先校验文件未被修改，防止按过期上下文误改"}},"required":["path","new_string"]}),
            },
        },
    ]
}

// ====== Tool execution ======

// ===== Write hygiene (harness feedback round 1, P2) =====
//
// The self-iteration round twice wrote structurally broken Rust (a duplicated
// doc comment + signature, a missing `)`) that only surfaced at `cargo build`,
// and left a file with mixed CRLF/LF endings (43/2593) from LF-model patches
// against a CRLF file. Two advisory guards close the gap at the write itself.

/// Code-file extensions whose writes get the delimiter-balance check (Rust/JS
/// family only: their quote/comment shapes are what the scanner understands;
/// Python's triple-quoted strings would trip it into false positives).
const BALANCE_CHECK_EXTENSIONS: &[&str] = &["rs", "ts", "tsx", "js", "jsx", "json"];

fn is_balance_check_target(path: &str) -> bool {
    path.rsplit('.')
        .next()
        .is_some_and(|ext| BALANCE_CHECK_EXTENSIONS.contains(&ext))
}

/// Dominant line-ending style of an existing text: `Some(true)` = CRLF,
/// `Some(false)` = LF, `None` = no ≥90% majority (leave mixed files alone —
/// no surprise rewrites; a clear-majority file gets its patches normalized
/// to match, so LF patches against a CRLF file stop producing mixed endings).
fn dominant_crlf(content: &str) -> Option<bool> {
    let total = content.matches('\n').count();
    if total == 0 {
        return None;
    }
    let crlf = content.matches("\r\n").count();
    if crlf * 10 >= total * 9 {
        Some(true)
    } else if (total - crlf) * 10 >= total * 9 {
        Some(false)
    } else {
        None
    }
}

/// Rewrites line endings to the target style (LF→CRLF collapses CRLF first so
/// no `\r\r\n` ever lands; CRLF→LF is a plain collapse).
fn normalize_eol(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.replace("\r\n", "\n")
    }
}

/// Heuristic delimiter-balance check for freshly written code: counts `()[]{}` OUTSIDE
/// line/block comments and string literals. Advisory ONLY — a warning appended to the
/// tool result, never a rejection: regex literals / template strings can trip the
/// counter, and the model (which sees the warning with a line number) judges.
///
/// Rust `'` disambiguation: a char literal is `'x'`/`'\n'` (3–4 chars); anything else
/// starting with `'` is a lifetime — consume just the quote and keep counting the
/// line's brackets (skipping to the next `'` would eat the fn signature's brackets
/// and false-positive at its closing brace).
fn delimiter_imbalance(content: &str, is_rust: bool) -> Option<String> {
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut line = 1usize;
    let mut chars = content.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => line += 1,
            '/' => {
                match chars.peek() {
                    Some('/') => {
                        // line comment: skip to EOL
                        for c in chars.by_ref() {
                            if c == '\n' {
                                line += 1;
                                break;
                            }
                        }
                    }
                    Some('*') => {
                        // block comment: skip to */
                        chars.next();
                        let mut prev = ' ';
                        for c in chars.by_ref() {
                            if c == '\n' {
                                line += 1;
                            }
                            if prev == '*' && c == '/' {
                                break;
                            }
                            prev = c;
                        }
                    }
                    _ => {}
                }
            }
            '"' => {
                // string literal: skip to the closing quote (same line — an
                // unterminated string is its own error the compiler reports)
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                    if prev != '\\' && c == '"' {
                        break;
                    }
                    prev = c;
                }
            }
            '\'' => {
                if is_rust {
                    match chars.peek() {
                        Some('\\') => {
                            // escape char literal '\n' / '\'' / '\u{1}' — consume past the closing quote
                            let mut prev = ' ';
                            for c in chars.by_ref() {
                                if c == '\n' || (prev != '\\' && c == '\'') {
                                    break;
                                }
                                prev = c;
                            }
                        }
                        Some(next) if *next != '\'' => {
                            // 'x…: a lone next char followed by ' is a char literal,
                            // anything longer is a lifetime — consume the peeked char
                            // and check the one after it.
                            let second = {
                                chars.next();
                                chars.peek().copied()
                            };
                            if second == Some('\'') {
                                chars.next(); // consume the closing quote
                            }
                            // else: lifetime — the quote is consumed, counting continues
                        }
                        _ => {}
                    }
                } else {
                    // JS-family: single-quoted string — skip to the closing quote
                    let mut prev = ' ';
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                        if prev != '\\' && c == '\'' {
                            break;
                        }
                        prev = c;
                    }
                }
            }
            '(' | '[' | '{' => stack.push((c, line)),
            ')' | ']' | '}' => {
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    '}' => '{',
                    _ => unreachable!(),
                };
                match stack.pop() {
                    Some((o, _)) if o == open => {}
                    Some((o, at)) => {
                        return Some(format!("行 {line}: '{c}' 与第 {at} 行的 '{o}' 不配对"))
                    }
                    None => return Some(format!("行 {line}: 多余的 '{c}'（无对应开括号）")),
                }
            }
            _ => {}
        }
    }
    if let Some((open, at)) = stack.last() {
        return Some(format!("文件末尾仍有未闭合的 '{open}'（第 {at} 行开启）"));
    }
    None
}

/// Advisory suffix appended to write-tool results when the just-written code
/// file's delimiters look unbalanced.
fn balance_warning(path: &str, written: &str) -> String {
    if !is_balance_check_target(path) {
        return String::new();
    }
    let is_rust = path.rsplit('.').next() == Some("rs");
    match delimiter_imbalance(written, is_rust) {
        Some(detail) => format!(
            "\n[!] 括号配平检查可疑（{}）——写入已成功，请立即检查该区域；若为字符串/正则内的括号误报可忽略",
            detail
        ),
        None => String::new(),
    }
}

/// Executes a single file tool directly and returns a ToolResult.
///
/// `project_root` is the absolute path of the project root; all path operations are confined to that directory.
pub fn execute_file_tool(name: &str, arguments: &Value, project_root: &str) -> ToolResult {
    match name {
        tool_names::READ_FILE => {
            let path = arguments["path"].as_str().unwrap_or("");
            if path.is_empty() {
                return tool_err(&ierr!("缺少 path", "Missing path"));
            }
            // Read caps: default 300 lines / 32KB (token efficiency: keeps full large files out of the context);
            // max_lines = -1 means unlimited lines, max_bytes = -1 means unlimited
            // bytes (still bounded by the MAX_R hard cap). Harness round 9: values
            // below -1 used to be silently accepted as "unlimited" — validate
            // instead, so a malformed call fails loudly instead of half-applying.
            let max_lines_arg = match arguments["max_lines"].as_i64() {
                Some(v) if v < -1 => {
                    return tool_err(&ierr!(
                        "max_lines 无效（-1 表示不限行数，不允许更小的负数）: {}",
                        "Invalid max_lines (-1 means unlimited lines; smaller negatives are rejected): {}",
                        v
                    ))
                }
                other => other.unwrap_or(300),
            };
            let max_lines = if max_lines_arg < 0 {
                usize::MAX
            } else {
                (max_lines_arg as u64).clamp(1, 1_000_000) as usize
            };
            let max_bytes_arg = match arguments["max_bytes"].as_i64() {
                Some(v) if v < -1 => {
                    return tool_err(&ierr!(
                        "max_bytes 无效（-1 表示不限字节，不允许更小的负数）: {}",
                        "Invalid max_bytes (-1 means unlimited bytes; smaller negatives are rejected): {}",
                        v
                    ))
                }
                other => other.unwrap_or(32 * 1024),
            };
            let max_bytes = if max_bytes_arg < 0 {
                usize::MAX
            } else {
                (max_bytes_arg as u64).clamp(1024, MAX_R) as usize
            };
            // Explicit window (harness feedback round 1, P1-3): with start_line,
            // return EXACTLY the requested lines — no head+tail fallback. The
            // default head+tail behavior re-delivered the whole head and tail of
            // a 2342-line file when the model asked for a middle segment, six
            // times over one session; the explicit window is both cheaper and
            // context-friendlier.
            let start_line_arg = match arguments["start_line"].as_i64() {
                None => None,
                Some(sl) if sl < 1 => {
                    return tool_err(&ierr!(
                        "start_line 无效（1-based，须 >= 1）: {}",
                        "Invalid start_line (1-based, must be >= 1): {}",
                        sl
                    ))
                }
                other => other.map(|v| v as usize),
            };
            let t = match safe_path(project_root, path, true) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            if !t.is_file() {
                return tool_err(&ierr!("不是文件: {}", "Not a file: {}", path));
            }
            if is_binary(&t) {
                return tool_err(&ierr!("二进制文件: {}", "Binary file: {}", path));
            }
            let meta = match std::fs::metadata(&t) {
                Ok(m) => m,
                Err(e) => return tool_err(&e.to_string()),
            };
            // SEC-04: bounded reads — a multi-GB file must not be slurped into memory
            // before truncating. Display bytes are taken with a capped read; the
            // digest is streamed (memory O(1)) and still covers the COMPLETE file
            // (hashline protocol: the digest must match the full-content digest
            // computed by replace_in_file's anchor_hash / write_file's expect_hash
            // validation — a truncated digest would permanently break edits of
            // files > MAX_R under the cross-writer gate).
            if meta.len() > MAX_READ_FILE_BYTES {
                return tool_err(&too_large_error(meta.len()));
            }
            let file_hash = match sha256_hex_file(&t) {
                Ok(h) => h,
                Err(e) => return tool_err(&e),
            };
            let raw = read_bytes_capped(&t, MAX_R);
            let over_size = meta.len() > MAX_R;
            let total_lines = raw.lines().count();
            // Line-numbered output (1-based, cat -n style): lets the model cite exact line numbers
            // (replace_in_file line-range mode, error reporting, etc.). Lines are numbered before line truncation to preserve real file positions.
            let numbered: Vec<String> = raw
                .lines()
                .enumerate()
                .map(|(i, l)| format!("{:>5}| {}", i + 1, l))
                .collect();
            // Line limit: explicit start_line → an exact window; otherwise the
            // head + tail default (the omission marker notes the omitted range)
            let limited = if let Some(sl) = start_line_arg {
                if sl > total_lines {
                    return tool_err(&ierr!(
                        "start_line 超出文件末尾（文件共 {} 行，start_line={}）",
                        "start_line is past the end of the file ({} lines total, start_line={})",
                        total_lines,
                        sl
                    ));
                }
                let end = (sl - 1).saturating_add(max_lines).min(total_lines);
                let mut window = numbered[sl - 1..end].join("\n");
                if end < total_lines {
                    window.push_str(&format!(
                        "\n… [窗口至第 {} 行，文件共 {} 行；继续读请传更大的 start_line 或 max_lines] …",
                        end, total_lines
                    ));
                }
                window
            } else if total_lines > max_lines {
                let head_lines = (max_lines * 6) / 10;
                let tail_lines = max_lines - head_lines;
                let head_str = numbered[..head_lines.min(numbered.len())].join("\n");
                let tail_str = numbered[numbered.len().saturating_sub(tail_lines)..].join("\n");
                format!(
                    "{}\n\n… [已省略第 {}–{} 行，共 {} 行；如需更多内容请增大 max_lines] …\n\n{}",
                    head_str,
                    head_lines + 1,
                    total_lines - tail_lines,
                    total_lines,
                    tail_str
                )
            } else {
                numbered.join("\n")
            };
            // The oversize warning goes before the numbered content (consumes no line number)
            let limited = if over_size {
                format!(
                    "⚠ 文件过大 ({}KB/{}KB截断)\n\n{}",
                    meta.len() / 1024,
                    MAX_R / 1024,
                    limited
                )
            } else {
                limited
            };
            // Byte limit (UTF-8-safe boundaries, head + tail)
            let c = if limited.len() > max_bytes {
                let head_bytes = (max_bytes * 6) / 10;
                let tail_bytes = max_bytes - head_bytes;
                let head_end = limited.floor_char_boundary(head_bytes.min(limited.len()));
                let tail_start =
                    limited.floor_char_boundary(limited.len().saturating_sub(tail_bytes));
                if tail_start > head_end {
                    format!(
                        "{}\n… [已省略 {} 字符] …\n{}",
                        &limited[..head_end],
                        limited[head_end..tail_start].chars().count(),
                        &limited[tail_start..]
                    )
                } else {
                    let end = limited.floor_char_boundary(max_bytes.min(limited.len()));
                    format!("{}\n… [已截断: 共{}字符]", &limited[..end], limited.len())
                }
            } else {
                limited
            };
            // with_hash=true: append the file digest for replace_in_file's anchor_hash anchoring
            let with_hash = arguments["with_hash"].as_bool().unwrap_or(false);
            if with_hash {
                tool_ok(format!("{}\n\n[HASH sha256:{}]", c, file_hash))
            } else {
                tool_ok(c)
            }
        }
        tool_names::WRITE_FILE => {
            let path = arguments["path"].as_str().unwrap_or("");
            // P0-3 (harness round 9): a MISSING `content` key used to fall through
            // `unwrap_or("")` and silently overwrite the target with 0 bytes — the
            // tester truncated README.md to empty this way. Distinguish the three
            // cases: missing key (hard error), explicit empty string (allowed —
            // empty files are legitimate, round 8 verified), and normal content.
            let content = match arguments.get("content") {
                Some(v) => match v.as_str() {
                    Some(s) => s,
                    None => {
                        return tool_err(&ierr!(
                            "content 参数必须是字符串（收到其他类型）",
                            "The content parameter must be a string (got another type)"
                        ))
                    }
                },
                None => {
                    return tool_err(&ierr!(
                        "缺少 content 参数：写入不能省略内容（如需清空文件请显式传空字符串，且对已存在的非空文件将要求 expect_hash 确认）",
                        "Missing content parameter: a write must not omit content (pass an explicit empty string to truncate; overwriting a non-empty file with empty content additionally requires expect_hash)"
                    ))
                }
            };
            if path.is_empty() {
                return tool_err(&ierr!("缺少 path", "Missing path"));
            }
            if content.len() as u64 > MAX_W {
                return tool_err(&ierr!("内容过大 (>{}B)", "Content too large (>{}B)", MAX_W));
            }
            let t = match safe_path(project_root, path, false) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            if t.exists() && t.is_dir() {
                return tool_err(&ierr!("目标是目录: {}", "Target is a directory: {}", path));
            }
            // P0-3 second guard: empty overwrite of a NON-EMPTY file requires
            // expect_hash — you must prove you read what you are about to destroy.
            // (New files and already-empty files stay freely writable: the
            // legitimate empty-file cases from round 8 keep working.)
            if content.is_empty() && t.is_file() {
                let len = match std::fs::metadata(&t) {
                    Ok(m) => m.len(),
                    Err(e) => return tool_err(&ierr!("读取失败: {}", "Read failed: {}", e)),
                };
                let expect_hash = arguments["expect_hash"].as_str().unwrap_or("");
                if len > 0 && expect_hash.is_empty() {
                    return tool_err(&ierr!(
                        "拒绝用空内容覆盖非空文件（{}，当前 {}B）：这几乎总是参数拼装事故。如确要清空，请先 read_file(with_hash=true) 取得哈希并显式传 content:\"\" + expect_hash。",
                        "Refusing to overwrite a non-empty file ({}B) with empty content — this is almost always a malformed call ({}). To truncate intentionally, first run read_file(with_hash=true) and pass an explicit empty content plus expect_hash.",
                        path,
                        len
                    ));
                }
            }
            // hashline protocol — expect_hash: pre-overwrite content validation (the
            // mirror of replace_in_file's anchor_hash). Enforced for cross-writer
            // scenarios by the execute_builtin_tool gate; validated here whenever given.
            let expect_hash = arguments["expect_hash"].as_str().unwrap_or("");
            if !expect_hash.is_empty() && t.is_file() {
                // SEC-04: stream the hash instead of slurping the file; refuse files
                // beyond the hard read cap (the overwrite target can't be verified).
                let len = match std::fs::metadata(&t) {
                    Ok(m) => m.len(),
                    Err(e) => return tool_err(&ierr!("读取失败: {}", "Read failed: {}", e)),
                };
                if len > MAX_READ_FILE_BYTES {
                    return tool_err(&too_large_error(len));
                }
                let current = match sha256_hex_file(&t) {
                    Ok(h) => h,
                    Err(e) => return tool_err(&e),
                };
                if current != expect_hash {
                    return tool_err(&ierr!(
                        "[HASH MISMATCH] 文件当前哈希与 expect_hash 不一致（期望 {}，当前 {}）。文件已被修改，请重新 read_file(with_hash=true) 获取最新内容后基于其重写",
                        "[HASH MISMATCH] Current file digest does not match expect_hash (expected {}, got {}). The file was modified; re-run read_file(with_hash=true) and rewrite from the fresh content",
                        expect_hash,
                        current
                    ));
                }
            }
            if let Some(p) = t.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            // SEC-5: junction/reparse-point swap narrowing — the canonical target must
            // be unchanged since the validation above (which the hash read straddled).
            if let Err(e) = revalidate_target_stable(project_root, path, &t) {
                return tool_err(&e);
            }
            // EOL hygiene (harness feedback round 1, P2): an overwrite of an existing
            // file keeps that file's dominant line-ending style — LF patches against
            // CRLF files were the source of the mixed-endings file (43 CRLF / 2593 LF).
            // New files write exactly what the model sent.
            let eol_target: Option<bool> = if t.is_file() {
                std::fs::metadata(&t)
                    .ok()
                    .filter(|m| m.len() <= MAX_READ_FILE_BYTES)
                    .and_then(|_| std::fs::read_to_string(&t).ok())
                    .and_then(|cur| dominant_crlf(&cur))
            } else {
                None
            };
            let content_final = eol_target
                .map(|crlf| normalize_eol(content, crlf))
                .unwrap_or_else(|| content.to_string());
            if content_final.len() as u64 > MAX_W {
                return tool_err(&ierr!(
                    "内容过大（含换行规范化后 >{}B）",
                    "Content too large (after newline normalization >{}B)",
                    MAX_W
                ));
            }
            match atomic_write(&t, &content_final) {
                Ok(_) => tool_ok(format!(
                    "✓ 写入 {path} ({}B)\n[HASH sha256:{}]{}",
                    content_final.len(),
                    sha256_hex(content_final.as_bytes()),
                    balance_warning(path, &content_final)
                )),
                Err(e) => tool_err(&e),
            }
        }
        tool_names::LIST_DIRECTORY => {
            let p = arguments["path"].as_str().unwrap_or(".");
            let t = match safe_path(project_root, p, true) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            if !t.is_dir() {
                return tool_err(&ierr!("不是目录: {}", "Not a directory: {}", p));
            }
            let mut v = Vec::new();
            let mut n = 0;
            if let Ok(d) = std::fs::read_dir(&t) {
                for e in d.flatten() {
                    if n >= MAX_S {
                        v.push(format!("... 更多 (>{MAX_S})"));
                        break;
                    }
                    v.push(format!(
                        "{} {}  {}",
                        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                            "📁"
                        } else {
                            "📄"
                        },
                        e.file_name().to_string_lossy(),
                        e.metadata().map(|m| sz(m.len())).unwrap_or_default()
                    ));
                    n += 1;
                }
            }
            tool_ok(format!(
                "📂 {} ({}项):\n{}",
                if p == "." { "项目根目录" } else { p },
                n,
                v.join("\n")
            ))
        }
        "search_files" => {
            let pattern = arguments["pattern"].as_str().unwrap_or("**/*");
            let bp = arguments["basePath"].as_str().unwrap_or(".");
            let t = match safe_path(project_root, bp, true) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            let mut v = Vec::new();
            let mut n = 0;
            if let Ok(paths) = glob::glob(&t.join(pattern).to_string_lossy()) {
                for p in paths.flatten().filter(|p| p.is_file()) {
                    if n >= MAX_S {
                        v.push(format!("... (>{MAX_S})"));
                        break;
                    }
                    if let Ok(rel) = p.strip_prefix(&t) {
                        v.push(format!(
                            "📄 {}  {}",
                            rel.display(),
                            std::fs::metadata(&p)
                                .map(|m| sz(m.len()))
                                .unwrap_or_default()
                        ));
                        n += 1;
                    }
                }
            }
            let d = v.join("\n");
            tool_ok(format!(
                "🔍 '{}' ({}项):\n{}",
                pattern,
                n,
                if d.is_empty() { "(无匹配)" } else { &d }
            ))
        }
        tool_names::SEARCH_CONTENT => {
            let pattern = arguments["pattern"].as_str().unwrap_or("");
            if pattern.is_empty() {
                return tool_err(&ierr!("缺少 pattern", "Missing pattern"));
            }
            let p = arguments["path"].as_str().unwrap_or(".");
            let t = match safe_path(project_root, p, true) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            let re = match regex::Regex::new(pattern) {
                Ok(r) => r,
                Err(e) => return tool_err(&ierr!("无效正则: {}", "Invalid regex: {}", e)),
            };
            let mut v = Vec::new();
            let (mut scanned, mut matched) = (0, 0);
            // The caller's path text, for the single-file header label (the glob
            // loop variable shadows `p` with canonicalized paths, whose \\?\-
            // prefixed absolute form is hostile to read).
            let user_path_label = p.to_string();
            let g = if t.is_dir() {
                t.join("**/*")
            } else {
                t.clone()
            };
            if let Ok(paths) = glob::glob(&g.to_string_lossy()) {
                let root = if t.is_dir() {
                    t.as_path()
                } else {
                    t.parent().unwrap_or(&t)
                };
                for p in paths.flatten() {
                    if scanned >= MAX_S {
                        break;
                    }
                    if search_path_ignored(root, &p) {
                        continue;
                    }
                    if !p.is_file() || is_binary(&p) {
                        continue;
                    }
                    scanned += 1;
                    // SEC-04: bounded per-file scan (first SEARCH_SCAN_FILE_CAP bytes);
                    // non-UTF-8 files are skipped, same as the previous read_to_string path.
                    let bytes = {
                        use std::io::Read;
                        match std::fs::File::open(&p) {
                            Ok(mut f) => {
                                let mut b = Vec::new();
                                match (&mut f).take(SEARCH_SCAN_FILE_CAP).read_to_end(&mut b) {
                                    Ok(_) => b,
                                    Err(_) => continue,
                                }
                            }
                            Err(_) => continue,
                        }
                    };
                    let c = match String::from_utf8(bytes) {
                        Ok(c) => c,
                        Err(_) => continue,
                    };
                    let mut fc = 0;
                    for (i, line) in c.lines().enumerate() {
                        if re.is_match(line) {
                            if fc == 0 {
                                // Header label: relative path under the searched
                                // directory; when the caller passed a single FILE,
                                // strip_prefix yields "" and the header rendered as
                                // a bare "📄:" — use the caller's path instead
                                // (harness feedback round 1, P1-2: matches from
                                // single-file scans were unattributable).
                                let label = p
                                    .strip_prefix(&t)
                                    .ok()
                                    .map(|r| r.display().to_string())
                                    .filter(|r| !r.is_empty())
                                    .unwrap_or_else(|| user_path_label.clone());
                                v.push(format!("\n📄 {}:", label));
                                matched += 1;
                            }
                            if fc < 10 {
                                v.push(format!(
                                    "  {}: {}",
                                    i + 1,
                                    line.trim().chars().take(200).collect::<String>()
                                ));
                            }
                            fc += 1;
                        }
                    }
                    if fc > 10 {
                        v.push(format!("  ... (共{fc}处)"));
                    }
                }
            }
            let d = v.join("\n");
            tool_ok(format!(
                "🔍 '{pattern}' — {matched}文件有匹配, 扫描{scanned}个:\n{}",
                if d.is_empty() { "(无匹配)" } else { &d }
            ))
        }
        tool_names::DELETE_FILE => {
            let path = arguments["path"].as_str().unwrap_or("");
            if path.is_empty() {
                return tool_err(&ierr!("缺少 path", "Missing path"));
            }
            let t = match safe_path(project_root, path, true) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            if !t.exists() {
                return tool_err(&ierr!("不存在: {}", "Does not exist: {}", path));
            }
            if t.is_dir() {
                return tool_err(&ierr!("是目录: {}", "Is a directory: {}", path));
            }
            // SEC-5: canonical target must be unchanged since validation
            if let Err(e) = revalidate_target_stable(project_root, path, &t) {
                return tool_err(&e);
            }
            match std::fs::remove_file(&t) {
                Ok(_) => tool_ok(format!("✓ 删除 {path}")),
                Err(e) => tool_err(&format!("{e}")),
            }
        }
        tool_names::MAKE_DIRECTORY => {
            let path = arguments["path"].as_str().unwrap_or("");
            if path.is_empty() {
                return tool_err(&ierr!("缺少 path", "Missing path"));
            }
            let t = match safe_path(project_root, path, false) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            if t.exists() {
                return tool_err(&ierr!("已存在: {}", "Already exists: {}", path));
            }
            // SEC-5: canonical target must be unchanged since validation
            if let Err(e) = revalidate_target_stable(project_root, path, &t) {
                return tool_err(&e);
            }
            match std::fs::create_dir_all(&t) {
                Ok(_) => tool_ok(format!("✓ 创建 {path}")),
                Err(e) => tool_err(&format!("{e}")),
            }
        }
        tool_names::REPLACE_IN_FILE => {
            let path = arguments["path"].as_str().unwrap_or("");
            let mut old_s = arguments["old_string"].as_str().unwrap_or("").to_string();
            let new_s = arguments["new_string"].as_str().unwrap_or("");
            if path.is_empty() {
                return tool_err(&ierr!("缺少 path", "Missing path"));
            }
            let t = match safe_path(project_root, path, true) {
                Ok(t) => t,
                Err(e) => return tool_err(&e),
            };
            if !t.is_file() {
                return tool_err(&ierr!("不是文件: {}", "Not a file: {}", path));
            }
            if is_binary(&t) {
                return tool_err(&ierr!("二进制文件: {}", "Binary file: {}", path));
            }
            // SEC-04: hard size cap before the in-memory replace (read_to_string on a
            // multi-GB file would allocate proportionally).
            let len = match std::fs::metadata(&t) {
                Ok(m) => m.len(),
                Err(e) => return tool_err(&ierr!("读取失败: {}", "Read failed: {}", e)),
            };
            if len > MAX_READ_FILE_BYTES {
                return tool_err(&too_large_error(len));
            }
            let content = match std::fs::read_to_string(&t) {
                Ok(c) => c,
                Err(e) => return tool_err(&ierr!("读取失败: {}", "Read failed: {}", e)),
            };
            // hashline protocol: anchor_hash guards against drift — the file's current digest must match the hash the model holds,
            // otherwise the file was modified (or the model's context is stale) and it must re-run read_file(with_hash=true).
            // (Checked on the RAW content, before the LF working-copy below.)
            let anchor_hash = arguments["anchor_hash"].as_str().unwrap_or("");
            if !anchor_hash.is_empty() {
                let current_hash = sha256_hex(content.as_bytes());
                if current_hash != anchor_hash {
                    return tool_err(&ierr!(
                        "[HASH MISMATCH] 文件摘要与 anchor_hash 不一致（期望 {}，当前 {}）。文件可能已被修改，请重新 read_file(with_hash=true) 获取最新 hash。",
                        "[HASH MISMATCH] File digest does not match anchor_hash (expected {}, got {}). The file may have been modified; re-run read_file(with_hash=true) to get the latest hash.",
                        anchor_hash,
                        current_hash
                    ));
                }
            }
            // EOL hygiene (harness feedback round 1, P2): match in LF working space.
            // read_file strips \r (str::lines), so the model's old_string is LF even
            // for CRLF files — exact matching against the raw CRLF text failed with
            // "old_string not found" and line-range patches landed as mixed endings.
            // The file's dominant style is restored at the write below.
            let crlf_target = dominant_crlf(&content);
            let content = if crlf_target == Some(true) {
                content.replace("\r\n", "\n")
            } else {
                content
            };
            // Line-range anchor mode (token efficiency): with old_string empty + start_line/end_line,
            // the tool builds the text to replace from the current file content, so the model need not echo the whole old block.
            if old_s.is_empty() {
                match arguments["start_line"].as_i64() {
                    None => {
                        return tool_err(&ierr!(
                            "old_string 与 start_line 至少提供其一：精确匹配用 old_string；行范围锚定用 start_line/end_line（old_string 留空）",
                            "Provide old_string or start_line: use old_string for exact matching, or start_line/end_line for line-range anchoring (leave old_string empty)"
                        ))
                    }
                    Some(sl) => {
                        let el = arguments["end_line"].as_i64().unwrap_or(sl);
                        if sl < 1 || el < sl {
                            return tool_err(&ierr!(
                                "start_line/end_line 无效（1-based，end_line >= start_line）",
                                "Invalid start_line/end_line (1-based, end_line >= start_line)"
                            ));
                        }
                        // Build the line-range text (without the trailing newline; the original newline structure is preserved after replacement)
                        let lines: Vec<&str> = content.split('\n').collect();
                        let last_empty = lines.last().is_some_and(|s| s.is_empty());
                        let total = if last_empty { lines.len() - 1 } else { lines.len() };
                        if el as usize > total {
                            return tool_err(&ierr!(
                                "行号越界：文件共 {} 行，end_line={}。若文件已被修改，请重新 read_file 获取最新行号。",
                                "Line number out of range: the file has {} lines, end_line={}. If the file has changed, re-run read_file to get the latest line numbers.",
                                total,
                                el
                            ));
                        }
                        let sl_u = sl as usize;
                        let el_u = el as usize;
                        old_s = lines[sl_u - 1..el_u].join("\n");
                    }
                }
            }
            if old_s.is_empty() {
                return tool_err(&ierr!(
                    "old_string 不能为空（若要前置/追加内容，请包含周围的上下文行）",
                    "old_string must not be empty (to prepend/append content, include surrounding context lines)"
                ));
            }
            // Count old_string occurrences and their line numbers.
            // Linear scan: the newline counter advances with the cursor (a per-match
            // prefix re-scan made this quadratic — catastrophic on large files with many
            // matches); the listed lines are capped so the error stays readable and cheap.
            // The cursor advances by the WHOLE match (non-overlapping, str::matches
            // semantics) — the historic `abs_pos + 1` byte-step panicked whenever
            // old_string started with a multi-byte UTF-8 char (any CJK old_string with
            // one match made the next `content[pos..]` slice land mid-character:
            // "file-tool thread panicked" in harness round 4) and also miscounted
            // overlapping occurrences ("aa" in "aaaa" → 3 instead of 2).
            let mut matches: Vec<usize> = Vec::new();
            let mut pos = 0;
            let mut line = 1usize;
            while let Some(found) = content[pos..].find(old_s.as_str()) {
                let abs_pos = pos + found;
                line += content[pos..abs_pos].matches('\n').count();
                matches.push(line);
                pos = abs_pos + old_s.len();
            }
            match matches.len() {
                0 => {
                    tool_err(&ierr!(
                        "未找到匹配的 old_string。请用 read_file 重新读取文件内容，确保 old_string 与文件中的文本完全一致（包括缩进和换行）。\n文件: {}",
                        "old_string not found. Re-read the file with read_file and make sure old_string matches the file text exactly (including indentation and line breaks).\nFile: {}",
                        path
                    ))
                }
                1 => {
                    let new_content = content.replacen(old_s.as_str(), new_s, 1);
                    // Restore the file's dominant line-ending style at the write
                    // (LF working space above; the model's new_string may carry
                    // either style — the normalization heals both directions).
                    let new_content_out = match crlf_target {
                        Some(true) => normalize_eol(&new_content, true),
                        Some(false) => new_content.replace("\r\n", "\n"),
                        None => new_content,
                    };
                    if new_content_out.len() as u64 > MAX_W {
                        return tool_err(&ierr!(
                            "替换后内容过大 (>{}B)",
                            "Content too large after replacement (>{}B)",
                            MAX_W
                        ));
                    }
                    // SEC-5: junction/reparse-point swap narrowing — the canonical
                    // target must be unchanged since validation (the content read
                    // and match scan straddled it).
                    if let Err(e) = revalidate_target_stable(project_root, path, &t) {
                        return tool_err(&e);
                    }
                    match atomic_write(&t, &new_content_out) {
                        Ok(_) => tool_ok(format!(
                            "✓ 替换 {path}\n第 {} 行: {} 处匹配已替换\n[HASH sha256:{}]{}",
                            matches[0],
                            1,
                            sha256_hex(new_content_out.as_bytes()),
                            balance_warning(path, &new_content_out)
                        )),
                        Err(e) => tool_err(&e),
                    }
                }
                n => {
                    const MAX_LISTED_LINES: usize = 20;
                    let lines_str = matches
                        .iter()
                        .take(MAX_LISTED_LINES)
                        .map(|l| l.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let lines_str = if n > MAX_LISTED_LINES {
                        format!("{lines_str}… 共 {n} 处")
                    } else {
                        lines_str
                    };
                    tool_err(&ierr!(
                        "old_string 在文件中出现了 {} 次（行 {}）。请增加更多周围的上下文行使匹配唯一，然后重试。",
                        "old_string appears {} times in the file (lines {}). Add more surrounding context lines to make the match unique, then retry.",
                        n,
                        lines_str
                    ))
                }
            }
        }
        _ => tool_err(&ierr!("未知工具: {}", "Unknown tool: {}", name)),
    }
}

/// Resolves the absolute project root path from project_id.
pub fn resolve_project_root(
    app: &tauri::AppHandle,
    project_id: Option<&str>,
) -> Result<String, String> {
    let pid = project_id.ok_or_else(|| ierr!("未指定项目", "No project specified"))?;
    // Path resolution is centralized in utils::project_index (includes Windows extended-prefix normalization)
    crate::utils::project_index::project_path(app, pid)
}

/// Strips the Windows extended-length path prefix `\\?\` (produced by `std::fs::canonicalize`).
/// The prefix is transparent to file operations but confuses the LLM when exposed.
pub fn strip_windows_extended_prefix(path: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        path.strip_prefix("\\\\?\\").unwrap_or(path).to_string()
    }
    #[cfg(not(target_os = "windows"))]
    {
        path.to_string()
    }
}

#[cfg(test)]
mod safe_path_tests {
    use super::{execute_file_tool, safe_path, search_path_ignored};
    use crate::core::tool_names;
    use std::fs;
    use std::path::PathBuf;

    fn fresh_base(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aio_safepath_{}_{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Absolute path targeting a nonexistent drive/UNC root (walk-up reaches the root with no anchor)
    /// must still be rejected by the final out-of-bounds check.
    #[test]
    fn rejects_absolute_path_on_nonexistent_root() {
        let base = fresh_base("noroot");
        let base_s = base.to_string_lossy().to_string();
        #[cfg(target_os = "windows")]
        let outside = "Q:\\__aio_never_exists_drive__\\x\\evil.txt";
        #[cfg(not(target_os = "windows"))]
        let outside = "/__aio_never_exists_dir__/x/evil.txt";
        let r = safe_path(&base_s, outside, false);
        assert!(r.is_err(), "越界路径必须被拒绝，实际得到 {r:?}");
        let _ = fs::remove_dir_all(&base);
    }

    /// Escaping the project directory via .. traversal.
    #[test]
    fn rejects_parent_traversal_escape() {
        let base = fresh_base("dotdot");
        let base_s = base.to_string_lossy().to_string();
        let r = safe_path(&base_s, "../../../../outside_evil.txt", false);
        assert!(r.is_err(), ".. 逃逸必须被拒绝，实际得到 {r:?}");
        let _ = fs::remove_dir_all(&base);
    }

    /// A new file inside the project directory (including nonexistent intermediate directories) must be allowed.
    #[test]
    fn allows_new_file_inside_project() {
        let base = fresh_base("inside");
        let base_s = base.to_string_lossy().to_string();
        let r = safe_path(&base_s, "new_dir/new_file.txt", false).unwrap();
        let canon_base = fs::canonicalize(&base).unwrap();
        assert!(
            r.starts_with(&canon_base),
            "结果 {r:?} 应位于 {canon_base:?} 内"
        );
        assert!(r.ends_with("new_file.txt"));
        let _ = fs::remove_dir_all(&base);
    }

    /// With must_exist=true the target must actually exist.
    #[test]
    fn must_exist_rejects_missing_path() {
        let base = fresh_base("mustexist");
        let base_s = base.to_string_lossy().to_string();
        assert!(safe_path(&base_s, "definitely_missing.txt", true).is_err());
        fs::write(base.join("real.txt"), b"x").unwrap();
        let r = safe_path(&base_s, "real.txt", true).unwrap();
        assert!(r.starts_with(fs::canonicalize(&base).unwrap()));
        let _ = fs::remove_dir_all(&base);
    }

    /// Harness round 6 (report 9.1 caveat): an out-of-bounds request whose probe
    /// FAILS (target does not exist) must surface the distinct out-of-bounds
    /// error —
    /// the old flow leaked the raw canonicalize io error ("os error 3"),
    /// indistinguishable from a genuinely missing in-project path.
    #[test]
    fn escape_with_missing_target_yields_out_of_bounds_error() {
        let base = fresh_base("escape-missing");
        let base_s = base.to_string_lossy().to_string();
        // Relative .. escape to a nonexistent outside target, both must_exist modes
        for must_exist in [true, false] {
            let r = safe_path(&base_s, "../../../__aio_no_such_dir__/x.txt", must_exist);
            let err = r.expect_err("越界+缺失目标必须报错");
            assert!(err.contains("路径越界"), "应报越界而非裸 io 错误: {err}");
            assert!(!err.contains("os error"), "不应泄露原始 io 错误: {err}");
        }
        // Absolute escape to a definitely-missing location (parent of the temp base)
        let outside = base
            .parent()
            .unwrap()
            .join("__aio_no_such_dir__")
            .join("x.txt");
        let r = safe_path(&base_s, &outside.to_string_lossy(), true);
        let err = r.expect_err("绝对路径越界+缺失必须报错");
        assert!(err.contains("路径越界"), "应报越界: {err}");
        let _ = fs::remove_dir_all(&base);
    }

    /// The counter-edge must keep its semantics: a MISSING path that IS inside the
    /// project still reports path-inaccessible (io error passthrough), not
    /// out-of-bounds.
    #[test]
    fn missing_in_project_path_keeps_inaccessible_error() {
        let base = fresh_base("missing-in");
        let base_s = base.to_string_lossy().to_string();
        let r = safe_path(&base_s, "no_such_dir/no_such_file.txt", true);
        let err = r.expect_err("缺失的库内路径必须报错");
        assert!(err.contains("路径不可访问"), "库内缺失应报不可访问: {err}");
        assert!(!err.contains("路径越界"), "不应误报越界: {err}");
        let _ = fs::remove_dir_all(&base);
    }

    /// An EXISTING out-of-bounds target still reaches the final canonical check
    /// (regression: the lexical pre-sign only picks the error message when the
    /// probe fails — probing-success behavior must be unchanged).
    #[test]
    fn existing_escape_target_still_rejected_by_canonical_check() {
        let base = fresh_base("escape-exists");
        let base_s = base.to_string_lossy().to_string();
        // The temp dir's parent definitely exists
        let outside = base.parent().unwrap().to_path_buf();
        let r = safe_path(&base_s, &outside.to_string_lossy(), true);
        let err = r.expect_err("存在的越界目标必须被拒");
        assert!(err.contains("路径越界"), "应报越界: {err}");
        let _ = fs::remove_dir_all(&base);
    }

    /// Absolute path INSIDE the project keeps working (harness round 6: the LLM's
    /// delete_file test passed a full absolute path — `D:\aio-harness-sandbox\tests\x.txt`).
    #[test]
    fn absolute_path_inside_project_still_allowed() {
        let base = fresh_base("abs-inside");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("inside_abs.txt"), b"x").unwrap();
        let abs = base.join("inside_abs.txt");
        let r = safe_path(&base_s, &abs.to_string_lossy(), true);
        assert!(r.is_ok(), "项目内绝对路径应放行: {r:?}");
        // Windows case variance on an in-project absolute path is NOT an escape
        #[cfg(windows)]
        {
            let lower = abs.to_string_lossy().to_lowercase();
            let r = safe_path(&base_s, &lower, true);
            assert!(r.is_ok(), "大小写不同的项目内绝对路径应放行: {r:?}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    fn text_of(r: &super::ToolResult) -> String {
        r.content
            .first()
            .and_then(|c| c.data.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// read_file output carries 1-based line numbers; after line truncation the numbers keep the real file positions,
    /// and the omission marker notes the omitted line range (for replace_in_file line-range mode).
    #[test]
    fn read_file_outputs_real_line_numbers() {
        let base = fresh_base("lineno");
        let base_s = base.to_string_lossy().to_string();
        // 10-line file, max_lines=5 -> head 3 lines + tail 2 lines, omitting lines 4-8
        let body: String = (1..=10).map(|i| format!("line{i}\n")).collect();
        fs::write(base.join("ten.txt"), body).unwrap();

        let args = serde_json::json!({"path": "ten.txt", "max_lines": 5, "max_bytes": -1});
        let r = execute_file_tool(tool_names::READ_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("    1| line1"), "首行应带行号: {text}");
        assert!(text.contains("    3| line3"), "头部末行: {text}");
        assert!(
            text.contains("    9| line9"),
            "尾部行号应为真实位置: {text}"
        );
        assert!(text.contains("   10| line10"), "末行: {text}");
        assert!(text.contains("已省略第 4–8 行"), "省略区间: {text}");
        let _ = fs::remove_dir_all(&base);
    }

    /// Line-numbered output stays compatible with the hashline protocol (the with_hash digest still trails).
    #[test]
    fn read_file_line_numbers_with_hash() {
        let base = fresh_base("lineno-hash");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("h.txt"), "hello\nworld\n").unwrap();
        let args = serde_json::json!({"path": "h.txt", "with_hash": true});
        let r = execute_file_tool(tool_names::READ_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("    1| hello"));
        assert!(text.contains("    2| world"));
        assert!(text.contains("[HASH sha256:"), "hashline 应保留: {text}");
        let _ = fs::remove_dir_all(&base);
    }

    /// P1-2 (harness feedback round 1): search_content headers on a
    /// single-file path used to render as the empty "📄:" (strip_prefix
    /// yielding an empty string) — matches could not be attributed to the
    /// file, and the matched counter did not increment (reporting "0 files
    /// matched" while listing hits).
    #[test]
    fn search_content_single_file_path_is_attributed() {
        let base = fresh_base("scsingle");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("notes.md"), "alpha\nneedle here\nomega\n").unwrap();

        let args = serde_json::json!({"pattern": "needle", "path": "notes.md"});
        let r = execute_file_tool(tool_names::SEARCH_CONTENT, &args, &base_s);
        let text = text_of(&r);
        assert!(
            text.contains("📄 notes.md:"),
            "单文件搜索头部应带文件名: {text}"
        );
        assert!(!text.contains("📄 :"), "不应再出现空文件名头部: {text}");
        assert!(text.contains("needle here"), "命中行应在: {text}");
        assert!(
            text.contains("1文件有匹配"),
            "matched 计数应包含单文件命中: {text}"
        );

        // Directory path (existing-behavior regression): relative-path
        // headers are unaffected
        let args = serde_json::json!({"pattern": "needle", "path": "."});
        let r = execute_file_tool(tool_names::SEARCH_CONTENT, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("notes.md"), "目录扫描应列出文件: {text}");
        let _ = fs::remove_dir_all(&base);
    }

    /// Plan 021: VCS/dependency trees never hold first-party source — the
    /// traversal skips them so the 10k-file budget goes to `src/`. An explicit
    /// single-file path is still searched (a user choice, not a traversal hit).
    #[test]
    fn search_content_skips_vcs_and_dependency_trees() {
        let base = fresh_base("scignore");
        let base_s = base.to_string_lossy().to_string();
        fs::create_dir_all(base.join("src")).unwrap();
        fs::create_dir_all(base.join("node_modules")).unwrap();
        fs::create_dir_all(base.join(".git").join("objects")).unwrap();
        fs::create_dir_all(base.join("target")).unwrap();
        fs::write(base.join("src").join("a.rs"), "needle\n").unwrap();
        fs::write(base.join("node_modules").join("x.js"), "needle\n").unwrap();
        fs::write(base.join(".git").join("objects").join("abcdef"), "needle\n").unwrap();
        fs::write(base.join("target").join("t.txt"), "needle\n").unwrap();

        let args = serde_json::json!({"pattern": "needle", "path": "."});
        let r = execute_file_tool(tool_names::SEARCH_CONTENT, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("a.rs"), "src 命中应在: {text}");
        assert!(!text.contains("node_modules"), "依赖树不应被搜索: {text}");
        assert!(!text.contains(".git"), "VCS 元数据不应被搜索: {text}");
        assert!(!text.contains("target"), "构建产物不应被搜索: {text}");

        // Explicit single-file path is a user choice: still searched even inside
        // an ignored tree.
        let args = serde_json::json!({"pattern": "needle", "path": "target/t.txt"});
        let r = execute_file_tool(tool_names::SEARCH_CONTENT, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("t.txt"), "显式路径必须仍然可搜索: {text}");
        let _ = fs::remove_dir_all(&base);
    }

    /// Plan 021: a `.git` FILE (worktree gitfile) is not a directory component
    /// case that can appear below an ignored dir — but a path whose component
    /// matches an ignored name as a FILE still gets skipped in traversal.
    /// The component filter is name-based, so this documents the behavior.
    #[test]
    fn search_path_ignored_matches_any_component_depth() {
        let root = std::path::Path::new("/proj");
        assert!(search_path_ignored(
            root,
            std::path::Path::new("/proj/src/.git/config")
        ));
        assert!(search_path_ignored(
            root,
            std::path::Path::new("/proj/node_modules/pkg/x.js")
        ));
        assert!(!search_path_ignored(
            root,
            std::path::Path::new("/proj/src/main.rs")
        ));
        // Explicit single file: strip_prefix yields an EMPTY relative path,
        // so the file is never skipped regardless of the component names.
        assert!(!search_path_ignored(
            std::path::Path::new("/proj/src/main.rs"),
            std::path::Path::new("/proj/src/main.rs")
        ));
    }

    /// P1-3 (harness feedback round 1): an explicit start_line returns
    /// exactly that window (real line numbers), with no head/tail
    /// padding — requesting a mid-file window used to stuff the file's
    /// head and tail back into the context.
    #[test]
    fn read_file_start_line_returns_exact_window() {
        let base = fresh_base("startline");
        let base_s = base.to_string_lossy().to_string();
        let body: String = (1..=100).map(|i| format!("line{i}\n")).collect();
        fs::write(base.join("big.txt"), body).unwrap();

        // Window: 10 lines from line 40 (default max_lines=300 > remaining,
        // so the window runs to the file's end)
        let args = serde_json::json!({"path": "big.txt", "start_line": 40, "max_bytes": -1});
        let r = execute_file_tool(tool_names::READ_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("   40| line40"), "窗口首行: {text}");
        assert!(text.contains("  100| line100"), "窗口末行(文件尾): {text}");
        assert!(
            !text.contains("    1| line1"),
            "显式窗口不应回传文件头部: {text}"
        );
        assert!(
            !text.contains("已省略"),
            "显式窗口不应有头尾省略标记: {text}"
        );

        // max_lines truncates the window: 5 lines from line 40, with a tail
        // note guiding further reads
        let args = serde_json::json!({"path": "big.txt", "start_line": 40, "max_lines": 5, "max_bytes": -1});
        let r = execute_file_tool(tool_names::READ_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("   40| line40"), "截断窗口首行: {text}");
        assert!(text.contains("   44| line44"), "截断窗口末行: {text}");
        assert!(
            !text.contains("   45| line45"),
            "不应超出 max_lines: {text}"
        );
        assert!(
            text.contains("窗口至第 44 行"),
            "尾注应标注窗口边界: {text}"
        );

        // start_line out of bounds errors (with the file's total line count)
        let args = serde_json::json!({"path": "big.txt", "start_line": 101});
        let r = execute_file_tool(tool_names::READ_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("文件共 100 行"), "越界错误应带总行数: {text}");

        // start_line < 1 is rejected
        let args = serde_json::json!({"path": "big.txt", "start_line": 0});
        let r = execute_file_tool(tool_names::READ_FILE, &args, &base_s);
        assert!(text_of(&r).contains("start_line 无效"));

        let _ = fs::remove_dir_all(&base);
    }

    /// expect_hash guards write_file overwrites: a mismatched digest is rejected and the
    /// file is left untouched.
    #[test]
    fn write_file_expect_hash_mismatch_rejects() {
        let base = fresh_base("expect-mismatch");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("a.txt"), "hello").unwrap();
        let args =
            serde_json::json!({"path": "a.txt", "content": "NEW", "expect_hash": "deadbeef"});
        let r = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("[HASH MISMATCH]"), "应报哈希不匹配: {text}");
        assert_eq!(fs::read_to_string(base.join("a.txt")).unwrap(), "hello");
        let _ = fs::remove_dir_all(&base);
    }

    /// A matching expect_hash lets the overwrite proceed atomically.
    #[test]
    fn write_file_expect_hash_match_overwrites() {
        let base = fresh_base("expect-match");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("a.txt"), "hello").unwrap();
        let hash = super::sha256_hex(b"hello");
        let args = serde_json::json!({"path": "a.txt", "content": "NEW", "expect_hash": hash});
        let r = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("✓ 写入"), "应写入成功: {text}");
        assert_eq!(fs::read_to_string(base.join("a.txt")).unwrap(), "NEW");
        let _ = fs::remove_dir_all(&base);
    }

    /// Creating a new file ignores expect_hash (there is nothing to compare against).
    #[test]
    fn write_file_expect_hash_new_file_skips_validation() {
        let base = fresh_base("expect-new");
        let base_s = base.to_string_lossy().to_string();
        let args =
            serde_json::json!({"path": "n.txt", "content": "first", "expect_hash": "whatever"});
        let r = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        assert!(text_of(&r).contains("✓ 写入"));
        assert_eq!(fs::read_to_string(base.join("n.txt")).unwrap(), "first");
        let _ = fs::remove_dir_all(&base);
    }

    /// Atomic replace leaves no `.aio-tmp-*` residue behind, for both create and overwrite.
    #[test]
    fn atomic_write_leaves_no_temp_files() {
        let base = fresh_base("atomic");
        let base_s = base.to_string_lossy().to_string();
        execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "sub/dir/f.txt", "content": "v1"}),
            &base_s,
        );
        execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "sub/dir/f.txt", "content": "v2"}),
            &base_s,
        );
        execute_file_tool(
            tool_names::REPLACE_IN_FILE,
            &serde_json::json!({"path": "sub/dir/f.txt", "old_string": "v2", "new_string": "v3"}),
            &base_s,
        );
        assert_eq!(
            fs::read_to_string(base.join("sub/dir/f.txt")).unwrap(),
            "v3"
        );
        for e in fs::read_dir(base.join("sub/dir")).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            assert!(!name.starts_with(".aio-tmp-"), "不应残留临时文件: {name}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    /// replace_in_file exact-match mode still works through the atomic write path and
    /// returns the new hash for chained hashline edits.
    #[test]
    fn replace_in_file_exact_match_replaces() {
        let base = fresh_base("replace");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("r.txt"), "alpha\nbeta\ngamma\n").unwrap();
        let args = serde_json::json!({"path": "r.txt", "old_string": "beta", "new_string": "BETA"});
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(text.contains("✓ 替换"), "应替换成功: {text}");
        assert!(text.contains("[HASH sha256:"), "应返回新哈希: {text}");
        assert_eq!(
            fs::read_to_string(base.join("r.txt")).unwrap(),
            "alpha\nBETA\ngamma\n"
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// P2 (harness feedback round 1): exact matching and newline
    /// consistency on CRLF files. read_file output has \r stripped, so the
    /// model's old_string/new_string are LF — exact matches on CRLF files
    /// used to fail outright ("no match found"), and line-range patches
    /// landed as CRLF/LF mixtures. Now: matching happens in an LF working
    /// copy + writes restore the file's dominant style.
    #[test]
    fn replace_in_file_matches_crlf_files_and_restores_style() {
        let base = fresh_base("crlf");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("c.txt"), "alpha\r\nbeta\r\ngamma\r\n").unwrap();

        // An LF-shaped old_string must also hit a CRLF file
        let args = serde_json::json!({
            "path": "c.txt",
            "old_string": "beta",
            "new_string": "BETA\nSIGMA"
        });
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(
            text.contains("✓ 替换"),
            "LF old_string 应命中 CRLF 文件: {text}"
        );
        let out = fs::read_to_string(base.join("c.txt")).unwrap();
        assert!(
            out.contains("BETA\r\nSIGMA"),
            "替换体应保持文件的 CRLF 风格: {out:?}"
        );
        assert!(!out.contains("BETA\nSIGMA"), "不应混入 LF: {out:?}");

        // LF-dominant files are unaffected (regression)
        fs::write(base.join("l.txt"), "alpha\nbeta\n").unwrap();
        let args = serde_json::json!({"path": "l.txt", "old_string": "beta", "new_string": "BETA"});
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        assert!(text_of(&r).contains("✓ 替换"));
        assert_eq!(
            fs::read_to_string(base.join("l.txt")).unwrap(),
            "alpha\nBETA\n"
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// P2: write_file overwriting an existing file follows its dominant
    /// newline style; new files keep the model's text verbatim.
    #[test]
    fn write_file_follows_existing_line_style() {
        let base = fresh_base("eolwrite");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("c.txt"), "one\r\ntwo\r\n").unwrap();
        // LF content overwriting a CRLF file → written back as CRLF
        let args = serde_json::json!({"path": "c.txt", "content": "three\nfour\n"});
        let r = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        assert!(text_of(&r).contains("✓ 写入"));
        let out = fs::read_to_string(base.join("c.txt")).unwrap();
        assert_eq!(out, "three\r\nfour\r\n", "应规范化为 CRLF: {out:?}");
        // A new file keeps the original text
        let args = serde_json::json!({"path": "n.txt", "content": "five\nsix\n"});
        let _ = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        assert_eq!(
            fs::read_to_string(base.join("n.txt")).unwrap(),
            "five\nsix\n"
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// P2: post-write delimiter-balance warning — unbalanced delimiters
    /// surface at write time (previously only caught by cargo build); legal
    /// code (including Rust lifetimes) is not flagged.
    #[test]
    fn write_tools_flag_unbalanced_delimiters() {
        let base = fresh_base("balance");
        let base_s = base.to_string_lossy().to_string();

        // Unclosed (observed in self-iteration: repeated doc-comment +
        // signature insertions producing an unclosed delimiter)
        let bad = "fn broken(a: usize {\n    let _ = (1;\n}\n";
        let args = serde_json::json!({"path": "bad.rs", "content": bad});
        let r = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(
            text.contains("✓ 写入"),
            "写入仍应成功（建议性检查不阻断）: {text}"
        );
        assert!(text.contains("括号配平"), "应带配平警告: {text}");

        // Legal Rust with lifetimes and in-string delimiters: zero false
        // positives
        let good = "fn ok<'a>(x: &'a str) -> usize {\n    let s = \"])}\";\n    s.len() + (1)\n}\n";
        let args = serde_json::json!({"path": "good.rs", "content": good});
        let r = execute_file_tool(tool_names::WRITE_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(!text.contains("括号配平"), "合法代码不应告警: {text}");

        // replace_in_file hooks in too (balanced file + balanced
        // replacement → no warning)
        fs::write(base.join("m.rs"), "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
        let args = serde_json::json!({
            "path": "m.rs",
            "old_string": "println!(\"hi\");",
            "new_string": "println!(\"bye ({})\", 1);"
        });
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        assert!(!text_of(&r).contains("括号配平"), "平衡替换不应告警");
        let _ = fs::remove_dir_all(&base);
    }

    /// Regression (harness round 10, test 3 closure): max_lines=-1 lifts ONLY the
    /// line cap — the default 32KB byte cap still truncates; passing max_bytes=-1
    /// as well returns the full file. The live round-10 probe couldn't verify
    /// this (its test file was only 7.2KB); this closes it decisively.
    #[test]
    fn read_file_minus_one_byte_cap_semantics() {
        let base = fresh_base("bytecap");
        let base_s = base.to_string_lossy().to_string();
        // ~44KB body: exceeds the 32KB default byte cap, far under the 1MB hard cap
        let body = "0123456789abcdef\n".repeat(2600);
        fs::write(base.join("big.txt"), &body).unwrap();
        let total_lines = body.lines().count();

        // max_lines=-1 alone: byte cap still applies -> a truncation marker appears
        let r = execute_file_tool(
            tool_names::READ_FILE,
            &serde_json::json!({"path": "big.txt", "max_lines": -1}),
            &base_s,
        );
        let text = text_of(&r);
        assert!(
            text.contains("已省略") || text.contains("已截断"),
            "仅解除行数上限时 32KB 字节截断应生效"
        );

        // max_lines=-1 + max_bytes=-1: full body, no truncation marker
        let r = execute_file_tool(
            tool_names::READ_FILE,
            &serde_json::json!({"path": "big.txt", "max_lines": -1, "max_bytes": -1}),
            &base_s,
        );
        let text = text_of(&r);
        assert!(
            !text.contains("已省略") && !text.contains("已截断") && !text.contains("文件过大"),
            "双 -1 应解除字节截断"
        );
        assert!(
            text.contains(&format!("{total_lines}| ")),
            "应包含最后一行（第 {total_lines} 行），证明返回全文"
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// Regression (harness round 9, P0-3): a MISSING `content` key used to fall
    /// through unwrap_or("") and silently truncate the target to 0 bytes (the
    /// tester emptied README.md this way). Now: missing → hard error; explicit
    /// empty string over a non-empty file → requires expect_hash; explicit empty
    /// on a NEW file stays allowed (round-8 empty-file case).
    #[test]
    fn write_file_missing_content_and_empty_overwrite_guards() {
        let base = fresh_base("p03");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("readme.md"), "line1\nline2\n").unwrap();

        // 1) Missing content → error, file untouched
        let r = execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "readme.md"}),
            &base_s,
        );
        let text = text_of(&r);
        assert!(
            r.is_error && text.contains("缺少 content"),
            "漏传 content 必须报错: {text}"
        );
        assert_eq!(
            fs::read_to_string(base.join("readme.md")).unwrap(),
            "line1\nline2\n",
            "文件必须原样保留"
        );

        // 2) Explicit empty content over a NON-EMPTY file without expect_hash → error
        let r = execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "readme.md", "content": ""}),
            &base_s,
        );
        let text = text_of(&r);
        assert!(
            r.is_error && text.contains("空内容覆盖非空文件"),
            "空覆盖非空文件必须要求 expect_hash: {text}"
        );
        assert_eq!(
            fs::read_to_string(base.join("readme.md")).unwrap(),
            "line1\nline2\n"
        );

        // 3) Explicit empty + correct expect_hash → allowed (intentional truncate)
        let hash = super::sha256_hex(b"line1\nline2\n");
        let r = execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "readme.md", "content": "", "expect_hash": hash}),
            &base_s,
        );
        assert!(
            !r.is_error,
            "带 expect_hash 的显式清空应放行: {}",
            text_of(&r)
        );
        assert_eq!(fs::read_to_string(base.join("readme.md")).unwrap(), "");

        // 4) Explicit empty on a NEW file → allowed (round-8 case)
        let r = execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "fresh_empty.txt", "content": ""}),
            &base_s,
        );
        assert!(!r.is_error, "新建空文件应放行: {}", text_of(&r));
        assert!(base.join("fresh_empty.txt").exists());

        // 5) Non-string content type → error
        let r = execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "readme.md", "content": 42}),
            &base_s,
        );
        assert!(r.is_error && text_of(&r).contains("必须是字符串"));
        let _ = fs::remove_dir_all(&base);
    }

    /// Regression (harness round 9): max_lines/max_bytes below -1 used to be
    /// silently treated as unlimited — now rejected loudly.
    #[test]
    fn read_file_rejects_below_minus_one_limits() {
        let base = fresh_base("neglimit");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("f.txt"), "x\ny\n").unwrap();
        for arg in ["max_lines", "max_bytes"] {
            let r = execute_file_tool(
                tool_names::READ_FILE,
                &serde_json::json!({"path": "f.txt", arg: -5}),
                &base_s,
            );
            let text = text_of(&r);
            assert!(
                r.is_error && text.contains("无效"),
                "{arg}=-5 应报错: {text}"
            );
        }
        // -1 stays valid for both
        let r = execute_file_tool(
            tool_names::READ_FILE,
            &serde_json::json!({"path": "f.txt", "max_lines": -1, "max_bytes": -1}),
            &base_s,
        );
        assert!(!r.is_error, "-1 应保持合法: {}", text_of(&r));
        let _ = fs::remove_dir_all(&base);
    }

    /// Regression (harness round 4, tool-stability incident): an old_string that
    /// STARTS with a multi-byte UTF-8 char (any CJK text) used to panic the file
    /// tool thread — the match-count loop stepped the cursor by +1 BYTE, so the
    /// next `content[pos..]` slice landed mid-character. The writer subagent hit
    /// this appending a Chinese chapter and had to fall back to line-range mode.
    #[test]
    fn replace_in_file_cjk_old_string_does_not_panic() {
        let base = fresh_base("replace-cjk");
        let base_s = base.to_string_lossy().to_string();
        // Exact reproduction: single match of a CJK-leading old_string (the second
        // loop iteration used to slice at match_start+1 = mid-character).
        fs::write(base.join("c.txt"), "前文\n拒绝访问\n后文\n").unwrap();
        let args = serde_json::json!({
            "path": "c.txt",
            "old_string": "拒绝访问",
            "new_string": "访问被拒"
        });
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(
            text.contains("✓ 替换"),
            "中文 old_string 应正常替换: {text}"
        );
        assert_eq!(
            fs::read_to_string(base.join("c.txt")).unwrap(),
            "前文\n访问被拒\n后文\n"
        );

        // Append-by-replacement (the writer's exact scenario): old_string is the
        // CJK file tail, new_string = tail + new chapter.
        fs::write(base.join("a.txt"), "标题\n（完整清单见附录）\n").unwrap();
        let args = serde_json::json!({
            "path": "a.txt",
            "old_string": "（完整清单见附录）",
            "new_string": "（完整清单见附录）\n## 7. 新章节\n新增内容。"
        });
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        assert!(text_of(&r).contains("✓ 替换"), "中文追加替换不应 panic");
        assert!(fs::read_to_string(base.join("a.txt"))
            .unwrap()
            .contains("## 7. 新章节"));
        let _ = fs::remove_dir_all(&base);
    }

    /// Non-overlapping match semantics (str::matches): the historic +1 byte step
    /// counted "aa" in "aaaa" as 3 occurrences; the whole-match step counts 2.
    #[test]
    fn replace_in_file_counts_non_overlapping_matches() {
        let base = fresh_base("replace-overlap");
        let base_s = base.to_string_lossy().to_string();
        fs::write(base.join("o.txt"), "xaaaaax\n").unwrap();
        let args = serde_json::json!({"path": "o.txt", "old_string": "aa", "new_string": "bb"});
        let r = execute_file_tool(tool_names::REPLACE_IN_FILE, &args, &base_s);
        let text = text_of(&r);
        assert!(
            text.contains("出现了 2 次"),
            "非重叠语义应计 2 处（不是 3 处）: {text}"
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// Regression (P0-2): read_file's [HASH] must be the digest of the COMPLETE file —
    /// files > 1MB must remain editable through anchor_hash (the digest previously
    /// covered only the first MAX_R bytes, making cross-writer edits a permanent
    /// mismatch-retry loop).
    #[test]
    fn read_file_hash_covers_files_over_one_mb() {
        let base = fresh_base("big-hash");
        let base_s = base.to_string_lossy().to_string();
        // 1.2MB body: > MAX_R (1MB) but < MAX_W (5MB), so write_file/replace_in_file accept it
        let body = format!("{}UNIQUE_MARKER", "a".repeat(1_199_990));
        fs::write(base.join("big.txt"), &body).unwrap();

        let r = execute_file_tool(
            tool_names::READ_FILE,
            &serde_json::json!({"path": "big.txt", "max_bytes": 1024, "with_hash": true}),
            &base_s,
        );
        let text = text_of(&r);
        let expected = super::sha256_hex(body.as_bytes());
        assert!(
            text.contains(&format!("[HASH sha256:{expected}]")),
            "返回的摘要必须覆盖完整文件: {text}"
        );

        // anchor_hash validation uses the full-content digest — must pass with the read hash
        let r = execute_file_tool(
            tool_names::REPLACE_IN_FILE,
            &serde_json::json!({"path": "big.txt", "old_string": "UNIQUE_MARKER", "new_string": "REPLACED", "anchor_hash": expected}),
            &base_s,
        );
        let text = text_of(&r);
        assert!(
            text.contains("✓ 替换"),
            "大文件 anchor_hash 应校验通过: {text}"
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// Perf regression: the multi-match scan must stay linear on large files — an
    /// old_string matching ~every position of a 1.2MB file must resolve quickly as a
    /// capped multi-match error instead of re-scanning the prefix per match (quadratic).
    #[test]
    fn multi_match_scan_stays_linear_on_large_files() {
        let base = fresh_base("multimatch");
        let base_s = base.to_string_lossy().to_string();
        let body = "a".repeat(1_200_000);
        fs::write(base.join("many.txt"), &body).unwrap();

        let start = std::time::Instant::now();
        let r = execute_file_tool(
            tool_names::REPLACE_IN_FILE,
            &serde_json::json!({"path": "many.txt", "old_string": "aaa", "new_string": "bbb"}),
            &base_s,
        );
        let text = text_of(&r);
        // Non-overlapping match semantics (str::matches): "aaa" in 1.2M "a"s = 400,000
        // occurrences. (The historic +1 byte-step counted 1,199,998 overlapping
        // matches — the overlap semantics fix in the CJK-boundary patch changed this.)
        assert!(
            text.contains("出现了") && text.contains("共 400000 处"),
            "应报多匹配错误（含总数）: {text}"
        );
        assert!(text.matches(" 1").count() < 40, "列出的匹配行号必须截断");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "扫描必须保持线性（实际 {:?}）",
            start.elapsed()
        );
        let _ = fs::remove_dir_all(&base);
    }

    /// Regression (P1-4): an edit must preserve the target's mode bits on Unix (the
    /// executable flag) — the tmp+rename swap used to reset them to the default mode.
    /// Windows carries only the readonly flag in fs::permissions (copying it would block
    /// the swap entirely); there the write itself is the smoke assertion.
    #[test]
    fn atomic_write_preserves_permissions() {
        let base = fresh_base("perm");
        let base_s = base.to_string_lossy().to_string();
        let target = base.join("script.sh");
        fs::write(&target, "#!/bin/sh\necho v1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        }

        execute_file_tool(
            tool_names::WRITE_FILE,
            &serde_json::json!({"path": "script.sh", "content": "#!/bin/sh\necho v2\n"}),
            &base_s,
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "可执行位必须保留");
            assert_eq!(
                fs::read_to_string(&target).unwrap(),
                "#!/bin/sh\necho v2\n",
                "内容必须更新"
            );
        }
        #[cfg(windows)]
        {
            assert_eq!(
                fs::read_to_string(&target).unwrap(),
                "#!/bin/sh\necho v2\n",
                "写入必须成功"
            );
        }
        let _ = fs::remove_dir_all(&base);
    }
}
