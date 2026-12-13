//! Bounded, policy-checked HTTP fetching for URLs that cross a trust boundary.
//!
//! Static URL checks (`url_validation`) plus runtime DNS pinning (`ssrf`) are
//! applied on every redirect hop; the response body is capped by the caller.
//! Every new outbound fetcher that consumes a model-written or otherwise
//! untrusted URL must go through this helper instead of a raw `reqwest::Client`.

use crate::utils::ssrf::{resolve_pinned, ConnectPolicy, ResolveOutcome};
use crate::utils::url_validation::{validate_http_url, HttpUrlOptions};

/// Hard cap on redirect hops (matches web_fetch's documented behavior).
const MAX_REDIRECTS: u32 = 5;

/// Body/timeout bounds for one fetch.
pub struct FetchLimits {
    pub max_bytes: usize,
    pub timeout: std::time::Duration,
}

impl FetchLimits {
    fn client(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(self.timeout)
            .user_agent(crate::core::http::user_agent())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("构建 HTTP client 失败")
    }
}

/// Who controls the URL decides how strict the egress policy is.
///
/// Model-controlled egress (agent tool output, generated-image URLs): static
/// checks forbid localhost/private hosts and runtime resolution is pinned to
/// public unicast addresses only. User-configured endpoints (local engines,
/// MCP servers) do NOT go through this helper — they call
/// `ssrf::resolve_pinned` with `ConnectPolicy::AllowLocalNoMetadata` directly;
/// add a `UserConfigured` variant here only when such a caller needs bounded
/// redirect+body handling.
pub enum FetchPolicy {
    /// Public unicast only.
    ModelControlled,
}

impl FetchPolicy {
    fn static_options(&self) -> HttpUrlOptions {
        match self {
            // HTTP allowed: image hosts exist on plain http; localhost is NOT.
            Self::ModelControlled => HttpUrlOptions::default(),
        }
    }

    fn connect_policy(&self) -> ConnectPolicy {
        match self {
            Self::ModelControlled => ConnectPolicy::PublicOnly,
        }
    }
}

/// Resolves a redirect Location (relative paths supported) to an absolute URL.
pub(crate) fn resolve_redirect(base: &str, location: &str) -> Option<String> {
    url::Url::parse(base)
        .ok()?
        .join(location)
        .ok()
        .map(|u| u.to_string())
}

/// GET `url`, following at most 5 redirects. Returns (content_type, bytes).
///
/// Every hop is statically validated against the policy and DNS-pinned via
/// `ssrf::resolve_pinned`. The body is read incrementally and aborted at
/// `limits.max_bytes` — never buffered whole. Default content type is
/// `application/octet-stream`; the caller decides safety.
pub async fn fetch_bytes(
    url: &str,
    policy: FetchPolicy,
    limits: FetchLimits,
) -> Result<(String, Vec<u8>), String> {
    let client = limits.client();
    let mut current = url.to_string();
    for _hop in 0..=MAX_REDIRECTS {
        validate_http_url(&current, &policy.static_options()).map_err(|e| e.to_string())?;

        let parsed = url::Url::parse(&current).map_err(|e| e.to_string())?;
        let hop_client = match resolve_pinned(&parsed, policy.connect_policy()).await {
            ResolveOutcome::Rejected(msg) => return Err(msg),
            ResolveOutcome::Pinned { host, addr } => reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(limits.timeout)
                .user_agent(crate::core::http::user_agent())
                .redirect(reqwest::redirect::Policy::none())
                .resolve(&host, addr)
                .build()
                .map_err(|e| e.to_string())?,
            // IP literals cannot rebind; a DNS outage fails the connect anyway.
            ResolveOutcome::LiteralOk | ResolveOutcome::DnsUnavailable(_) => client.clone(),
        };

        let mut resp = hop_client
            .get(&current)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    crate::ierr!(
                        "重定向缺少 Location 头",
                        "Redirect is missing the Location header"
                    )
                })?;
            current = resolve_redirect(&current, loc).ok_or_else(|| {
                crate::ierr!(
                    "无法解析重定向地址",
                    "Failed to resolve the redirect address"
                )
            })?;
            continue;
        }
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        // Incremental read with the cap — a hostile/huge response cannot OOM.
        if let Some(len) = resp.content_length() {
            if len as usize > limits.max_bytes {
                return Err(format!("响应体超出上限（{len}B > {}B）", limits.max_bytes));
            }
        }
        let mut body: Vec<u8> = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > limits.max_bytes {
                        return Err(format!("响应体超出上限（已读 > {}B）", limits.max_bytes));
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => return Err(e.to_string()),
            }
        }
        return Ok((content_type, body));
    }
    Err(crate::ierr!(
        "重定向次数超过上限 (5)",
        "Redirect limit exceeded (5)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_redirect_supports_relative_locations() {
        assert_eq!(
            resolve_redirect("https://a.example/x/y", "z"),
            Some("https://a.example/x/z".to_string())
        );
        assert_eq!(
            resolve_redirect("https://a.example/x/y", "https://b.example/w"),
            Some("https://b.example/w".to_string())
        );
        assert_eq!(
            resolve_redirect("https://a.example/x/", "../q"),
            Some("https://a.example/q".to_string())
        );
    }

    #[tokio::test]
    async fn model_controlled_rejects_loopback_before_connecting() {
        let err = fetch_bytes(
            "http://127.0.0.1:9/x.png",
            FetchPolicy::ModelControlled,
            FetchLimits {
                max_bytes: 1024,
                timeout: std::time::Duration::from_secs(1),
            },
        )
        .await
        .unwrap_err();
        // The static check rejects bare-IP and localhost hosts outright (the
        // DNS-pinned PublicOnly policy is the second layer for named hosts).
        assert!(
            err.to_lowercase().contains("loopback")
                || err.contains("内网")
                || err.contains("私")
                || err.contains("本地")
                || err.contains("IP 地址"),
            "expected loopback/IP rejection, got: {err}"
        );
    }

    #[tokio::test]
    async fn user_configured_policy_still_rejects_cloud_metadata() {
        // The helper itself only exposes ModelControlled; user-configured
        // callers use ssrf::resolve_pinned directly — pin the invariant that
        // metadata ranges are never reachable under any policy.
        let parsed = url::Url::parse("http://169.254.169.254/latest/meta-data").expect("parse");
        let outcome = resolve_pinned(&parsed, ConnectPolicy::AllowLocalNoMetadata).await;
        assert!(
            matches!(outcome, ResolveOutcome::Rejected(_)),
            "metadata endpoint must be rejected under AllowLocalNoMetadata"
        );
    }

    #[tokio::test]
    async fn invalid_scheme_is_rejected() {
        let err = fetch_bytes(
            "ftp://example.com/x.png",
            FetchPolicy::ModelControlled,
            FetchLimits {
                max_bytes: 1024,
                timeout: std::time::Duration::from_secs(1),
            },
        )
        .await
        .unwrap_err();
        assert!(!err.is_empty());
    }
}
