//! Micro-app manifest (`aio.app.json`): the contract between a community app and AIO.
//!
//! The manifest is the only place an app declares what it wants: its identity, its UI
//! mode, and the capabilities the host may grant. Everything the host enforces later
//! (bridge dispatch, CSP, UI shell) derives from this file, so validation here is the
//! first security boundary — an unknown capability or a path-like `entry` is rejected
//! before anything is copied to disk.
//!
//! Deliberately minimal for v1: no network allowlist entries are accepted yet (`net.fetch`
//! is declared but not implemented), no lifecycle hooks, no bundled executables. Those are
//! the capabilities that would let an app act on its own, and the marketplace review model
//! (light hosting) assumes apps stay inside the host's sandbox.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Capability set the host understands. Anything outside this list fails install: an app
/// cannot smuggle in a capability the bridge would silently ignore, because a silent grant
/// would look like consent to the user while doing nothing.
pub(crate) const SUPPORTED_CAPABILITIES: &[&str] = &[
    "ai.chat",
    "ai.embed",
    "ai.image",
    "storage.kv",
    "storage.file",
    "vector.self",
    "net.fetch",
    "import.file",
    "export.file",
    "ui.notify",
    "ui.openLink",
    "ui.theme",
];

/// Hard caps for one installed bundle: a micro-app is a small UI, not a game engine.
pub(crate) const MAX_BUNDLE_BYTES: u64 = 20 * 1024 * 1024;
pub(crate) const MAX_BUNDLE_FILES: usize = 400;
pub(crate) const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// Extensions a bundle may contain: markup, styles, scripts, images and fonts. Enough for a
/// canvas UI; nothing that executes outside the WebView sandbox.
pub(crate) const ALLOWED_BUNDLE_EXTENSIONS: &[&str] = &[
    "html", "htm", "css", "js", "mjs", "json", "txt", "md", "svg", "png", "jpg", "jpeg", "webp",
    "gif", "woff", "woff2", "ttf", "otf",
];

/// How much of AIO's surface the app is allowed to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppUiMode {
    /// Renders inside the middle column; the host keeps the three-column frame.
    Panel,
    /// Full content area; the host still provides the window chrome, navigation and theme.
    Canvas,
    /// In-conversation card (future MCP Apps parity).
    Inline,
}

impl AppUiMode {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Canvas => "canvas",
            Self::Inline => "inline",
        }
    }
}

/// Localized display name (`{"zh-CN": "…", "en-US": "…"}`).
pub(crate) type AppNames = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUi {
    pub mode: AppUiMode,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppNetwork {
    /// Origins the app would like to reach. v1 accepts an empty list only.
    #[serde(default)]
    pub allow: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEngines {
    /// Minimum AIO version (informational in M0; enforced once the registry exists).
    #[serde(default)]
    pub aio: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppManifest {
    /// Globally unique, reverse-DNS style (`io.example.notebook`).
    pub id: String,
    pub name: AppNames,
    /// Store description, localized like `name`. Shown on the store detail page; an app
    /// without one is still installable but reads as a bare technical entry.
    #[serde(default)]
    pub description: AppNames,
    /// Publisher display name (a person or a team), shown on the detail page.
    #[serde(default)]
    pub author: Option<String>,
    /// Public project page; only http/https is accepted and it opens in the browser.
    #[serde(default)]
    pub homepage: Option<String>,
    /// SPDX-ish license label (`MIT`, `Apache-2.0`, …); a label, not a license file.
    #[serde(default)]
    pub license: Option<String>,
    /// Free-form discovery tags (`research`, `notes`, …).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Bundle-relative screenshots for the detail page (≤ 4, images only).
    #[serde(default)]
    pub screenshots: Vec<String>,
    pub version: String,
    /// Bundle-relative HTML entry (never absolute, never `..`).
    pub entry: String,
    pub ui: AppUi,
    /// Optional bundle-relative tile icon (png/svg/webp/jpg). The launcher falls back to a
    /// generated letter tile when absent, so icons are an affordance, not a requirement.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub network: AppNetwork,
    #[serde(default)]
    pub engines: Option<AppEngines>,
}

impl AppManifest {
    /// Parses and validates a manifest. Returns a user-facing (bilingual) error so the
    /// desktop can show why an app was refused instead of a bare parse failure.
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let manifest: Self = serde_json::from_str(raw).map_err(|e| {
            crate::ierr!(
                "aio.app.json 解析失败: {}",
                "Failed to parse aio.app.json: {}",
                e
            )
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), String> {
        if !is_valid_app_id(&self.id) {
            return Err(crate::ierr!(
                "微应用 ID 非法：{}（需为 3-64 位 a-z0-9.-_）",
                "Invalid app id: {} (expected 3-64 chars of a-z0-9.-_)",
                self.id
            ));
        }
        if !is_valid_version(&self.version) {
            return Err(crate::ierr!(
                "微应用版本号非法：{}",
                "Invalid app version: {}",
                self.version
            ));
        }
        if self.name.is_empty() {
            return Err(crate::ierr!(
                "微应用缺少名称（name 至少需要一个语言键）",
                "The app has no name (provide at least one locale key)"
            ));
        }
        if !is_safe_bundle_path(&self.entry) || !self.entry.ends_with(".html") {
            return Err(crate::ierr!(
                "微应用入口必须是相对的 .html 路径：{}",
                "The app entry must be a relative .html path: {}",
                self.entry
            ));
        }
        validate_store_metadata(self)?;
        if let Some(icon) = &self.icon {
            if !is_safe_bundle_path(icon) || !is_icon_extension(icon) {
                return Err(crate::ierr!(
                    "微应用图标必须是包内的 png/svg/webp/jpg 路径：{}",
                    "The app icon must be a bundle-relative png/svg/webp/jpg path: {}",
                    icon
                ));
            }
        }
        if self.capabilities.len() > 32 {
            return Err(crate::ierr!(
                "微应用声明的能力过多（上限 32）",
                "The app declares too many capabilities (max 32)"
            ));
        }
        let mut seen: Vec<&str> = Vec::new();
        for capability in &self.capabilities {
            if !SUPPORTED_CAPABILITIES.contains(&capability.as_str()) {
                // Bilingual by design: this string reaches the install dialog.
                return Err(crate::ierr!(
                    "未知能力：{}（可用能力：{}）",
                    "Unknown capability: {} (supported: {})",
                    capability,
                    SUPPORTED_CAPABILITIES.join(", ")
                ));
            }
            if seen.contains(&capability.as_str()) {
                return Err(crate::ierr!(
                    "能力重复声明：{}",
                    "Duplicate capability: {}",
                    capability
                ));
            }
            seen.push(capability);
        }
        if self
            .network
            .allow
            .iter()
            .any(|host| !host.trim().is_empty())
        {
            return Err(crate::ierr!(
                "v1 尚不接受外网访问声明（net.fetch 未实现）",
                "v1 does not accept network declarations yet (net.fetch is not implemented)"
            ));
        }
        Ok(())
    }
}

/// Caps for store metadata: a detail page, not a landing page.
const MAX_DESCRIPTION_CHARS: usize = 1000;
const MAX_AUTHOR_CHARS: usize = 120;
const MAX_LICENSE_CHARS: usize = 80;
const MAX_TAGS: usize = 8;
const MAX_TAG_CHARS: usize = 32;
const MAX_SCREENSHOTS: usize = 4;

/// Validates the store metadata block. Kept separate from the structural checks so the
/// rules read as one list (an app may omit all of it, but what it supplies must be sane).
fn validate_store_metadata(manifest: &AppManifest) -> Result<(), String> {
    if manifest.description.len() > 6 {
        return Err(crate::ierr!(
            "描述的语言条目过多（上限 6）",
            "Too many description locales (max 6)"
        ));
    }
    for (locale, text) in &manifest.description {
        if locale.trim().is_empty() {
            return Err(crate::ierr!(
                "描述的语言键不能为空",
                "A description locale key must not be empty"
            ));
        }
        if text.chars().count() > MAX_DESCRIPTION_CHARS {
            return Err(crate::ierr!(
                "描述过长（{} 超过 {} 字符）",
                "Description is too long ({} > {} characters)",
                text.chars().count(),
                MAX_DESCRIPTION_CHARS
            ));
        }
    }
    if let Some(author) = &manifest.author {
        if author.trim().is_empty() || author.chars().count() > MAX_AUTHOR_CHARS {
            return Err(crate::ierr!(
                "作者名需为 1-{} 字符",
                "Author must be 1-{} characters",
                MAX_AUTHOR_CHARS
            ));
        }
    }
    if let Some(homepage) = &manifest.homepage {
        let parsed = url::Url::parse(homepage).map_err(|_| {
            crate::ierr!(
                "主页地址无法解析：{}",
                "Homepage URL cannot be parsed: {}",
                homepage
            )
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(crate::ierr!(
                "主页地址只支持 http/https：{}",
                "Homepage must be http/https: {}",
                homepage
            ));
        }
    }
    if let Some(license) = &manifest.license {
        if license.trim().is_empty() || license.chars().count() > MAX_LICENSE_CHARS {
            return Err(crate::ierr!(
                "许可证标识需为 1-{} 字符",
                "License label must be 1-{} characters",
                MAX_LICENSE_CHARS
            ));
        }
    }
    if manifest.tags.len() > MAX_TAGS {
        return Err(crate::ierr!(
            "标签过多（上限 {}）",
            "Too many tags (max {})",
            MAX_TAGS
        ));
    }
    for tag in &manifest.tags {
        if tag.trim().is_empty() || tag.chars().count() > MAX_TAG_CHARS {
            return Err(crate::ierr!(
                "标签需为 1-{} 字符",
                "A tag must be 1-{} characters",
                MAX_TAG_CHARS
            ));
        }
    }
    if manifest.screenshots.len() > MAX_SCREENSHOTS {
        return Err(crate::ierr!(
            "截图过多（上限 {}）",
            "Too many screenshots (max {})",
            MAX_SCREENSHOTS
        ));
    }
    for shot in &manifest.screenshots {
        if !is_safe_bundle_path(shot) || !is_icon_extension(shot) {
            return Err(crate::ierr!(
                "截图必须是包内的图片路径：{}",
                "A screenshot must be a bundle-relative image path: {}",
                shot
            ));
        }
    }
    Ok(())
}

/// App ids become directory names and URL path segments: keep them boring.
pub(crate) fn is_valid_app_id(id: &str) -> bool {
    let len = id.len();
    if !(3..=64).contains(&len) {
        return false;
    }
    let mut chars = id.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let last_ok = id
        .chars()
        .last()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    first_ok
        && last_ok
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
}

/// `1.2.3`, optionally with `-pre` and/or `+build` semver suffixes.
/// Only path-safe ASCII is accepted: ids/versions become directory names.
pub(crate) fn is_valid_version(version: &str) -> bool {
    if version.is_empty() || version.len() > 64 {
        return false;
    }
    if !version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return false;
    }
    // Reject `..` outright; path separators are already excluded above.
    if version.contains("..") {
        return false;
    }
    let without_build = match version.split_once('+') {
        Some((core, build)) => {
            if build.contains('+') || !valid_semver_identifiers(build) {
                return false;
            }
            core
        }
        None => version,
    };
    let core = match without_build.split_once('-') {
        Some((core, pre)) => {
            if !valid_semver_identifiers(pre) {
                return false;
            }
            core
        }
        None => without_build,
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn valid_semver_identifiers(value: &str) -> bool {
    !value.is_empty()
        && value.split('.').all(|identifier| {
            !identifier.is_empty()
                && identifier
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// Rejects absolute paths, `..`, NUL bytes and Windows separators in bundle-relative paths.
pub(crate) fn is_safe_bundle_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 200 || path.contains('\0') {
        return false;
    }
    if path.starts_with('/') || path.starts_with('\\') || path.contains('\\') {
        return false;
    }
    // Windows drive letters ("c:").
    if path.len() > 1 && path.as_bytes()[1] == b':' {
        return false;
    }
    !path
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
}

/// Icon formats the launcher can render. SVG is allowed for crisp scaling; it is served
/// from the bundle origin, not inlined into the host page.
pub(crate) fn is_icon_extension(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "svg" | "webp" | "jpg" | "jpeg")
}

/// True when a bundle may contain this file extension.
pub(crate) fn is_allowed_bundle_extension(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ALLOWED_BUNDLE_EXTENSIONS.contains(&ext.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_json() -> serde_json::Value {
        serde_json::json!({
            "id": "io.aio.hello-echo",
            "name": { "zh-CN": "回声", "en-US": "Hello Echo" },
            "version": "0.1.0",
            "entry": "index.html",
            "ui": { "mode": "canvas" },
            "capabilities": ["ai.chat", "storage.kv"]
        })
    }

    #[test]
    fn accepts_a_minimal_manifest() {
        let m = AppManifest::parse(&manifest_json().to_string()).expect("valid manifest");
        assert_eq!(m.ui.mode, AppUiMode::Canvas);
        assert_eq!(m.name.get("zh-CN").map(String::as_str), Some("回声"));
    }

    #[test]
    fn rejects_unknown_capabilities() {
        let mut value = manifest_json();
        value["capabilities"] = serde_json::json!(["ai.chat", "fs.write"]);
        let err = AppManifest::parse(&value.to_string()).expect_err("unknown capability");
        assert!(err.contains("fs.write"));
    }

    #[test]
    fn rejects_path_like_entry_and_ids() {
        let mut value = manifest_json();
        value["entry"] = serde_json::json!("../index.html");
        assert!(AppManifest::parse(&value.to_string()).is_err());
        value["entry"] = serde_json::json!("index.html");
        value["id"] = serde_json::json!("../escape");
        assert!(AppManifest::parse(&value.to_string()).is_err());
    }

    #[test]
    fn rejects_network_declarations_in_v1() {
        let mut value = manifest_json();
        value["network"] = serde_json::json!({ "allow": ["https://example.com"] });
        assert!(AppManifest::parse(&value.to_string()).is_err());
    }

    #[test]
    fn icons_must_be_bundle_relative_images() {
        let mut value = manifest_json();
        value["icon"] = serde_json::json!("icon.png");
        assert!(AppManifest::parse(&value.to_string()).is_ok());
        value["icon"] = serde_json::json!("../icon.png");
        assert!(AppManifest::parse(&value.to_string()).is_err());
        value["icon"] = serde_json::json!("icon.exe");
        assert!(AppManifest::parse(&value.to_string()).is_err());
        assert!(is_icon_extension("a.svg"));
        assert!(!is_icon_extension("a.gif"));
    }

    #[test]
    fn store_metadata_is_validated() {
        let mut value = manifest_json();
        value["description"] =
            serde_json::json!({ "zh-CN": "研究笔记", "en-US": "Research notes" });
        value["author"] = serde_json::json!("Example Team");
        value["homepage"] = serde_json::json!("https://example.com/app");
        value["license"] = serde_json::json!("MIT");
        value["tags"] = serde_json::json!(["research", "notes"]);
        value["screenshots"] = serde_json::json!(["shots/a.png"]);
        let parsed = AppManifest::parse(&value.to_string()).expect("valid metadata");
        assert_eq!(parsed.tags.len(), 2);
        assert_eq!(parsed.screenshots.len(), 1);

        value["homepage"] = serde_json::json!("javascript:alert(1)");
        assert!(AppManifest::parse(&value.to_string()).is_err());
        value["homepage"] = serde_json::json!("https://example.com/app");
        value["screenshots"] = serde_json::json!(["../escape.png"]);
        assert!(AppManifest::parse(&value.to_string()).is_err());
        value["screenshots"] = serde_json::json!(["a.png", "b.png", "c.png", "d.png", "e.png"]);
        assert!(AppManifest::parse(&value.to_string()).is_err());
        value["screenshots"] = serde_json::json!(["a.exe"]);
        assert!(AppManifest::parse(&value.to_string()).is_err());
    }

    #[test]
    fn bundle_paths_and_extensions_are_checked() {
        assert!(is_safe_bundle_path("index.html"));
        assert!(is_safe_bundle_path("assets/app.js"));
        assert!(!is_safe_bundle_path("../index.html"));
        assert!(!is_safe_bundle_path("/etc/passwd"));
        assert!(!is_safe_bundle_path("c:/windows/x"));
        assert!(is_allowed_bundle_extension("a.png"));
        assert!(!is_allowed_bundle_extension("run.exe"));
        assert!(!is_allowed_bundle_extension("lib.so"));
    }

    #[test]
    fn version_validation_accepts_semver_and_rejects_path_segments() {
        for version in [
            "0.1.0",
            "1.2.3-beta.1",
            "2.0.0+build.5",
            "1.0.0-rc.1+build.7",
        ] {
            assert!(is_valid_version(version), "expected valid: {version}");
        }
        for version in [
            "",
            "1.0",
            "1.0.0.0",
            "1.0.0-../../x",
            "1.0.0/../x",
            "1.0.0+build/../../x",
            "1.0.0-",
            "1.0.0+",
            "1.0.0-a..b",
            "1.0.0:evil",
            "1.0.0-β",
        ] {
            assert!(!is_valid_version(version), "expected invalid: {version}");
        }
    }
}
