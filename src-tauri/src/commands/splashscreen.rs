//! Splash-screen lifecycle command.
//!
//! The app starts with a small always-on-top splash window while the main
//! window is created hidden; the main UI calls `close_splashscreen` once its
//! layout is fully initialized (see public/splashscreen.html for the failsafe
//! timer that covers a hung webview).

use tauri::Manager;

/// Close the splash window and reveal the main window.
///
/// Called by the frontend when the main UI is fully loaded (Layout mount
/// complete); idempotent — a missing splash or main window is not an error
/// (the failsafe timer in splashscreen.html can race with this call).
#[tauri::command]
pub fn close_splashscreen(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        // Order matters on Windows: the main window is created with
        // visible(false), and unminimize() alone maps to SW_RESTORE which
        // leaves a never-shown window minimized. Show first (SW_SHOW), then
        // restore only if it actually is minimized, then focus.
        main.show().map_err(|e| e.to_string())?;
        let _ = main.unminimize();
        main.set_focus().map_err(|e| e.to_string())?;
    }
    if let Some(splash) = app.get_webview_window("splashscreen") {
        // Closing (not hiding) frees the webview; nothing references it again.
        splash.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}
