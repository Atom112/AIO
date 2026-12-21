//! Navigation URL policy for the browser tools.
//!
//! Best-effort static check, **not** a sandbox: it validates the requested URL
//! and the final top-level URL, but redirects, popups and page scripts can still
//! reach other origins. The real boundary is the isolated persistent profile plus
//! the per-call user approval.
//!
//! Rules:
//! - `about:blank` is always allowed (the initial tab).
//! - `http`/`https` only; credentials in the URL are refused (they would be
//!   echoed into approval prompts and logs).
//! - Cloud metadata endpoints are always refused.
//! - An empty `allowedOrigins` allows every other host, loopback and private
//!   addresses included.
//! - A non-empty `allowedOrigins` allows only those exact origins.
//!
//! DNS rebinding is out of scope for a static string check; the approval prompt
//! remains the boundary.

use url::Url;

use crate::core::browser::BrowserConfig;
use crate::ierr;

/// Cloud metadata endpoints refused regardless of configuration.
const METADATA_HOSTS: &[&str] = &[
    "169.254.169.254",
    "metadata.google.internal",
    "100.100.100.200",
    "fd00:ec2::254",
    "fd00:ec2::254/",
];

/// Validate + normalize a navigation target.
///
/// Returns the URL to navigate to (trimmed, unchanged semantics — the browser
/// needs the path/query even though display/logging redacts them).
pub fn validate_navigation_url(raw: &str, cfg: &BrowserConfig) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ierr!("URL 不能为空", "URL must not be empty"));
    }
    if trimmed == "about:blank" {
        return Ok(trimmed.to_string());
    }
    let parsed =
        Url::parse(trimmed).map_err(|e| ierr!("URL 解析失败: {}", "Failed to parse URL: {}", e))?;
    match parsed.scheme() {
        "http" | "https" => {}
        "about" => {
            return Err(ierr!(
                "只允许 about:blank，不支持其他 about: 页面",
                "Only about:blank is allowed; other about: pages are not supported"
            ))
        }
        other => {
            return Err(ierr!(
                "不支持的协议: {}（仅允许 http/https 与 about:blank）",
                "Unsupported scheme: {} (only http/https and about:blank are allowed)",
                other
            ))
        }
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ierr!("URL 必须包含 host", "URL must contain a host"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ierr!(
            "URL 不能包含用户名或密码",
            "URL must not contain a username or password"
        ));
    }

    let host_lower = host.to_ascii_lowercase();
    let bare_ip = host_lower
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host_lower);
    if METADATA_HOSTS.contains(&host_lower.as_str()) || METADATA_HOSTS.contains(&bare_ip) {
        return Err(ierr!(
            "不允许访问云 metadata 服务地址",
            "Access to cloud metadata service addresses is not allowed"
        ));
    }

    let origin = parsed.origin().ascii_serialization();
    // An empty allowlist means no origin restriction (metadata stays blocked above).
    if !cfg.allowed_origins.is_empty() && !cfg.allowed_origins.iter().any(|o| o == &origin) {
        return Err(ierr!(
            "URL {} 不在浏览器设置的允许 URL 列表中",
            "URL {} is not in the allowed URLs list in Browser settings",
            origin
        ));
    }
    Ok(trimmed.to_string())
}

/// Display/log form of a URL: query and fragment stripped, credential-free.
/// Used everywhere a URL is echoed to the model or an approval prompt.
pub fn redact_url(raw: &str) -> String {
    let trimmed = raw.trim();
    match Url::parse(trimmed) {
        Ok(mut parsed) => {
            parsed.set_query(None);
            parsed.set_fragment(None);
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            let mut s = parsed.to_string();
            // `Url::to_string` keeps the trailing slash for origin-only URLs,
            // which is fine and unambiguous; never let an empty url slip through.
            if s.is_empty() {
                s = "/".into();
            }
            s
        }
        Err(_) => {
            let cut = trimmed
                .find(['?', '#'])
                .map(|i| &trimmed[..i])
                .unwrap_or(trimmed);
            crate::utils::truncate::truncate_chars_head(cut, 300)
        }
    }
}

/// `scheme://host[:port]` of a URL, `None` when unparsable or hostless.
pub fn origin_of(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    parsed.host_str()?;
    Some(parsed.origin().ascii_serialization())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(origins: &[&str]) -> BrowserConfig {
        BrowserConfig {
            allowed_origins: origins.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn public_https_allowed() {
        assert!(validate_navigation_url("https://example.com/x", &cfg(&[])).is_ok());
    }

    #[test]
    fn loopback_allowed_without_allowlist() {
        assert!(validate_navigation_url("http://localhost:8000", &cfg(&[])).is_ok());
        assert!(validate_navigation_url("http://127.0.0.1:3000/x", &cfg(&[])).is_ok());
        assert!(validate_navigation_url("http://[::1]:3000/x", &cfg(&[])).is_ok());
    }

    #[test]
    fn private_url_allowed_without_allowlist_and_scoped_by_it() {
        let url = "http://192.168.1.10:3000/dev";
        assert!(validate_navigation_url(url, &cfg(&[])).is_ok());
        assert!(validate_navigation_url("http://intranet.lan/x", &cfg(&[])).is_ok());
        assert!(validate_navigation_url(url, &cfg(&["http://192.168.1.10:3000"])).is_ok());
        // A different port is a different origin.
        assert!(validate_navigation_url(url, &cfg(&["http://192.168.1.10:4000"])).is_err());
        assert!(
            validate_navigation_url("http://intranet.lan/x", &cfg(&["https://example.com"]))
                .is_err()
        );
    }

    #[test]
    fn metadata_always_blocked() {
        assert!(validate_navigation_url(
            "http://169.254.169.254/latest/meta-data",
            &cfg(&["http://169.254.169.254"])
        )
        .is_err());
    }

    #[test]
    fn non_web_schemes_blocked() {
        for url in [
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "data:text/html,x",
            "vbscript:msgbox(1)",
            "chrome://settings",
            "devtools://devtools/bundled/inspector.html",
            "about:history",
        ] {
            assert!(
                validate_navigation_url(url, &cfg(&[])).is_err(),
                "{url} must be rejected"
            );
        }
        assert!(validate_navigation_url("about:blank", &cfg(&[])).is_ok());
    }

    #[test]
    fn allowlist_tightens_public_hosts_and_rejects_suffix_attack() {
        let c = cfg(&["https://example.com"]);
        assert!(validate_navigation_url("https://example.com/a", &c).is_ok());
        assert!(validate_navigation_url("https://example.com.evil.test/a", &c).is_err());
        assert!(validate_navigation_url("https://example.org/a", &c).is_err());
        // Loopback is tightened too once the allowlist is non-empty.
        assert!(validate_navigation_url("http://localhost:8000", &c).is_err());
        // about:blank bypasses the allowlist (the initial empty tab).
        assert!(validate_navigation_url("about:blank", &c).is_ok());
    }

    #[test]
    fn credentials_rejected() {
        assert!(validate_navigation_url("https://u:p@example.com", &cfg(&[])).is_err());
    }

    #[test]
    fn redaction_drops_query_and_fragment() {
        assert_eq!(
            redact_url("https://example.com/a/b?token=secret#frag"),
            "https://example.com/a/b"
        );
        assert_eq!(
            redact_url("https://u:p@example.com/x"),
            "https://example.com/x"
        );
        assert_eq!(redact_url("not a url?x=1"), "not a url");
    }

    #[test]
    fn origin_of_extracts_scheme_host_port() {
        assert_eq!(
            origin_of("https://example.com:8443/x?q=1"),
            Some("https://example.com:8443".into())
        );
        assert_eq!(origin_of("about:blank"), None);
    }
}
