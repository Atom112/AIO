//! Text snapshot of a browser page: `@eN` refs + visible text.
//!
//! The snapshot is the model's only view of the DOM. It runs in the main frame
//! only — cross-origin iframe contents are intentionally not traversed (the ref
//! would point into a document the policy check never validated), so refs inside
//! iframes are absent.
//!
//! Refs are valid only for the newest snapshot; after any DOM change the caller
//! must take a fresh one. Page text is untrusted data, never instructions.

use std::collections::HashMap;

use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::{Element, Page};
use serde::Deserialize;

use super::session::TabInfo;
use crate::ierr;

/// Snapshot text cap handed to `format`.
pub const SNAPSHOT_MAX_CHARS: usize = 24_000;
/// Per-element label cap.
const LABEL_MAX: usize = 80;
/// Per-element value cap.
const VALUE_MAX: usize = 120;

/// One interactive element of the page.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SnapshotElement {
    /// `e1`, `e2`, … (document order)
    pub r#ref: String,
    /// Normalized role (`button` / `link` / `textbox` / …)
    pub role: String,
    /// Accessible label (truncated)
    pub label: String,
    /// Uppercase tag name
    pub tag: String,
    /// Link target (raw `href` attribute), links only
    #[serde(default)]
    pub href: Option<String>,
    /// Current value (`***` for passwords, `checked`/`unchecked` for boolean inputs)
    #[serde(default)]
    pub value: Option<String>,
    /// Disabled controls are listed but must not be acted on
    #[serde(default)]
    pub disabled: bool,
}

/// Viewport size reported by the page.
#[derive(Clone, Debug, Deserialize, Default, PartialEq, Eq)]
pub struct Viewport {
    /// CSS pixels
    pub w: i64,
    /// CSS pixels
    pub h: i64,
}

/// Scroll offsets reported by the page.
#[derive(Clone, Debug, Deserialize, Default, PartialEq, Eq)]
pub struct ScrollPos {
    /// horizontal offset
    pub x: i64,
    /// vertical offset
    pub y: i64,
}

/// Parsed snapshot payload produced by `SNAPSHOT_JS`.
#[derive(Clone, Debug, Deserialize, Default)]
pub struct SnapshotData {
    /// Page URL (may carry a query string — redact before display)
    #[serde(default)]
    pub url: String,
    /// Page title
    #[serde(default)]
    pub title: String,
    /// `document.readyState`
    #[serde(default, rename = "readyState")]
    pub ready_state: String,
    /// Viewport size
    #[serde(default)]
    pub viewport: Viewport,
    /// Scroll offsets
    #[serde(default)]
    pub scroll: ScrollPos,
    /// Interactive elements in document order
    #[serde(default)]
    pub elements: Vec<SnapshotElement>,
    /// Visible text (`body.innerText`, whitespace-normalized, capped)
    #[serde(default)]
    pub text: String,
    /// Set when the page has no body (e.g. a `chrome-error://` document)
    #[serde(default)]
    pub error: Option<String>,
}

/// What a ref pointed at when the snapshot was taken (stale-ref verification).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefInfo {
    /// Normalized role
    pub role: String,
    /// Normalized label
    pub label: String,
    /// Uppercase tag name
    pub tag: String,
    /// Link target
    pub href: Option<String>,
    /// Value at snapshot time
    pub value: Option<String>,
    /// Disabled state at snapshot time
    pub disabled: bool,
}

/// Snapshot metadata kept per session: the URL the refs belong to plus the refs.
#[derive(Clone, Debug, Default)]
pub struct SnapshotMeta {
    /// URL the snapshot was taken on
    pub url: String,
    /// `eN` -> element identity
    pub refs: HashMap<String, RefInfo>,
}

/// Snapshot JS (main frame). `__MAX_ELEMENTS__` is replaced by a numeric literal.
///
/// Kept as script text on purpose: the traversal needs layout/computed-style
/// checks that CDP's DOM domain exposes only through many round-trips.
const SNAPSHOT_JS_TEMPLATE: &str = r##"(() => {
  try {
    const MAX = __MAX_ELEMENTS__;
    const norm = (s) => (s || '').replace(/\s+/g, ' ').trim();
    const cut = (s, n) => (s && s.length > n ? s.slice(0, n) : (s || ''));
    const doc = document;
    const href = (typeof location !== 'undefined' && location.href) || '';
    if (!doc || !doc.body) {
      return JSON.stringify({ url: href, title: doc ? doc.title : '', error: 'document.body is unavailable' });
    }
    const old = doc.querySelectorAll('[data-aio-ref]');
    for (let i = 0; i < old.length; i++) old[i].removeAttribute('data-aio-ref');
    const SEL = 'a[href],button,input,textarea,select,summary,[role="button"],[role="link"],[role="textbox"],[role="checkbox"],[role="radio"],[role="combobox"],[role="slider"],[contenteditable="true"],[tabindex]:not([tabindex="-1"])';
    const labelOf = (el) => {
      const aria = el.getAttribute('aria-label');
      if (aria && norm(aria)) return aria;
      const ids = el.getAttribute('aria-labelledby');
      if (ids) {
        const parts = [];
        const list = ids.split(/\s+/);
        for (let i = 0; i < list.length; i++) {
          const node = doc.getElementById(list[i]);
          if (node && norm(node.innerText)) parts.push(norm(node.innerText));
        }
        if (parts.length) return parts.join(' ');
      }
      if (el.id) {
        const esc = (window.CSS && CSS.escape) ? CSS.escape(el.id) : el.id.replace(/"/g, '\\"');
        const lbl = doc.querySelector('label[for="' + esc + '"]');
        if (lbl && norm(lbl.innerText)) return norm(lbl.innerText);
      }
      const wrap = el.closest ? el.closest('label') : null;
      if (wrap && norm(wrap.innerText)) return norm(wrap.innerText);
      const attrs = ['placeholder', 'alt', 'title'];
      for (let i = 0; i < attrs.length; i++) {
        const v = el.getAttribute(attrs[i]);
        if (v && norm(v)) return v;
      }
      return el.innerText || '';
    };
    const roleOf = (el) => {
      const tag = el.tagName.toLowerCase();
      const type = (el.getAttribute('type') || '').toLowerCase();
      if (tag === 'a') return 'link';
      if (tag === 'button' || tag === 'summary') return 'button';
      if (tag === 'select') return 'combobox';
      if (tag === 'textarea') return 'textbox';
      if (tag === 'input') {
        if (type === 'checkbox') return 'checkbox';
        if (type === 'radio') return 'radio';
        if (type === 'range') return 'slider';
        if (type === 'button' || type === 'submit' || type === 'reset') return 'button';
        return 'textbox';
      }
      const explicit = el.getAttribute('role');
      if (explicit) return explicit;
      if (el.isContentEditable) return 'textbox';
      return 'element';
    };
    const valueOf = (el, role) => {
      const tag = el.tagName.toLowerCase();
      const type = (el.getAttribute('type') || '').toLowerCase();
      if (tag === 'input' && type === 'password') return '***';
      if (role === 'checkbox' || role === 'radio') return el.checked ? 'checked' : 'unchecked';
      if (tag === 'select') {
        const opt = el.options ? el.options[el.selectedIndex] : null;
        return opt ? norm(opt.text) : '';
      }
      if (tag === 'input' || tag === 'textarea') return el.value || '';
      return '';
    };
    const visible = (el) => {
      if ((el.getAttribute('type') || '').toLowerCase() === 'hidden') return false;
      if (!el.getClientRects || el.getClientRects().length === 0) return false;
      const st = window.getComputedStyle(el);
      if (!st || st.display === 'none' || st.visibility === 'hidden') return false;
      return true;
    };
    const all = doc.querySelectorAll(SEL);
    const elements = [];
    let n = 0;
    for (let i = 0; i < all.length && n < MAX; i++) {
      const el = all[i];
      if (!visible(el)) continue;
      n += 1;
      const ref = 'e' + n;
      el.setAttribute('data-aio-ref', ref);
      const role = roleOf(el);
      const value = valueOf(el, role);
      const tag = el.tagName.toUpperCase();
      elements.push({
        ref: ref,
        role: role,
        label: cut(norm(labelOf(el)), 80),
        tag: tag,
        href: tag === 'A' ? cut(el.getAttribute('href') || '', 300) : null,
        value: value ? cut(value, 120) : null,
        disabled: !!(el.disabled || el.getAttribute('aria-disabled') === 'true')
      });
    }
    const text = doc.body && doc.body.innerText ? norm(doc.body.innerText).slice(0, 6000) : '';
    return JSON.stringify({
      url: href,
      title: doc.title || '',
      readyState: doc.readyState || '',
      viewport: { w: window.innerWidth || 0, h: window.innerHeight || 0 },
      scroll: { x: Math.round(window.scrollX || 0), y: Math.round(window.scrollY || 0) },
      elements: elements,
      text: text
    });
  } catch (e) {
    return JSON.stringify({ url: '', title: '', error: String((e && e.message) || e) });
  }
})()"##;

/// Take a fresh snapshot of `page`, capping the element count.
pub async fn take(page: &Page, max_elements: usize) -> Result<SnapshotData, String> {
    let max = max_elements.clamp(50, 500).to_string();
    let expression = SNAPSHOT_JS_TEMPLATE.replace("__MAX_ELEMENTS__", &max);
    let mut params = EvaluateParams::new(expression);
    params.return_by_value = Some(true);
    let raw = page
        .evaluate(params)
        .await
        .map_err(|e| ierr!("页面快照失败: {}", "Page snapshot failed: {}", e))?;
    let json: String = raw.into_value().map_err(|e| {
        ierr!(
            "页面快照返回格式异常: {}",
            "Unexpected snapshot payload: {}",
            e
        )
    })?;
    let data: SnapshotData = serde_json::from_str(&json).map_err(|e| {
        ierr!(
            "页面快照解析失败: {}（原文: {}）",
            "Failed to parse the page snapshot: {} (raw: {})",
            e,
            crate::utils::truncate::truncate_chars_head(&json, 200)
        )
    })?;
    if let Some(err) = &data.error {
        return Err(ierr!(
            "无法快照当前页面: {}（{}）",
            "Cannot snapshot the current page: {} ({})",
            err,
            super::url_policy::redact_url(&data.url)
        ));
    }
    Ok(data)
}

/// Build the `SnapshotMeta` (refs by `eN`) of a snapshot.
pub fn meta_of(data: &SnapshotData) -> SnapshotMeta {
    let refs = data
        .elements
        .iter()
        .map(|el| {
            (
                el.r#ref.clone(),
                RefInfo {
                    role: el.role.clone(),
                    label: el.label.clone(),
                    tag: el.tag.clone(),
                    href: el.href.clone(),
                    value: el.value.clone(),
                    disabled: el.disabled,
                },
            )
        })
        .collect();
    SnapshotMeta {
        url: data.url.clone(),
        refs,
    }
}

/// Render a snapshot as model-facing text.
pub fn format(data: &SnapshotData, tabs: &[TabInfo], active: usize, max_chars: usize) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str(&format!(
        "[Browser] {} | title: {}",
        super::url_policy::redact_url(&data.url),
        sanitize(&data.title, 200)
    ));
    if !tabs.is_empty() {
        out.push_str("\nTabs: ");
        let mut parts: Vec<String> = Vec::with_capacity(tabs.len());
        for (idx, tab) in tabs.iter().enumerate() {
            parts.push(format!(
                "[{}] {}{}",
                tab.id,
                sanitize(&tab.title, 80),
                if idx == active { " (active)" } else { "" }
            ));
        }
        out.push_str(&parts.join(" | "));
    }
    out.push_str(&format!(
        "\nViewport: {}x{} | Scroll: {},{} | readyState: {}",
        data.viewport.w, data.viewport.h, data.scroll.x, data.scroll.y, data.ready_state
    ));
    out.push_str("\nElements:");
    if data.elements.is_empty() {
        out.push_str(" (none)");
    }
    for el in &data.elements {
        out.push_str(&format!(
            "\n@{} {} \"{}\"",
            el.r#ref,
            el.role,
            sanitize(&el.label, LABEL_MAX * 2)
        ));
        if let Some(href) = &el.href {
            out.push_str(&format!(" href={}", super::url_policy::redact_url(href)));
        }
        if let Some(value) = &el.value {
            if el.role == "checkbox" || el.role == "radio" {
                out.push(' ');
                out.push_str(value);
            } else if value == "***" {
                out.push_str(" value=\"***\"");
            } else {
                out.push_str(&format!(" value=\"{}\"", sanitize(value, VALUE_MAX * 2)));
            }
        }
        if el.disabled {
            out.push_str(" disabled");
        }
    }
    out.push_str("\nVisible text:\n");
    out.push_str(&data.text);
    crate::utils::truncate::truncate_chars_head_tail(&out, max_chars)
}

/// Collapse whitespace, escape quotes/newlines, and cap the length.
fn sanitize(raw: &str, max: usize) -> String {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => s.push('\''),
            '\n' | '\r' => s.push(' '),
            c if c.is_whitespace() => s.push(' '),
            c => s.push(c),
        }
    }
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::utils::truncate::truncate_chars_head(&collapsed, max)
}

/// Error raised whenever a ref cannot be resolved to the current DOM.
pub fn stale_ref_error(raw: &str) -> String {
    ierr!(
        "引用 {} 已失效（元素不存在或页面已变化）；请重新调用 browser_snapshot 获取新引用",
        "Ref {} is stale (the element is gone or the page changed); call browser_snapshot for fresh refs",
        raw
    )
}

/// Resolve `@e12` / `e12` / `12` (1-based) against the snapshot metadata.
pub fn lookup_ref(meta: &SnapshotMeta, raw: &str) -> Result<RefInfo, String> {
    let key = normalize_ref_key(raw)?;
    meta.refs.get(&key).cloned().ok_or_else(|| {
        ierr!(
            "引用 @{} 不在最新快照中（共 {} 个引用，快照页面: {}）；请重新调用 browser_snapshot",
            "Ref @{} is not in the latest snapshot ({} refs, snapshot page: {}); call browser_snapshot again",
            key,
            meta.refs.len(),
            super::url_policy::redact_url(&meta.url)
        )
    })
}

/// `@e12` / `e12` / `12` -> `e12`; index 0 and non-numeric input are refused.
fn normalize_ref_key(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('@').unwrap_or(trimmed);
    let digits = stripped
        .strip_prefix('e')
        .or_else(|| stripped.strip_prefix('E'))
        .unwrap_or(stripped);
    let index: u32 = digits.parse().map_err(|_| {
        ierr!(
            "引用格式无效: {}（期望形如 @e12）",
            "Invalid ref format: {} (expected e.g. @e12)",
            raw
        )
    })?;
    if index == 0 {
        return Err(stale_ref_error(raw));
    }
    Ok(format!("e{index}"))
}

/// Find the live element behind a ref (requires a current snapshot).
pub async fn find_ref(page: &Page, raw: &str) -> Result<Element, String> {
    let key = normalize_ref_key(raw)?;
    let selector = format!("[data-aio-ref=\"{key}\"]");
    page.find_element(selector)
        .await
        .map_err(|_| stale_ref_error(raw))
}

/// Re-read the element's role/label and refuse when it no longer matches the
/// snapshot (the approval wait may have re-rendered the page).
pub async fn verify_ref(element: &Element, info: &RefInfo) -> Result<(), String> {
    let js = r#"function() {
      const norm = (s) => (s || '').replace(/\s+/g, ' ').trim();
      const el = this;
      const tag = el.tagName.toLowerCase();
      const type = (el.getAttribute('type') || '').toLowerCase();
      let role = 'element';
      if (tag === 'a') role = 'link';
      else if (tag === 'button' || tag === 'summary') role = 'button';
      else if (tag === 'select') role = 'combobox';
      else if (tag === 'textarea') role = 'textbox';
      else if (tag === 'input') {
        if (type === 'checkbox') role = 'checkbox';
        else if (type === 'radio') role = 'radio';
        else if (type === 'range') role = 'slider';
        else if (type === 'button' || type === 'submit' || type === 'reset') role = 'button';
        else role = 'textbox';
      } else if (el.getAttribute('role')) role = el.getAttribute('role');
      else if (el.isContentEditable) role = 'textbox';
      let label = el.getAttribute('aria-label') || '';
      if (!norm(label)) label = el.innerText || '';
      if (!norm(label)) label = el.getAttribute('placeholder') || el.getAttribute('title') || '';
      return JSON.stringify({ role: role, label: norm(label).slice(0, 200) });
    }"#;
    let res = element.call_js_fn(js, false).await.map_err(|e| {
        ierr!(
            "无法校验元素引用: {}",
            "Failed to verify the element ref: {}",
            e
        )
    })?;
    let payload = res.result.value.as_ref().and_then(|v| v.as_str());
    let Some(payload) = payload else {
        return Err(stale_ref_error("unknown"));
    };
    let parsed: serde_json::Value = serde_json::from_str(payload).map_err(|e| {
        ierr!(
            "元素校验结果解析失败: {}",
            "Failed to parse the element check: {}",
            e
        )
    })?;
    let role = parsed
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let label = parsed
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if role != info.role {
        return Err(ierr!(
            "元素角色已变化（快照为 {}，当前为 {}），引用已失效；请重新快照",
            "The element role changed (snapshot: {}, now: {}), so the ref is stale; take a fresh snapshot",
            info.role,
            role
        ));
    }
    let expected = sanitize(&info.label, 200);
    let actual = sanitize(label, 200);
    if !expected.is_empty() && !actual.is_empty() && expected != actual {
        return Err(ierr!(
            "元素文字已变化（快照为 \"{}\"，当前为 \"{}\"），引用已失效；请重新快照",
            "The element label changed (snapshot: \"{}\", now: \"{}\"), so the ref is stale; take a fresh snapshot",
            expected,
            actual
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> SnapshotData {
        SnapshotData {
            url: "https://example.com/a?token=secret#frag".into(),
            title: "Example".into(),
            ready_state: "complete".into(),
            viewport: Viewport { w: 1440, h: 900 },
            scroll: ScrollPos { x: 0, y: 12 },
            elements: vec![
                SnapshotElement {
                    r#ref: "e1".into(),
                    role: "button".into(),
                    label: "Save".into(),
                    tag: "BUTTON".into(),
                    href: None,
                    value: None,
                    disabled: false,
                },
                SnapshotElement {
                    r#ref: "e2".into(),
                    role: "link".into(),
                    label: "Docs".into(),
                    tag: "A".into(),
                    href: Some("/docs?x=1".into()),
                    value: None,
                    disabled: true,
                },
                SnapshotElement {
                    r#ref: "e3".into(),
                    role: "textbox".into(),
                    label: "Password".into(),
                    tag: "INPUT".into(),
                    href: None,
                    value: Some("***".into()),
                    disabled: false,
                },
                SnapshotElement {
                    r#ref: "e4".into(),
                    role: "checkbox".into(),
                    label: "Remember me".into(),
                    tag: "INPUT".into(),
                    href: None,
                    value: Some("checked".into()),
                    disabled: false,
                },
            ],
            text: "Hello page".into(),
            error: None,
        }
    }

    #[test]
    fn format_renders_refs_markers_and_redacted_urls() {
        let tabs = vec![
            TabInfo {
                id: "t1".into(),
                title: "One".into(),
                url: "https://example.com/a?token=secret".into(),
                active: true,
            },
            TabInfo {
                id: "t2".into(),
                title: "Two".into(),
                url: "https://example.com/b".into(),
                active: false,
            },
        ];
        let out = format(&data(), &tabs, 0, SNAPSHOT_MAX_CHARS);
        assert!(
            out.starts_with("[Browser] https://example.com/a | title: Example"),
            "{out}"
        );
        assert!(
            !out.contains("token=secret"),
            "query strings are redacted: {out}"
        );
        assert!(out.contains("Tabs: [t1] One (active) | [t2] Two"), "{out}");
        assert!(
            out.contains("Viewport: 1440x900 | Scroll: 0,12 | readyState: complete"),
            "{out}"
        );
        assert!(out.contains("@e1 button \"Save\""), "{out}");
        // Relative hrefs stay relative (only the query is dropped): the model acts
        // through refs, and redact_url keeps the path that identifies the target.
        assert!(out.contains("@e2 link \"Docs\" href=/docs"), "{out}");
        assert!(
            out.contains("@e3 textbox \"Password\" value=\"***\""),
            "{out}"
        );
        assert!(!out.contains("secret"), "no secret leaks: {out}");
        assert!(
            out.contains("@e4 checkbox \"Remember me\" checked"),
            "{out}"
        );
        assert!(
            out.contains("@e2 link \"Docs\" href=/docs disabled"),
            "{out}"
        );
        assert!(out.contains("Visible text:\nHello page"), "{out}");
    }

    #[test]
    fn format_truncates_to_max_chars() {
        let mut d = data();
        d.text = "x".repeat(20_000);
        let out = format(&d, &[], 0, 500);
        assert!(
            out.chars().count() <= 600,
            "truncated: {}",
            out.chars().count()
        );
    }

    #[test]
    fn lookup_accepts_all_ref_forms_and_rejects_bad_ones() {
        let meta = meta_of(&data());
        assert_eq!(lookup_ref(&meta, "@e1").unwrap().role, "button");
        assert_eq!(lookup_ref(&meta, "e1").unwrap().role, "button");
        assert_eq!(lookup_ref(&meta, " 1 ").unwrap().role, "button");
        assert_eq!(lookup_ref(&meta, "4").unwrap().label, "Remember me");
        assert!(lookup_ref(&meta, "0").is_err());
        assert!(lookup_ref(&meta, "e99").is_err());
        assert!(lookup_ref(&meta, "@x").is_err());
    }

    #[test]
    fn empty_snapshot_is_marked() {
        let d = SnapshotData {
            url: "about:blank".into(),
            ..Default::default()
        };
        let out = format(&d, &[], 0, SNAPSHOT_MAX_CHARS);
        assert!(out.contains("Elements: (none)"), "{out}");
    }
}
