//! Linux accessibility backend (AT-SPI2 / zbus).
//!
//! Prerequisite: desktop accessibility must be enabled (GNOME: `gsettings set
//! org.gnome.desktop.interface toolkit-accessibility true`) and `at-spi-bus-launcher`
//! must be running; otherwise even connecting to the bus fails.
//!
//! Wayland limitation: AT-SPI **actions and text insertion** go over D-Bus and work for
//! native Wayland clients too, but physical input injection (enigo/x11rb) only reaches
//! X11/XWayland clients — `input` reports an explicit error when `DISPLAY` is missing,
//! never a silent no-op.

use std::collections::HashMap;

use atspi::proxy::accessible::AccessibleProxy;
use atspi::proxy::proxy_ext::ProxyExt;
use atspi::{AccessibilityConnection, CoordType, State};

use super::{cap, normalize_role, TreeNode, MAX_DEPTH, REF_SCAN_CAP};
use crate::ierr;
use crate::utils::computer::{stale_ref_error, Rect, RefIdent, RefTarget, UiNode, UiWindow};

/// Connect to the AT-SPI bus (once per call; zbus connection overhead is far below one UI tree walk).
async fn connect() -> Result<AccessibilityConnection, String> {
    AccessibilityConnection::new().await.map_err(|e| {
        ierr!(
            "无法连接 AT-SPI 无障碍总线：请确认已启用桌面无障碍（GNOME: gsettings set org.gnome.desktop.interface toolkit-accessibility true），且 at-spi-bus-launcher 正在运行（{}）",
            "Cannot connect to the AT-SPI accessibility bus: enable desktop accessibility (GNOME: gsettings set org.gnome.desktop.interface toolkit-accessibility true) and ensure at-spi-bus-launcher is running ({})",
            e
        )
    })
}

/// Build an `AccessibleProxy` from a bus unique name + object path.
async fn accessible<'a>(
    conn: &'a zbus::Connection,
    bus: &str,
    path: &str,
) -> Result<AccessibleProxy<'a>, String> {
    let destination = zbus::names::BusName::try_from(bus.to_string())
        .map_err(|e| ierr!("无效的总线名: {}", "Invalid bus name: {}", e))?;
    let object_path = zbus::zvariant::ObjectPath::try_from(path.to_string())
        .map_err(|e| ierr!("无效的对象路径: {}", "Invalid object path: {}", e))?;
    AccessibleProxy::builder(conn)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .destination(destination)
        .map_err(|e| e.to_string())?
        .path(object_path)
        .map_err(|e| e.to_string())?
        .build()
        .await
        .map_err(|e| e.to_string())
}

/// Element rect: extents in screen coordinates; a zero rect when the interface is missing.
async fn rect_of(proxy: &AccessibleProxy<'_>) -> Rect {
    let Ok(proxies) = proxy.proxies().await else {
        return super::EMPTY_RECT;
    };
    let Ok(component) = proxies.component().await else {
        return super::EMPTY_RECT;
    };
    match component.get_extents(CoordType::Screen).await {
        Ok((x, y, width, height)) => Rect {
            x,
            y,
            width,
            height,
        },
        Err(_) => super::EMPTY_RECT,
    }
}

/// Value: `valuetext` preferred, then `value` (AT-SPI exposes both in the attribute map).
async fn value_of(proxy: &AccessibleProxy<'_>) -> Option<String> {
    let attributes: HashMap<String, String> = proxy.get_attributes().await.ok()?;
    attributes
        .get("valuetext")
        .or_else(|| attributes.get("value"))
        .map(|text| cap(text, 200))
        .filter(|text| !text.is_empty())
}

/// Whether in the enabled state.
async fn enabled_of(proxy: &AccessibleProxy<'_>) -> bool {
    proxy
        .get_state()
        .await
        .map(|state| state.contains(State::Enabled))
        .unwrap_or(true)
}

/// Collect one element's node data.
async fn node_of(proxy: &AccessibleProxy<'_>, depth: usize) -> UiNode {
    let role = proxy
        .get_role_name()
        .await
        .map(|raw| normalize_role(&raw))
        .unwrap_or_else(|_| "unknown".to_string());
    let name = cap(&proxy.name().await.unwrap_or_default(), 200);
    let ident = proxy
        .accessible_id()
        .await
        .ok()
        .filter(|value| !value.is_empty());
    UiNode {
        depth,
        role,
        name,
        value: value_of(proxy).await,
        ident,
        rect: rect_of(proxy).await,
        enabled: enabled_of(proxy).await,
    }
}

/// Walk the app tree to find the target window (frame/window with a name matching the title).
async fn find_window<'a>(
    conn: &'a AccessibilityConnection,
    app_bus: &str,
    app_path: &str,
    window: &UiWindow,
) -> Result<AccessibleProxy<'a>, String> {
    let zbus_conn = conn.connection();
    let root = accessible(zbus_conn, app_bus, app_path).await?;
    if window.title.is_empty() {
        return Ok(root);
    }
    let mut stack: Vec<AccessibleProxy<'a>> = vec![root];
    let mut visited = 0usize;
    while let Some(proxy) = stack.pop() {
        visited += 1;
        if visited > REF_SCAN_CAP {
            break;
        }
        let role = proxy
            .get_role_name()
            .await
            .map(|raw| normalize_role(&raw))
            .unwrap_or_default();
        let name = proxy.name().await.unwrap_or_default();
        if (role == "frame" || role == "window" || role == "dialog") && name == window.title {
            return Ok(proxy);
        }
        if let Ok(children) = proxy.get_children().await {
            for child in children {
                let Some(bus) = child.name_as_str() else {
                    continue;
                };
                let path = child.path_as_str();
                if let Ok(child_proxy) = accessible(zbus_conn, bus, path).await {
                    stack.push(child_proxy);
                }
            }
        }
    }
    Err(ierr!(
        "没有找到窗口 \"{}\" 的无障碍对象",
        "No accessibility object found for window \"{}\"",
        window.title
    ))
}

/// Locate the window tree root: find the app object by app name first, then its subtree for the window.
async fn window_root<'a>(
    conn: &'a AccessibilityConnection,
    window: &UiWindow,
) -> Result<AccessibleProxy<'a>, String> {
    let registry = conn
        .root_accessible_on_registry()
        .await
        .map_err(|e| e.to_string())?;
    let apps = registry.get_children().await.map_err(|e| e.to_string())?;
    let needle = window.app_name.to_lowercase();
    let mut names: Vec<String> = Vec::new();
    for app in apps {
        let Some(bus) = app.name_as_str() else {
            continue;
        };
        let path = app.path_as_str();
        let Ok(proxy) = accessible(conn.connection(), bus, path).await else {
            continue;
        };
        let name = proxy.name().await.unwrap_or_default();
        names.push(name.clone());
        if needle.is_empty() || name.to_lowercase().contains(&needle) {
            if let Ok(root) = find_window(conn, bus, path, window).await {
                return Ok(root);
            }
        }
    }
    names.truncate(8);
    Err(ierr!(
        "没有找到应用 \"{}\" 的无障碍对象（可用应用: {}）",
        "No accessibility object found for app \"{}\" (available apps: {})",
        window.app_name,
        names.join(", ")
    ))
}

/// Snapshot entry point: walk the target window's AT-SPI tree.
pub(crate) async fn window_tree(
    window: &UiWindow,
    max_nodes: usize,
) -> Result<Vec<TreeNode>, String> {
    let conn = connect().await?;
    let zbus_conn = conn.connection();
    let root = window_root(&conn, window).await?;
    let mut out: Vec<TreeNode> = Vec::with_capacity(max_nodes.min(256));
    let mut stack: Vec<(AccessibleProxy<'_>, usize)> = vec![(root, 0)];
    while let Some((proxy, depth)) = stack.pop() {
        if out.len() >= max_nodes {
            break;
        }
        let bus = proxy.inner().destination().to_string();
        let path = proxy.inner().path().to_string();
        out.push(TreeNode {
            node: node_of(&proxy, depth).await,
            ident: RefIdent::Linux { bus, path },
        });
        if depth >= MAX_DEPTH {
            continue;
        }
        if let Ok(children) = proxy.get_children().await {
            let mut built: Vec<AccessibleProxy<'_>> = Vec::new();
            for child in children {
                let Some(child_bus) = child.name_as_str() else {
                    continue;
                };
                let child_path = child.path_as_str();
                if let Ok(child_proxy) = accessible(zbus_conn, child_bus, child_path).await {
                    built.push(child_proxy);
                }
            }
            // Push in reverse to keep visual order on the LIFO stack
            for child in built.into_iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    Ok(out)
}

/// Focus the window: `Component.GrabFocus` preferred, falling back to the action list.
pub(crate) async fn focus_window(window: &UiWindow) -> Result<(), String> {
    let conn = connect().await?;
    let proxy = window_root(&conn, window).await?;
    focus_proxy(&proxy).await
}

/// Focus an `AccessibleProxy` (Component.grab_focus → action fallback).
async fn focus_proxy(proxy: &AccessibleProxy<'_>) -> Result<(), String> {
    if let Ok(proxies) = proxy.proxies().await {
        if let Ok(component) = proxies.component().await {
            if component.grab_focus().await.unwrap_or(false) {
                return Ok(());
            }
        }
    }
    if let Ok(proxies) = proxy.proxies().await {
        if let Ok(action) = proxies.action().await {
            if action.do_action(0).await.unwrap_or(false) {
                return Ok(());
            }
        }
    }
    Err(ierr!(
        "聚焦元素失败：该元素没有可用的 Component/Action 接口",
        "Failed to focus the element: no usable Component/Action interface"
    ))
}

/// Re-locate a ref element: rebuild the proxy from identity, then scan the app tree by role+name+position on failure.
async fn resolve_element<'a>(
    conn: &'a AccessibilityConnection,
    target: &RefTarget,
) -> Result<AccessibleProxy<'a>, String> {
    let RefIdent::Linux { bus, path } = &target.ident else {
        return Err(stale_ref_error(&target.ref_label));
    };
    let zbus_conn = conn.connection();
    if let Ok(proxy) = accessible(zbus_conn, bus, path).await {
        let role = proxy
            .get_role_name()
            .await
            .map(|raw| normalize_role(&raw))
            .unwrap_or_default();
        let name = cap(&proxy.name().await.unwrap_or_default(), 200);
        if role == target.role && name == target.name {
            return Ok(proxy);
        }
    }

    let root = window_root(conn, &target.window).await?;
    let mut stack: Vec<AccessibleProxy<'a>> = vec![root];
    let mut visited = 0usize;
    let (cx, cy) = target.rect.center();
    while let Some(proxy) = stack.pop() {
        visited += 1;
        if visited > REF_SCAN_CAP {
            break;
        }
        let role = proxy
            .get_role_name()
            .await
            .map(|raw| normalize_role(&raw))
            .unwrap_or_default();
        let name = cap(&proxy.name().await.unwrap_or_default(), 200);
        if role == target.role && name == target.name {
            let rect = rect_of(&proxy).await;
            let (x, y) = rect.center();
            if (x - cx).abs() <= 40 && (y - cy).abs() <= 40 {
                return Ok(proxy);
            }
        }
        if let Ok(children) = proxy.get_children().await {
            for child in children {
                let Some(child_bus) = child.name_as_str() else {
                    continue;
                };
                let child_path = child.path_as_str();
                if let Ok(child_proxy) = accessible(zbus_conn, child_bus, child_path).await {
                    stack.push(child_proxy);
                }
            }
        }
    }
    Err(stale_ref_error(&target.ref_label))
}

/// Native activation action (Click/Press/Activate preferred, then index 0); returns `Ok(false)` when no action exists.
pub(crate) async fn press(target: &RefTarget) -> Result<bool, String> {
    let conn = connect().await?;
    let proxy = resolve_element(&conn, target).await?;
    let Ok(proxies) = proxy.proxies().await else {
        return Ok(false);
    };
    let Ok(action) = proxies.action().await else {
        return Ok(false);
    };
    let Ok(actions) = action.get_actions().await else {
        return Ok(false);
    };
    if actions.is_empty() {
        return Ok(false);
    }
    let index = actions
        .iter()
        .position(|candidate| {
            let name = candidate.name.to_lowercase();
            name.contains("click") || name.contains("press") || name.contains("activate")
        })
        .unwrap_or(0);
    Ok(action.do_action(index as i32).await.unwrap_or(false))
}

/// Focus the element.
pub(crate) async fn focus_element(target: &RefTarget) -> Result<(), String> {
    let conn = connect().await?;
    let proxy = resolve_element(&conn, target).await?;
    focus_proxy(&proxy).await
}

/// Accessibility text insertion (EditableText; CJK text needs no IME).
pub(crate) async fn insert_text(target: &RefTarget, text: &str) -> Result<bool, String> {
    let conn = connect().await?;
    let proxy = resolve_element(&conn, target).await?;
    let Ok(proxies) = proxy.proxies().await else {
        return Ok(false);
    };
    let Ok(editable) = proxies.editable_text().await else {
        return Ok(false);
    };
    let caret = match proxies.text().await {
        Ok(text_proxy) => text_proxy.caret_offset().await.unwrap_or(0),
        Err(_) => 0,
    };
    let length = text.chars().count() as i32;
    Ok(editable
        .insert_text(caret, text, length)
        .await
        .unwrap_or(false))
}
