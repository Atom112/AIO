//! # Provider plugin system
//!
//! LobeHub-style architecture: each provider (OpenAI / Anthropic / Google Gemini / Ollama, etc.)
//! implements the [`ProviderPlugin`] trait, describing its specifics:
//! - endpoint URL construction rules
//! - HTTP auth headers (Bearer / x-goog-api-key / x-api-key / no auth)
//! - response JSON field mapping (`{data:[{id}]}` / `{models:[{name}]}` / `{data:[{id,display_name}]}`)
//! - hardcoded default model list used when fetching fails
//!
//! [`ProviderManager`] dispatches by host to the first matching plugin; with no match it falls back to [`openai_compat`].
//!
//! Mirrors the local-inference engine plugin shape of [`crate::plugins::engine`] (synchronous trait;
//! internal I/O is done by the caller within async commands), avoiding an `async_trait` dependency.

pub mod anthropic;
pub mod deepseek;
pub mod google;
pub mod ollama;
pub mod openai_compat;
pub mod opencode;
pub mod perplexity;

use crate::core::models::LiveModel;
use crate::ierr;
use std::sync::Arc;

/// Builds a reqwest client with timeout and proxy (shared implementation for all four plugins).
/// The user-agent carries the crate version, avoiding a hardcoded version drifting out of date across releases.
pub fn build_http_client(
    proxy_url: Option<&str>,
    timeout_secs: u64,
    provider_tag: &str,
) -> Result<reqwest::Client, String> {
    build_http_client_pinned(proxy_url, timeout_secs, provider_tag, None)
}

/// SEC-7: `build_http_client` with the DNS resolution pinned to a pre-validated
/// address. The connection-test request carries the user's real API key, so a
/// rebinding flip (benign A record at check time, metadata/internal at connect
/// time) must not be able to redirect it; `utils::ssrf` produces the pin pair.
pub fn build_http_client_pinned(
    proxy_url: Option<&str>,
    timeout_secs: u64,
    provider_tag: &str,
    pin: Option<(String, std::net::SocketAddr)>,
) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder()
        .user_agent(format!(
            "AIO-Desktop/{} ({}-provider)",
            env!("CARGO_PKG_VERSION"),
            provider_tag
        ))
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(timeout_secs));
    if let Some(p) = proxy_url {
        if !p.trim().is_empty() {
            let proxy = reqwest::Proxy::all(p)
                .map_err(|e| ierr!("代理 URL 非法: {}", "Invalid proxy URL: {}", e))?;
            b = b.proxy(proxy);
        }
    }
    if let Some((host, addr)) = pin {
        b = b.resolve(&host, addr);
    }
    b.build().map_err(|e| {
        ierr!(
            "构造 HTTP 客户端失败: {}",
            "Failed to build HTTP client: {}",
            e
        )
    })
}

/// Provider plugin trait - per-vendor API adapter
pub trait ProviderPlugin: Send + Sync {
    /// Machine identifier, e.g. "google" / "anthropic" / "openai_compat" / "ollama"
    fn identifier(&self) -> &'static str;

    /// Decides whether this plugin applies to the given api_url by matching its host
    fn matches(&self, api_url: &str) -> bool;

    /// Builds a reqwest client with timeout and proxy (default implementation = build_http_client with identifier as tag)
    fn build_client(
        &self,
        proxy_url: Option<&str>,
        timeout_secs: u64,
    ) -> Result<reqwest::Client, String> {
        build_http_client(proxy_url, timeout_secs, self.identifier())
    }

    /// Computes the list-models endpoint URL
    fn models_url(&self, api_url: &str) -> String;

    /// Attaches auth headers to the RequestBuilder
    fn apply_auth(&self, req: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder;

    /// Auth for the CHAT completions path — stage-4 item 5 (unified chat path exit).
    ///
    /// Distinct from [`apply_auth`] only where a provider runs two API surfaces:
    /// Google's model-list fetch hits the native Gemini endpoint (x-goog-api-key)
    /// while chat goes through the OpenAI-compat endpoint whose documented auth is
    /// Bearer; Anthropic sends its native headers on both. Default = the
    /// OpenAI-compat Bearer convention (empty key sends no header — local engines
    /// need none); Anthropic and Ollama override.
    fn apply_chat_auth(
        &self,
        req: reqwest::RequestBuilder,
        api_key: &str,
    ) -> reqwest::RequestBuilder {
        if api_key.is_empty() {
            req
        } else {
            req.bearer_auth(api_key)
        }
    }

    /// Attaches conversation-scoped session identity to the CHAT completions
    /// path (post-auth). Currently only OpenCode Go needs it: the gateway
    /// rejects session-less chat requests with `400 MissingSessionID` and uses
    /// the stable per-conversation ID for routing / prompt-cache locality.
    /// `session_id` is the caller's conversation identity (AIO topic id) when
    /// known; `None` marks conversation-less auxiliary calls (titles / BTW /
    /// memory pipeline) — plugins fall back to their own stable session.
    /// Default: no extra headers (every provider except OpenCode Go).
    fn apply_chat_session(
        &self,
        req: reqwest::RequestBuilder,
        _session_id: Option<&str>,
    ) -> reqwest::RequestBuilder {
        req
    }

    /// Whether assistant messages in tool-carrying conversations must carry
    /// their `reasoning_content` back to the API (harness round 3, real-world
    /// DeepSeek V4.1 Flash report: "thinks for tens of minutes, re-reads dozens
    /// of files, never acts").
    ///
    /// DeepSeek's documented tool-call contract makes the field the model's
    /// cross-round working memory — dropping it forces every round to re-think
    /// from scratch and re-read files to re-establish understanding. Default
    /// false: strict OpenAI schemas reject the unknown message field, so only
    /// providers documenting the contract opt in.
    fn roundtrip_reasoning_content(&self, _model: &str) -> bool {
        false
    }

    /// Provider-specific chat-body adjustments after the generic fields are set
    /// (model, messages, stream, tools, reasoning_effort). Runs on the streaming
    /// chat path only — the aux non-streaming paths stay provider-agnostic.
    ///
    /// DeepSeek's override maps the reasoning ladder onto its real one
    /// (low/high/max; upstream collapses medium→high) and actively disables
    /// thinking when the caller passes no effort — the documented
    /// `{"thinking":{"type":"disabled"}}` switch, without which the reasoning
    /// slider's "off" is a no-op (thinking defaults ON at high effort).
    /// Default: no-op.
    fn adjust_chat_body(
        &self,
        _body: &mut serde_json::Map<String, serde_json::Value>,
        _reasoning_effort: Option<&str>,
    ) {
    }

    /// Parses the JSON response into the unified LiveModel list
    fn parse_models(&self, body: &serde_json::Value) -> Vec<LiveModel>;

    /// Computes the chat completions endpoint URL (including provider-specific path prefixes).
    /// Default behavior: strip trailing slashes and any existing /chat/completions suffix, then append /chat/completions.
    /// Providers like Ollama can override this to insert prefixes such as /v1.
    fn chat_completions_url(&self, api_url: &str) -> String {
        let base = api_url
            .trim_end_matches('/')
            .replace("/chat/completions", "");
        format!("{}/chat/completions", base)
    }
}

/// Provider plugin manager: dispatches by host to the first matching plugin
pub struct ProviderManager {
    plugins: Vec<Arc<dyn ProviderPlugin>>,
}

impl ProviderManager {
    pub fn new() -> Self {
        let mut mgr = Self {
            plugins: Vec::new(),
        };
        // Registration order matters: dedicated plugins first; openai_compat must stay last as the fallback
        mgr.register(Arc::new(google::GoogleProvider));
        mgr.register(Arc::new(anthropic::AnthropicProvider));
        mgr.register(Arc::new(deepseek::DeepSeekProvider));
        mgr.register(Arc::new(ollama::OllamaProvider));
        mgr.register(Arc::new(opencode::OpenCodeProvider));
        mgr.register(Arc::new(perplexity::PerplexityProvider));
        mgr.register(Arc::new(openai_compat::OpenAICompatProvider));
        mgr
    }

    pub fn register(&mut self, plugin: Arc<dyn ProviderPlugin>) {
        self.plugins.push(plugin);
    }

    /// Finds the first plugin matching the api_url; returns the last one when nothing matches (openai_compat fallback).
    /// Stage-4 item 5: returns an OWNED Arc clone, so the plugin outlives the manager —
    /// the historic `boxed_for_url` second registry (identifier → rebuild a Box, one
    /// more list to touch per new plugin, and it silently mis-dispatched plugins that
    /// were registered but not re-mapped) is gone: registering in [`ProviderManager::new`]
    /// is now the single list.
    pub fn for_url(&self, api_url: &str) -> Arc<dyn ProviderPlugin> {
        self.plugins
            .iter()
            .find(|p| p.matches(api_url))
            .cloned()
            .unwrap_or_else(|| {
                self.plugins
                    .last()
                    .expect("at least one provider plugin must be registered")
                    .clone()
            })
    }
}

#[cfg(test)]
mod manager_tests {
    use super::*;

    /// Registration order invariant: openai_compat (the fallback) must always stay last.
    /// for_url's fallback logic assumes the last plugin is openai_compat; changing the order silently misdispatches.
    #[test]
    fn openai_compat_stays_last() {
        let mgr = ProviderManager::new();
        let last = mgr.plugins.last().unwrap();
        assert_eq!(last.identifier(), "openai_compat");
        // A generic URL must dispatch to the fallback
        assert_eq!(
            mgr.for_url("https://api.example.com/v1").identifier(),
            "openai_compat"
        );
    }

    /// PROV-5 regression: look-alike hosts must NOT claim the native plugins —
    /// the historic whole-string `contains` dispatch sent x-api-key (Anthropic)
    /// and Bearer credentials to foreign hosts like `api.anthropic.com.evil.io`.
    /// They must fall through to the openai_compat fallback (whose auth is
    /// whatever the user configured for that URL, never a native header set).
    #[test]
    fn lookalike_hosts_do_not_claim_native_plugins() {
        let mgr = ProviderManager::new();
        assert_eq!(
            mgr.for_url("https://api.anthropic.com.evil.io/v1")
                .identifier(),
            "openai_compat"
        );
        assert_eq!(
            mgr.for_url("https://generativelanguage.googleapis.com.evil.io/v1beta")
                .identifier(),
            "openai_compat"
        );
        // The genuine hosts still dispatch to their native plugins.
        assert_eq!(
            mgr.for_url("https://api.anthropic.com/v1").identifier(),
            "anthropic"
        );
        assert_eq!(
            mgr.for_url("https://generativelanguage.googleapis.com/v1beta")
                .identifier(),
            "google"
        );
    }

    /// Stage-4 item 5 regression: a newly registered plugin takes effect
    /// immediately via for_url, and the returned Arc outlives the manager. The
    /// old boxed_for_url second registry (identifier → rebuild a Box) knew
    /// nothing about new plugins — the same URL silently rebuilt the
    /// openai_compat fallback (mis-dispatch), a structural flaw of the dual
    /// registry.
    struct TestProvider;
    impl ProviderPlugin for TestProvider {
        fn identifier(&self) -> &'static str {
            "test_provider"
        }
        fn matches(&self, api_url: &str) -> bool {
            api_url.contains("test.example.com")
        }
        fn models_url(&self, api_url: &str) -> String {
            format!("{api_url}/models")
        }
        fn apply_auth(
            &self,
            req: reqwest::RequestBuilder,
            _api_key: &str,
        ) -> reqwest::RequestBuilder {
            req
        }
        fn parse_models(&self, _body: &serde_json::Value) -> Vec<LiveModel> {
            Vec::new()
        }
    }

    #[test]
    fn for_url_dispatches_newly_registered_plugin_without_a_second_registry() {
        let mut mgr = ProviderManager::new();
        mgr.register(Arc::new(TestProvider));
        let plugin = mgr.for_url("https://test.example.com/v1");
        assert_eq!(plugin.identifier(), "test_provider");
        // The Arc clone outlives the manager (the reason boxed_for_url existed)
        drop(mgr);
        assert_eq!(plugin.identifier(), "test_provider");
        assert_eq!(
            plugin.chat_completions_url("https://test.example.com/v1"),
            "https://test.example.com/v1/chat/completions"
        );
    }
}

/// PROV-5: host-suffix match against the URL authority.
/// The historic whole-string `contains` dispatch let look-alike hosts
/// (`api.anthropic.com.evil.io`) claim the native plugin and receive its auth
/// headers (x-api-key / Bearer) — credential leakage to a foreign host. The
/// host must equal `host` or be a subdomain of it; a URL that cannot be parsed
/// claims no dedicated plugin (falls through to openai_compat).
pub fn url_host_matches(api_url: &str, host: &str) -> bool {
    let parsed = if api_url.contains("://") {
        url::Url::parse(api_url)
    } else {
        url::Url::parse(&format!("https://{api_url}"))
    };
    match parsed
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_lowercase()))
    {
        Some(h) => h == host || h.ends_with(&format!(".{host}")),
        None => false,
    }
}

/// Strips the query string and fragment from a URL (PROV-11): Gemini-style auth puts
/// the API key in `?key=…`, and full URLs otherwise end up verbatim in toasts and
/// logs when errors are echoed. Non-URL input is returned unchanged.
pub fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => {
            let mut out = format!(
                "{}://{}",
                parsed.scheme(),
                parsed.host_str().unwrap_or("host")
            );
            if let Some(port) = parsed.port() {
                out = format!("{out}:{port}");
            }
            out.push_str(parsed.path());
            out
        }
        Err(_) => url.to_string(),
    }
}

/// Replaces every URL embedded in free-form text (error bodies, reqwest Display
/// strings) with its redacted form (PROV-11) — credentials in query strings never
/// reach the UI or the logs.
pub fn redact_urls_in(text: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#"https?://[^\s'"<>()\[\]]+"#).expect("固定 URL 正则必然编译成功")
    });
    re.replace_all(text, |caps: &regex::Captures| redact_url(&caps[0]))
        .into_owned()
}

/// Classifies a reqwest error into a user-friendly message (locale-aware).
/// PROV-11: `host` may actually be a full request URL (callers pass api_url), and
/// reqwest's Display carries the complete URL — both are redacted before display.
pub fn classify_reqwest_error(err: &reqwest::Error, host: &str) -> String {
    let host = redact_url(host);
    if err.is_timeout() {
        ierr!(
            "请求超时 ({}): 请检查网络或代理设置",
            "Request timed out ({}): check your network or proxy settings",
            host
        )
    } else if err.is_connect() {
        ierr!(
            "网络无法访问 {}: 请检查网络或配置代理 (proxyUrl)",
            "Cannot reach {}: check your network or configure a proxy (proxyUrl)",
            host
        )
    } else if err.is_request() {
        ierr!(
            "请求错误 ({}): {}",
            "Request error ({}): {}",
            host,
            redact_urls_in(&err.to_string())
        )
    } else {
        ierr!(
            "HTTP 客户端错误: {}",
            "HTTP client error: {}",
            redact_urls_in(&err.to_string())
        )
    }
}

/// Standard timeout
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
/// Shorter timeout for connection tests
pub const TEST_TIMEOUT_SECS: u64 = 20;

/// Unix seconds timestamp -> YYYY-MM-DD (for the OpenAI `created` field).
/// Single source of truth: implemented in utils::time.
pub fn unix_to_ymd(secs: i64) -> Option<String> {
    crate::utils::time::unix_to_ymd(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unix_to_ymd() {
        // 2025-01-01 00:00:00 UTC = 1735689600
        assert_eq!(unix_to_ymd(1_735_689_600), Some("2025-01-01".to_string()));
        // 2000-01-01 00:00:00 UTC = 946684800
        assert_eq!(unix_to_ymd(946_684_800), Some("2000-01-01".to_string()));
        // 1970-01-01 00:00:00 UTC = 0
        assert_eq!(unix_to_ymd(0), Some("1970-01-01".to_string()));
    }

    /// PROV-11: URLs echoed in error text are redacted before display — the
    /// query string (Gemini `?key=…`) never reaches toasts or logs.
    #[test]
    fn url_redaction_strips_credentials() {
        assert_eq!(
            redact_url(
                "https://generativelanguage.googleapis.com/v1beta/models?key=AIzaSyVERYSECRET"
            ),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            redact_url("http://localhost:8080/v1/chat"),
            "http://localhost:8080/v1/chat"
        );
        // Non-URL input passes through unchanged
        assert_eq!(redact_url("api.example.com"), "api.example.com");
        // Embedded URLs inside free-form error text are redacted in place
        let text =
            "error sending request for url (https://x.example.com/v1?q=SECRET) after 3 tries";
        assert_eq!(
            redact_urls_in(text),
            "error sending request for url (https://x.example.com/v1) after 3 tries"
        );
        assert!(
            redact_urls_in(text).contains("error sending request"),
            "重试逻辑依赖的错误子串必须保留"
        );
        // Text without URLs is untouched
        assert_eq!(redact_urls_in("plain error"), "plain error");
    }
}
