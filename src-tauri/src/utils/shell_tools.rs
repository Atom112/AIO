//! Built-in system command execution tool - lets the Agent run terminal commands.
//!
//! Design reference: Claude Code's Bash tool (simple schema + permission memory).
//! Invoked directly by `run_agent_turn` at tool dispatch, bypassing the MCP subprocess channel.
//!
//! Safety measures:
//! - Path sandbox: working directory confined to the project root
//! - Output truncation: stdout/stderr capped at 50KB each
//! - Timeout control: default 60s, max 300s
//! - Dangerous-command detection: lexical token analysis; Critical findings
//!   (system destruction / privilege escalation / fork bomb) are rejected in
//!   every mode; High/Medium findings log a warn and surface in the approval prompt
//! - Command filtering: 4096-char length limit; backtick/$() substitution forbidden
//! - Windows Job Object sandbox: constrains child process privileges
//! - Permission system: reuses the existing Allow/Ask/Deny rule engine

use crate::core::models::{ToolFunctionSpec, ToolResult, ToolSpec};
use crate::utils::exec_resolve::HiddenConsole;
use serde_json::json;
use std::process::Command;
use std::time::Duration;

// ====== Constants ======

const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_TIMEOUT_MS: u64 = 300_000;
/// Output budget for one command stream: the drain layer keeps the head AND the
/// tail (compilers, test runners, and failure stack traces put the signal at the
/// END; a head-only cap hid `cargo test` failure details for outputs past 50KB —
/// harness feedback round 1, P1-1). Total per stream stays 50KB.
const MAX_OUTPUT_HEAD_BYTES: usize = 30_000;
const MAX_OUTPUT_TAIL_BYTES: usize = 20_000;
const MAX_COMMAND_LEN: usize = 4096;

// ====== Helpers ======

// tool_ok / tool_err come from utils::tool_result (single source of truth repo-wide)
pub use crate::utils::tool_result::{tool_err, tool_ok};

// Truncation is provided by utils::truncate (name matches semantics)
use crate::core::tool_names;

// ====== Console output decoding (harness round 3, hidden P0) =====
//
// Moved to `utils::shell_codec` (with the Windows script-shaping family) when
// harness round 2 grew this file past the file-size gate; re-exported here so
// every call site and test keeps the historical name.
pub(crate) use crate::utils::shell_codec::decode_console_output;

// ====== Dangerous-command detection ======

/// Danger category - used for tiered warning display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DangerCategory {
    /// Critical: system destruction / privilege escalation / fork bomb
    Critical,
    /// High: network exfiltration / environment injection
    High,
    /// Medium: code execution / dangerous git operations
    Medium,
}

/// Result of dangerous-command detection.
#[derive(Debug, Clone)]
pub struct DangerInfo {
    /// Risk description (zh-CN, shown in the UI)
    pub risk: &'static str,
    /// Danger category
    pub category: DangerCategory,
}

/// Splits a command into a token list, preserving quote boundaries.
/// e.g. `rm -rf "/path with spaces"` → `["rm", "-rf", "/path with spaces"]`
fn tokenize_command(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let bytes = command.as_bytes();

    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;

        match (ch, in_single, in_double) {
            ('\'', _, false) if !in_double => {
                // toggle single-quote (inside double-quote = literal)
                in_single = !in_single;
            }
            ('"', false, _) if !in_single => {
                // toggle double-quote (inside single-quote = literal)
                in_double = !in_double;
            }
            ('\\', true, _) | ('\\', _, true) => {
                // SEC-10 companion fix: backslashes are escape characters only
                // inside quotes; outside quotes they are Windows path separators
                // and must be kept verbatim — the old unconditional stripping
                // turned `C:\Windows\Temp` into `c:windowstemp`, dead-coding
                // every `c:\` prefix check
                if i + 1 < bytes.len() {
                    i += 1;
                    current.push(bytes[i] as char);
                }
            }
            _ if ch.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => {
                current.push(ch);
            }
        }
        i += 1;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Windows: finds the real user command behind the `cmd /C` wrapper.
#[cfg(windows)]
fn extract_inner_command(command: &str) -> &str {
    let trimmed = command.trim();
    let lower = trimmed.to_lowercase();
    if lower.starts_with("cmd ") || lower.starts_with("cmd.exe ") {
        // find /C or /c
        let after_cmd = &trimmed[if lower.starts_with("cmd.exe ") { 8 } else { 4 }..];
        if let Some(idx) = after_cmd.to_lowercase().find(" /c ") {
            return after_cmd[idx + 4..].trim();
        }
        if let Some(idx) = after_cmd.find(" /C ") {
            return after_cmd[idx + 4..].trim();
        }
    }
    trimmed
}

#[cfg(not(windows))]
fn extract_inner_command(command: &str) -> &str {
    command.trim()
}

/// Directories of the trusted command's executable, for the AppContainer R+X
/// grant. Developer toolchains (node/git/npm) live outside the project, and a
/// trust point in the permission layer does not grant sandbox ACLs by itself.
///
/// Only command prefixes the user explicitly trusted are eligible: granting an
/// arbitrary path named by the model would let a sandboxed command widen its
/// own read access to that directory. Handles bare names (PATH resolution) and
/// absolute paths, and follows the scoop `<scoop>/shims` → `<scoop>/apps`
/// layout (the shim launches the real executable from the sibling tree).
#[cfg(windows)]
fn sandbox_command_dirs(command: &str, trusted_prefixes: &[String]) -> Vec<String> {
    if trusted_prefixes.is_empty() {
        return Vec::new();
    }
    // Shell tokenization strips backslashes inside double quotes (POSIX
    // escaping), which corrupts a Windows path like "...\git.exe". The
    // forwarded command is either a bare name or one quoted absolute path,
    // so take the first quoted token verbatim / the first whitespace token.
    let trimmed = extract_inner_command(command).trim_start();
    let token = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        &rest[..end]
    } else {
        trimmed.split_whitespace().next().unwrap_or_default()
    };
    if token.is_empty() {
        return Vec::new();
    }
    let basename = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let stem = std::path::Path::new(basename)
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| basename.to_string());
    let trusted = trusted_prefixes.iter().any(|prefix| {
        prefix.eq_ignore_ascii_case(token)
            || prefix.eq_ignore_ascii_case(basename)
            || prefix.eq_ignore_ascii_case(&stem)
    });
    if !trusted {
        return Vec::new();
    }
    let resolved = if token.contains(['/', '\\']) {
        let path = std::path::Path::new(token);
        path.is_file().then(|| path.to_path_buf())
    } else {
        crate::utils::exec_resolve::resolve_executable(token)
    };
    let Some(path) = resolved else {
        return Vec::new();
    };
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let mut dirs = vec![parent.to_string_lossy().into_owned()];
    if parent
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("shims"))
    {
        if let Some(apps) = parent.parent().map(|p| p.join("apps")) {
            if apps.is_dir() {
                dirs.push(apps.to_string_lossy().into_owned());
            }
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Checks whether a token is an `rm` alias (rm, /bin/rm, /usr/bin/rm, rmdir, del).
fn is_rm_command(token: &str) -> bool {
    let basename = if let Some(pos) = token.rfind(['/', '\\']) {
        &token[pos + 1..]
    } else {
        token
    };
    matches!(basename, "rm" | "rmdir" | "del" | "rm.exe" | "del.exe")
}

/// Extracts the target URL from `curl` / `wget` command tokens.
fn extract_url_from_tokens(tokens: &[String], expected_cmd: &[&str]) -> Option<String> {
    // skip the command name itself; take the first argument that is not a flag (not starting with -)
    let start_idx = tokens.iter().position(|t| {
        let lower = t.to_lowercase();
        expected_cmd.iter().any(|c| lower.ends_with(c))
    })?;
    for t in &tokens[start_idx + 1..] {
        if !t.starts_with('-') && !t.is_empty() {
            // strip any surrounding quotes
            let url = t.trim_matches(|c: char| c == '"' || c == '\'');
            if url.contains("://") || url.contains('.') {
                return Some(url.to_string());
            }
        }
    }
    None
}

/// Detects whether a command contains high-risk operations (lexically).
///
/// **Positioning**: the enforcement layer is the OS sandbox (Linux bwrap / macOS sandbox-exec /
/// Windows AppContainer; see utils::sandbox); this check is a defense-in-depth
/// early-warning layer - Critical findings are hard-blocked unconditionally
/// (backstop for the no-approval Auto mode), while High/Medium findings only
/// annotate risk in the approval prompt. Lexical checks are inherently bypassable
/// and must not be the sole line of defense.
///
/// Uses token analysis instead of substring matching to avoid path-prefix bypasses
/// (e.g. `/usr/bin/sudo` bypassing a `sudo` prefix match).
///
/// Returns `Some(DangerInfo)` for dangerous, `None` for safe.
pub fn check_dangerous_command(command: &str) -> Option<DangerInfo> {
    let cmd = extract_inner_command(command);
    let lower_cmd = cmd.to_lowercase();
    let tokens = tokenize_command(cmd);
    let lower_tokens: Vec<String> = tokens.iter().map(|t| t.to_lowercase()).collect();

    // --- 1. System destruction: rm -rf + critical system paths ---
    // SEC-10: two-tier matching. (a) The directory ITSELF (exact) is always
    // catastrophic — `rm -rf /etc`, `rm -rf /home`, `rm -rf ~`, `rm -rf /`.
    // (b) Prefix matching applies ONLY to OS-critical trees (/etc, /usr, ...)
    // where any depth IS the system. Paths under /home/<user>/..., /tmp/...,
    // ~/..., /opt/... are USER data: the old prefix list hard-blocked e.g.
    // `rm -rf /home/u/proj/build` and `rm -rf ~/build` in every mode (Critical
    // bypasses approvals entirely) — those now go through the normal sandbox +
    // approval flow instead.
    let os_critical_prefixes: &[&str] = &[
        "/etc",
        "/bin",
        "/boot",
        "/dev",
        "/lib",
        "/lib64",
        "/proc",
        "/root",
        "/run",
        "/sbin",
        "/sys",
        "/usr",
        "c:\\windows",
    ];
    let exact_catastrophic: &[&str] = &[
        "/", "/*", "/home", "/opt", "/mnt", "/media", "/srv", "/var", "/tmp", "/var/tmp", "~",
        "/bin", "/boot", "/dev", "/etc", "/lib", "/lib64", "/proc", "/root", "/run", "/sbin",
        "/sys", "/usr", "c:", "c:\\", "c:/",
    ];
    // SEC-10: normalize trailing slashes so `/etc/` and `~/` hit the exact list
    // (`//` collapses to `/`); a leading-slash-only string normalizes to `/`.
    let norm_path = |p: &str| -> String {
        let n = p.trim_end_matches('/');
        if n.is_empty() && p.starts_with('/') {
            "/".to_string()
        } else {
            n.to_string()
        }
    };

    for i in 0..tokens.len() {
        if is_rm_command(&lower_tokens[i]) {
            let args: Vec<&str> = tokens[i + 1..].iter().map(|t| t.as_str()).collect();
            let has_force = args
                .iter()
                .any(|a| *a == "-rf" || *a == "-fr" || *a == "-r" || *a == "-f");
            if has_force {
                for arg in &args {
                    if arg.starts_with('-') || arg.is_empty() {
                        continue;
                    }
                    let norm = norm_path(arg);
                    let is_system = exact_catastrophic.contains(&norm.as_str())
                        || os_critical_prefixes.iter().any(|p| {
                            norm.starts_with(&format!("{p}/"))
                                || norm.starts_with(&format!("{p}\\"))
                        });
                    if is_system {
                        return Some(DangerInfo {
                            risk: "危险：递归删除系统关键路径",
                            category: DangerCategory::Critical,
                        });
                    }
                }
            }
        }
    }

    // Windows detection: `del /s /q C:\`, `rmdir /s /q C:\`, `format C:`
    #[cfg(windows)]
    {
        for i in 0..lower_tokens.len() {
            let t = &lower_tokens[i];
            if (t == "del" || t == "del.exe" || t == "rmdir" || t == "rmdir.exe")
                && lower_tokens.get(i + 1).is_some_and(|a| a == "/s")
            {
                // check for a system drive path such as C:\
                for arg in lower_tokens.iter().skip(i + 2) {
                    if arg.starts_with("c:\\") || arg.starts_with("c:") || arg == "c:\\" {
                        return Some(DangerInfo {
                            risk: "危险：删除/格式化系统盘",
                            category: DangerCategory::Critical,
                        });
                    }
                }
            }
            if t == "format" || t == "format.com" {
                let next = lower_tokens.get(i + 1).map(|s| s.as_str()).unwrap_or("");
                if next.starts_with("c:") || next.starts_with("c:\\") {
                    return Some(DangerInfo {
                        risk: "危险：删除/格式化系统盘",
                        category: DangerCategory::Critical,
                    });
                }
            }
        }
    }

    // PowerShell recursive delete: `Remove-Item -Recurse [-Force] <system path/~>`.
    // §11a recursion feeds quoted payloads into this function (reachable after
    // the SEC-07 flag fix), so cmdlet lexing is covered here too.
    // SEC-10: same two-tier rule as the rm section — exact system-dir targets or
    // OS-critical-tree prefixes are Critical; user subpaths (/home/u/..., ~/build,
    // C:\Users\...) go through sandbox + approval instead of a hard block.
    for i in 0..lower_tokens.len() {
        if lower_tokens[i] == "remove-item" {
            let args = &tokens[i + 1..];
            let has_recurse = args.iter().any(|a| {
                let la = a.to_lowercase();
                la == "-recurse" || la == "-r" || la == "-recurse:$true"
            });
            if has_recurse {
                for arg in args {
                    if arg.starts_with('-') {
                        continue;
                    }
                    let lowered = arg.to_lowercase();
                    let target = lowered.trim_matches('"').trim_matches('\'');
                    let norm = norm_path(target);
                    let is_system = exact_catastrophic.contains(&norm.as_str())
                        || os_critical_prefixes.iter().any(|p| {
                            norm.starts_with(&format!("{p}/"))
                                || norm.starts_with(&format!("{p}\\"))
                        });
                    if is_system {
                        return Some(DangerInfo {
                            risk: "危险：PowerShell 递归删除系统关键路径",
                            category: DangerCategory::Critical,
                        });
                    }
                }
            }
        }
    }

    // --- 2. Privilege escalation: sudo / su ---
    for t in &lower_tokens {
        // match standalone `sudo` only, not e.g. `sudoedit`
        if t == "sudo" || t == "sudo.exe" {
            return Some(DangerInfo {
                risk: "危险：尝试提权执行 (sudo)",
                category: DangerCategory::Critical,
            });
        }
        if t == "su" || t == "su.exe" {
            // check whether it is followed by `-c` or `root`
            let idx = lower_tokens.iter().position(|x| x == t).unwrap_or(0);
            let next = lower_tokens.get(idx.saturating_add(1)).map(|s| s.as_str());
            let next2 = lower_tokens.get(idx.saturating_add(2)).map(|s| s.as_str());
            if next == Some("-c") || next == Some("root") || next2 == Some("-c") {
                return Some(DangerInfo {
                    risk: "危险：尝试提权执行 (su)",
                    category: DangerCategory::Critical,
                });
            }
        }
    }

    // --- 3. Device-file writes: dd of=/dev/... / > /dev ---
    if lower_tokens.iter().any(|t| t == "dd" || t == "dd.exe") {
        // find an of= argument pointing into /dev/
        for t in &tokens {
            let lower = t.to_lowercase();
            if (lower.starts_with("of=/dev/") || lower.starts_with("of=/dev/"))
                && !lower.contains("null")
                && !lower.contains("zero")
                && !lower.contains("random")
                && !lower.contains("urandom")
            {
                return Some(DangerInfo {
                    risk: "危险：直接写入设备文件 (dd)",
                    category: DangerCategory::Critical,
                });
            }
        }
    }

    // redirection into a /dev/ device
    if cmd.contains("> /dev/") || cmd.contains(">> /dev/") || cmd.contains("> /dev") {
        // allow /dev/null, /dev/zero, /dev/random, /dev/urandom
        let has_dangerous_redirect = ["> /dev/", ">> /dev/", "> /dev"].iter().any(|pat| {
            if let Some(pos) = cmd.find(pat) {
                let suffix = &cmd[pos + pat.len()..];
                let first_word = suffix
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(|c: char| !c.is_alphanumeric());
                !matches!(
                    first_word,
                    "null"
                        | "zero"
                        | "random"
                        | "urandom"
                        | "stdout"
                        | "stdin"
                        | "stderr"
                        | "fd"
                        | "tty"
                )
            } else {
                false
            }
        });
        if has_dangerous_redirect {
            return Some(DangerInfo {
                risk: "危险：重定向写入设备文件",
                category: DangerCategory::Critical,
            });
        }
    }

    // --- 4. fork bomb ---
    if lower_cmd.contains(":(){ :|:& };:")
        || lower_cmd.contains(":(){ :|:&};:")
        || (lower_cmd.contains("() {") && lower_cmd.contains(":&"))
    {
        return Some(DangerInfo {
            risk: "危险：fork bomb 模式",
            category: DangerCategory::Critical,
        });
    }

    // --- 5. System shutdown/reboot ---
    {
        let shutdown_cmds = [
            "shutdown",
            "reboot",
            "halt",
            "poweroff",
            "init",
            "shutdown.exe",
            "reboot.exe",
        ];
        for t in &lower_tokens {
            if shutdown_cmds.contains(&t.as_str()) {
                // only `init 6` / `init 0` are dangerous; bare `init` is not
                if t == "init" {
                    let idx = lower_tokens.iter().position(|x| x == t).unwrap_or(0);
                    let next = lower_tokens.get(idx.saturating_add(1)).map(|s| s.as_str());
                    if next == Some("0") || next == Some("6") {
                        return Some(DangerInfo {
                            risk: "危险：系统关机/重启",
                            category: DangerCategory::Critical,
                        });
                    }
                    continue;
                }
                return Some(DangerInfo {
                    risk: "危险：系统关机/重启",
                    category: DangerCategory::Critical,
                });
            }
        }
    }

    // --- 6. Network exfiltration: curl/wget + intranet addresses ---
    {
        let download_cmds = ["curl", "curl.exe", "wget", "wget.exe"];
        if lower_tokens
            .iter()
            .any(|t| download_cmds.contains(&t.as_str()))
        {
            if let Some(url_str) = extract_url_from_tokens(&tokens, &download_cmds) {
                if let Ok(parsed) = url::Url::parse(&url_str) {
                    let host = parsed.host_str().unwrap_or("");
                    // check for an intranet host
                    if host.parse::<std::net::Ipv4Addr>().is_ok()
                        || host.parse::<std::net::Ipv6Addr>().is_ok()
                    {
                        return Some(DangerInfo {
                            risk: "危险：curl/wget 访问 IP 地址（疑似数据外泄）",
                            category: DangerCategory::High,
                        });
                    }
                    if ["localhost", "127.0.0.1", "[::1]", "169.254.169.254"]
                        .contains(&host.to_lowercase().as_str())
                    {
                        return Some(DangerInfo {
                            risk: "危险：curl/wget 访问内网/元数据地址",
                            category: DangerCategory::High,
                        });
                    }
                    // non-HTTPS target
                    if parsed.scheme() != "https" {
                        return Some(DangerInfo {
                            risk: "危险：curl/wget 使用非 HTTPS 协议（明文传输）",
                            category: DangerCategory::High,
                        });
                    }
                }
            }
            // curl piped into bash/sh
            if cmd.contains("| bash")
                || cmd.contains("| sh")
                || cmd.contains("|bash")
                || cmd.contains("|sh")
            {
                return Some(DangerInfo {
                    risk: "危险：curl/wget 管道到 shell 执行（远程代码执行）",
                    category: DangerCategory::Critical,
                });
            }
        }
    }

    // netcat reverse-shell detection
    {
        let nc_cmds = ["nc", "ncat", "netcat", "nc.exe", "ncat.exe", "netcat.exe"];
        if lower_tokens.iter().any(|t| nc_cmds.contains(&t.as_str()))
            && lower_tokens.iter().any(|t| t == "-e" || t == "-c")
        {
            return Some(DangerInfo {
                risk: "危险：nc/netcat 执行远程命令（反弹 shell）",
                category: DangerCategory::High,
            });
        }
    }

    // --- 7. Code execution: eval / exec / source ---
    {
        let exec_cmds = ["eval", "exec", "source"];
        if lower_tokens.iter().any(|t| exec_cmds.contains(&t.as_str())) {
            return Some(DangerInfo {
                risk: "危险：使用 eval/exec/source 动态执行代码",
                category: DangerCategory::Medium,
            });
        }
        // detect the `. script.sh` pattern (dot-space: bash source syntax)
        if lower_tokens.len() >= 2
            && lower_tokens[0] == "."
            && !lower_tokens[1].starts_with('/')
            && !lower_tokens[1].starts_with("./")
        {
            // `.` followed by a non-path token is likely the source command
            if lower_tokens[1].contains(".sh") || lower_tokens[1].contains(".bash") {
                return Some(DangerInfo {
                    risk: "危险：使用 source/dot 命令执行脚本",
                    category: DangerCategory::Medium,
                });
            }
        }
    }

    // --- 8. Environment injection: KEY=VALUE cmd ---
    {
        let env_inject_regex = regex::Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").ok();
        if let Some(re) = &env_inject_regex {
            let first = tokens.first().map(|t| t.as_str()).unwrap_or("");
            if re.is_match(first)
                && !first.contains('/')  // exclude '=' inside paths
                && tokens.len() > 1
            {
                // check for tampering with critical vars like PATH/LD_PRELOAD/LD_LIBRARY_PATH
                let var_name = first.split('=').next().unwrap_or("").to_uppercase();
                if matches!(
                    var_name.as_str(),
                    "PATH" | "LD_PRELOAD" | "LD_LIBRARY_PATH" | "PYTHONPATH"
                ) {
                    return Some(DangerInfo {
                        risk: "危险：命令注入前篡改关键环境变量",
                        category: DangerCategory::High,
                    });
                }
            }
        }
    }

    // --- 9. Dangerous git operations ---
    {
        let git_idx = lower_tokens
            .iter()
            .position(|t| t == "git" || t == "git.exe");
        if let Some(idx) = git_idx {
            let subcmd = lower_tokens.get(idx + 1).map(|s| s.as_str()).unwrap_or("");
            if subcmd == "push" {
                let has_force = lower_tokens
                    .get(idx + 2)
                    .is_some_and(|a| a == "--force" || a == "-f");
                let has_delete = tokens.get(idx + 2).is_some_and(|a| a == "--delete");
                if has_force {
                    return Some(DangerInfo {
                        risk: "危险：强制推送 (git push --force)",
                        category: DangerCategory::Medium,
                    });
                }
                if has_delete {
                    return Some(DangerInfo {
                        risk: "危险：删除远程分支 (git push --delete)",
                        category: DangerCategory::Medium,
                    });
                }
            }
        }
    }

    // --- 10. chmod 777 / chown on critical paths ---
    {
        let chmod_idx = lower_tokens
            .iter()
            .position(|t| t == "chmod" || t == "chmod.exe");
        if let Some(idx) = chmod_idx {
            let mode = lower_tokens.get(idx + 1).map(|s| s.as_str()).unwrap_or("");
            if mode == "777" || mode == "7777" || mode == "a+rwx" || mode == "ugo+rwx" {
                let target = tokens.get(idx + 2).map(|s| s.as_str()).unwrap_or("");
                if target.starts_with('/') && !target.starts_with("/tmp") {
                    return Some(DangerInfo {
                        risk: "危险：对系统路径设置 777 权限",
                        category: DangerCategory::Critical,
                    });
                }
            }
        }
    }

    // --- 11. Historical bypass vectors ---
    {
        // 11a. Interpreter -c quoted payloads: after tokenization the payload is a
        //      single token, bypassing the lexical checks above (e.g. bash -c "rm -rf ~").
        //      Strip the quotes and recursively check the payload itself.
        //      SEC-07: PowerShell's single-dash long option `-Command` (lowercased
        //      "-command") must also count as a payload flag — without it,
        //      `powershell -Command "rm -rf ~"` escaped the recursive check.
        let shells = ["bash", "sh", "zsh", "dash", "ksh", "pwsh", "powershell"];
        for i in 0..lower_tokens.len() {
            if shells.contains(&lower_tokens[i].as_str())
                && lower_tokens
                    .get(i + 1)
                    .is_some_and(|a| a == "-c" || a == "--command" || a == "-command")
            {
                if let Some(payload) = tokens.get(i + 2) {
                    let stripped = payload.trim_matches(|c| c == '"' || c == '\'');
                    if let Some(inner) = check_dangerous_command(stripped) {
                        return Some(inner);
                    }
                }
            }
        }

        // 11b. Any producer piped into a shell: applies to every producer
        //      (echo/ cat/ base64, ...), not only curl/wget.
        let is_shell_token = |t: &str| {
            let base = t.rsplit('/').next().unwrap_or(t);
            matches!(base, "sh" | "bash" | "zsh" | "dash" | "ksh")
        };
        for i in 0..tokens.len() {
            let t = tokens[i].as_str();
            // shape 1: `|` as a standalone token, next token is a shell
            if t == "|" && tokens.get(i + 1).is_some_and(|n| is_shell_token(n)) {
                return Some(DangerInfo {
                    risk: "危险：命令管道到 shell 执行（任意代码执行）",
                    category: DangerCategory::Critical,
                });
            }
            // shape 2: `|sh` written as a single token
            if let Some(rest) = t.strip_prefix('|') {
                if is_shell_token(rest) {
                    return Some(DangerInfo {
                        risk: "危险：命令管道到 shell 执行（任意代码执行）",
                        category: DangerCategory::Critical,
                    });
                }
            }
        }

        // 11c. find -delete / find -exec rm: common recursive-deletion bypass shapes
        if lower_tokens.iter().any(|t| t == "find" || t == "find.exe") {
            if lower_tokens.iter().any(|t| t == "-delete") {
                return Some(DangerInfo {
                    risk: "危险：find -delete 递归删除",
                    category: DangerCategory::Critical,
                });
            }
            if let Some(exec_idx) = lower_tokens.iter().position(|t| t == "-exec") {
                if lower_tokens
                    .get(exec_idx + 1)
                    .is_some_and(|n| is_rm_command(n))
                {
                    return Some(DangerInfo {
                        risk: "危险：find -exec rm 递归删除",
                        category: DangerCategory::Critical,
                    });
                }
            }
        }

        // 11d. xargs rm: bulk deletion
        if let Some(xidx) = lower_tokens
            .iter()
            .position(|t| t == "xargs" || t == "xargs.exe")
        {
            if lower_tokens.get(xidx + 1).is_some_and(|n| is_rm_command(n)) {
                return Some(DangerInfo {
                    risk: "危险：xargs rm 批量删除",
                    category: DangerCategory::Critical,
                });
            }
        }

        // 11e. git clean -f*: wipes all untracked files (-x includes ignored files)
        if let Some(idx) = lower_tokens
            .iter()
            .position(|t| t == "git" || t == "git.exe")
        {
            if lower_tokens.get(idx + 1).is_some_and(|s| s == "clean") {
                let has_f = lower_tokens
                    .get(idx + 2)
                    .is_some_and(|a| a.starts_with('-') && a.contains('f'));
                if has_f {
                    return Some(DangerInfo {
                        risk: "危险：git clean -f 删除未跟踪文件",
                        category: DangerCategory::Critical,
                    });
                }
            }
        }
    }

    None
}

// ====== Tool definitions ======

/// Returns the ToolSpec for execute_command.
pub fn get_command_tool_spec() -> ToolSpec {
    ToolSpec {
        kind: "function".into(),
        function: ToolFunctionSpec {
            name: tool_names::EXECUTE_COMMAND.into(),
            description: "在项目目录中执行系统命令，返回 stdout/stderr 和退出码。沙箱内默认**无网络**（Linux/macOS OS 级隔离）：命令需要联网（下载依赖、API 调用、访问 localhost 服务）时必须显式设 network=true（审批时向用户标注）。用于运行构建、测试、git 命令等。注意（Windows）：沙箱的 Job UI 限制使窗口枚举/查找 API（EnumWindows/FindWindow）在本命令的子进程内看不到任何桌面对象——窗口探测恒为空是沙箱所致而非目标无窗口；需要观测/验证 GUI 窗口行为的任务应在本机全权模式下运行（无沙箱）。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "要执行的命令。如 'cargo build', 'npm test', 'git status'。避免使用 sudo 或高危操作。"
                    },
                    "description": {
                        "type": "string",
                        "description": "简短描述命令用途，仅用于审计日志。如 '编译 Rust 项目'"
                    },
                    "timeout": {
                        "type": "integer",
                        "description": "超时毫秒，默认 60s，最大 300s（5分钟）。长时间编译适量增大。"
                    },
                    "network": {
                        "type": "boolean",
                        "description": "此命令是否需要网络访问。默认 false（沙箱内无网络，OS 级阻断外部出口）。npm install / cargo build 首次拉取依赖、curl API 等必须设为 true。"
                    }
                },
                "required": ["command"]
            }),
        },
    }
}

// ====== Command execution ======

/// Executable names eligible for host-PATH forwarding. Harness findings:
/// round 2 — the sandboxed shell sees a stripped environment (`python`/`node`
/// probes exit 9009) while the host AIO process has them on PATH; round 3 —
/// the same holds for `git` (report: shell has no git either). `git`/`cargo`
/// installs usually live under Program Files, whose default ALL APPLICATION
/// PACKAGES ACE makes the forwarded absolute path genuinely executable inside
/// the AppContainer (unlike user-dir interpreters, which the expansion
/// dialog then mediates).
const FORWARDED_INTERPRETERS: &[&str] = &[
    "python", "python3", "py", "pip", "node", "npm", "npx", "git", "cargo",
];

/// Whether a command result text carries the Windows sandbox (AppContainer)
/// access-denied signature: WinError 5 surfaces as "Access is denied" (en) or
/// "拒绝访问" (zh) from cmd, PowerShell (UnauthorizedAccessException maps here),
/// and Python ([WinError 5]). Harness round 3: this signature triggers the
/// sandbox-expansion request (one-click grant / unsandboxed-once / ignore).
/// Depends on [`decode_console_output`] — GBK mojibake previously made the
/// Chinese half of this matcher dead on zh-CN systems.
pub(crate) fn is_sandbox_access_denied(result_text: &str) -> bool {
    result_text.contains("Access is denied")
        || result_text.contains("拒绝访问")
        || result_text.contains("Access to the path is denied")
        // Node-family EPERM: the CJS loader realpath/lstats the entry's ancestors
        // (npm/npx bootstraps, `node script.js` main entries) and the AppContainer
        // denies the volume root — surfacing as EPERM with lstat/realpath of a
        // drive root. Without this arm the expansion/hint machinery never fires
        // for node-based toolchains (the model then burns turns re-trying).
        || is_sandbox_root_realpath_denied(result_text)
}

/// Node EPERM-on-drive-root signature: `EPERM: operation not permitted, lstat 'C:\'`
/// (also realpath). The path inside the quotes must be a bare drive root — an
/// EPERM on a project file is a different failure (write target) and must NOT
/// match the root-loader class.
pub(crate) fn is_sandbox_root_realpath_denied(result_text: &str) -> bool {
    result_text.contains("EPERM: operation not permitted")
        && result_text.lines().any(|line| {
            (line.contains("lstat") || line.contains("realpath")) && line.contains(":\\'")
        })
}

/// Whether a command result text says the command was NOT FOUND (as opposed to
/// found-and-failed): cmd's "'x' 不是内部或外部命令" / "'x' is not recognized",
/// plus the 9009 exit marker. Environment-class failure signature (harness
/// round 3: the breaker must distinguish env-blocked from business failures).
pub(crate) fn is_command_not_found_result(result_text: &str) -> bool {
    result_text.contains("不是内部或外部命令")
        || result_text.contains("is not recognized")
        || result_text.contains("无法将")
        || result_text.contains("exit code: 9009")
}

/// Whether a command result text is an ENVIRONMENT-class failure (missing
/// command / missing dependency / permission denied) rather than a business
/// failure (command ran and returned nonzero). Used by the tool failure
/// breaker: only env-class consecutive failures trip the disable.
pub(crate) fn is_env_blocked_failure(result_text: &str) -> bool {
    is_sandbox_access_denied(result_text)
        || is_command_not_found_result(result_text)
        || result_text.contains("系统找不到指定的文件")
        || result_text.contains("The system cannot find the file specified")
        || result_text.contains("ModuleNotFoundError")
        || result_text.contains("command not found")
}

/// Splits the command into whitespace tokens, returning (byte offset of the
/// operation token, token text). The operation token is the first token after
/// unwrapping `cmd`/`cmd.exe` + its `/x` flags — i.e. what actually runs:
/// `cmd /c python -V` → `python`; `cmd /c del x` → `del`; `cargo build` → `cargo`.
/// Bails (None) when a quote appears before the operation token (conservative).
fn operation_token_span(command: &str) -> Option<(usize, &str)> {
    let trimmed = command.trim_start();
    let offset = command.len() - trimmed.len();
    let mut pos = 0usize;
    let mut first = true;
    let mut in_cmd_header = false;
    for tok in trimmed.split_whitespace() {
        let tok_start = trimmed[pos..].find(tok).unwrap_or(0) + pos;
        let lower = tok.to_ascii_lowercase();
        if first {
            first = false;
            if lower == "cmd" || lower == "cmd.exe" {
                in_cmd_header = true;
                pos = tok_start + tok.len();
                continue;
            }
        }
        if in_cmd_header && tok.starts_with('/') {
            pos = tok_start + tok.len();
            continue; // cmd flags: /c /k /s ...
        }
        if tok.contains('"') {
            return None; // quoted payload — do not guess inside quotes
        }
        return Some((offset + tok_start, tok));
    }
    None
}

/// The forwarded-executable name this command targets, if any: `python -V` →
/// "python", `cmd /c npm install` → "npm". None for non-forwarded operations
/// (`cmd /c del x` → None; `del` is not in the list). Quoted/absolute/relative
/// operation tokens are never forwarded.
pub(crate) fn forwarded_interpreter_of(command: &str) -> Option<String> {
    let (_, tok) = operation_token_span(command)?;
    let lower = tok.to_ascii_lowercase();
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    let bare = !base.is_empty()
        && !base.contains(['/', '\\', ':'])
        && !base.contains('"')
        && FORWARDED_INTERPRETERS.contains(&base);
    bare.then(|| base.to_string())
}

/// Dedup key for the sandbox-expansion ask-once window: the OPERATION the
/// command performs (post cmd-unwrap), not the raw first token — `cmd /c del x`
/// and `del x` share the key "del"; `cmd /c python -V` and `python -V` share
/// "python"; unrelated cmd invocations do not collide.
// Windows-only at runtime (only the AppContainer expansion consumes it); the
// unit test keeps running on the Windows CI runner.
#[cfg(windows)]
pub(crate) fn expansion_key(command: &str) -> String {
    operation_token_span(command)
        .map(|(_, tok)| tok.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Rewrites a command whose operation token (first token, or the token after
/// `cmd /c`-style flags) is a bare known-executable name into the host-process-
/// resolved absolute path, returning the rewritten command plus the executable's
/// directory (for best-effort R+X granting inside the AppContainer sandbox —
/// the tree is normally invisible to the AC token, e.g. a D:\Anaconda3 without
/// an ALL APPLICATION PACKAGES ACE).
///
/// Fires only on a literally bare operation token (no quotes, path separators,
/// or drive colons): `python tests/x.py`, `node -e "..."`, `npm install`, and —
/// harness round 3, the gap the LLM testers actually hit — `cmd /c python -V`.
/// Anything else (`cd x && python y`, absolute paths) passes through untouched.
/// Resolution is PATH-only via [`crate::utils::exec_resolve`] (SEC-06: the
/// project cwd is never consulted, so a planted interpreter is not picked up).
/// When resolution fails the command passes through unchanged. Pure — unit-tested.
pub(crate) fn forward_script_interpreter(command: &str) -> (String, Option<std::path::PathBuf>) {
    let Some((tok_start, tok)) = operation_token_span(command) else {
        return (command.to_string(), None);
    };
    if forwarded_interpreter_of(command).is_none() {
        return (command.to_string(), None);
    }
    let Some(resolved) = crate::utils::exec_resolve::resolve_executable(tok) else {
        return (command.to_string(), None);
    };
    let mut rewritten = String::with_capacity(command.len() + 16);
    rewritten.push_str(&command[..tok_start]);
    rewritten.push('"');
    rewritten.push_str(&resolved.display().to_string());
    rewritten.push('"');
    rewritten.push_str(&command[tok_start + tok.len()..]);
    (rewritten, resolved.parent().map(|p| p.to_path_buf()))
}

/// Checks the command for dangerous shell metacharacter sequences.
///
/// Blanket-block on purpose (harness feedback round 2, P1-1 asked to relax `$()`
/// for read-only commands — declined: `$()` is a genuine command-substitution
/// vector regardless of the statement's read/write intent, and the scan runs
/// BEFORE any approval/sandbox trust decision, so it cannot rely on that intent).
/// The mitigation is the message itself: teach the equivalent PowerShell
/// rewrites so the caller does not burn turns rediscovering them.
fn check_shell_metacharacters(command: &str) -> Option<&'static str> {
    // 1. backtick (PowerShell escape / line-continuation — an obfuscation vector;
    //    not bash command substitution, but the blanket-block rationale is the same)
    if command.contains('`') {
        return Some(
            "反引号已被拦截（PowerShell 转义/续行字符，可用于绕过扫描）。改写方式：长命令拆为多语句（';' 或管道）；多行脚本写入临时 .ps1 后以 pwsh -File 执行",
        );
    }

    // 2. $() command substitution (excluding ones inside single quotes)
    // simplified: any $( outside single quotes is rejected
    let mut in_single = false;
    let bytes = command.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        let ch = bytes[i] as char;
        match (ch, in_single) {
            ('\'', _) => in_single = !in_single,
            ('$', false) if i + 1 < bytes.len() && bytes[i + 1] as char == '(' => {
                return Some(
                    "$() 子表达式已被拦截（具命令替换语义，安全扫描一刀切）。改写方式：取字段用管道 Select-Object -ExpandProperty；拼接用属性访问 + '+'；复杂内插写入临时 .ps1 后以 pwsh -File 执行",
                );
            }
            _ => {}
        }
    }

    // 3. `> /dev/` device-file redirection
    // already covered by check_dangerous_command; not rechecked here

    None
}

/// One drained pipe stream: the kept head and tail byte slices plus the total
/// bytes read. `gap()` tells whether a middle section was dropped.
#[derive(Default)]
pub(crate) struct DrainedOutput {
    pub(crate) head: Vec<u8>,
    pub(crate) tail: Vec<u8>,
    pub(crate) total: usize,
}

impl DrainedOutput {
    /// Bytes kept in total (head + tail).
    fn kept(&self) -> usize {
        self.head.len() + self.tail.len()
    }
    /// True when a middle section of the stream was discarded while draining.
    fn gap(&self) -> bool {
        self.total > self.kept()
    }
    /// The full kept stream as one contiguous buffer (only meaningful when the
    /// stream fit within head+tail — no gap — so no seam splits a code point).
    fn joined(&self) -> Vec<u8> {
        let mut all = Vec::with_capacity(self.kept());
        all.extend_from_slice(&self.head);
        all.extend_from_slice(&self.tail);
        all
    }
}

/// Reads a pipe into bounded head+tail buffers, **keeps draining** (discarding
/// the middle) and counts total bytes read. Continuous draining guarantees the
/// producer never blocks writing to the pipe (paired with reader threads
/// started before wait(), this avoids the deadlock when output exceeds the
/// ~64KB OS pipe buffer).
///
/// Tail semantics: the LAST `tail_cap` bytes are retained via a draining ring —
/// compiler/test-runner failures land at the end of the stream, so the tail
/// carries the actionable lines (harness feedback round 1, P1-1: a head-only
/// cap repeatedly hid `cargo test` failure details behind "前 50000B / 共…").
fn drain_pipe_capped<R: std::io::Read>(
    mut pipe: R,
    head_cap: usize,
    tail_cap: usize,
) -> DrainedOutput {
    let mut out = DrainedOutput::default();
    let mut tail: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
    let mut buf = [0u8; 16384];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                out.total += n;
                if out.head.len() < head_cap {
                    let take = (head_cap - out.head.len()).min(n);
                    out.head.extend_from_slice(&buf[..take]);
                    if take < n {
                        tail.extend(buf[take..n].iter().copied());
                    }
                } else {
                    tail.extend(buf[..n].iter().copied());
                }
                // Trim the ring to the tail cap (amortized O(total)).
                if tail.len() > tail_cap {
                    tail.drain(0..tail.len() - tail_cap);
                }
            }
        }
    }
    out.tail = tail.into();
    out
}

/// Windows shell selection (config `shellWindows`): `"powershell"` (default —
/// pwsh 7 with a `powershell.exe` 5.1 fallback) or `"cmd"`.
/// `Cmd` stays constructible on all platforms (the non-Windows execute path
/// passes it as a placeholder argument); `PowerShell` is Windows-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsShell {
    Cmd,
    #[cfg(windows)]
    PowerShell,
}

/// Parses the config value; unknown values fall back to PowerShell (the default).
#[cfg(windows)]
pub fn parse_windows_shell(value: &str) -> WindowsShell {
    match value {
        "cmd" => WindowsShell::Cmd,
        _ => WindowsShell::PowerShell,
    }
}

/// Resolved shell executable.
#[cfg(windows)]
struct ShellInvocation {
    program: String,
    is_powershell: bool,
}

/// Resolves the Windows shell binary: cmd via ComSpec/PATH; PowerShell prefers
/// pwsh 7 (App Execution Alias on PATH) and falls back to `powershell.exe` 5.1
/// (System32, always present).
#[cfg(windows)]
fn resolve_windows_shell(kind: WindowsShell) -> Result<ShellInvocation, String> {
    match kind {
        WindowsShell::Cmd => {
            let program = std::env::var("ComSpec")
                .ok()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    crate::utils::exec_resolve::resolve_executable("cmd")
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "cmd.exe".to_string());
            Ok(ShellInvocation {
                program,
                is_powershell: false,
            })
        }
        WindowsShell::PowerShell => {
            if let Some(p) = crate::utils::exec_resolve::resolve_executable("pwsh") {
                return Ok(ShellInvocation {
                    program: p.to_string_lossy().into_owned(),
                    is_powershell: true,
                });
            }
            if let Some(p) = crate::utils::exec_resolve::resolve_executable("powershell") {
                return Ok(ShellInvocation {
                    program: p.to_string_lossy().into_owned(),
                    is_powershell: true,
                });
            }
            Err(
                "未找到 PowerShell（pwsh / powershell 均不可解析）/ PowerShell not found"
                    .to_string(),
            )
        }
    }
}

// ====== Windows shell script shaping =====
//
// Moved to `utils::shell_codec` (with the console-decoding family) when harness
// round 2 grew this file past the file-size gate; re-exported here so every call
// site and test keeps the historical names.
#[cfg(windows)]
pub(crate) use crate::utils::shell_codec::{cmd_utf8_prelude, pwsh_encoded, pwsh_script};
// Test-only re-export: the rewrite is exercised by this module's unit tests;
// production code reaches it through cmd_utf8_prelude inside shell_codec.
#[cfg(all(windows, test))]
pub(crate) use crate::utils::shell_codec::rewrite_cmd_start_hidden;

/// Executes a system command in the project root directory.
///
/// # Arguments
/// - `command` - the command string to execute
/// - `project_root` - absolute path of the project root (working directory)
/// - `timeout_ms` - optional timeout in milliseconds, default 60s
/// - `allow_network` - whether network egress is allowed (false = Linux --unshare-net /
///   macOS SBPL deny network*; declared explicitly by the model via the `network` tool
///   parameter, default false)
/// - `ac_dirs` - Windows AppContainer config (Some = enabled + toolchain R+X dirs;
///   resolved by the caller from the app config; always None on non-Windows)
/// - `protect_git_ro` - Codex-style `<root>/.git` deny-write inside whichever sandbox
///   runs (Windows AppContainer deny ACE / Linux ro-bind / macOS SBPL deny); the
///   builtin git_* tools run in the host process and are unaffected
/// - `shell` - Windows shell selection (`shellWindows` config: powershell default / cmd)
///
/// - `cancel` — user-stop token (agent loop). The wait loop polls it in 500ms slices;
///   on cancellation the process tree is torn down exactly like the timeout path and
///   the call returns a "stopped by user" ToolResult. `None` = uncancellable (tests,
///   non-agent callers).
///
/// # Returns
/// A ToolResult carrying stdout, stderr, exit_code and timed_out.
#[allow(
    clippy::too_many_arguments,
    reason = "explicit execution context (sandbox, shell kind, cancellation token)"
)]
pub fn execute_command(
    command: &str,
    project_root: &str,
    timeout_ms: Option<u64>,
    allow_network: bool,
    ac_dirs: Option<Vec<String>>,
    protect_git_ro: bool,
    shell: WindowsShell,
    cancel: Option<tokio_util::sync::CancellationToken>,
) -> ToolResult {
    if command.trim().is_empty() {
        return tool_err("命令为空");
    }

    // length limit
    if command.len() > MAX_COMMAND_LEN {
        return tool_err(&format!(
            "命令过长 ({:.1}KB)，最大允许 {:.1}KB",
            command.len() as f64 / 1024.0,
            MAX_COMMAND_LEN as f64 / 1024.0
        ));
    }

    // Harness follow-up (round 2, issue 2): bare interpreter names resolve against
    // the HOST PATH (the sandbox shell's stripped PATH can't see them).
    let (command, interpreter_dir) = forward_script_interpreter(command);
    let command = command.as_str();
    #[cfg(not(windows))]
    let _ = &interpreter_dir; // only the AppContainer branch consumes the dir
                              // Windows-only sandbox inputs have no role on Unix (ac_dirs = AppContainer
                              // dir list, shell = Windows shell selection): consume them so the
                              // cross-platform signature stays unchanged, mirroring interpreter_dir above.
    #[cfg(not(windows))]
    let _ = (ac_dirs, shell);

    // dangerous shell metacharacter check
    if let Some(reason) = check_shell_metacharacters(command) {
        return tool_err(&format!("安全拦截: {reason}"));
    }

    // Dangerous-command detection: Critical findings (system destruction / privilege
    // escalation / fork bomb) are **rejected in every agent mode** - in Auto
    // (full-permission Auto) mode the execute_command permission is Allow and skips the approval
    // prompt, so without this interception there would be no protection at all.
    // High/Medium findings only log a warning (in Ask mode the approval prompt shows
    // the risk description to the user).
    if let Some(danger) = check_dangerous_command(command) {
        if danger.category == DangerCategory::Critical {
            return tool_err(&format!("已拒绝执行高危命令: {}", danger.risk));
        }
        tracing::warn!("检测到潜在风险命令（{}）: {}", danger.risk, command);
    }

    let timeout = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).min(MAX_TIMEOUT_MS);

    // Windows AppContainer OS-level sandbox: when enabled via config
    // (sandboxWindows=appcontainer) take a dedicated path - file-write control +
    // network blocked by default; any failure fails closed with an error.
    #[cfg(windows)]
    if let Some(dirs) = ac_dirs {
        // Mode dispatch: restrictedToken keeps real-user reads (toolchains work)
        // with an AND-gate on writes; appcontainer locks reads too (default).
        // The caller (llm mod) guarantees ac_dirs is Some only when one of the
        // two sandbox modes is active; the mode string decides the path here.
        let mode = crate::core::config::current_sandbox_windows_mode();
        if mode == "restrictedToken" {
            return execute_command_in_restricted_token(
                command,
                project_root,
                timeout,
                allow_network,
                protect_git_ro,
                cancel,
            );
        }
        // The forwarded interpreter's tree needs R+X inside the AC (its directory
        // usually has no ALL APPLICATION PACKAGES ACE, e.g. D:\Anaconda3). Granted
        // best-effort: a system location (C:\Windows py.exe) may deny the ACL write
        // while already being readable — that must not kill the command.
        let dirs_lower: Vec<String> = dirs.iter().map(|d| d.to_ascii_lowercase()).collect();
        let interpreter_extra: Vec<String> = interpreter_dir
            .filter(|d| {
                let dl = d.to_string_lossy().to_ascii_lowercase();
                !dirs_lower.iter().any(|x| x.eq_ignore_ascii_case(&dl))
            })
            .map(|d| vec![d.to_string_lossy().into_owned()])
            .unwrap_or_default();
        return execute_command_in_appcontainer(
            command,
            project_root,
            timeout,
            allow_network,
            &dirs,
            &interpreter_extra,
            protect_git_ro,
            shell,
            cancel,
        );
    }

    // Shell resolution per platform. Windows: config-selected (powershell default /
    // cmd); Unix: sh, wrapped by bwrap/SBPL when available.
    #[cfg(windows)]
    let (sandbox_argv, shell_program, shell_is_powershell) = {
        let inv = match resolve_windows_shell(shell) {
            Ok(i) => i,
            Err(e) => return tool_err(&e),
        };
        (None::<Vec<String>>, inv.program, inv.is_powershell)
    };
    #[cfg(not(windows))]
    let (sandbox_argv, shell_program, _shell_is_powershell) = {
        let Some(shell) = crate::utils::exec_resolve::resolve_executable("sh") else {
            return tool_err("无法定位系统 shell（PATH 中未找到 sh），拒绝执行");
        };
        let shell = shell.to_string_lossy().into_owned();
        let argv = crate::utils::sandbox::sandbox_command_prefix(
            &shell,
            "-c",
            command,
            project_root,
            allow_network,
            protect_git_ro,
        );
        let program = match &argv {
            Some(a) => a[0].clone(),
            None => shell,
        };
        (argv, program, false)
    };
    let mut cmd = if let Some(argv) = sandbox_argv {
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]);
        c
    } else {
        let mut c = Command::new(&shell_program);
        #[cfg(windows)]
        {
            if shell_is_powershell {
                // pwsh: -EncodedCommand (UTF-16LE base64) is immune to every
                // quote-escaping problem; the script tail propagates the exit
                // code (pwsh -Command exits 0 by default — without this layer
                // every failed command would count as success, breaking error
                // detection, the breaker, and sandbox expansion).
                // -OutputFormat Text (harness round 2, P0-3): with stderr
                // redirected, PowerShell serializes error records as CLIXML
                // (#< CLIXML <Objs><S …>), making error text unreadable and
                // breaking every text-signature check; pwsh 7 honors this flag
                // and stays plain-text, 5.1 silently ignores it (residuals are
                // handled by the CLIXML decoding in decode_console_output).
                // Observed: with the flag, stderr went from 229B CLIXML to 52B
                // plain text.
                c.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-NoLogo",
                    "-OutputFormat",
                    "Text",
                    "-EncodedCommand",
                    &pwsh_encoded(&pwsh_script(command)),
                ]);
            } else {
                // cmd: canonical /S /C "<command>" form — with /S only the
                // outermost wrapping quotes are stripped; inner quotes (the
                // forwarded interpreter's quoted path + in-argument quotes)
                // are preserved verbatim.
                use std::os::windows::process::CommandExt;
                c.raw_arg("/S")
                    .raw_arg("/C")
                    .raw_arg(format!("\"{}\"", cmd_utf8_prelude(command)));
            }
        }
        #[cfg(not(windows))]
        c.arg("-c").arg(command);
        c
    };
    cmd.current_dir(project_root)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // GUI-subsystem release build owns no console: without this the shell child
        // allocates one and the user sees a terminal flash on every command.
        // SEC-8: the suspended variant — the child spawns frozen, joins its Job
        // Object below, and only then executes (assign-then-resume). Without the
        // suspension a fast-spawning child can put grandchildren outside the job
        // in the CreateProcess→AssignProcessToJobObject window, and those would
        // survive the timeout's whole-tree teardown.
        .hidden_console_suspended();
    // Non-Windows: run the command in its own process group so timeout/cleanup kills the whole subtree
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return tool_err(&format!("启动命令失败: {e}")),
    };

    // Windows: assign the child to a per-execution Job Object sandbox (the guard's
    // Drop tears down the entire process tree, grandchildren included, on timeout).
    // No-op on non-Windows.
    let mut job_guard = match crate::utils::sandbox::assign_to_job(&child) {
        Ok(g) => Some(g),
        Err(e) => {
            // SEC-15: fail-closed. The Job Object is the only process-tree containment
            // on the native Windows path — without it, a timeout kill would take down
            // only the direct child and leak every grandchild. Running unsandboxed
            // after a failed assignment (the historic fail-open) silently dropped the
            // tree-teardown guarantee. Kill the just-spawned child and error instead.
            let _ = child.kill();
            let _ = child.wait();
            return tool_err(&format!(
                "无法分配 Job Object 沙箱（fail-closed，命令未执行）: {e}"
            ));
        }
    };

    // SEC-8: the child spawned frozen (hidden_console_suspended) and has now joined
    // the Job Object — let it execute. A failed resume would leave it frozen forever,
    // so that failure is fatal for this execution (kill + error, fail-closed).
    #[cfg(windows)]
    if let Err(e) = crate::utils::sandbox::resume_suspended_child(child.id()) {
        let _ = child.kill();
        let _ = child.wait();
        return tool_err(&format!(
            "恢复挂起子进程失败（fail-closed，命令未执行）: {e}"
        ));
    }

    // Reader threads must start before wait(): reading only after wait() deadlocks
    // once output exceeds the OS pipe buffer (~64KB) - the child blocks writing to
    // the pipe and never exits, then gets killed by the timeout even if the command
    // itself would finish in 2 seconds. Readers keep the head+tail budget
    // (MAX_OUTPUT_HEAD/TAIL_BYTES) and keep draining the middle so the child
    // never blocks on pipe writes.
    use std::sync::mpsc;
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    if let Some(pipe) = child.stdout.take() {
        std::thread::spawn(move || {
            let _ = stdout_tx.send(drain_pipe_capped(
                pipe,
                MAX_OUTPUT_HEAD_BYTES,
                MAX_OUTPUT_TAIL_BYTES,
            ));
        });
    }
    if let Some(pipe) = child.stderr.take() {
        std::thread::spawn(move || {
            let _ = stderr_tx.send(drain_pipe_capped(
                pipe,
                MAX_OUTPUT_HEAD_BYTES,
                MAX_OUTPUT_TAIL_BYTES,
            ));
        });
    }

    // wait with timeout via a channel, avoiding a dependency on the unstable wait_timeout.
    // The wait is sliced (500ms) so user cancellation (stop button -> CancellationToken)
    // interrupts a running command mid-flight instead of waiting out its full timeout —
    // mainstream-parity behavior (Claude Code's Esc kills the running process tree).
    // Cancel teardown is identical to the timeout path.
    use std::sync::{Arc, Mutex};
    // unix-only: the process-group kill in the teardown path runs BEFORE the lock
    // (the waiter thread holds it until exit) — captured here so the kill needs no lock.
    #[cfg(unix)]
    let child_pid = child.id();
    let child_arc = Arc::new(Mutex::new(child));
    let child_clone = Arc::clone(&child_arc);

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut c = child_clone.lock().unwrap();
        let status = c.wait();
        let _ = tx.send(status);
    });

    const WAIT_SLICE: Duration = Duration::from_millis(500);
    let budget = Duration::from_millis(timeout);
    let wait_started = std::time::Instant::now();
    let mut exit_status: Option<std::process::ExitStatus> = None;
    let mut timed_out = false;
    let mut cancelled = false;
    loop {
        if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
            cancelled = true;
            break;
        }
        let elapsed = wait_started.elapsed();
        if elapsed >= budget {
            timed_out = true;
            break;
        }
        match rx.recv_timeout(WAIT_SLICE.min(budget - elapsed)) {
            Ok(Ok(status)) => {
                exit_status = Some(status);
                break;
            }
            Ok(Err(_)) => return tool_err("等待命令进程失败"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return tool_err("命令进程意外终止");
            }
        }
    }

    if timed_out || cancelled {
        // timeout/cancel -> tear down the whole process tree immediately:
        // - Windows: dropping the Job guard triggers KILL_ON_JOB_CLOSE (all grandchildren included)
        // - non-Windows: kill the process group (process_group(0) put the subtree in its own group).
        //   The group kill must precede the lock: the waiter thread holds it until the child exits,
        //   so acquiring it before killing would deadlock on Unix.
        // `let _ =` instead of drop(): the non-Windows JobGuard has no Drop impl
        // (drop_non_drop lint); the value still releases at the statement end.
        let _ = job_guard.take();
        #[cfg(unix)]
        {
            if child_pid > 0 {
                // PATH-only resolution (SEC-06): never spawn a bare `kill`
                if let Some(kill) = crate::utils::exec_resolve::resolve_executable("kill") {
                    let _ = std::process::Command::new(kill)
                        .arg("-KILL")
                        .arg(format!("-{child_pid}"))
                        .hidden_console()
                        .status();
                }
            }
        }
        if let Ok(mut c) = child_arc.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    if cancelled {
        return tool_err("命令已被用户停止");
    }
    let exit_code = exit_status.and_then(|s| s.code());

    // collect reader results: the process has exited or been torn down, so the pipes
    // close and the readers finish shortly; in the extreme case (a leftover process
    // still holds the pipe write end) give up after 10s to avoid unbounded waiting.
    let stdout = stdout_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_default();
    let stderr = stderr_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_default();

    build_command_result(
        command,
        project_root,
        exit_code,
        timed_out,
        timeout,
        stdout,
        stderr,
    )
}

/// Full command lifecycle for the Windows AppContainer path.
///
/// Differences from the native path: the process is created with the
/// SECURITY_CAPABILITY attribute (low-privilege token, network off by default);
/// file writes are limited to the project root / dedicated temp dir / toolchain
/// R+X dirs; stdout/stderr pipes are created by the AC module (File read ends);
/// timeouts tear down the whole process tree via Job guard Drop + TerminateProcess.
/// All other semantics (drain-to-avoid-deadlock, truncation, result building)
/// match the native path.
#[cfg(windows)]
#[allow(
    clippy::too_many_arguments,
    reason = "explicit sandbox execution context (shell kind, git protection, grant lists)"
)]
fn execute_command_in_appcontainer(
    command: &str,
    project_root: &str,
    timeout: u64,
    allow_network: bool,
    toolchain_dirs: &[String],
    best_effort_rx_dirs: &[String],
    protect_git_ro: bool,
    _shell: WindowsShell,
    cancel: Option<tokio_util::sync::CancellationToken>,
) -> ToolResult {
    // The shell inside the AppContainer is fixed to cmd.exe. Windows PowerShell
    // 5.1 on current Windows 11 cannot start native child processes inside an
    // AppContainer: the command exits 0 with zero output, and the PowerShell
    // provider falls back to D:\ because the volume root (C:\) is not enumerable
    // (observed: Get-Location = D:\, Set-Location = Access denied, node/git/cmd
    // native calls all silent). Codex's Windows sandbox also runs cmd (its
    // restricted-token scheme). Under cmd, native tools, the working directory,
    // and exit codes all work (node/git/read_dir verified); file-listing style
    // capabilities are covered by the builtin tools, and the mode prompt tells
    // the model to use cmd syntax.
    let invocation = match resolve_windows_shell(WindowsShell::Cmd) {
        Ok(i) => i,
        Err(e) => return tool_err(&e),
    };
    let program = invocation.program.clone();
    let trusted_prefixes = crate::core::permission::trusted_command_prefixes(project_root);
    let mut best_effort_dirs = best_effort_rx_dirs.to_vec();
    best_effort_dirs.extend(sandbox_command_dirs(command, &trusted_prefixes));
    if let Some(parent) = std::path::Path::new(&program).parent() {
        if !parent.as_os_str().is_empty() {
            best_effort_dirs.push(parent.to_string_lossy().into_owned());
        }
    }
    let cmdline = format!("\"{program}\" /S /C \"{}\"", cmd_utf8_prelude(command));
    // Direct egress from the AppContainer is blocked by network isolation on
    // current Windows (even when the token carries internetClient). Networked
    // commands instead go through a host-side loopback proxy: the sandbox
    // reaches 127.0.0.1 and the AIO host process performs the real request.
    // The proxy exists only for the duration of this command.
    let proxy = if allow_network {
        match crate::utils::sandbox::host_proxy::HostProxy::start() {
            Ok(proxy) => Some(proxy),
            Err(e) => {
                return tool_err(&format!(
                    "无法启动沙箱联网代理（fail-closed，命令未执行）: {e}"
                ))
            }
        }
    } else {
        None
    };
    let (mut child, job) = match crate::utils::sandbox::spawn_in_appcontainer(
        &cmdline,
        project_root,
        allow_network,
        proxy.as_ref().map(|proxy| proxy.url()),
        toolchain_dirs,
        &best_effort_dirs,
        protect_git_ro,
    ) {
        Ok(v) => v,
        Err(e) => {
            return tool_err(&format!(
                "AppContainer 沙箱启动失败（fail-closed，不回退无沙箱执行）: {e}"
            ))
        }
    };
    let mut job = Some(job);
    tracing::debug!("[appcontainer] 命令已启动 (pid={}): {command}", child.pid);

    // reader threads (same drain semantics as the native path; avoids the >64KB output deadlock)
    use std::sync::mpsc;
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    if let Some(pipe) = child.stdout_read.take() {
        std::thread::spawn(move || {
            let _ = stdout_tx.send(drain_pipe_capped(
                pipe,
                MAX_OUTPUT_HEAD_BYTES,
                MAX_OUTPUT_TAIL_BYTES,
            ));
        });
    }
    if let Some(pipe) = child.stderr_read.take() {
        std::thread::spawn(move || {
            let _ = stderr_tx.send(drain_pipe_capped(
                pipe,
                MAX_OUTPUT_HEAD_BYTES,
                MAX_OUTPUT_TAIL_BYTES,
            ));
        });
    }

    // wait (blocking; this function runs on a spawn_blocking thread), sliced so user
    // cancellation interrupts a running command mid-flight. Timeout/cancel -> Job kills
    // the whole tree + terminate as backstop.
    let (exit_code, timed_out, cancelled) = {
        const WAIT_SLICE_MS: u64 = 500;
        let budget = timeout;
        let wait_started = std::time::Instant::now();
        let outcome: (Option<i32>, bool, bool) = loop {
            if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                break (None, false, true);
            }
            let elapsed = wait_started.elapsed().as_millis() as u64;
            if elapsed >= budget {
                break (None, true, false);
            }
            let slice = (budget - elapsed).min(WAIT_SLICE_MS) as u32;
            let (code, to) = crate::utils::sandbox::wait_with_timeout(&child, slice);
            if !to {
                break (code, false, false);
            }
        };
        if outcome.1 || outcome.2 {
            drop(job.take());
            crate::utils::sandbox::terminate(&child);
        }
        outcome
    };
    if cancelled {
        return tool_err("命令已被用户停止");
    }

    let stdout = stdout_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_default();
    let stderr = stderr_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_default();
    // also clean up potentially leftover grandchildren (daemons etc.) on the normal path
    drop(job.take());

    build_command_result(
        command,
        project_root,
        exit_code,
        timed_out,
        timeout,
        stdout,
        stderr,
    )
}

/// Windows write-restricted-token sandbox executor (sandboxWindows=restrictedToken).
///
/// **Currently fails closed.** Empirically (Windows 11 26100, standard user):
/// CreateRestrictedToken with LUA_TOKEN does NOT enforce the write AND-gate for
/// child processes — the restricted list must contain the logon-session SID for
/// the spawn CWD check to pass, and that same logon SID then satisfies the
/// write gate on user-owned paths (the escape test wrote to %TEMP%
/// deterministically; see win_restricted_token tests history). This matches why
/// Codex shipped a *dedicated user* as the token principal rather than a
/// same-user restricted token. Until AIO grows that dedicated-user
/// architecture (one-time admin setup), this mode refuses to run anything —
/// fail-closed, never an unenforced boundary. The spawn/token infrastructure
/// stays for the day that architecture lands; see win_restricted_token.rs.
#[cfg(windows)]
fn execute_command_in_restricted_token(
    _command: &str,
    _project_root: &str,
    _timeout: u64,
    _allow_network: bool,
    _protect_git_ro: bool,
    _cancel: Option<tokio_util::sync::CancellationToken>,
) -> ToolResult {
    tool_err(
        "受限令牌沙箱当前不可用（fail-closed）：Windows 标准用户的 CreateRestrictedToken+LUA_TOKEN \
         组合经实测无法强制写边界（登录 SID 同时满足 spawn 与写检查，项目外写逃逸）。完整形态需要 \
         Codex 式专用沙箱用户（一次性管理员安装）。请将 sandboxWindows 改回 appcontainer 或 off。",
    )
}

/// Shared result construction for the native and AppContainer paths.
fn build_command_result(
    command: &str,
    project_root: &str,
    exit_code: Option<i32>,
    timed_out: bool,
    timeout: u64,
    stdout: DrainedOutput,
    stderr: DrainedOutput,
) -> ToolResult {
    // A command that could have created/removed a repository invalidates the memoized
    // `is_git_repo` answer, so the git tools appear (or disappear) on the next turn
    // instead of after the cache TTL. git init / clone / rm -rf .git must not appear
    // to have had no effect on the tool set.
    if crate::utils::git_tools::command_may_change_repo(command) {
        crate::utils::git_tools::invalidate_git_repo_cache(project_root);
    }
    let mut result = String::new();
    result.push_str(&format!("$ {command}\n"));

    if timed_out {
        result.push_str(&format!("\n⏱ 命令超时 (>{timeout}ms)，已强制终止\n"));
    }

    if let Some(code) = exit_code {
        result.push_str(&format!("\nexit code: {code}\n"));
    }

    // Decode BEFORE truncation: GBK/ANSI console messages must reach the
    // model (and the signature detectors) as readable text (harness round 3).
    // With no gap, head+tail joined first so a code point never splits at the
    // seam; with a gap, the marker line separates the two lossy decodes.
    let render_stream = |label: &str, s: &DrainedOutput, out: &mut String| {
        if s.head.is_empty() && s.total == 0 {
            return;
        }
        if s.gap() {
            let head = decode_console_output(&s.head);
            let tail = decode_console_output(&s.tail);
            out.push_str(&format!(
                "\n[{label}]:\n{}\n\n[!] …中段输出已丢弃（共 {}B，保留头 {}B + 尾 {}B）…\n\n{}\n",
                head,
                s.total,
                s.head.len(),
                s.tail.len(),
                tail
            ));
        } else {
            let body = decode_console_output(&s.joined());
            out.push_str(&format!("\n[{label}]:\n{body}\n"));
        }
    };
    render_stream("stdout", &stdout, &mut result);
    render_stream("stderr", &stderr, &mut result);

    if (exit_code != Some(0)) || timed_out {
        tool_err(&result)
    } else {
        tool_ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(r: &ToolResult) -> String {
        r.content
            .first()
            .and_then(|c| c.data.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// Critical-level dangerous commands must be rejected directly inside
    /// execute_command, without relying on the approval prompt. Covers the
    /// protection gap of Auto (full-permission) mode (execute_command permission is
    /// Allow, no Ask prompt). Note: these samples are all lexically matched -
    /// detection returns before anything actually runs.
    #[test]
    fn critical_dangerous_commands_are_blocked() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        for cmd in [
            "sudo echo aio_test",
            // targets a nonexistent device name: harmless even if the guard fails
            "dd if=/dev/zero of=/dev/aio_test_nonexistent_device",
        ] {
            let r = execute_command(
                cmd,
                &root,
                Some(5_000),
                false,
                None,
                false,
                WindowsShell::Cmd,
                None,
            );
            assert!(r.is_error, "命令应被拒绝: {cmd}");
            assert!(
                text_of(&r).contains("高危命令"),
                "拒绝原因缺失: {}",
                text_of(&r)
            );
        }
    }

    /// Known bypass vectors listed in the security review must all be classified Critical.
    #[test]
    fn known_bypass_vectors_are_blocked() {
        for cmd in [
            // interpreter quoted payload (a single token after tokenization)
            "bash -c \"rm -rf ~\"",
            "sh -c 'sudo reboot'",
            // any producer piped into a shell
            "echo payload | sh",
            "cat evil.sh | bash",
            "base64 -d payload | sh",
            "xxd -r x | bash",
            "|bash echo x",
            // find / xargs recursive deletion
            "find / -delete",
            "find . -exec rm {} ;",
            "xargs rm -rf .",
            // git clean
            "git clean -fdx",
        ] {
            let info = check_dangerous_command(cmd);
            assert!(info.is_some(), "绕过向量未命中: {cmd}");
            assert_eq!(
                info.unwrap().category,
                DangerCategory::Critical,
                "应为 Critical: {cmd}"
            );
        }
    }

    /// New checks must not introduce false positives (benign pipe/find/git usage stays unaffected).
    #[test]
    fn benign_pipe_and_find_still_run() {
        for cmd in [
            "ls | grep foo",
            "cargo build | tee log.txt",
            "find . -name '*.rs'",
            "find . -type f -exec grep x {} ;",
            "echo rm | xargs echo",
            "git clean -n",
            "bash -c 'cargo test'",
            "powershell -Command Get-Date",
            "powershell -Command Get-ChildItem",
        ] {
            assert!(check_dangerous_command(cmd).is_none(), "假阳性: {cmd}");
        }
    }

    /// Regression (SEC-07): `powershell -Command "<payload>"` is a quoted payload the
    /// §11a recursion must inspect — the flag set used to miss the single-dash long
    /// form, letting `rm -rf ~` slip through as one quoted token.
    #[test]
    fn powershell_single_dash_command_flag_is_inspected() {
        for cmd in [
            "powershell -Command \"Remove-Item -Recurse -Force ~\"",
            "pwsh -command 'rm -rf ~'",
        ] {
            let danger = check_dangerous_command(cmd);
            assert!(
                danger.is_some_and(|d| d.category == DangerCategory::Critical),
                "应识别载荷危险: {cmd}"
            );
        }
    }

    /// Benign commands are unaffected (false-positive regression guard).
    #[test]
    fn benign_command_still_runs() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        let r = execute_command(
            "echo aio_benign_check",
            &root,
            Some(10_000),
            false,
            None,
            false,
            WindowsShell::Cmd,
            None,
        );
        assert!(!r.is_error, "普通命令不应被拦截: {}", text_of(&r));
        assert!(text_of(&r).contains("aio_benign_check"));
    }

    /// SEC-10: user absolute paths under /home, /tmp, ~ are NOT system destruction —
    /// the old prefix list hard-blocked them as Critical in every mode (Critical
    /// bypasses approvals entirely), breaking legitimate `rm -rf` cleanup.
    #[test]
    fn rm_rf_user_subpaths_are_not_critical() {
        for cmd in [
            "rm -rf /home/user/project/build",
            "rm -rf /tmp/cache-dir",
            "rm -rf ~/build",
            "rm -rf /opt/myapp/cache",
            "rm -rf C:\\Users\\me\\proj\\target",
            "Remove-Item -Recurse C:\\Users\\me\\proj\\node_modules",
        ] {
            assert!(
                check_dangerous_command(cmd).is_none(),
                "用户路径误判系统销毁: {cmd}"
            );
        }
    }

    /// SEC-10: the system directories themselves and OS-critical trees stay Critical.
    #[test]
    fn rm_rf_system_targets_stay_critical() {
        for cmd in [
            "rm -rf /",
            "rm -rf /*",
            "rm -rf /etc",
            "rm -rf /etc/",
            "rm -rf /etc/nginx",
            "rm -rf /usr",
            "rm -rf /usr/share/data",
            "rm -rf /home",
            "rm -rf /tmp",
            "rm -rf /var",
            "rm -rf ~",
            "rm -rf ~/",
            "rm -rf /",
            "Remove-Item -Recurse C:\\Windows\\Temp",
            "Remove-Item -Recurse ~",
        ] {
            let info = check_dangerous_command(cmd);
            assert!(
                info.is_some_and(|d| d.category == DangerCategory::Critical),
                "系统路径应保持 Critical: {cmd}"
            );
        }
    }

    /// Large-output commands must not deadlock: stdout/stderr must be read before
    /// wait(); reading only after wait() deadlocks once output exceeds the OS pipe
    /// buffer (~64KB) - the child blocks writing to the pipe, never exits, and gets
    /// killed by the timeout even if it would finish in 2 seconds. Readers start
    /// before wait and drain continuously.
    #[test]
    fn large_output_does_not_deadlock() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        // ~340KB output (Windows: 20000 lines x 17B; Unix: head -n 20000)
        let cmd = if cfg!(windows) {
            "for /L %i in (1,1,20000) do @echo 0123456789ABCDEF"
        } else {
            "yes 0123456789ABCDEF | head -n 20000"
        };
        let r = execute_command(
            cmd,
            &root,
            Some(30_000),
            false,
            None,
            false,
            WindowsShell::Cmd,
            None,
        );
        let text = text_of(&r);
        assert!(!r.is_error, "大输出命令应正常完成: {text}");
        assert!(!text.contains("超时"), "不应被超时误杀: {text}");
        assert!(text.contains("0123456789ABCDEF"), "输出内容缺失");
    }

    /// Access-denied signature detection (harness round 3): WinError 5 renders as
    /// either locale string, from cmd, PowerShell, or Python tracebacks.
    #[test]
    fn sandbox_access_denied_signature() {
        for text in [
            "[Error] $ cmd\nexit code: 1\n[stderr]:\nAccess is denied.\n",
            "Remove-Item : 拒绝访问",
            "PermissionError: [WinError 5] 拒绝访问",
        ] {
            assert!(is_sandbox_access_denied(text), "应识别: {text}");
        }
        for text in [
            "exit code: 1\n[stderr]:\n不是内部或外部命令", // 9009: missing, not denied
            "cargo build finished",
            "",
            "错误: 文件不存在",
        ] {
            assert!(!is_sandbox_access_denied(text), "不应误报: {text}");
        }
    }

    // ====== forward_script_interpreter (harness round 2 + round 3) ======

    /// Commands that must pass through untouched: operators, absolute/quoted
    /// first tokens, unknown names, sub-commands after another command.
    /// (Round 3: `cmd /c python run.py` MOVED OUT of this list — it is now
    /// forwarded, which is exactly the gap the LLM testers hit; `cargo` and
    /// `python.exe` are also forwarded now, so they are rewrite cases.)
    #[test]
    fn forward_interpreter_passthrough_cases() {
        for cmd in [
            "cd tests && python run.py",
            "cmd /c del abc.txt", // del is not a forwarded executable
            "cmd /c nosuchcmd_r3_1",
            "\"python\" run.py",
            "D:\\Anaconda3\\python.exe run.py",
            "./scripts/python.sh",
            "echo python",
            "",
            "   ",
        ] {
            let (rewritten, dir) = forward_script_interpreter(cmd);
            assert_eq!(rewritten, cmd, "不应改写: {cmd}");
            assert!(dir.is_none(), "不应产生授权目录: {cmd}");
        }
    }

    /// A bare known interpreter first token is rewritten to the quoted
    /// host-resolved absolute path, preserving the rest and leading whitespace.
    #[test]
    fn forward_interpreter_rewrites_bare_names() {
        // python is on the test machine's PATH (the AIO dev environment guarantees it)
        if crate::utils::exec_resolve::resolve_executable("python").is_none() {
            return; // PATH-less CI runner: nothing to forward, skip
        }
        let (rewritten, dir) = forward_script_interpreter("python tests/run.py");
        assert!(
            rewritten.starts_with('"'),
            "应改写为带引号绝对路径: {rewritten}"
        );
        assert!(
            rewritten.ends_with("tests/run.py"),
            "参数应保留: {rewritten}"
        );
        assert!(
            !rewritten.contains(" python"),
            "首 token 应被整体替换: {rewritten}"
        );
        assert!(dir.is_some(), "应返回解释器目录用于 R+X 授权");
        let (rewritten2, _) = forward_script_interpreter("  npm  install --no-audit");
        assert!(
            rewritten2.starts_with("  \""),
            "前导空白应保留: {rewritten2}"
        );
        assert!(
            rewritten2.ends_with(" install --no-audit"),
            "参数与中间空白应保留: {rewritten2}"
        );
    }

    /// Harness round 3 (the actual tester form): `cmd /c <interp> …` unwraps
    /// the cmd header and its flags, then forwards the operation token. The
    /// `python.exe` suffix form forwards too.
    // Windows-resolution semantics (PATHEXT suffix probing of `python.exe`);
    // the Linux resolver matches literal names only, so this runs on Windows.
    #[test]
    #[cfg(windows)]
    fn forward_interpreter_rewrites_cmd_wrapped() {
        if crate::utils::exec_resolve::resolve_executable("python").is_none() {
            return;
        }
        let (rewritten, dir) = forward_script_interpreter("cmd /c python --version");
        assert!(
            rewritten.starts_with("cmd /c \"") && rewritten.ends_with("--version"),
            "应改写 cmd 包裹内的解释器: {rewritten}"
        );
        assert!(
            !rewritten.contains(" python "),
            "内部 token 应被整体替换: {rewritten}"
        );
        assert!(dir.is_some(), "cmd 包裹也应返回解释器目录");

        // Uppercase CMD.EXE header + multiple flags
        let (rewritten2, _) = forward_script_interpreter("CMD.EXE /C /F python -V");
        assert!(
            rewritten2.starts_with("CMD.EXE /C /F \""),
            "大小写与多 flag 都应解包: {rewritten2}"
        );

        // .exe-suffixed operation token
        let (rewritten3, dir3) = forward_script_interpreter("cmd /c python.exe tests/run.py");
        assert!(
            rewritten3.starts_with("cmd /c \"") && dir3.is_some(),
            "python.exe 形态也应转发: {rewritten3}"
        );
    }

    /// forwarded_interpreter_of: what the command targets, for expansion triggering.
    #[test]
    fn forwarded_interpreter_of_forms() {
        assert_eq!(
            forwarded_interpreter_of("cmd /c python --version").as_deref(),
            Some("python"),
            "cmd 包裹应识别"
        );
        assert_eq!(
            forwarded_interpreter_of("python -V").as_deref(),
            Some("python")
        );
        assert_eq!(
            forwarded_interpreter_of("PYTHON.EXE -V").as_deref(),
            Some("python"),
            "大小写与 .exe 后缀应归一"
        );
        assert_eq!(
            forwarded_interpreter_of("cmd /c npm install").as_deref(),
            Some("npm")
        );
        assert_eq!(
            forwarded_interpreter_of("git status").as_deref(),
            Some("git")
        );
        assert_eq!(
            forwarded_interpreter_of("cmd /c del abc.txt"),
            None,
            "del 不在转发列表"
        );
        assert_eq!(forwarded_interpreter_of("cd x && python y"), None);
        assert_eq!(forwarded_interpreter_of("\"python\" x"), None);
    }

    /// expansion_key: operation-level dedup for the sandbox-expansion window —
    /// `cmd /c X` and bare `X` share one key; unrelated operations do not.
    #[test]
    #[cfg(windows)]
    fn expansion_key_is_operation_level() {
        assert_eq!(expansion_key("cmd /c python --version"), "python");
        assert_eq!(expansion_key("python -V"), "python");
        assert_eq!(expansion_key("cmd /c del x"), "del");
        assert_eq!(expansion_key("del x"), "del");
        assert_eq!(expansion_key("  cmd /c ver"), "ver");
        assert_eq!(expansion_key(""), "");
    }

    /// Case-insensitive on the interpreter name (Windows shells are).
    // Windows-resolution semantics: PATHEXT probing is case-insensitive; the
    // Linux resolver is case-sensitive, so an uppercase PYTHON stays unresolved.
    #[test]
    #[cfg(windows)]
    fn forward_interpreter_matches_case_insensitive() {
        if crate::utils::exec_resolve::resolve_executable("python").is_none() {
            return;
        }
        let (rewritten, _) = forward_script_interpreter("PYTHON -V");
        assert!(rewritten.starts_with('"'), "大写名也应转发: {rewritten}");
    }

    // ====== console output decoding (harness round 3, hidden P0) ======

    /// Root-realpath denial signature: node-family loader EPERM on a drive root
    /// (npm/npx/`node script.js` main entries) must match; look-alike failures
    /// on project files or ENOENT must not (they are different remediation
    /// classes — write-target denial / missing file).
    #[test]
    fn sandbox_root_realpath_denied_signature() {
        assert!(
            is_sandbox_root_realpath_denied("EPERM: operation not permitted, lstat 'C:\\'"),
            "npm/npx 主入口根 lstat 应命中"
        );
        assert!(
            is_sandbox_root_realpath_denied(
                "Error: EPERM: operation not permitted, realpath 'D:\\'"
            ),
            "realpath 变体应命中"
        );
        assert!(
            is_sandbox_root_realpath_denied(
                "node:internal/modules/cjs/loader:1149\nError: EPERM: operation not permitted, lstat 'C:\\'"
            ),
            "多行堆栈应命中"
        );
        assert!(
            !is_sandbox_root_realpath_denied(
                "EPERM: operation not permitted, lstat 'C:\\Users\\x\\a.txt'"
            ),
            "项目文件 EPERM 是写目标类，不应命中"
        );
        assert!(
            !is_sandbox_root_realpath_denied("EPERM: operation not permitted, unlink 'C:\\p\\a'"),
            "非 lstat/realpath 的 EPERM 不应命中"
        );
        assert!(
            !is_sandbox_root_realpath_denied("ENOENT: no such file or directory, lstat 'Q:\\'"),
            "ENOENT 不是拒绝类"
        );
        assert!(
            is_sandbox_access_denied("EPERM: operation not permitted, lstat 'C:\\'"),
            "根 realpath 拒绝应计入 access-denied 大类（扩权/提示机制由此触发）"
        );
    }

    /// UTF-8 output passes through untouched; invalid-UTF-8 GBK bytes decode to
    /// readable Chinese via the ANSI code page (zh-CN CP936) — the case that
    /// previously turned "拒绝访问。" into mojibake and killed signature matching.
    #[test]
    fn decode_console_output_utf8_and_gbk() {
        assert_eq!(decode_console_output(b"plain ascii"), "plain ascii");
        assert_eq!(decode_console_output("中文 utf-8".as_bytes()), "中文 utf-8");
        // GBK bytes of "拒绝访问。" (BE DC BE F8 B7 C3 CE CA A1 A3)
        let gbk_denied = [0xBEu8, 0xDC, 0xBE, 0xF8, 0xB7, 0xC3, 0xCE, 0xCA, 0xA1, 0xA3];
        // CP_ACP fallback is ACP-based BY DESIGN: the GBK decode (and the
        // signature matching built on it) targets zh-CN systems (ACP=936).
        // On other locales (en-US CI runner, ACP=1252) these bytes legitimately
        // take the lossy path — assert the full decode only when ACP is 936;
        // otherwise assert the no-panic contract (run first, decide by
        // environment — same spirit as the AppContainer tests).
        #[cfg(windows)]
        {
            extern "system" {
                fn GetACP() -> u32;
            }
            let acp = unsafe { GetACP() };
            if acp == 936 {
                let decoded = decode_console_output(&gbk_denied);
                assert!(
                    decoded.contains("拒绝访问"),
                    "GBK 拒绝访问应正确解码（ACP=936 系统），got: {decoded:?}"
                );
                // The signature matcher must now see the real text
                assert!(is_sandbox_access_denied(&decoded), "解码后签名应可识别");
            } else {
                let _ = decode_console_output(&gbk_denied);
            }
        }
        // On non-Windows there is no ANSI fallback: lossy UTF-8, no panic
        let _ = decode_console_output(&gbk_denied);
    }

    /// Not-found + env-class signatures (harness round 3): the breaker's
    /// env/business distinction and the 9009-expansion trigger depend on these.
    #[test]
    fn not_found_and_env_class_signatures() {
        for text in [
            "'python' 不是内部或外部命令，也不是可运行的程序或批处理文件",
            "'x' is not recognized as an internal or external command",
            "exit code: 9009",
        ] {
            assert!(is_command_not_found_result(text), "应识别未找到: {text}");
            assert!(is_env_blocked_failure(text), "未找到属环境类: {text}");
        }
        for text in [
            "拒绝访问。",
            "Access is denied.",
            "ModuleNotFoundError: No module named 'numpy'",
            "/bin/sh: 1: git: command not found",
        ] {
            assert!(is_env_blocked_failure(text), "应识别环境类: {text}");
        }
        // Business failures: command RAN and failed — must NOT be env-class
        for text in [
            "exit code: 1\n[stderr]:\n1 test failed",
            "assert False: assertion failed",
            "error: could not compile `aio`",
        ] {
            assert!(
                !is_env_blocked_failure(text),
                "业务失败不应判为环境类: {text}"
            );
            assert!(!is_command_not_found_result(text));
        }
    }

    /// E2E decode verification (harness round 3 + environment-report fix): a real
    /// cmd.exe run whose hidden console starts at the zh-CN default (code page
    /// 936) must surface readable Chinese in the tool result. The UTF-8 prelude
    /// (`chcp 65001`) now flips the console before the user command, so this
    /// exercises the UTF-8 path end-to-end; the decoder's GBK fallback remains
    /// covered by `decode_console_output_utf8_and_gbk` (raw GBK writers like
    /// direct git spawns still exist).
    #[test]
    #[cfg(windows)]
    fn gbk_console_output_decodes_e2e() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        let r = execute_command(
            "cmd /c echo 拒绝访问测试OK",
            &root,
            Some(15_000),
            false,
            None,
            false,
            WindowsShell::Cmd,
            None,
        );
        let text = text_of(&r);
        assert!(
            !r.is_error && text.contains("拒绝访问测试OK"),
            "控制台输出应正确解码: {text}"
        );
    }

    /// E2E (harness round 2, issue 2): a bare `python` command must run inside
    /// the Windows AppContainer sandbox — forwarding rewrites it to the host-PATH
    /// absolute path and the best-effort R+X grant makes the interpreter tree
    /// (normally invisible: no ALL APPLICATION PACKAGES ACE) readable/executable.
    ///
    /// Ignored by default: on machines with path-level security filtering beyond
    /// the DACL (the dev box's EDR-layer denies exec/dir-list on its Anaconda
    /// install even WITH the R+X grant in place — reads pass, exec is refused),
    /// the assertion fails despite a correct grant. Rerun manually on a clean
    /// machine: `cargo test ac_python_forwarding -- --ignored`. Skipped silently
    /// when the host has no python on PATH.
    #[test]
    #[cfg(windows)]
    #[ignore = "interpreter exec is subject to machine-level path filtering; run manually on clean machines"]
    fn ac_python_forwarding_end_to_end() {
        if crate::utils::exec_resolve::resolve_executable("python").is_none() {
            return; // host has no python — nothing to forward
        }
        let project = std::env::temp_dir().join("aio-ac-test-python-fwd");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        let r = execute_command(
            "python -c \"print('aio_py_ok')\"",
            project.to_str().unwrap(),
            Some(30_000),
            false,
            Some(vec![]), // AppContainer enabled, empty toolchain list
            false,
            WindowsShell::Cmd,
            None,
        );
        let text = text_of(&r);
        assert!(
            !r.is_error && text.contains("aio_py_ok"),
            "AC 内 python 转发应成功: {text}"
        );
        let _ = std::fs::remove_dir_all(&project);
    }

    /// E2E quote fidelity on the host-full-permission/native path: the whole
    /// command text must reach cmd **verbatim** — double quotes inside arguments
    /// neither stripped nor escaped. Regression background: the native path used
    /// to pass the whole command through arg() as a single MSVCRT-quoted argument
    /// (quoting when spaces appeared, escaping inner quotes as \"), so cmd
    /// received a doubly-wrapped text → quotes lost, space-containing arguments
    /// split (observed in the host full-permission mode).
    #[test]
    #[cfg(windows)]
    fn native_path_preserves_quotes() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        let r = execute_command(
            "echo \"A B\" end",
            &root,
            Some(15_000),
            false,
            None,
            false,
            WindowsShell::Cmd,
            None,
        );
        let text = text_of(&r);
        assert!(
            !r.is_error && text.contains("\"A B\""),
            "引号应原样保留: {text}"
        );
    }

    /// E2E for the native path's forwarded interpreter: a bare-name python is
    /// rewritten to an absolute path and executed via the raw command line; cmd's
    /// /C quote rules must strip the path quotes correctly (same semantics as
    /// the sandbox path).
    #[test]
    #[cfg(windows)]
    fn native_path_forwarded_interpreter_runs() {
        let Some(python) = crate::utils::exec_resolve::resolve_executable("python") else {
            return; // host has no python on PATH
        };
        // WindowsApps python.exe is the Store app-execution alias stub, not an
        // interpreter: executing it prints the install prompt and exits 9009.
        if python
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("\\windowsapps\\")
        {
            return;
        }
        let root = std::env::temp_dir().to_string_lossy().to_string();
        let r = execute_command(
            "python -c \"print('aio_native_ok')\"",
            &root,
            Some(30_000),
            false,
            None,
            false,
            WindowsShell::Cmd,
            None,
        );
        let text = text_of(&r);
        assert!(
            !r.is_error && text.contains("aio_native_ok"),
            "native 转发解释器应成功: {text}"
        );
    }

    /// PowerShell default-shell e2e (native path): basic execution + exit-code
    /// propagation — pwsh -Command exits 0 by default, so the script tail's
    /// `exit $LASTEXITCODE` wrapper must forward the native command's failure
    /// code (error detection, the breaker, and sandbox expansion all rely on it).
    #[test]
    #[cfg(windows)]
    fn powershell_native_runs_and_propagates_exit_code() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        let ok = execute_command(
            "Write-Output 'aio_pwsh_ok'",
            &root,
            Some(30_000),
            false,
            None,
            false,
            WindowsShell::PowerShell,
            None,
        );
        let ok_text = text_of(&ok);
        assert!(
            !ok.is_error && ok_text.contains("aio_pwsh_ok"),
            "pwsh 基本执行应成功: {ok_text}"
        );
        let fail = execute_command(
            "cmd /c exit 7",
            &root,
            Some(30_000),
            false,
            None,
            false,
            WindowsShell::PowerShell,
            None,
        );
        assert!(
            fail.is_error,
            "退出码 7 应传播为错误 (exit={:?}, text={})",
            text_of(&fail),
            text_of(&fail)
        );
    }

    /// The Windows AppContainer path is fixed to cmd.exe: PowerShell 5.1 cannot
    /// start native child processes inside the AC (zero output / exit 0), while
    /// native tools and exit codes work fine under cmd. This verifies cmd syntax
    /// and quoted arguments work inside the sandbox.
    #[test]
    #[cfg(windows)]
    fn appcontainer_cmd_runs() {
        let project = std::env::temp_dir().join("aio-ac-test-cmd");
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).unwrap();
        let r = execute_command(
            "echo ac_cmd_42",
            project.to_str().unwrap(),
            Some(30_000),
            false,
            Some(vec![]), // AppContainer enabled
            false,
            WindowsShell::PowerShell,
            None,
        );
        let text = text_of(&r);
        assert!(
            !r.is_error && text.contains("ac_cmd_42"),
            "AC 内 cmd 应可用: {text}"
        );
        let _ = std::fs::remove_dir_all(&project);
    }

    /// The cancellation token (user clicks stop) must interrupt a running command
    /// mid-flight and tear down its process tree — mainstream parity (Claude
    /// Code's Esc kills the running command); when cooperative cancellation only
    /// checks a select! branch, the stop button is useless during long commands.
    /// A 30s sleep command cancelled after 300ms must return within seconds.
    #[test]
    #[cfg(windows)]
    fn cancel_token_interrupts_running_command_promptly() {
        let root = std::env::temp_dir().to_string_lossy().to_string();
        let token = tokio_util::sync::CancellationToken::new();
        let cancel = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            cancel.cancel();
        });
        let started = std::time::Instant::now();
        let r = execute_command(
            "ping 127.0.0.1 -n 30 >nul",
            &root,
            Some(60_000),
            false,
            None,
            false,
            WindowsShell::Cmd,
            Some(token),
        );
        let elapsed = started.elapsed();
        assert!(r.is_error, "被取消的命令应返回错误结果");
        assert!(
            elapsed < std::time::Duration::from_secs(10),
            "取消应秒级生效（实际 {:?}）",
            elapsed
        );
    }

    /// cmd's `start` builtin defaults to CREATE_NEW_CONSOLE: in a GUI-subsystem
    /// release build, AIO's own hidden shell has no console, so `start` opens a
    /// **visible** window that persists — the cause of "frontend and backend each
    /// pop up a terminal window". Rewritten to `start /b`, the child shares the
    /// parent shell's (invisible) console; everything stays invisible while the
    /// stdout/stderr pipes are still inherited and no output is lost.
    #[test]
    #[cfg(windows)]
    fn cmd_start_is_rewritten_to_background() {
        assert_eq!(
            rewrite_cmd_start_hidden("start \"\" npm.cmd run dev"),
            "start /b \"\" npm.cmd run dev"
        );
        // Command start positions introduced by `&&` / `&` / `||` / `(` / line start — all must be covered
        assert_eq!(
            rewrite_cmd_start_hidden("cd /d D:\\proj && start \"\" npm.cmd run dev"),
            "cd /d D:\\proj && start /b \"\" npm.cmd run dev"
        );
        assert_eq!(
            rewrite_cmd_start_hidden("echo hi & start \"\" mover-v.exe"),
            "echo hi & start /b \"\" mover-v.exe"
        );
        assert_eq!(rewrite_cmd_start_hidden("a || start b"), "a || start /b b");
        assert_eq!(rewrite_cmd_start_hidden("(start b)"), "(start /b b)");
        // Case-insensitive
        assert_eq!(rewrite_cmd_start_hidden("START b"), "START /b b");
    }

    /// Don't break cases where `start` is an argument of another program:
    /// `net start`, `npm start`, `sc start`, `echo start` are all arguments of
    /// **other programs** — rewriting them would break semantics; quoted text
    /// likewise.
    #[test]
    #[cfg(windows)]
    fn cmd_start_rewrite_leaves_non_builtin_untouched() {
        for keep in [
            "net start mysql",
            "npm start",
            "sc start wuauserv",
            "echo start here",
            "echo \"start the server\"",
            "start /b \"\" npm.cmd run dev",
            "start /min \"\" app.exe",
            "start /wait setup.exe",
            "start /i app.exe",
        ] {
            assert_eq!(rewrite_cmd_start_hidden(keep), keep, "不应改写: {keep}");
        }
    }

    /// Idempotence: rewriting the rewrite result must be a no-op (cmd_utf8_prelude and other call sites may stack).
    #[test]
    #[cfg(windows)]
    fn cmd_start_rewrite_is_idempotent() {
        for c in [
            "start \"\" npm.cmd run dev",
            "cd /d D:\\p && start /min app.exe",
            "npm start",
            "net start mysql",
        ] {
            let once = rewrite_cmd_start_hidden(c);
            assert_eq!(rewrite_cmd_start_hidden(&once), once, "非幂等: {c}");
        }
    }

    /// End-to-end: spawn a real `cmd /S /C`; output from a grandchild started by
    /// `start /b` must still come back through the pipes — `/b` only changes
    /// console ownership and must not lose output (the precondition for
    /// "hidden window" and "output reachable" to hold at the same time).
    #[test]
    #[cfg(windows)]
    fn cmd_start_rewrite_keeps_child_output() {
        use std::io::Read as _;
        use std::os::windows::process::CommandExt as _;
        let mut cmd = std::process::Command::new("cmd.exe");
        // Same argv shape as the production cmd path (raw_arg + one outer quote
        // pair); plain arg() would add a second quoting layer and `start /b ""`
        // would no longer parse.
        cmd.raw_arg("/S")
            .raw_arg("/C")
            .raw_arg("\"start /b \"\" cmd /c echo aio_start_ok\"")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .stdin(std::process::Stdio::null());
        cmd.hidden_console();
        let mut child = cmd.spawn().expect("spawn cmd");
        let mut out = String::new();
        if let Some(mut so) = child.stdout.take() {
            let _ = so.read_to_string(&mut out);
        }
        let _ = child.wait();
        assert!(
            out.contains("aio_start_ok"),
            "start /b 的子进程输出应经管道返回: {out:?}"
        );
    }

    /// The PowerShell path's shim must actually be in the generated script, and
    /// the script must be syntactically valid: the shim shadows the real cmdlet,
    /// so one typo silently breaks every `Start-Process` — worse than the popup
    /// it prevents. Also guards `-PassThru` and exit-code propagation against
    /// shim breakage.
    #[test]
    #[cfg(windows)]
    fn pwsh_script_carries_working_start_process_shim() {
        let script = pwsh_script("Start-Process cmd -ArgumentList '/c','exit 3' -Wait");
        // Structural: shim definition + default hidden + hash splatting forward
        assert!(
            script.contains("function global:Start-Process"),
            "missing shim"
        );
        assert!(
            script.contains("ProcessWindowStyle]::Hidden"),
            "missing default-hidden"
        );
        assert!(
            script.contains("@PSBoundParameters"),
            "must splat $PSBoundParameters as a hashtable (array splatting binds positionally and fails)"
        );
        // Review round 1: the parameter surface must cover what the real cmdlet
        // accepts, or calls using those switches fail binding before forwarding.
        assert!(
            script.contains("[CmdletBinding(SupportsShouldProcess)]"),
            "must declare SupportsShouldProcess (otherwise -WhatIf/-Confirm fail to bind)"
        );
        assert!(
            script.contains("[hashtable]$Environment"),
            "must declare -Environment (pwsh 7.4+ callers use it)"
        );
        // The shim must precede the body, or the body's first Start-Process misses it
        let shim_at = script.find("function global:Start-Process").unwrap();
        let body_at = script.find("Start-Process cmd").unwrap();
        assert!(shim_at < body_at, "shim must precede the user command");

        // Behavior: the script runs under pwsh, -PassThru still returns a
        // process object, and exit code 3 is propagated
        let out = std::process::Command::new("cmd")
            .args(["/C", "where pwsh >nul 2>nul && echo yes"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if !out.contains("yes") {
            return; // no pwsh (Windows PowerShell 5.1 is covered by other tests)
        }
        let probe = "Start-Process cmd -ArgumentList '/c','exit 3' -Wait -PassThru | ".to_string()
            + "ForEach-Object { Write-Output ('pid_' + ($null -ne $_.Id)) }; exit 3";
        let mut c = std::process::Command::new("pwsh");
        c.args([
            "-NoProfile",
            "-EncodedCommand",
            &pwsh_encoded(&pwsh_script(&probe)),
        ]);
        crate::utils::exec_resolve::HiddenConsole::hidden_console(&mut c);
        let r = c.output().expect("run pwsh");
        let text = String::from_utf8_lossy(&r.stdout).to_string();
        assert!(
            text.contains("pid_True"),
            "shim 下 -PassThru 应仍返回进程对象: {text:?} / {r:?}"
        );
        assert_eq!(r.status.code(), Some(3), "退出码应透传");
    }

    /// P1-1 (harness feedback round 1): oversized output must keep **both head and
    /// tail** — compiler/test-runner failure details almost always sit at the end,
    /// and a head-only cap kept losing `cargo test` failure info. The drain layer
    /// keeps the tail; the result body marks where the middle was dropped.
    #[test]
    fn long_output_keeps_head_and_tail() {
        // Markers at both ends of a >head+tail stream so the assertion is unambiguous.
        let mut data = vec![b'a'; 100_000];
        data[..4].copy_from_slice(b"HEAD");
        let tail_len = MAX_OUTPUT_TAIL_BYTES;
        let tail_marker_at = data.len() - 10;
        data[tail_marker_at..].copy_from_slice(b"TAILMARKER");
        let d = drain_pipe_capped(&data[..], MAX_OUTPUT_HEAD_BYTES, tail_len);
        assert_eq!(d.total, data.len());
        assert!(d.gap(), "中段应被丢弃");
        assert_eq!(d.head.len(), MAX_OUTPUT_HEAD_BYTES);
        assert_eq!(d.tail.len(), MAX_OUTPUT_TAIL_BYTES);
        assert_eq!(&d.head[..4], b"HEAD");
        assert_eq!(&d.tail[d.tail.len() - 10..], b"TAILMARKER");
        let r = build_command_result(
            "x",
            "root",
            Some(0),
            false,
            1000,
            d,
            DrainedOutput::default(),
        );
        let text = text_of(&r);
        assert!(text.contains("[stdout]:"), "应含 stdout 段: {text}");
        assert!(text.contains("中段输出已丢弃"), "应含中段丢弃标记: {text}");
        assert!(text.contains("HEAD"), "头部标记应保留: {text}");
        assert!(text.contains("TAILMARKER"), "尾部标记应保留: {text}");
    }

    /// P1-1 companion: a stream that fits the budget stays contiguous (no gap
    /// marker, no seam — a code point must never split at a head/tail boundary).
    #[test]
    fn short_output_stays_contiguous_without_gap_marker() {
        let data = "短输出 short output".repeat(50); // UTF-8 multi-byte, well under the caps
        let d = drain_pipe_capped(
            data.as_bytes(),
            MAX_OUTPUT_HEAD_BYTES,
            MAX_OUTPUT_TAIL_BYTES,
        );
        assert!(!d.gap());
        assert_eq!(d.joined(), data.as_bytes());
        let r = build_command_result(
            "x",
            "root",
            Some(0),
            false,
            1000,
            d,
            DrainedOutput::default(),
        );
        let text = text_of(&r);
        assert!(!text.contains("中段输出已丢弃"), "无中段不应有标记: {text}");
        assert!(text.contains("短输出"), "内容应完整: {text}");
    }

    /// P0-3 (harness feedback round 2): decode the CLIXML stream (PowerShell 5.1
    /// serializing error records under redirected stderr) back to readable text —
    /// record boundaries become lines, tags are stripped, `_xHHHH_` entities are
    /// restored, ANSI color codes removed.
    #[test]
    fn decode_console_output_unwraps_clixml() {
        let raw = "#< CLIXML\r\n<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\"><S S=\"Error\">_x001B_[31;1mGet-Content: _x001B_[0m_x000D__x000A_找不到路径\"nope\"。_x000D__x000A_</S><S S=\"Error\">_x001B_[31;1msecond line_x001B_[0m_x000D__x000A_</S></Objs>";
        let out = decode_console_output(raw.as_bytes());
        assert!(
            out.contains("Get-Content:"),
            "first error should be readable: {out}"
        );
        assert!(out.contains("找不到路径"), "body should be readable: {out}");
        assert!(
            out.contains("second line"),
            "second record on its own line: {out}"
        );
        assert!(
            !out.contains("CLIXML"),
            "wrapper marker must be stripped: {out}"
        );
        assert!(!out.contains("_x001B_"), "entities must be restored: {out}");
        assert!(
            !out.contains('\u{1b}'),
            "ANSI color codes must be removed: {out:?}"
        );
        // Non-CLIXML streams pass through unchanged
        assert_eq!(decode_console_output("普通文本".as_bytes()), "普通文本");
    }

    /// P0-1/P0-2 (harness feedback round 2): the pwsh script tail — scriptblock +
    /// Out-Default + capturing `$?` inside the block + exiting only on nonzero
    /// native exit codes.
    ///
    /// The old tail (exit whenever `$null -ne $LASTEXITCODE`) dropped the table
    /// 100% of the time "after one git run then a table" and reported subsequent
    /// cmdlet errors as success.
    #[test]
    #[cfg(windows)]
    fn pwsh_script_uses_out_default_tail() {
        let script = pwsh_script("Write-Output hello");
        assert!(
            script.contains("& {"),
            "body must be inside the scriptblock: {script}"
        );
        assert!(
            script.contains("| Out-Default"),
            "formatted output must render immediately via Out-Default: {script}"
        );
        assert!(
            script.contains("$global:__aio_ok = $?"),
            "$? must be captured inside the block (it resets outside the pipeline): {script}"
        );
        assert!(
            script.contains("$LASTEXITCODE -ne 0"),
            "exit only on nonzero native exit codes: {script}"
        );
        // Body inside the scriptblock, before the tail
        let block_at = script.find("& {").unwrap();
        let body_at = script.find("Write-Output hello").unwrap();
        let tail_at = script.rfind("Out-Default").unwrap();
        assert!(block_at < body_at && body_at < tail_at);
    }

    /// P0-1/P0-2 behavior matrix (real pwsh, full production form with
    /// -OutputFormat Text). All three cases fail under the old tail: lost table
    /// (2B stdout), cmdlet error masked by exit 0.
    #[test]
    #[cfg(windows)]
    fn pwsh_tail_preserves_formatter_output_and_reports_cmdlet_errors() {
        let has_pwsh = std::process::Command::new("cmd")
            .args(["/C", "where pwsh >nul 2>nul && echo yes"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if !has_pwsh.contains("yes") {
            return; // no pwsh: the 5.1 path's equivalent behavior is covered by structural tests and probe reports
        }
        use crate::utils::exec_resolve::HiddenConsole as _;
        // cargo test runs the binary with the CRATE root as cwd — use a file that
        // exists there (Cargo.toml). package.json only exists at the workspace root
        // (the first version of this test asserted against it and false-failed).
        let workdir = std::env::current_dir().expect("cwd");
        let probe_file = if workdir.join("Cargo.toml").exists() {
            "Cargo.toml"
        } else {
            "package.json"
        };
        let table_cmd = format!(
            "git rev-parse --short HEAD | Out-Null; Get-ChildItem -Filter {probe_file} | Select-Object Name"
        );
        let run = |cmd: &str| {
            let mut c = std::process::Command::new("pwsh");
            c.current_dir(&workdir).args([
                "-NoProfile",
                "-NonInteractive",
                "-NoLogo",
                "-OutputFormat",
                "Text",
                "-EncodedCommand",
                &pwsh_encoded(&pwsh_script(cmd)),
            ]);
            c.hidden_console();
            let r = c.output().expect("run pwsh");
            (
                r.status.code(),
                String::from_utf8_lossy(&r.stdout).into_owned(),
                String::from_utf8_lossy(&r.stderr).into_owned(),
            )
        };

        // 1) Table output after a successful native: the old tail lost the table
        // (deferred formatter skipped by exit)
        let (rc1, out1, _) = run(&table_cmd);
        assert!(
            out1.contains(probe_file),
            "table output after a native must be preserved (P0-1): {out1:?}"
        );
        assert_eq!(rc1, Some(0), "git success + table → rc0");

        // 2) cmdlet error after a successful native: the old tail masked it with exit 0 (P0-2)
        let (rc2, out2, err2) =
            run("git rev-parse --short HEAD | Out-Null; Get-Content nope_xyz_aio");
        assert_eq!(
            rc2,
            Some(1),
            "a cmdlet error must report rc1, not be masked by $LASTEXITCODE=0"
        );
        assert!(
            !err2.contains("CLIXML"),
            "stderr must be plain text (-OutputFormat Text): {err2:?}"
        );
        assert!(
            out2.is_empty() || out2.len() < 8,
            "this case produces no object output: {out2:?}"
        );

        // 3) nonzero native + table: exit code and output both preserved
        let (rc3, out3, _) = run(&format!(
            "cmd /c exit 7; Get-ChildItem -Filter {probe_file} | Select-Object Name"
        ));
        assert_eq!(rc3, Some(7), "nonzero native exit code must propagate");
        assert!(
            out3.contains(probe_file),
            "the table after a nonzero native must be preserved too: {out3:?}"
        );
    }
}
