//! macOS accessibility backend (AXUIElement).
//!
//! Permissions: reading other apps' accessibility trees requires the "Accessibility"
//! grant. Without it every `AX*` call returns `kAXErrorAPIDisabled` — there is no
//! partial-availability state — so each entry point first runs
//! `AXIsProcessTrustedWithOptions({prompt:true})` and, when untrusted, points to the
//! System Settings path. Screen recording is a separate grant (for screenshots, see
//! `capture`).
//!
//! Threading: `AXUIElement` is a CFType handle (Send+Sync) and cross-process property
//! reads are synchronous IPC, so the whole tree walk runs on the blocking pool — never
//! on an async worker.

use axuielement::ax_action::{AX_PRESS_ACTION, AX_RAISE_ACTION};
use axuielement::ax_attribute::attributes as attrs;
use axuielement::{is_process_trusted_with_prompt, AXUIElement};

use super::{cap, normalize_role, TreeNode, MAX_DEPTH, REF_SCAN_CAP};
use crate::ierr;
use crate::utils::computer::{stale_ref_error, Rect, RefIdent, RefTarget, UiNode, UiWindow};

/// Per-property-read IPC timeout (seconds) — keeps one unresponsive app from hanging the whole snapshot.
const AX_TIMEOUT_SECS: f32 = 1.5;

/// Coordinate tolerance for fallback matching (small positional drift still counts as the same element).
const MATCH_TOLERANCE: i32 = 40;

/// Accessibility-permission gate.
fn ensure_trusted() -> Result<(), String> {
    if is_process_trusted_with_prompt() {
        return Ok(());
    }
    Err(ierr!(
        "需要辅助功能权限：系统设置 → 隐私与安全性 → 辅助功能，允许 AIO 后重试",
        "Accessibility permission required: System Settings → Privacy & Security → Accessibility, allow AIO and retry"
    ))
}

/// App root element (with timeout).
fn app_root(window: &UiWindow) -> Result<AXUIElement, String> {
    let element = AXUIElement::from_pid(window.pid as i32).ok_or_else(|| {
        ierr!(
            "无法连接到应用进程 {}（窗口可能已关闭）",
            "Cannot attach to application process {} (the window may have closed)",
            window.pid
        )
    })?;
    let _ = element.set_timeout(AX_TIMEOUT_SECS);
    Ok(element)
}

/// Target window element: find by title in `AXWindows` first, then fall back to the focused window, finally to the app root.
fn window_root(app: &AXUIElement, window: &UiWindow) -> AXUIElement {
    if let Ok(windows) = app.element_array_attribute(attrs::AX_WINDOWS_ATTRIBUTE) {
        for candidate in windows {
            let title = candidate
                .string_attribute(attrs::AX_TITLE_ATTRIBUTE)
                .ok()
                .flatten();
            if title.as_deref() == Some(window.title.as_str()) {
                return candidate;
            }
        }
    }
    if let Ok(Some(focused)) = app.element_attribute(attrs::AX_FOCUSED_WINDOW_ATTRIBUTE) {
        return focused;
    }
    app.clone()
}

/// Element rect (position + size, rounded to whole pixels).
fn rect_of(element: &AXUIElement) -> Option<Rect> {
    let position = element
        .point_attribute(attrs::AX_POSITION_ATTRIBUTE)
        .ok()??;
    let size = element.size_attribute(attrs::AX_SIZE_ATTRIBUTE).ok()??;
    Some(Rect {
        x: position.x.round() as i32,
        y: position.y.round() as i32,
        width: size.width.round() as i32,
        height: size.height.round() as i32,
    })
}

/// Collect one element's node data (per-property fault tolerance).
fn node_of(element: &AXUIElement, depth: usize) -> UiNode {
    let role = element
        .string_attribute(attrs::AX_ROLE_ATTRIBUTE)
        .ok()
        .flatten()
        .map(|raw| normalize_role(&raw))
        .unwrap_or_else(|| "unknown".to_string());
    let name = element
        .string_attribute(attrs::AX_TITLE_ATTRIBUTE)
        .ok()
        .flatten()
        .or_else(|| {
            element
                .string_attribute(attrs::AX_DESCRIPTION_ATTRIBUTE)
                .ok()
                .flatten()
        })
        .unwrap_or_default();
    let value = element
        .string_attribute(attrs::AX_VALUE_ATTRIBUTE)
        .ok()
        .flatten()
        .filter(|text| !text.is_empty());
    let ident = element
        .string_attribute(attrs::AX_IDENTIFIER_ATTRIBUTE)
        .ok()
        .flatten()
        .filter(|text| !text.is_empty());
    UiNode {
        depth,
        role,
        name: cap(&name, 200),
        value,
        ident,
        rect: rect_of(element).unwrap_or(super::EMPTY_RECT),
        enabled: element
            .bool_attribute(attrs::AX_ENABLED_ATTRIBUTE)
            .ok()
            .flatten()
            .unwrap_or(true),
    }
}

/// Whether hidden (`AXHidden`).
fn is_hidden(element: &AXUIElement) -> bool {
    element
        .bool_attribute(attrs::AX_HIDDEN_ATTRIBUTE)
        .ok()
        .flatten()
        == Some(true)
}

/// Walk the window tree (pre-order, dual caps on depth/max_nodes; hidden subtrees skipped entirely).
fn collect_tree(root: &AXUIElement, max_nodes: usize) -> Vec<TreeNode> {
    let mut out: Vec<TreeNode> = Vec::with_capacity(max_nodes.min(256));
    let mut stack: Vec<(AXUIElement, usize, Vec<usize>)> = vec![(root.clone(), 0, Vec::new())];
    while let Some((element, depth, path)) = stack.pop() {
        if out.len() >= max_nodes {
            break;
        }
        if depth > 0 && is_hidden(&element) {
            continue;
        }
        out.push(TreeNode {
            node: node_of(&element, depth),
            ident: RefIdent::Mac { path: path.clone() },
        });
        if depth >= MAX_DEPTH {
            continue;
        }
        if let Ok(children) = element.children() {
            for (index, child) in children.into_iter().enumerate().rev() {
                let mut child_path = path.clone();
                child_path.push(index);
                stack.push((child, depth + 1, child_path));
            }
        }
    }
    out
}

/// Snapshot entry point (blocking pool).
pub(crate) async fn window_tree(
    window: &UiWindow,
    max_nodes: usize,
) -> Result<Vec<TreeNode>, String> {
    let window = window.clone();
    tokio::task::spawn_blocking(move || {
        ensure_trusted()?;
        let app = app_root(&window)?;
        let root = window_root(&app, &window);
        Ok(collect_tree(&root, max_nodes))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Focus the window (Raise + make main).
pub(crate) async fn focus_window(window: &UiWindow) -> Result<(), String> {
    let window = window.clone();
    tokio::task::spawn_blocking(move || {
        ensure_trusted()?;
        let app = app_root(&window)?;
        let root = window_root(&app, &window);
        root.perform_action(AX_RAISE_ACTION)
            .map_err(|e| ierr!("聚焦窗口失败: {}", "Failed to focus the window: {}", e))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Get an element by index path.
fn element_at_path(root: &AXUIElement, path: &[usize]) -> Option<AXUIElement> {
    let mut current = root.clone();
    for index in path {
        let children = current.children().ok()?;
        current = children.get(*index)?.clone();
    }
    Some(current)
}

/// Whether role and name still match.
fn identity_matches(element: &AXUIElement, target: &RefTarget) -> bool {
    let role = element
        .string_attribute(attrs::AX_ROLE_ATTRIBUTE)
        .ok()
        .flatten()
        .map(|raw| normalize_role(&raw))
        .unwrap_or_default();
    if role != target.role {
        return false;
    }
    let name = element
        .string_attribute(attrs::AX_TITLE_ATTRIBUTE)
        .ok()
        .flatten()
        .or_else(|| {
            element
                .string_attribute(attrs::AX_DESCRIPTION_ATTRIBUTE)
                .ok()
                .flatten()
        })
        .unwrap_or_default();
    cap(&name, 200) == target.name
}

/// Re-locate a ref element: path first (most precise while the UI is unchanged), then a role+name+position fallback scan.
fn resolve_element(window: &UiWindow, target: &RefTarget) -> Result<AXUIElement, String> {
    let RefIdent::Mac { path } = &target.ident else {
        return Err(stale_ref_error(&target.ref_label));
    };
    let app = app_root(window)?;
    let root = window_root(&app, window);
    if let Some(element) = element_at_path(&root, path) {
        if identity_matches(&element, target) {
            return Ok(element);
        }
    }

    let mut stack: Vec<AXUIElement> = vec![root];
    let mut visited = 0usize;
    while let Some(element) = stack.pop() {
        visited += 1;
        if visited > REF_SCAN_CAP {
            break;
        }
        if identity_matches(&element, target) {
            let (cx, cy) = target.rect.center();
            let near = rect_of(&element)
                .map(|rect| {
                    let (x, y) = rect.center();
                    (x - cx).abs() <= MATCH_TOLERANCE && (y - cy).abs() <= MATCH_TOLERANCE
                })
                .unwrap_or(false);
            if near {
                return Ok(element);
            }
        }
        if let Ok(children) = element.children() {
            stack.extend(children);
        }
    }
    Err(stale_ref_error(&target.ref_label))
}

/// Native activation (AXPress); returns `Ok(false)` when the action is absent.
pub(crate) async fn press(target: &RefTarget) -> Result<bool, String> {
    let target = target.clone();
    tokio::task::spawn_blocking(move || {
        ensure_trusted()?;
        let element = resolve_element(&target.window, &target)?;
        let names = element.action_names().unwrap_or_default();
        if !names.iter().any(|name| name == AX_PRESS_ACTION) {
            return Ok(false);
        }
        Ok(element.perform_action(AX_PRESS_ACTION).is_ok())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Focus the element: set `AXFocused` first, fall back to `AXRaise` on failure.
pub(crate) async fn focus_element(target: &RefTarget) -> Result<(), String> {
    let target = target.clone();
    tokio::task::spawn_blocking(move || {
        ensure_trusted()?;
        let element = resolve_element(&target.window, &target)?;
        if element
            .set_bool_attribute(attrs::AX_FOCUSED_ATTRIBUTE, true)
            .is_ok()
        {
            return Ok(());
        }
        element
            .perform_action(AX_RAISE_ACTION)
            .map_err(|e| ierr!("聚焦元素失败: {}", "Failed to focus the element: {}", e))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Physical typing is more faithful on macOS, so always return `Ok(false)`.
pub(crate) async fn insert_text(_target: &RefTarget, _text: &str) -> Result<bool, String> {
    Ok(false)
}
