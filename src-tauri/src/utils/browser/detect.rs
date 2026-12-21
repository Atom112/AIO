//! Browser executable detection (Chrome / Edge / Chromium).
//!
//! Policy: the browser is **user-installed by convention** — this module never
//! downloads one. The browser is always auto-detected in a fixed order (Edge
//! before Chrome on Windows so a stock Windows box works without installing
//! anything).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::utils::exec_resolve::HiddenConsole;

/// A detected browser binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserInstall {
    /// Absolute path of the executable.
    pub path: PathBuf,
    /// First line of `<path> --version` when it could be read.
    pub version: Option<String>,
}

/// Resolve the browser to launch via auto-detection.
///
/// `None` means no browser was found at all.
pub fn detect_browser() -> Option<BrowserInstall> {
    for candidate in candidates() {
        if candidate.is_file() {
            let version = version_of(&candidate);
            return Some(BrowserInstall {
                path: candidate,
                version,
            });
        }
    }
    None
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
