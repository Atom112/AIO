//! Desktop window enumeration and screenshots (a thin xcap wrapper).
//!
//! Boundary: produces only `UiWindow` (metadata) and PNG file paths; UI semantics
//! live in `backend`. When a single-window capture fails (minimized/occluded/TCC
//! denied), fall back to the monitor at the window center so the model always sees
//! what is actually on screen, never a black frame.

use std::path::{Path, PathBuf};

use xcap::image::imageops;
use xcap::{Monitor, Window};

use super::{Rect, UiWindow};
use crate::ierr;

/// Longest edge of a screenshot (larger is scaled down proportionally to bound
/// vision-model tokens and file size).
const MAX_CAPTURE_EDGE: u32 = 1600;

/// Screenshots kept on disk (oldest deleted by filename order beyond this).
const KEEP_SCREENSHOTS: usize = 20;

/// Enumerate all visible windows (foreground window first, rest in system Z order).
///
/// A property read failing for one window only skips that window; only
/// `Window::all()` failing is an error.
pub(crate) fn list_windows() -> Result<Vec<UiWindow>, String> {
    let windows = Window::all()
        .map_err(|e| ierr!("枚举窗口失败: {}", "Failed to enumerate windows: {}", e))?;
    let mut out: Vec<UiWindow> = Vec::with_capacity(windows.len());
    for window in windows {
        let Ok(id) = window.id() else { continue };
        let Ok(pid) = window.pid() else { continue };
        let app_name = window.app_name().unwrap_or_default();
        let title = window.title().unwrap_or_default();
        if title.is_empty() && app_name.is_empty() {
            continue;
        }
        let (Ok(x), Ok(y), Ok(width), Ok(height)) =
            (window.x(), window.y(), window.width(), window.height())
        else {
            continue;
        };
        out.push(UiWindow {
            id,
            pid,
            app_name,
            title,
            rect: Rect {
                x,
                y,
                width: width as i32,
                height: height as i32,
            },
            minimized: window.is_minimized().unwrap_or(false),
            focused: window.is_focused().unwrap_or(false),
        });
    }
    // Stable partition: foreground window to the front, rest keep the system Z order.
    out.sort_by_key(|w| !w.focused);
    Ok(out)
}

/// One-line screen summary (monitor count + primary size); degrades to "unknown" on failure.
pub(crate) fn screen_header() -> String {
    let monitors = match Monitor::all() {
        Ok(list) => list,
        Err(_) => return ierr!("未知", "unknown"),
    };
    let count = monitors.len();
    let primary = monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .or_else(|| monitors.first());
    match primary {
        Some(monitor) => match (monitor.width(), monitor.height()) {
            (Ok(w), Ok(h)) => ierr!(
                "{}x{} (主屏), 显示器 {} 台",
                "{}x{} (primary), {} displays",
                w,
                h,
                count
            ),
            _ => ierr!("显示器 {} 台", "{} displays", count),
        },
        None => ierr!("未知", "unknown"),
    }
}

/// Capture a window (falls back to the monitor at its center when missing/failing),
/// scale, write to disk, and prune old files.
pub(crate) fn capture_png(window: &UiWindow, dir: &Path) -> Result<PathBuf, String> {
    let image = match capture_window(window) {
        Some(image) => image,
        None => capture_monitor(window)?,
    };
    let image = downscale(image);
    std::fs::create_dir_all(dir).map_err(|e| {
        ierr!(
            "创建截图目录失败: {}",
            "Failed to create screenshot directory: {}",
            e
        )
    })?;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("{millis}.png"));
    image
        .save(&path)
        .map_err(|e| ierr!("保存截图失败: {}", "Failed to save screenshot: {}", e))?;
    prune_screenshots(dir, KEEP_SCREENSHOTS);
    Ok(path)
}

/// Look the window up by id in the latest window list and capture it; `None` when
/// the window is not capturable (left to the monitor fallback).
fn capture_window(window: &UiWindow) -> Option<xcap::image::RgbaImage> {
    let windows = Window::all().ok()?;
    let target = windows
        .into_iter()
        .find(|w| w.id().ok() == Some(window.id))?;
    target.capture_image().ok()
}

/// Monitor fallback: the monitor holding the window center first, then the
/// primary, then any.
fn capture_monitor(window: &UiWindow) -> Result<xcap::image::RgbaImage, String> {
    let (cx, cy) = (
        window.rect.x + window.rect.width / 2,
        window.rect.y + window.rect.height / 2,
    );
    if let Ok(monitor) = Monitor::from_point(cx, cy) {
        if let Ok(image) = monitor.capture_image() {
            return Ok(image);
        }
    }
    let monitors = Monitor::all().map_err(|e| {
        ierr!(
            "截屏失败: {}（如为权限问题，请在 系统设置 → 隐私与安全性 → 屏幕录制 中允许 AIO）",
            "Screenshot failed: {} (if this is a permission issue, allow AIO in System Settings → Privacy & Security → Screen Recording)",
            e
        )
    })?;
    let fallback = monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())
        .ok_or_else(|| ierr!("没有可用的显示器", "No display available"))?;
    fallback.capture_image().map_err(|e| {
        ierr!(
            "截屏失败: {}（如为权限问题，请在 系统设置 → 隐私与安全性 → 屏幕录制 中允许 AIO）",
            "Screenshot failed: {} (if this is a permission issue, allow AIO in System Settings → Privacy & Security → Screen Recording)",
            e
        )
    })
}

/// Scale screenshots over `MAX_CAPTURE_EDGE` proportionally (fast thumbnail-quality resample).
fn downscale(image: xcap::image::RgbaImage) -> xcap::image::RgbaImage {
    let (width, height) = (image.width(), image.height());
    if width <= MAX_CAPTURE_EDGE && height <= MAX_CAPTURE_EDGE {
        return image;
    }
    let scale = MAX_CAPTURE_EDGE as f32 / width.max(height) as f32;
    let target_w = ((width as f32 * scale).round() as u32).max(1);
    let target_h = ((height as f32 * scale).round() as u32).max(1);
    imageops::thumbnail(&image, target_w, target_h)
}

/// Keep only the newest `keep` PNGs (filenames sort by timestamp); errors ignored.
pub(crate) fn prune_screenshots(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("png"))
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort();
    let remove_count = files.len() - keep;
    for path in files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_keeps_newest() {
        let dir = std::env::temp_dir().join(format!("aio-computer-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..25u32 {
            std::fs::write(dir.join(format!("{i:013}.png")), b"x").unwrap();
        }
        // Non-PNG files are unaffected
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        prune_screenshots(&dir, 20);
        let mut remaining: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".png"))
            .collect();
        remaining.sort();
        assert_eq!(remaining.len(), 20);
        assert!(remaining.contains(&"0000000000005.png".to_string()));
        assert!(!remaining.contains(&"0000000000004.png".to_string()));
        assert!(dir.join("note.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
