//! Browser executable detection (Chrome / Edge / Chromium).
//!
//! Policy: the browser is **user-installed by convention** — this module never
//! downloads one. An explicit configured path is authoritative (no silent
//! fallback to auto-detection, so a typo surfaces in Settings instead of
//! launching a different browser).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::core::browser::BrowserConfig;
use crate::ierr;
use crate::utils::exec_resolve::HiddenConsole;

/// A detected browser binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserInstall {
    /// Absolute path of the executable.
    pub path: PathBuf,
    /// First line of `<path> --version` when it could be read.
    pub version: Option<String>,
}

/// Resolve the browser to launch.
///
/// - Non-empty `cfg.executable_path`: must be an existing file; a missing path
///   is an error naming it (never a silent auto-detect fallback).
/// - Otherwise auto-detect in a fixed order (Edge before Chrome on Windows so a
///   stock Windows box works without installing anything).
///
/// `Ok(None)` means no browser was found at all.
pub fn detect_browser(cfg: &BrowserConfig) -> Result<Option<BrowserInstall>, String> {
    let explicit = cfg.executable_path.trim();
    if !explicit.is_empty() {
        let path = PathBuf::from(explicit);
        if !path.is_file() {
            return Err(ierr!(
                "配置的浏览器路径不存在: {}",
                "The configured browser path does not exist: {}",
                explicit
            ));
        }
        let version = version_of(&path);
        return Ok(Some(BrowserInstall { path, version }));
    }
    for candidate in candidates() {
        if candidate.is_file() {
            let version = version_of(&candidate);
            return Ok(Some(BrowserInstall {
                path: candidate,
                version,
            }));
        }
    }
    Ok(None)
}

/// Candidate paths in detection order (platform-specific).
fn candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        let env_dir = |key: &str| std::env::var_os(key).map(PathBuf::from);
        for (key, rest) in [
            ("ProgramFiles", "Microsoft\\Edge\\Application\\msedge.exe"),
            (
                "ProgramFiles(x86)",
                "Microsoft\\Edge\\Application\\msedge.exe",
            ),
            ("ProgramFiles", "Google\\Chrome\\Application\\chrome.exe"),
            (
                "ProgramFiles(x86)",
                "Google\\Chrome\\Application\\chrome.exe",
            ),
            ("LOCALAPPDATA", "Google\\Chrome\\Application\\chrome.exe"),
            ("LOCALAPPDATA", "Chromium\\Application\\chromium.exe"),
        ] {
            if let Some(base) = env_dir(key) {
                out.push(base.join(rest));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for path in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ] {
            out.push(PathBuf::from(path));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
        ] {
            if let Some(path) = crate::utils::exec_resolve::resolve_executable(name) {
                out.push(path);
            }
        }
    }
    out
}

/// Read `<path> --version` (first non-empty line). Best effort: any failure
/// yields `None` and never fails detection.
pub fn version_of(path: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .hidden_console();
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Whatever the child wrote before exiting/timing out is enough for a banner.
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut text);
    }
    if text.trim().is_empty() {
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut text);
        }
    }
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_missing_path_is_an_error() {
        let cfg = BrowserConfig {
            executable_path: if cfg!(windows) {
                r"C:\definitely\not\here\chrome.exe".into()
            } else {
                "/definitely/not/here/chrome".into()
            },
            ..Default::default()
        };
        let err = detect_browser(&cfg).expect_err("explicit missing path must error");
        assert!(err.contains("chrome"), "error names the path: {err}");
    }
}
