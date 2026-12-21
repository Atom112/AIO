//! Browser-control settings commands (config, detection, test launch, data reset).
//!
//! The runtime lives in `utils::browser`; these commands are thin wrappers that
//! keep blocking work (file I/O, process spawn) off the async worker threads.

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::core::browser::{self, BrowserConfig};
use crate::ierr;
use crate::utils::browser::{detect, BrowserManager};

/// Detected browser binary (Settings display).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserInstallInfo {
    /// Whether a browser was found
    pub found: bool,
    /// Absolute executable path
    pub path: Option<String>,
    /// Version banner (first line of `--version`)
    pub version: Option<String>,
}

/// Result of a test launch.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTestResult {
    /// CDP product string reported by the launched browser
    pub version: String,
    /// Executable that was launched
    pub path: String,
}

/// Load the browser settings (`browser/config.json`); defaults when absent.
#[tauri::command(async)]
pub async fn load_browser_config(app: AppHandle) -> Result<BrowserConfig, String> {
    tokio::task::spawn_blocking(move || browser::load_config(&app))
        .await
        .map_err(|e| e.to_string())
}

/// Validate + persist the browser settings, returning the normalized value.
///
/// # Parameters
/// - `config`: the full settings object; invalid `allowedOrigins` entries are an
///   error naming their position (the UI shows it next to the field)
#[tauri::command(async)]
pub async fn save_browser_config(
    app: AppHandle,
    config: BrowserConfig,
) -> Result<BrowserConfig, String> {
    tokio::task::spawn_blocking(move || browser::save_config(&app, &config))
        .await
        .map_err(|e| e.to_string())?
}

/// Detect the auto-selected browser (Chrome/Edge/Chromium); `{ found: false }`
/// when none is installed.
#[tauri::command(async)]
pub async fn detect_browser() -> Result<BrowserInstallInfo, String> {
    tokio::task::spawn_blocking(|| match detect::detect_browser() {
        Some(install) => BrowserInstallInfo {
            found: true,
            path: Some(install.path.to_string_lossy().into_owned()),
            version: install.version,
        },
        None => BrowserInstallInfo {
            found: false,
            path: None,
            version: None,
        },
    })
    .await
    .map_err(|e| e.to_string())
}

/// Launch the auto-detected browser headless against a temp profile, report its
/// version, and remove the temp profile. This is the Settings "Test" action.
#[tauri::command(async)]
pub async fn test_browser() -> Result<BrowserTestResult, String> {
    let temp = std::env::temp_dir().join(format!("aio-browser-test-{}", uuid::Uuid::new_v4()));
    let launched = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        crate::utils::browser::test_launch(temp.clone()),
    )
    .await
    .unwrap_or_else(|_| {
        Err(ierr!(
            "浏览器测试启动超时（30s）",
            "The browser test launch timed out (30s)"
        ))
    });
    let _ = std::fs::remove_dir_all(&temp);
    let version = launched?;
    // Report the executable that the test actually resolved.
    let detected = tokio::task::spawn_blocking(detect::detect_browser)
        .await
        .map_err(|e| e.to_string())?;
    let path = detected
        .map(|install| install.path.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(BrowserTestResult { version, path })
}

/// Close every browser session and delete all profiles/screenshots.
///
/// The settings file is preserved: only signed-in data goes away.
#[tauri::command(async)]
pub async fn reset_browser_profiles(app: AppHandle) -> Result<(), String> {
    app.state::<BrowserManager>().shutdown_all();
    // Give the just-killed processes a moment to release their profile locks
    // before the directory removal starts retrying.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    tokio::task::spawn_blocking(move || browser::reset_data(&app))
        .await
        .map_err(|e| e.to_string())?
}
