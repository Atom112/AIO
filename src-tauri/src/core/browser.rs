//! Browser-control configuration and paths.
//!
//! Boundaries: this module owns persistence and path resolution for the CDP
//! browser only. It never speaks CDP and never launches a process — the runtime
//! lives in `utils::browser`, the IPC surface in `commands::browser`.
//!
//! Trust boundary: the browser runs as a **separate** Chrome/Edge process with a
//! persistent profile per project (app data dir, outside the project sandbox).
//! Pages it loads are untrusted: page text is data for the model, and the origin
//! allowlist here is a best-effort static check, not a network sandbox.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::core::fs_util::atomic_write;
use crate::ierr;

/// Config file name inside `app_data_dir/browser`.
pub const BROWSER_CONFIG_FILE: &str = "browser.json";

/// Browser-control settings (`browser/config.json`).
///
/// `#[serde(default)]` at the container level plus `Default` covers every
/// missing-field migration path, so no version field is needed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct BrowserConfig {
    /// Whether the browser tools are injected into the main agent's tool set.
    pub enabled: bool,
    /// Explicit browser executable; empty means auto-detect Chrome/Edge/Chromium.
    pub executable_path: String,
    /// Run the dedicated browser headless (no visible window).
    pub headless: bool,
    /// Optional origin allowlist (`https://host[:port]`); empty = public origins + loopback.
    pub allowed_origins: Vec<String>,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            executable_path: String::new(),
            headless: false,
            allowed_origins: Vec::new(),
        }
    }
}

/// `app_data_dir/browser`.
fn browser_root(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("browser");
    Ok(dir)
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(browser_root(app)?.join(BROWSER_CONFIG_FILE))
}

/// Load the browser config. Never fails: a missing/unreadable/invalid file
/// yields defaults (a broken settings file must not brick the agent turn).
/// Invalid `allowedOrigins` entries are dropped with a warning rather than
/// failing the whole load.
pub fn load_config(app: &AppHandle) -> BrowserConfig {
    let path = match config_path(app) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("[browser] 配置目录不可用，使用默认配置: {}", e);
            return BrowserConfig::default();
        }
    };
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("[browser] 读取配置失败({}): {}", path.display(), e);
            }
            return BrowserConfig::default();
        }
    };
    let mut cfg: BrowserConfig = match serde_json::from_str(&raw) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("[browser] 配置解析失败({}): {}", path.display(), e);
            return BrowserConfig::default();
        }
    };
    let mut origins: Vec<String> = Vec::with_capacity(cfg.allowed_origins.len());
    for raw in &cfg.allowed_origins {
        match normalize_origin(raw) {
            Ok(n) => origins.push(n),
            Err(e) => tracing::warn!("[browser] 忽略无效 origin {:?}: {}", raw, e),
        }
    }
    if origins.len() != cfg.allowed_origins.len() {
        origins.sort();
        origins.dedup();
    }
    cfg.allowed_origins = origins;
    cfg
}

/// Normalize + persist the browser config, returning the stored value.
pub fn save_config(app: &AppHandle, cfg: &BrowserConfig) -> Result<BrowserConfig, String> {
    let normalized = normalize_config(cfg.clone())?;
    let path = config_path(app)?;
    let bytes = serde_json::to_vec_pretty(&normalized).map_err(|e| e.to_string())?;
    atomic_write(&path, &bytes).map_err(|e| {
        ierr!(
            "保存浏览器配置失败: {}",
            "Failed to save browser config: {}",
            e
        )
    })?;
    Ok(normalized)
}

/// Trim the executable path and normalize/dedupe/sort the origin allowlist.
/// Returns the index of the offending entry for an invalid origin.
pub fn normalize_config(mut cfg: BrowserConfig) -> Result<BrowserConfig, String> {
    cfg.executable_path = cfg.executable_path.trim().to_string();
    let mut origins = Vec::with_capacity(cfg.allowed_origins.len());
    for (idx, raw) in cfg.allowed_origins.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = normalize_origin(trimmed).map_err(|e| {
            ierr!(
                "allowedOrigins 第 {} 项无效: {}（{}）",
                "allowedOrigins entry {} is invalid: {} ({})",
                idx + 1,
                trimmed,
                e
            )
        })?;
        origins.push(normalized);
    }
    origins.sort();
    origins.dedup();
    cfg.allowed_origins = origins;
    Ok(cfg)
}

/// Normalize a user-supplied origin: `http`/`https` only, no credentials, and
/// path/query/fragment are discarded (users paste full URLs).
pub fn normalize_origin(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ierr!("origin 不能为空", "Origin must not be empty"));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|e| ierr!("origin 解析失败: {}", "Failed to parse origin: {}", e))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ierr!(
            "不支持的协议: {}（仅允许 http/https）",
            "Unsupported scheme: {} (only http/https is allowed)",
            parsed.scheme()
        ));
    }
    if parsed.host_str().is_none() {
        return Err(ierr!("origin 必须包含 host", "Origin must contain a host"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ierr!(
            "origin 不能包含用户名或密码",
            "Origin must not contain a username or password"
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}

/// Filesystem-safe profile key: `global` for project-less chats, otherwise a
/// `p_`-prefixed sanitized project id (so a project literally named `global`
/// cannot collide with the no-project profile).
pub fn profile_key(project_id: Option<&str>) -> String {
    match project_id {
        None => "global".to_string(),
        Some(id) => {
            let sanitized: String = id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .take(64)
                .collect();
            format!("p_{sanitized}")
        }
    }
}

/// Profile directory for a project (pure path resolution — callers create it).
pub fn profile_dir(app: &AppHandle, project_id: Option<&str>) -> Result<PathBuf, String> {
    Ok(browser_root(app)?
        .join("profiles")
        .join(profile_key(project_id)))
}

/// Screenshot directory for a project (pure path resolution — callers create it).
pub fn screenshots_dir(app: &AppHandle, project_id: Option<&str>) -> Result<PathBuf, String> {
    Ok(browser_root(app)?
        .join("screenshots")
        .join(profile_key(project_id)))
}

/// Remove every profile and screenshot directory (config is preserved).
/// Callers must close live sessions first — a running browser holds its profile.
pub fn reset_data(app: &AppHandle) -> Result<(), String> {
    let root = browser_root(app)?;
    for dir in [root.join("profiles"), root.join("screenshots")] {
        remove_dir_all_with_retry(&dir)?;
    }
    Ok(())
}

/// Remove a directory tree, tolerating `NotFound` and retrying the Windows
/// sharing/lock violations (`os error 32/33`) that a just-killed browser still
/// holds briefly.
fn remove_dir_all_with_retry(dir: &std::path::Path) -> Result<(), String> {
    for attempt in 0..5 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                let retryable = cfg!(windows) && matches!(e.raw_os_error(), Some(32) | Some(33));
                if !retryable || attempt == 4 {
                    return Err(ierr!(
                        "删除目录失败({}): {}",
                        "Failed to remove directory ({}): {}",
                        dir.display(),
                        e
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_drops_path_and_query() {
        assert_eq!(
            normalize_origin("https://Example.com/path?q=1").unwrap(),
            "https://example.com"
        );
    }

    #[test]
    fn origin_keeps_explicit_port() {
        assert_eq!(
            normalize_origin("https://example.com:8443/x").unwrap(),
            "https://example.com:8443"
        );
    }

    #[test]
    fn origin_rejects_non_http_and_credentials() {
        assert!(normalize_origin("file:///tmp/x").is_err());
        assert!(normalize_origin("javascript:alert(1)").is_err());
        assert!(normalize_origin("data:text/html,x").is_err());
        assert!(normalize_origin("https://user:pass@example.com").is_err());
        assert!(normalize_origin("").is_err());
    }

    #[test]
    fn missing_fields_deserialize_to_defaults() {
        let cfg: BrowserConfig = serde_json::from_str("{}").expect("empty object parses");
        assert_eq!(cfg, BrowserConfig::default());
        let cfg: BrowserConfig =
            serde_json::from_str(r#"{"enabled":false,"headless":true}"#).expect("partial parses");
        assert!(!cfg.enabled);
        assert!(cfg.headless);
        assert!(cfg.executable_path.is_empty());
        assert!(cfg.allowed_origins.is_empty());
    }

    #[test]
    fn normalize_config_sorts_and_dedupes_origins() {
        let cfg = BrowserConfig {
            allowed_origins: vec![
                "https://b.example/ ".into(),
                "https://a.example".into(),
                "https://a.example/x".into(),
                "   ".into(),
            ],
            executable_path: "  /usr/bin/chrome  ".into(),
            ..Default::default()
        };
        let out = normalize_config(cfg).unwrap();
        assert_eq!(
            out.allowed_origins,
            vec!["https://a.example".to_string(), "https://b.example".into()]
        );
        assert_eq!(out.executable_path, "/usr/bin/chrome");
    }

    #[test]
    fn normalize_config_names_the_bad_index() {
        let cfg = BrowserConfig {
            allowed_origins: vec!["https://ok.example".into(), "file:///etc/passwd".into()],
            ..Default::default()
        };
        let err = normalize_config(cfg).unwrap_err();
        assert!(err.contains('2'), "error names the 1-based index: {err}");
    }

    #[test]
    fn profile_keys_are_filesystem_safe_and_distinct() {
        assert_eq!(profile_key(None), "global");
        assert_eq!(profile_key(Some("global")), "p_global");
        assert_eq!(profile_key(Some("a/b:c")), "p_a_b_c");
        assert_eq!(profile_key(Some(&"x".repeat(200))).len(), 2 + 64);
    }
}
