//! Platform accessibility backend interface (UIA / AXUIElement / AT-SPI2).
//!
//! Free functions instead of a `dyn` trait: the Linux backend must be async (zbus),
//! while Windows/macOS must run COM/AX calls on the blocking pool — forcing both shapes
//! into one trait would just add a wrapper at every call site.
//!
//! Contract:
//! - `window_tree`: returns the target window's accessibility subtree (including the
//!   window root node, `depth` starting at 0), in absolute screen physical pixels,
//!   depth capped at 12 and node count capped by the caller;
//! - `press` / `insert_text` returning `Ok(false)` means "this element has no matching
//!   native interface" and the caller falls back to physical input — not an error;
//! - `focus_window` / `focus_element`: best-effort focusing (never resizes or reorders windows);
//! - when an element has disappeared, return the shared stale-ref message to steer the
//!   model back to a fresh snapshot.

use super::{Rect, RefIdent, UiNode};
use crate::utils::computer::truncate_chars;

/// Depth cap for the element tree (deeper levels add no locating value and inflate traversal cost).
pub(crate) const MAX_DEPTH: usize = 12;

/// Max nodes scanned when re-locating an element.
pub(crate) const REF_SCAN_CAP: usize = 5_000;

/// A tree node = display data + platform-native identity.
pub(crate) struct TreeNode {
    /// Snapshot text line data
    pub(crate) node: UiNode,
    /// Platform-native identity (for ref re-location)
    pub(crate) ident: RefIdent,
}

/// Normalize role names: lowercase + strip the macOS `AX` prefix.
pub(crate) fn normalize_role(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let stripped = lower.strip_prefix("ax").unwrap_or(&lower);
    if stripped.is_empty() {
        "unknown".to_string()
    } else {
        stripped.to_string()
    }
}

/// Unified name/value truncation (backends don't do final layout; this only keeps overlong text out of the snapshot).
pub(crate) fn cap(text: &str, max: usize) -> String {
    truncate_chars(text, max)
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

/// Fallback for platforms other than the big three (mobile etc.): report unsupported explicitly, never fake success.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod unsupported;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(crate) use unsupported::*;

/// Empty rect (placeholder when an interface is missing; shows as `rect=0,0,0,0` in the snapshot).
pub(crate) const EMPTY_RECT: Rect = Rect {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
};
