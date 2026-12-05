//! Windows accessibility backend (UI Automation).
//!
//! COM threading constraint: `UIAutomation`/`UIElement` are COM interface pointers that are
//! **created and consumed on the same thread only** — each entry point creates one fresh inside
//! its `spawn_blocking` and discards it; never pass them between threads. `UIAutomation::new()`
//! initializes MTA; if the thread was already initialized (`RPC_E_CHANGED_MODE`), fall back to
//! `new_direct()` to reuse the existing apartment.
//!
//! Elevated windows: input injected by a non-elevated process into an elevated window is
//! silently dropped by UIPI (success is reported but nothing happens). No detection here —
//! detection is unreliable and the outcome wouldn't change behavior; run AIO elevated if needed.
//!
//! Coordinate space: UIA's BoundingRectangle and xcap/enigo are all in **screen physical
//! pixels** (observed: UIA window rects match xcap window rects in a per-monitor-v2 aware
//! process). This assumes the process itself is DPI aware — tao/AIO's main process sets that;
//! test processes without a manifest get system-virtualized logical coordinates (~1/1.5),
//! which is a missing-manifest issue, not a coordinate-space bug.

use uiautomation::core::UIAutomation;
use uiautomation::patterns::{UIInvokePattern, UIValuePattern, UIWindowPattern};
use uiautomation::types::{Handle, Point, WindowVisualState};
use uiautomation::UIElement;

use super::{cap, normalize_role, TreeNode, MAX_DEPTH, REF_SCAN_CAP};
use crate::ierr;
use crate::utils::computer::{stale_ref_error, Rect, RefIdent, RefTarget, UiNode, UiWindow};

/// Create a UIA client (once per blocking call).
fn automation() -> Result<UIAutomation, String> {
    UIAutomation::new()
        .or_else(|_| UIAutomation::new_direct())
        .map_err(|e| {
            ierr!(
                "初始化 UI Automation 失败（请重启 AIO 后重试）: {}",
                "Failed to initialize UI Automation (restart AIO and retry): {}",
                e
            )
        })
}

/// UIA rect → unified rect.
fn rect_of(element: &UIElement) -> Option<Rect> {
    let rect = element.get_bounding_rectangle().ok()?;
    Some(Rect {
        x: rect.get_left(),
        y: rect.get_top(),
        width: rect.get_right() - rect.get_left(),
        height: rect.get_bottom() - rect.get_top(),
    })
}

/// Locate the window root element: by HWND first, then by process ID + title in the control view.
fn window_element(automation: &UIAutomation, window: &UiWindow) -> Result<UIElement, String> {
    if let Ok(element) = automation.element_from_handle(Handle::from(window.id as isize)) {
        return Ok(element);
    }
    let walker = automation
        .get_control_view_walker()
        .map_err(|e| e.to_string())?;
    let root = automation.get_root_element().map_err(|e| e.to_string())?;
    let mut stack: Vec<UIElement> = vec![root];
    let mut visited = 0usize;
    while let Some(element) = stack.pop() {
        visited += 1;
        if visited > REF_SCAN_CAP {
            break;
        }
        let pid_matches = element.get_process_id().ok() == Some(window.pid);
        if pid_matches {
            let name = element.get_name().unwrap_or_default();
            if name == window.title || (!window.title.is_empty() && name.contains(&window.title)) {
                return Ok(element);
            }
        }
        if let Some(children) = walker.get_children(&element) {
            stack.extend(children);
        }
    }
    Err(ierr!(
        "没有找到窗口 \"{}\" 的无障碍根元素（窗口可能已关闭）",
        "No accessibility root found for window \"{}\" (it may have closed)",
        window.title
    ))
}

/// Collect one element's node data (per-property fault tolerance: a single failed getter doesn't ruin the whole tree).
fn node_of(element: &UIElement, depth: usize) -> UiNode {
    let role = element
        .get_control_type()
        .map(|kind| normalize_role(&format!("{kind:?}")))
        .unwrap_or_else(|_| "unknown".to_string());
    let name = cap(&element.get_name().unwrap_or_default(), 200);
    let ident = element
        .get_automation_id()
        .ok()
        .filter(|value| !value.is_empty());
    let value = element
        .get_pattern::<UIValuePattern>()
        .ok()
        .and_then(|pattern| pattern.get_value().ok())
        .filter(|text| !text.is_empty());
    UiNode {
        depth,
        role,
        name,
        value,
        ident,
        rect: rect_of(element).unwrap_or(super::EMPTY_RECT),
        enabled: element.is_enabled().unwrap_or(true),
    }
}

/// Walk the target window's accessibility tree (pre-order, dual caps on depth and node count).
fn window_tree_blocking(window: &UiWindow, max_nodes: usize) -> Result<Vec<TreeNode>, String> {
    let automation = automation()?;
    let root = window_element(&automation, window)?;
    let walker = automation
        .get_control_view_walker()
        .map_err(|e| e.to_string())?;
    let mut out: Vec<TreeNode> = Vec::with_capacity(max_nodes.min(256));
    let mut stack: Vec<(UIElement, usize)> = vec![(root, 0)];
    while let Some((element, depth)) = stack.pop() {
        if out.len() >= max_nodes {
            break;
        }
        // Skip offscreen subtrees entirely: neither visible nor clickable
        if depth > 0 && element.is_offscreen().unwrap_or(false) {
            continue;
        }
        let runtime_id = element.get_runtime_id().unwrap_or_default();
        out.push(TreeNode {
            node: node_of(&element, depth),
            ident: RefIdent::Windows { runtime_id },
        });
        if depth >= MAX_DEPTH {
            continue;
        }
        if let Some(children) = walker.get_children(&element) {
            // The stack is LIFO; push in reverse to keep visual order
            for child in children.into_iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    Ok(out)
}

/// Walk the target window's accessibility tree (async entry point).
pub(crate) async fn window_tree(
    window: &UiWindow,
    max_nodes: usize,
) -> Result<Vec<TreeNode>, String> {
    let window = window.clone();
    tokio::task::spawn_blocking(move || window_tree_blocking(&window, max_nodes))
        .await
        .map_err(|e| e.to_string())?
}

/// Focus the window (restore first when minimized).
pub(crate) async fn focus_window(window: &UiWindow) -> Result<(), String> {
    let window = window.clone();
    tokio::task::spawn_blocking(move || {
        let automation = automation()?;
        let element = window_element(&automation, &window)?;
        if let Ok(pattern) = element.get_pattern::<UIWindowPattern>() {
            // A failed restore doesn't block focusing (some windows lack the WindowPattern)
            let _ = pattern.set_window_visual_state(WindowVisualState::Normal);
        }
        element
            .set_focus()
            .map_err(|e| ierr!("聚焦窗口失败: {}", "Failed to focus the window: {}", e))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Re-locate an element: runtime id first (stable across processes), then by point, finally by ident+role+name.
fn resolve_element(automation: &UIAutomation, target: &RefTarget) -> Result<UIElement, String> {
    let RefIdent::Windows { runtime_id } = &target.ident else {
        return Err(stale_ref_error(&target.ref_label));
    };
    let same = |element: &UIElement| {
        element.get_runtime_id().ok().as_deref() == Some(runtime_id.as_slice())
    };

    let (cx, cy) = target.rect.center();
    if let Ok(element) = automation.element_from_point(Point::new(cx, cy)) {
        if same(&element) {
            return Ok(element);
        }
    }

    let root = window_element(automation, &target.window)?;
    let walker = automation
        .get_control_view_walker()
        .map_err(|e| e.to_string())?;
    let mut stack: Vec<UIElement> = vec![root];
    let mut visited = 0usize;
    let mut fallback: Option<UIElement> = None;
    while let Some(element) = stack.pop() {
        visited += 1;
        if visited > REF_SCAN_CAP {
            break;
        }
        if same(&element) {
            return Ok(element);
        }
        if fallback.is_none() {
            // Name + role is the fallback matching key; fall back to automation ID
            // when the name is empty (automation ID is empty in some frameworks,
            // so it's not required).
            let role_matches = element
                .get_control_type()
                .map(|kind| normalize_role(&format!("{kind:?}")) == target.role)
                .unwrap_or(false);
            let name = element.get_name().unwrap_or_default();
            let ident_matches = target.ident_hint.as_deref().is_some_and(|hint| {
                element
                    .get_automation_id()
                    .map(|actual| actual == hint)
                    .unwrap_or(false)
            });
            if role_matches && (name == target.name || (target.name.is_empty() && ident_matches)) {
                fallback = Some(element.clone());
            }
        }
        if let Some(children) = walker.get_children(&element) {
            stack.extend(children);
        }
    }
    fallback.ok_or_else(|| stale_ref_error(&target.ref_label))
}

/// Native activation (Invoke pattern); returns `Ok(false)` when absent so the caller can click physically.
pub(crate) async fn press(target: &RefTarget) -> Result<bool, String> {
    let target = target.clone();
    tokio::task::spawn_blocking(move || {
        let automation = automation()?;
        let element = resolve_element(&automation, &target)?;
        match element.get_pattern::<UIInvokePattern>() {
            Ok(pattern) => Ok(pattern.invoke().is_ok()),
            Err(_) => Ok(false),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Focus the element (`set_focus`).
pub(crate) async fn focus_element(target: &RefTarget) -> Result<(), String> {
    let target = target.clone();
    tokio::task::spawn_blocking(move || {
        let automation = automation()?;
        let element = resolve_element(&automation, &target)?;
        element
            .set_focus()
            .map_err(|e| ierr!("聚焦元素失败: {}", "Failed to focus the element: {}", e))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Accessibility text insertion: focus the element, then paste via the clipboard (`Ctrl+V`);
/// the previous clipboard content is snapshotted and restored on a best-effort basis.
///
/// Why not `ValuePattern::SetValue`: it **replaces the whole value** and wipes existing field
/// content; pasting is insert-semantics and IME-independent (physical typing gets rewritten by
/// an active CJK IME — observed to swallow the whole text). Returns `Ok(false)` when the element
/// doesn't accept pasting or the clipboard is unavailable; the caller falls back to physical typing.
pub(crate) async fn insert_text(target: &RefTarget, text: &str) -> Result<bool, String> {
    let target = target.clone();
    let text = text.to_string();
    tokio::task::spawn_blocking(move || {
        let automation = automation()?;
        let element = resolve_element(&automation, &target)?;
        Ok(element.send_text_by_clipboard(&text).is_ok())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_normalization_strips_case() {
        assert_eq!(normalize_role("Button"), "button");
        assert_eq!(normalize_role("ListItem"), "listitem");
        assert_eq!(normalize_role("  "), "unknown");
    }
}
