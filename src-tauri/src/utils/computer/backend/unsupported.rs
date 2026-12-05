//! Fallback backend for non-desktop platforms: report unsupported, never fake success.
//!
//! Computer control needs Windows UIA / macOS AXUIElement / Linux AT-SPI2; other
//! platforms (mobile etc.) have neither a tree nor reliable input injection, so
//! tool calls fail directly with a clear reason.

use super::TreeNode;
use crate::ierr;
use crate::utils::computer::{RefTarget, UiWindow};

/// The shared "unsupported on this platform" error.
fn unsupported() -> String {
    ierr!(
        "当前平台不支持电脑控制（仅支持 Windows / macOS / Linux）",
        "Computer control is not supported on this platform (Windows / macOS / Linux only)"
    )
}

/// Snapshot: unsupported.
pub(crate) async fn window_tree(
    _window: &UiWindow,
    _max_nodes: usize,
) -> Result<Vec<TreeNode>, String> {
    Err(unsupported())
}

/// Focus window: unsupported.
pub(crate) async fn focus_window(_window: &UiWindow) -> Result<(), String> {
    Err(unsupported())
}

/// Native activation: unsupported (the physical-input fallback is unavailable too).
pub(crate) async fn press(_target: &RefTarget) -> Result<bool, String> {
    Err(unsupported())
}

/// Focus element: unsupported.
pub(crate) async fn focus_element(_target: &RefTarget) -> Result<(), String> {
    Err(unsupported())
}

/// Text insertion: unsupported.
pub(crate) async fn insert_text(_target: &RefTarget, _text: &str) -> Result<bool, String> {
    Err(unsupported())
}
