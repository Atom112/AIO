//! Ollama provider plugin (local inference)
//!
//! Endpoint spec:
//! - URL: `${base}/api/tags`
//! - Auth: none (local service)
//! - Response: `{models: [{name, ...}]}` - the field is `name`, the outer key is `models`
//!
//! Match rule: URL contains port `11434` or the `ollama` keyword
//!
//! Reference: LobeHub `packages/model-runtime/src/providers/ollama/index.ts:80-95`

use reqwest::RequestBuilder;

use super::ProviderPlugin;
use crate::core::models::LiveModel;

pub struct OllamaProvider;

impl ProviderPlugin for OllamaProvider {
    fn identifier(&self) -> &'static str {
        "ollama"
    }

    fn matches(&self, api_url: &str) -> bool {
        // Only claims unambiguous Ollama signatures: default port 11434 or "ollama" in the host/id.
        // Claiming any localhost/127.0.0.1 would misclassify local OpenAI-compatible
        // endpoints (LM Studio, llama.cpp server, text-generation-webui) as Ollama
        // and send /api/tags to the wrong endpoint (local engines use the engine_type direct path).
        // PROV-5: both tokens are now checked against the PARSED URL — the historic
        // whole-string `contains` also matched "11434"/"ollama" anywhere in paths/queries.
        let parsed = if api_url.contains("://") {
            url::Url::parse(api_url)
        } else {
            url::Url::parse(&format!("https://{api_url}"))
        };
        match parsed {
            Ok(u) => {
                let port_is_ollama = u.port() == Some(11434);
                let host_has_ollama = u
                    .host_str()
                    .map(|h| h.to_lowercase().contains("ollama"))
                    .unwrap_or(false);
                port_is_ollama || host_has_ollama
            }
            Err(_) => false,
        }
    }

    fn models_url(&self, api_url: &str) -> String {
        format!("{}/api/tags", api_url.trim_end_matches('/'))
    }

    fn apply_auth(&self, req: RequestBuilder, _api_key: &str) -> RequestBuilder {
        // Ollama has no auth
        req
    }

    /// Stage-4 item 5 (unified chat path exit): no auth on the /v1 OpenAI-compat chat
    /// endpoint either (the historic chat path sent a meaningless empty Bearer).
    fn apply_chat_auth(&self, req: RequestBuilder, _api_key: &str) -> RequestBuilder {
        req
    }

    fn chat_completions_url(&self, api_url: &str) -> String {
        let base = api_url.trim_end_matches('/');
        // Ollama's OpenAI-compatible endpoint lives under the /v1 path
        if base.ends_with("/v1") {
            format!("{}/chat/completions", base)
        } else {
            format!("{}/v1/chat/completions", base)
        }
    }

    fn parse_models(&self, body: &serde_json::Value) -> Vec<LiveModel> {
        let arr = body
            .get("models")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();
        arr.iter()
            .filter_map(|m| {
                let id = m.get("name").and_then(|x| x.as_str())?.to_string();
                Some(LiveModel {
                    id,
                    owned_by: "ollama".to_string(),
                    display_name: None,
                    released_at: None,
                })
            })
            .collect()
    }
}
