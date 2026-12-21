//! Browser action execution (`browser_action`).
//!
//! Every element action works on the newest snapshot's `@eN` refs and re-verifies
//! the element identity before touching it: the user approval may have taken
//! seconds, and a re-rendered page must produce a stale-ref error, never a blind
//! click on whatever now sits at that position.
//!
//! Actions run in the isolated browser process, outside the project sandbox. The
//! typed text and selected values are never echoed back into the tool result or
//! the approval reason.

use std::time::Duration;

use chromiumoxide::cdp::browser_protocol::input::{
    DispatchMouseEventParams, DispatchMouseEventType, MouseButton,
};
use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::Page;
use serde_json::Value;

use super::manager::{goto_and_settle, wait_ready};
use super::session::BrowserSession;
use super::snapshot::{self, SnapshotMeta, SNAPSHOT_MAX_CHARS};
use super::url_policy::{redact_url, validate_navigation_url};
use super::SessionHandle;
use crate::core::browser::BrowserConfig;
use crate::ierr;

/// Cap for the typed text argument.
pub const TYPE_MAX: usize = 4_000;
/// Cap for `keys`.
pub const KEYS_MAX: usize = 64;
/// Cap for `wait_for` text.
pub const WAIT_TEXT_MAX: usize = 256;
/// Cap for `select` value.
pub const SELECT_MAX: usize = 256;

/// Everything an action needs (bundled so the helpers stay readable).
pub struct ActionCtx<'a> {
    /// Live session (already locked by the caller)
    pub session: &'a mut BrowserSession,
    /// Session handle (view/snapshot state)
    pub handle: &'a SessionHandle,
    /// Browser config (URL policy)
    pub cfg: &'a BrowserConfig,
}

impl ActionCtx<'_> {
    /// Refresh the shared view from the live session.
    async fn refresh_view(&mut self) {
        let view = self.session.view().await;
        *self.handle.view.write() = view;
    }

    /// Active tab's page handle.
    fn page(&self) -> Result<Page, String> {
        Ok(self.session.active_tab()?.page.clone())
    }
}

/// Dispatch one `browser_action` call. `args` is already validated by
/// `prepare_arguments` (URL policy, required fields, ranges, ref/tab existence,
/// session presence).
pub async fn execute(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let action = str_arg(args, "action")
        .ok_or_else(|| ierr!("缺少 action 参数", "Missing the action argument"))?
        .to_string();
    // Post-dispatch policy check (plan 018): these actions can trigger link
    // navigation / form submission without going through `navigate`, so the
    // URL policy is re-enforced on the result below.
    let may_navigate = matches!(
        action.as_str(),
        "click" | "double_click" | "right_click" | "type" | "select" | "key"
    );
    let wait_ms = args
        .get("wait_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .clamp(0, 5_000) as u64;

    // `tab_id` selects the operating tab for EVERY action (navigate/click/
    // type/read all act on the active tab; a model passing t2 must not have its
    // action land on t1). `new_tab` ignores it — the tab it creates becomes
    // the active one. Read tools snapshot their requested tab too: the cached
    // view must follow the session's active tab or approvals go stale.
    if action != "new_tab" {
        if let Some(tab_id) = str_arg(args, "tab_id") {
            if !tab_id.is_empty() {
                let index = ctx.session.tab_by_id(tab_id)?;
                ctx.session.active = index;
            }
        }
    }

    let mut summary = match action.as_str() {
        "navigate" => navigate(ctx, args).await?,
        "back" => history(ctx, true).await?,
        "forward" => history(ctx, false).await?,
        "reload" => reload(ctx).await?,
        "click" | "double_click" | "right_click" => click(ctx, args, &action, wait_ms).await?,
        "type" => type_text(ctx, args, wait_ms).await?,
        "select" => select_option(ctx, args).await?,
        "scroll" => scroll(ctx, args, wait_ms).await?,
        "key" => press_key(ctx, args).await?,
        "wait_for" => wait_for_text(ctx, args).await?,
        "new_tab" => new_tab(ctx, args).await?,
        "switch_tab" => switch_tab(ctx, args).await?,
        "close_tab" => close_tab(ctx, args).await?,
        other => {
            return Err(ierr!(
                "未知浏览器动作: {}",
                "Unknown browser action: {}",
                other
            ))
        }
    };

    // Plan 018: a click/type/select/key can navigate (link, form submit,
    // window.location in a handler) without `navigate`'s policy check. The
    // handler already refreshed the view; re-check the CURRENT url — a
    // disallowed destination blanks the page and surfaces the policy error,
    // instead of leaving the agent on a blocked origin it can then snapshot.
    // navigate/back/forward/reload enforce inside their own handlers.
    if may_navigate {
        let page = ctx.page()?;
        let url = page.url().await.ok().flatten().unwrap_or_default();
        if !url.is_empty() && !url.starts_with("about:blank") {
            if let Err(e) = enforce_final_url(ctx, &page).await {
                *ctx.handle.snapshot.write() = None;
                ctx.refresh_view().await;
                return Err(e);
            }
        }
    }

    if args
        .get("include_snapshot")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        summary.push_str("\n\n");
        summary.push_str(&take_snapshot(ctx, 300).await?);
    } else if action_may_change_dom(&action) {
        summary.push_str(&ierr!(
            "\n调用 browser_snapshot 获取最新引用。",
            "\nCall browser_snapshot for fresh refs."
        ));
    }
    Ok(summary)
}

/// Whether the action can invalidate the current snapshot.
fn action_may_change_dom(action: &str) -> bool {
    !matches!(action, "wait_for" | "scroll")
}

/// Take a fresh snapshot of the active tab, refresh meta/view, and return the
/// formatted text.
async fn take_snapshot(ctx: &mut ActionCtx<'_>, max_elements: usize) -> Result<String, String> {
    let page = ctx.page()?;
    let data = snapshot::take(&page, max_elements).await?;
    *ctx.handle.snapshot.write() = Some(snapshot::meta_of(&data));
    let view = ctx.session.view().await;
    let active = view.active;
    let tabs = view.tabs.clone();
    *ctx.handle.view.write() = view;
    Ok(snapshot::format(&data, &tabs, active, SNAPSHOT_MAX_CHARS))
}

/// Navigate the active tab, then enforce the policy on the *final* URL
/// (a redirect can land on a blocked origin).
async fn navigate(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let target = str_arg(args, "url")
        .ok_or_else(|| ierr!("navigate 需要 url 参数", "navigate requires a url argument"))?
        .to_string();
    let page = ctx.page()?;
    goto_and_settle(&page, &target).await?;
    enforce_final_url(ctx, &page).await?;
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    Ok(ierr!(
        "已打开 {} | 标题: {}",
        "Navigated to {} | title: {}",
        redact_url(&target),
        title
    ))
}

/// Blank the page and return the policy error when the final URL is disallowed.
async fn enforce_final_url(ctx: &ActionCtx<'_>, page: &Page) -> Result<(), String> {
    let final_url = page.url().await.ok().flatten().unwrap_or_default();
    if final_url.starts_with("chrome-error://") {
        let title = page.get_title().await.ok().flatten().unwrap_or_default();
        return Err(ierr!(
            "页面加载失败: {}（{}）",
            "The page failed to load: {} ({})",
            redact_url(&final_url),
            title
        ));
    }
    if let Err(e) = validate_navigation_url(&final_url, ctx.cfg) {
        let _ = page.goto("about:blank").await;
        return Err(ierr!(
            "页面跳转到了不允许的地址 {}；已回到空白页。{}",
            "The page redirected to a disallowed address {}; the tab was blanked. {}",
            redact_url(&final_url),
            e
        ));
    }
    Ok(())
}

/// `back` / `forward`: wait for the URL to change, then re-check the policy.
async fn history(ctx: &mut ActionCtx<'_>, back: bool) -> Result<String, String> {
    let page = ctx.page()?;
    let before = page.url().await.ok().flatten().unwrap_or_default();
    let mut params = EvaluateParams::new(if back {
        "history.back()"
    } else {
        "history.forward()"
    });
    params.return_by_value = Some(true);
    page.evaluate(params).await.map_err(|e| {
        ierr!(
            "浏览器历史操作失败: {}",
            "Browser history navigation failed: {}",
            e
        )
    })?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let now = page.url().await.ok().flatten().unwrap_or_default();
        if now != before {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err(ierr!(
                "没有可用的浏览历史（{}）",
                "No browser history available ({})",
                if back { "back" } else { "forward" }
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait_ready(&page, Duration::from_secs(10), &["interactive", "complete"]).await;
    enforce_final_url(ctx, &page).await?;
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    let url = page.url().await.ok().flatten().unwrap_or_default();
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    let direction = if back { "back" } else { "forward" };
    Ok(ierr!(
        "已导航 {} 到 {} | 标题: {}",
        "Moved {} to {} | title: {}",
        direction,
        redact_url(&url),
        title
    ))
}

/// `reload`.
async fn reload(ctx: &mut ActionCtx<'_>) -> Result<String, String> {
    let page = ctx.page()?;
    page.reload()
        .await
        .map_err(|e| ierr!("重新加载失败: {}", "Reload failed: {}", e))?;
    wait_ready(&page, Duration::from_secs(10), &["complete"]).await;
    enforce_final_url(ctx, &page).await?;
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    let url = page.url().await.ok().flatten().unwrap_or_default();
    Ok(ierr!("已重新加载 {}", "Reloaded {}", redact_url(&url)))
}

/// `click` / `double_click` / `right_click` on a ref.
async fn click(
    ctx: &mut ActionCtx<'_>,
    args: &Value,
    action: &str,
    wait_ms: u64,
) -> Result<String, String> {
    let raw_ref = require_ref(args, action)?;
    let info = require_ref_info(ctx, &raw_ref)?;
    if info.disabled {
        return Err(ierr!(
            "元素 @{} 处于禁用状态，无法点击",
            "Element @{} is disabled and cannot be clicked",
            raw_ref
        ));
    }
    let page = ctx.page()?;
    let before = page.url().await.ok().flatten().unwrap_or_default();
    let origin = url::Url::parse(&before)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default();

    let element = snapshot::find_ref(&page, &raw_ref).await?;
    element.scroll_into_view().await.map_err(|e| {
        ierr!(
            "滚动到元素失败: {}",
            "Failed to scroll to the element: {}",
            e
        )
    })?;
    snapshot::verify_ref(&element, &info).await?;
    match action {
        "click" => {
            element
                .click()
                .await
                .map_err(|e| ierr!("点击失败: {}", "Click failed: {}", e))?;
        }
        "double_click" => {
            element
                .click_with(
                    chromiumoxide::types::ClickOptions::builder()
                        .click_count(2)
                        .build(),
                )
                .await
                .map_err(|e| ierr!("双击失败: {}", "Double click failed: {}", e))?;
        }
        _ => right_click(&page, &element).await?,
    }
    if wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
    let after = page.url().await.ok().flatten().unwrap_or_default();
    if after != before {
        *ctx.handle.snapshot.write() = None;
        wait_ready(&page, Duration::from_secs(10), &["interactive", "complete"]).await;
    }
    ctx.refresh_view().await;
    Ok(ierr!(
        "已点击 @{} \"{}\"（{}）于 {}",
        "Clicked @{} \"{}\" ({}) on {}",
        raw_ref,
        info.label,
        info.role,
        origin
    ))
}

/// Right click: chromiumoxide 0.9's `ClickOptions` carries only `click_count`, so
/// the button is set through `Input.dispatchMouseEvent` directly.
async fn right_click(page: &Page, element: &chromiumoxide::Element) -> Result<(), String> {
    let point = element.clickable_point().await.map_err(|e| {
        ierr!(
            "获取元素坐标失败: {}",
            "Failed to resolve the element position: {}",
            e
        )
    })?;
    for (kind, buttons) in [
        (DispatchMouseEventType::MousePressed, 2),
        (DispatchMouseEventType::MouseReleased, 0),
    ] {
        let mut params = DispatchMouseEventParams::new(kind, point.x, point.y);
        params.button = Some(MouseButton::Right);
        params.buttons = Some(buttons);
        params.click_count = Some(1);
        page.execute(params)
            .await
            .map_err(|e| ierr!("右键点击失败: {}", "Right click failed: {}", e))?;
    }
    Ok(())
}

/// `type` into a ref (clears first by default; the text is never echoed).
async fn type_text(ctx: &mut ActionCtx<'_>, args: &Value, wait_ms: u64) -> Result<String, String> {
    let raw_ref = require_ref(args, "type")?;
    let text = str_arg(args, "text")
        .ok_or_else(|| ierr!("type 需要 text 参数", "type requires a text argument"))?;
    let clear = args.get("clear").and_then(|v| v.as_bool()).unwrap_or(true);
    let info = require_ref_info(ctx, &raw_ref)?;
    let page = ctx.page()?;
    let element = snapshot::find_ref(&page, &raw_ref).await?;
    snapshot::verify_ref(&element, &info).await?;
    if clear {
        element
            .call_js_fn(
                "function(){ this.focus(); if (this.select) { this.select(); } }",
                false,
            )
            .await
            .map_err(|e| ierr!("聚焦输入框失败: {}", "Failed to focus the input: {}", e))?;
    } else {
        element
            .click()
            .await
            .map_err(|e| ierr!("聚焦输入框失败: {}", "Failed to focus the input: {}", e))?;
    }
    element
        .type_str(text)
        .await
        .map_err(|e| ierr!("输入失败: {}", "Typing failed: {}", e))?;
    if wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    let count = text.chars().count();
    Ok(ierr!(
        "已向 @{} \"{}\" 输入 {} 个字符",
        "Typed {} characters into @{} \"{}\"",
        count,
        raw_ref,
        info.label
    ))
}

/// `select` an option by value in a `<select>`.
async fn select_option(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let raw_ref = require_ref(args, "select")?;
    let value = str_arg(args, "value")
        .ok_or_else(|| ierr!("select 需要 value 参数", "select requires a value argument"))?
        .to_string();
    let info = require_ref_info(ctx, &raw_ref)?;
    let page = ctx.page()?;
    let element = snapshot::find_ref(&page, &raw_ref).await?;
    snapshot::verify_ref(&element, &info).await?;
    let encoded = serde_json::to_string(&value).unwrap_or_else(|_| "\"\"".into());
    let js = format!(
        "function(){{ this.value = {encoded}; this.dispatchEvent(new Event('input', {{bubbles:true}})); this.dispatchEvent(new Event('change', {{bubbles:true}})); }}"
    );
    element
        .call_js_fn(js, false)
        .await
        .map_err(|e| ierr!("选择选项失败: {}", "Selecting the option failed: {}", e))?;
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    Ok(ierr!(
        "已选择 {}（@{} \"{}\"）",
        "Selected {} in @{} \"{}\"",
        value,
        raw_ref,
        info.label
    ))
}

/// `scroll` by wheel steps (1 step = 300 CSS pixels).
async fn scroll(ctx: &mut ActionCtx<'_>, args: &Value, wait_ms: u64) -> Result<String, String> {
    let amount = args
        .get("amount")
        .and_then(|v| v.as_i64())
        .unwrap_or(3)
        .clamp(-50, 50);
    let page = ctx.page()?;
    let mut params = EvaluateParams::new(format!("window.scrollBy(0, {})", amount * 300));
    params.return_by_value = Some(true);
    page.evaluate(params)
        .await
        .map_err(|e| ierr!("滚动失败: {}", "Scroll failed: {}", e))?;
    if wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
    Ok(ierr!("已滚动 {} 步", "Scrolled {} steps", amount))
}

/// `key`: send keys to the page (optionally focused on a ref). Browser chrome
/// shortcuts (`Ctrl+L`, `Ctrl+T`) are out of scope — this is page input only.
async fn press_key(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let keys = str_arg(args, "keys")
        .ok_or_else(|| ierr!("key 需要 keys 参数", "key requires a keys argument"))?
        .to_string();
    let page = ctx.page()?;
    match str_arg(args, "ref") {
        Some(raw_ref) if !raw_ref.is_empty() => {
            let info = require_ref_info(ctx, raw_ref)?;
            let element = snapshot::find_ref(&page, raw_ref).await?;
            snapshot::verify_ref(&element, &info).await?;
            element
                .press_key(&keys)
                .await
                .map_err(|e| ierr!("按键失败: {}", "Key press failed: {}", e))?;
        }
        _ => {
            let body = page.find_element("body").await.map_err(|e| {
                ierr!(
                    "页面没有 body 元素: {}",
                    "The page has no body element: {}",
                    e
                )
            })?;
            body.press_key(&keys)
                .await
                .map_err(|e| ierr!("按键失败: {}", "Key press failed: {}", e))?;
        }
    }
    Ok(ierr!("已发送按键 {}", "Pressed {}", keys))
}

/// `wait_for`: poll for the text to appear (the page is never read into Rust).
async fn wait_for_text(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let text = str_arg(args, "text").ok_or_else(|| {
        ierr!(
            "wait_for 需要 text 参数",
            "wait_for requires a text argument"
        )
    })?;
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(10_000)
        .clamp(1_000, 30_000);
    let page = ctx.page()?;
    let encoded = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    let expression = format!("document.body ? document.body.innerText.includes({encoded}) : false");
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms as u64);
    loop {
        let mut params = EvaluateParams::new(expression.clone());
        params.return_by_value = Some(true);
        let found = page
            .evaluate(params)
            .await
            .ok()
            .and_then(|r| r.into_value::<bool>().ok())
            .unwrap_or(false);
        if found {
            return Ok(ierr!("文本已出现", "Text appeared"));
        }
        if std::time::Instant::now() >= deadline {
            return Err(ierr!(
                "等待文本出现超时（{}ms）",
                "Timed out waiting for the text to appear ({}ms)",
                timeout_ms
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `new_tab`.
async fn new_tab(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let url = str_arg(args, "url").unwrap_or("about:blank");
    let target = validate_navigation_url(url, ctx.cfg)?;
    *ctx.handle.snapshot.write() = None;
    let (id, page) = {
        let tab = ctx.session.new_tab(&target).await?;
        (tab.id.clone(), tab.page.clone())
    };
    ctx.refresh_view().await;
    let url = page.url().await.ok().flatten().unwrap_or_default();
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    Ok(ierr!(
        "已新建标签页 {}: {} | 标题: {}",
        "Opened tab {}: {} | title: {}",
        id,
        redact_url(&url),
        title
    ))
}

/// `switch_tab`.
async fn switch_tab(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let tab_id = str_arg(args, "tab_id")
        .ok_or_else(|| {
            ierr!(
                "switch_tab 需要 tab_id 参数",
                "switch_tab requires a tab_id argument"
            )
        })?
        .to_string();
    let index = ctx.session.tab_by_id(&tab_id)?;
    ctx.session.active = index;
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    let page = ctx.page()?;
    let url = page.url().await.ok().flatten().unwrap_or_default();
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    Ok(ierr!(
        "已切换到标签页 {}: {} | 标题: {}",
        "Switched to tab {}: {} | title: {}",
        tab_id,
        redact_url(&url),
        title
    ))
}

/// `close_tab`.
async fn close_tab(ctx: &mut ActionCtx<'_>, args: &Value) -> Result<String, String> {
    let tab_id = str_arg(args, "tab_id")
        .ok_or_else(|| {
            ierr!(
                "close_tab 需要 tab_id 参数",
                "close_tab requires a tab_id argument"
            )
        })?
        .to_string();
    ctx.session.close_tab(&tab_id).await?;
    *ctx.handle.snapshot.write() = None;
    ctx.refresh_view().await;
    let remaining = ctx.session.tabs.len();
    Ok(ierr!(
        "已关闭标签页 {}，剩余 {} 个",
        "Closed tab {}; {} remain",
        tab_id,
        remaining
    ))
}

/// Required `ref` argument of an action.
fn require_ref(args: &Value, action: &str) -> Result<String, String> {
    str_arg(args, "ref").map(|s| s.to_string()).ok_or_else(|| {
        ierr!(
            "{} 需要 ref 参数（形如 @e12）",
            "{} requires a ref argument (e.g. @e12)",
            action
        )
    })
}

/// Snapshot identity of a ref, or the "take a snapshot first" error.
fn require_ref_info(ctx: &ActionCtx<'_>, raw_ref: &str) -> Result<snapshot::RefInfo, String> {
    let meta = require_meta(ctx)?;
    snapshot::lookup_ref(&meta, raw_ref)
}

/// Current snapshot metadata or the "take a snapshot first" error.
fn require_meta(ctx: &ActionCtx<'_>) -> Result<SnapshotMeta, String> {
    ctx.handle.snapshot.read().clone().ok_or_else(|| {
        ierr!(
            "没有可用的页面快照，请先调用 browser_snapshot",
            "No page snapshot available; call browser_snapshot first"
        )
    })
}

/// Optional string argument.
fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}
