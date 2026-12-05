//! System tray (multi-platform close-to-tray support).
//!
//! Responsibilities:
//! - own the single tray instance (created lazily; only while close-to-tray is active);
//! - provide the tray menu (show main window / quit AIO);
//! - show/restore the main window from a tray click or menu action;
//! - centralize the close-button decision ("exit" vs "tray") for the window close handler in `lib.rs`.
//!
//! Platform notes:
//! - Windows/macOS: full support. `show_menu_on_left_click(false)` keeps the left
//!   click for "show window"; the menu opens on right click.
//! - Linux (WebKitGTK): tray-icon needs a StatusNotifier host; `show_menu_on_left_click`
//!   is unsupported (no-op). We register a right-click menu the host may render,
//!   and treat ANY tray click as "show window" (the pragmatic fallback), so the
//!   feature degrades to a plain "click to restore" behavior there.
//! - The tray icon reuses the bundled default window icon (same as the taskbar).

use crate::core::models::AppConfig;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Window};

/// Tray id (fixed; enables lookup/removal by id on config switch).
const TRAY_ID: &str = "aio-main";

/// Menu item id: show the main window.
const MENU_SHOW: &str = "aio-tray-show";
/// Menu item id: quit the app.
const MENU_QUIT: &str = "aio-tray-quit";

/// Whether the configured close behavior is "hide to tray".
pub fn is_close_to_tray(cfg: &AppConfig) -> bool {
    cfg.close_behavior == "tray"
}

/// Show and focus the main window (from a tray click or the tray menu).
///
/// Restores a minimized window and brings it to the front on every platform;
/// called from tray event callbacks, so failures are logged, not propagated.
pub fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    } else {
        tracing::warn!("[tray] main window not found; cannot show");
    }
}

/// Create (or recreate) the tray for close-to-tray mode.
///
/// Re-creating on every call is intentional: menu labels are locale-dependent
/// and the tray text must follow the current language, so the whole tray is
/// rebuilt from scratch rather than patched in place.
pub fn enable_tray(app: &AppHandle) {
    disable_tray(app); // idempotent; clears a previous instance first

    let show_item = MenuItem::with_id(app, MENU_SHOW, tray_label_show(), true, None::<&str>);
    let quit_item = MenuItem::with_id(app, MENU_QUIT, tray_label_quit(), true, None::<&str>);
    let (show_item, quit_item) = match (show_item, quit_item) {
        (Ok(s), Ok(q)) => (s, q),
        (Err(e), _) | (_, Err(e)) => {
            tracing::warn!("[tray] failed to build menu items: {e}");
            return;
        }
    };
    let menu = Menu::with_items(app, &[&show_item, &quit_item]);
    let menu = match menu {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!("[tray] failed to build menu: {e}");
            return;
        }
    };

    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("AIO")
        .menu(&menu)
        // Left click = show window (not the menu); right click opens the menu.
        // Unsupported on Linux — see the on_tray_icon_event fallback below.
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_SHOW => show_main_window(app),
            MENU_QUIT => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    // Same icon as the taskbar (bundled default window icon).
    let builder = match app.default_window_icon() {
        Some(icon) => builder.icon(icon.clone()),
        None => builder,
    };

    if let Err(e) = builder.build(app) {
        tracing::warn!("[tray] failed to create tray icon: {e}");
    }
}

/// Remove the tray (when close-to-tray is switched off).
pub fn disable_tray(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ID);
}

/// Re-apply the tray state after a config save/load (idempotent).
pub fn sync_tray_with_config(app: &AppHandle, cfg: &AppConfig) {
    if is_close_to_tray(cfg) {
        enable_tray(app);
    } else {
        disable_tray(app);
    }
}

/// Quit the whole app (tray menu "Quit AIO").
///
/// Exits via `app.exit(0)`: the `Destroyed` window-event cleanup in `lib.rs`
/// still runs (engine children, streams, MCP, harness), then the process ends.
fn quit_app(app: &AppHandle) {
    app.exit(0);
}

/// Locale-dependent menu label: show main window.
fn tray_label_show() -> String {
    crate::core::i18n::pick("显示主页面", "Show main window")
}

/// Locale-dependent menu label: quit.
fn tray_label_quit() -> String {
    crate::core::i18n::pick("关闭 AIO", "Quit AIO")
}

/// Window-close decision used by the `CloseRequested` handler in `lib.rs`.
///
/// "tray": prevent the default close, hide the window instead; the tray stays.
/// "exit": let the close proceed (app exits, `Destroyed` cleanup runs).
/// Returns true when the close was intercepted (window hidden to tray).
pub fn intercept_close(app: &AppHandle, window: &Window, cfg: &AppConfig) -> bool {
    if !is_close_to_tray(cfg) {
        return false;
    }
    // The tray must exist before we hide the window, or the user loses the
    // only way back in. sync_tray_with_config normally created it already;
    // this is the safety net (e.g. SNI host not yet ready at startup).
    sync_tray_with_config(app, cfg);
    let _ = window.hide();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_to_tray_flag_follows_config() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.close_behavior, "exit");
        assert!(!is_close_to_tray(&cfg));
        cfg.close_behavior = "tray".into();
        assert!(is_close_to_tray(&cfg));
        // Hand-edited junk never enables the tray path
        cfg.close_behavior = "junk".into();
        assert!(!is_close_to_tray(&cfg));
    }
}
