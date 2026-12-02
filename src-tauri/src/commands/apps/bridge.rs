//! Bridge dispatch: the only door between a sandboxed micro-app and the host.
//!
//! Every call is checked against the app's declared capabilities before anything runs, and
//! the implementation never accepts credentials or identities from the sandbox:
//! - `storage/*` is bound to the hosting app's id (see `AppsStore`);
//! - `ai/chat` uses the model connection the desktop selected; the app only supplies
//!   messages and receives text.
//!
//! M0 implements `storage.kv.*` and `ai/chat`. Other declared capabilities answer
//! `not_implemented` instead of silently succeeding: an app that believes it has network
//! access should fail visibly.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::store::AppKvEntry;
use super::AppsState;

/// Host-selected model connection for `ai/chat`. Supplied by the desktop, never by the app.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeModel {
    pub api_url: String,
    pub api_key: String,
    pub model_id: String,
}

/// Structured error returned inside `BridgeResponse`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeError {
    pub code: String,
    pub message: String,
}

/// JSON-RPC-ish reply envelope. The command itself answers `Ok` for app-level failures so
/// the AppHost can forward the code verbatim instead of parsing panic strings.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<BridgeError>,
}

impl BridgeResponse {
    pub(crate) fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub(crate) fn err(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(BridgeError {
                code: code.to_string(),
                message: message.into(),
            }),
        }
    }

    /// Bilingual denial (the message reaches the app's UI, which may show it to users).
    pub(crate) fn denied(code: &str, zh: &str, en: &str) -> Self {
        Self::err(code, crate::ierr!(zh, en))
    }
}

/// Capability a method belongs to (audit label).
pub(crate) fn capability_of(method: &str) -> &'static str {
    match method {
        "ai/chat" => "ai.chat",
        "ai/embed" => "ai.embed",
        "ai/image" => "ai.image",
        "storage/kv/get" | "storage/kv/set" | "storage/kv/del" | "storage/kv/list" => "storage.kv",
        "storage/file/read" | "storage/file/write" | "storage/file/list" => "storage.file",
        "vector/upsert" | "vector/query" | "vector/delete" | "vector/list" => "vector.self",
        "net/fetch" => "net.fetch",
        "import/file" => "import.file",
        "export/file" => "export.file",
        "ui/notify" => "ui.notify",
        "ui/openLink" => "ui.openLink",
        "ui/theme" => "ui.theme",
        _ => "unknown",
    }
}

/// Dispatches one bridge call.
#[allow(
    clippy::too_many_arguments,
    reason = "one bridge call: host handle, app state, identity, capability set, method, params, model, cancel"
)]
pub(crate) async fn dispatch(
    app: Option<&tauri::AppHandle>,
    state: &AppsState,
    app_id: &str,
    capabilities: &[String],
    method: &str,
    params: &Value,
    model: Option<&BridgeModel>,
    token: &CancellationToken,
) -> BridgeResponse {
    let capability = capability_of(method);
    if capability == "unknown" {
        return BridgeResponse::err(
            "method_not_found",
            format!("unknown bridge method: {method}"),
        );
    }
    if !capabilities.iter().any(|item| item == capability) {
        return BridgeResponse::denied(
            "capability_denied",
            "微应用未声明该能力",
            "The app did not declare this capability",
        );
    }
    if token.is_cancelled() {
        return BridgeResponse::err("cancelled", "cancelled");
    }

    match method {
        "storage/kv/get" => {
            let Some(key) = params.get("key").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "key is required");
            };
            match state.store.kv_get(app_id, key) {
                Ok(entry) => BridgeResponse::ok(json!({ "entry": entry.map(kv_json) })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "storage/kv/set" => {
            let Some(key) = params.get("key").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "key is required");
            };
            let Some(value) = params.get("value").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "value is required");
            };
            match state.store.kv_set(app_id, key, value) {
                Ok(updated_at) => BridgeResponse::ok(json!({ "updatedAt": updated_at })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "storage/kv/del" => {
            let Some(key) = params.get("key").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "key is required");
            };
            match state.store.kv_delete(app_id, key) {
                Ok(deleted) => BridgeResponse::ok(json!({ "deleted": deleted })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "storage/kv/list" => {
            let prefix = params.get("prefix").and_then(Value::as_str).unwrap_or("");
            match state.store.kv_list(app_id, prefix) {
                Ok(items) => BridgeResponse::ok(
                    json!({ "items": items.into_iter().map(kv_json).collect::<Vec<_>>() }),
                ),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "ai/image" => {
            let Some(model) = model else {
                return BridgeResponse::denied(
                    "model_unavailable",
                    "未选择模型",
                    "No model is selected",
                );
            };
            image(state, app_id, model, params, token).await
        }
        "ai/chat" => {
            let Some(model) = model else {
                return BridgeResponse::denied(
                    "model_unavailable",
                    "未配置可用模型",
                    "No model is configured",
                );
            };
            chat(state, capabilities, model, params, token).await
        }
        "storage/file/write" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "name is required");
            };
            let bytes = match decode_file_payload(params) {
                Ok(bytes) => bytes,
                Err(message) => return BridgeResponse::err("invalid_params", message),
            };
            match state.store.file_write(app_id, name, &bytes) {
                Ok(size) => BridgeResponse::ok(json!({ "name": name, "size": size })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "storage/file/read" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "name is required");
            };
            match state.store.file_read(app_id, name) {
                Ok(bytes) => BridgeResponse::ok(json!({
                    "name": name,
                    "size": bytes.len(),
                    // Base64 keeps the bridge JSON-safe for images/PDFs; the SDK decodes.
                    "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "storage/file/list" => match state.store.file_list(app_id) {
            Ok(items) => BridgeResponse::ok(json!({
                "items": items
                    .iter()
                    .map(|item| json!({
                        "name": item.name,
                        "size": item.size,
                        "modifiedAt": item.modified_at,
                    }))
                    .collect::<Vec<_>>(),
            })),
            Err(message) => BridgeResponse::err("storage_error", message),
        },
        "storage/file/delete" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "name is required");
            };
            match state.store.file_delete(app_id, name) {
                Ok(deleted) => BridgeResponse::ok(json!({ "deleted": deleted })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "ai/embed" => match app {
            Some(app) => embed(app, params, token).await,
            None => BridgeResponse::err("embedding_unavailable", "no host handle"),
        },
        "vector/upsert" => {
            let Some(id) = params.get("id").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "id is required");
            };
            let Some(text) = params.get("text").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "text is required");
            };
            let Some(vector) = parse_vector(params.get("vector")) else {
                return BridgeResponse::err("invalid_params", "vector must be an array of numbers");
            };
            let meta = params.get("meta").and_then(Value::as_str);
            match state.store.vector_upsert(app_id, id, text, &vector, meta) {
                Ok(()) => BridgeResponse::ok(json!({ "dim": vector.len() })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "vector/query" => {
            let Some(vector) = parse_vector(params.get("vector")) else {
                return BridgeResponse::err("invalid_params", "vector must be an array of numbers");
            };
            let top_k = params.get("topK").and_then(Value::as_u64).unwrap_or(10) as usize;
            match state.store.vector_query(app_id, &vector, top_k) {
                Ok(hits) => BridgeResponse::ok(json!({
                    "items": hits
                        .into_iter()
                        .map(|(id, text, score)| json!({ "id": id, "text": text, "score": score }))
                        .collect::<Vec<_>>(),
                })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "vector/delete" => {
            let Some(id) = params.get("id").and_then(Value::as_str) else {
                return BridgeResponse::err("invalid_params", "id is required");
            };
            match state.store.vector_delete(app_id, id) {
                Ok(deleted) => BridgeResponse::ok(json!({ "deleted": deleted })),
                Err(message) => BridgeResponse::err("storage_error", message),
            }
        }
        "vector/list" => match state.store.vector_list(app_id) {
            Ok(items) => BridgeResponse::ok(json!({
                "items": items
                    .into_iter()
                    .map(|(id, text, dim)| json!({ "id": id, "text": text, "dim": dim }))
                    .collect::<Vec<_>>(),
            })),
            Err(message) => BridgeResponse::err("storage_error", message),
        },
        // Host-side effects with a consent check: the AppHost performs the visible action
        // (toast / open link) only after this returns ok, so the grant stays authoritative.
        "ui/notify" | "ui/openLink" | "ui/theme" => BridgeResponse::ok(json!({ "accepted": true })),
        // Declared but not implemented yet: fail visibly instead of pretending.
        _ => BridgeResponse::err(
            "not_implemented",
            format!("{method} is not available in this AIO version"),
        ),
    }
}

/// Parses a vector from JSON numbers; `None` when any element is not finite.
fn parse_vector(value: Option<&Value>) -> Option<Vec<f32>> {
    let array = value?.as_array()?;
    let mut vector = Vec::with_capacity(array.len());
    for item in array {
        let number = item.as_f64()? as f32;
        if !number.is_finite() {
            return None;
        }
        vector.push(number);
    }
    Some(vector)
}

/// One embedding batch through the host's configured embedding model (`ai/embed`).
///
/// The model comes from the desktop's embedding configuration; when none is installed the
/// call fails with `embedding_unavailable` instead of returning empty vectors, so an app
/// can degrade to its own indexing strategy knowingly.
async fn embed(
    app: &tauri::AppHandle,
    params: &Value,
    token: &CancellationToken,
) -> BridgeResponse {
    let Some(texts) = params.get("texts").and_then(Value::as_array) else {
        return BridgeResponse::err("invalid_params", "texts must be an array");
    };
    if texts.is_empty() || texts.len() > 32 {
        return BridgeResponse::err("invalid_params", "texts must contain 1-32 items");
    }
    let mut normalized: Vec<String> = Vec::with_capacity(texts.len());
    let mut total = 0usize;
    for text in texts {
        let Some(value) = text.as_str() else {
            return BridgeResponse::err("invalid_params", "texts must be strings");
        };
        total += value.chars().count();
        normalized.push(value.to_string());
    }
    if total > 32_000 {
        return BridgeResponse::err("invalid_params", "the batch is too large");
    }

    let config = crate::core::config::load_app_config(app)
        .unwrap_or_default()
        .memory_embedding;
    let embedder = match crate::plugins::embed::resolve(app, &config) {
        Ok(embedder) => embedder,
        Err(message) => return BridgeResponse::err("embedding_unavailable", message),
    };
    let vectors = tokio::select! {
        _ = token.cancelled() => return BridgeResponse::err("cancelled", "cancelled"),
        result = embedder.embed(&normalized) => result,
    };
    match vectors {
        Ok(vectors) => {
            let dim = vectors.first().map(|vector| vector.len()).unwrap_or(0);
            BridgeResponse::ok(json!({
                "model": embedder.model_key(),
                "dim": dim,
                "vectors": vectors,
            }))
        }
        Err(message) => BridgeResponse::err("embedding_unavailable", message),
    }
}

/// Decodes a file payload from either `text` (UTF-8) or `base64` (binary).
fn decode_file_payload(params: &Value) -> Result<Vec<u8>, String> {
    if let Some(text) = params.get("text").and_then(Value::as_str) {
        return Ok(text.as_bytes().to_vec());
    }
    if let Some(encoded) = params.get("base64").and_then(Value::as_str) {
        return base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| String::from("base64 payload is invalid"));
    }
    Err(String::from("either text or base64 is required"))
}

fn kv_json(entry: AppKvEntry) -> Value {
    json!({
        "key": entry.key,
        "value": entry.value,
        "updatedAt": entry.updated_at,
    })
}

/// One image generation through the host-selected model (`ai/image`).
///
/// The result is written into the app's own file storage and identified by name, so a
/// generated image behaves like any other app file (read/export/list) and never travels as
/// a multi-megabyte base64 payload through the bridge.
async fn image(
    state: &AppsState,
    app_id: &str,
    model: &BridgeModel,
    params: &Value,
    token: &CancellationToken,
) -> BridgeResponse {
    let Some(prompt) = params.get("prompt").and_then(Value::as_str) else {
        return BridgeResponse::err("invalid_params", "prompt is required");
    };
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > 2000 {
        return BridgeResponse::err("invalid_params", "prompt must be 1-2000 characters");
    }
    if crate::utils::url_validation::validate_http_url(
        &model.api_url,
        &crate::utils::url_validation::HttpUrlOptions::local_engine(),
    )
    .is_err()
    {
        return BridgeResponse::err("invalid_params", "the model endpoint is not allowed");
    }

    let client = match reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(180))
        .build()
    {
        Ok(client) => client,
        Err(error) => return BridgeResponse::err("internal_error", error.to_string()),
    };
    let request = client
        .post(crate::commands::image_gen::images_generations_url(
            &model.api_url,
        ))
        .header("Authorization", format!("Bearer {}", model.api_key))
        .json(&json!({
            "model": model.model_id,
            "prompt": prompt,
            "n": 1,
            "response_format": "b64_json",
        }))
        .send();
    let response = tokio::select! {
        _ = token.cancelled() => return BridgeResponse::err("cancelled", "cancelled"),
        response = request => response,
    };
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            return BridgeResponse::err(
                "upstream_error",
                crate::plugins::provider::redact_urls_in(&error.to_string()),
            )
        }
    };
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        return BridgeResponse::err(
            "upstream_error",
            format!(
                "HTTP {status}: {}",
                text.chars().take(300).collect::<String>()
            ),
        );
    }
    let parsed: Value = match response.json().await {
        Ok(value) => value,
        Err(error) => return BridgeResponse::err("upstream_error", error.to_string()),
    };
    let item = match parsed.get("data").and_then(|data| data.get(0)) {
        Some(item) => item,
        None => return BridgeResponse::err("upstream_error", "image response has no data[0]"),
    };
    // Prefer inline base64; download the URL form through the host (the app has no network).
    let bytes = if let Some(encoded) = item.get("b64_json").and_then(Value::as_str) {
        match base64::engine::general_purpose::STANDARD.decode(encoded) {
            Ok(bytes) => bytes,
            Err(_) => return BridgeResponse::err("upstream_error", "invalid b64_json payload"),
        }
    } else if let Some(url) = item.get("url").and_then(Value::as_str) {
        // SSRF gate: the URL comes from the provider's response, not from this host —
        // validate it exactly like the host's own image pipeline does for the same
        // "provider returns a URL" case (`local_engine` preset, as in generated_images).
        if crate::utils::url_validation::validate_http_url(
            url,
            &crate::utils::url_validation::HttpUrlOptions::local_engine(),
        )
        .is_err()
        {
            return BridgeResponse::err("invalid_params", "the image URL is not allowed");
        }
        match client.get(url).send().await {
            Ok(response) if response.status().is_success() => match response.bytes().await {
                Ok(bytes) => bytes.to_vec(),
                Err(error) => return BridgeResponse::err("upstream_error", error.to_string()),
            },
            _ => {
                return BridgeResponse::err(
                    "upstream_error",
                    "failed to download the generated image",
                )
            }
        }
    } else {
        return BridgeResponse::err(
            "upstream_error",
            "image response has neither b64_json nor url",
        );
    };

    let name = format!("generated-{}.png", super::now_secs());
    match state.store.file_write(app_id, &name, &bytes) {
        Ok(size) => BridgeResponse::ok(json!({
            "name": name,
            "size": size,
            "mime": "image/png",
            "revisedPrompt": item.get("revised_prompt").cloned(),
        })),
        Err(message) => BridgeResponse::err("storage_error", message),
    }
}

/// One non-streaming chat completion through the host-selected model.
///
/// The app never sees the API key; the request body is built here from validated parts so
/// an app cannot smuggle provider-specific fields (tools, response formats, system
/// overrides) into the host's call.
async fn chat(
    state: &AppsState,
    _capabilities: &[String],
    model: &BridgeModel,
    params: &Value,
    token: &CancellationToken,
) -> BridgeResponse {
    let Some(messages) = params.get("messages").and_then(Value::as_array) else {
        return BridgeResponse::err("invalid_params", "messages must be an array");
    };
    if messages.is_empty() || messages.len() > 50 {
        return BridgeResponse::err("invalid_params", "messages must contain 1-50 items");
    }
    let mut total_chars = 0usize;
    let mut normalized: Vec<Value> = Vec::with_capacity(messages.len());
    for message in messages {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        let content = message.get("content").and_then(Value::as_str).unwrap_or("");
        if !matches!(role, "system" | "user" | "assistant") {
            return BridgeResponse::err("invalid_params", "role must be system, user or assistant");
        }
        total_chars += content.chars().count();
        normalized.push(json!({ "role": role, "content": content }));
    }
    if total_chars > 200_000 {
        return BridgeResponse::err("invalid_params", "the prompt is too long");
    }

    let temperature = params.get("temperature").and_then(Value::as_f64);
    if let Some(value) = temperature {
        if !(0.0..=2.0).contains(&value) {
            return BridgeResponse::err("invalid_params", "temperature must be within 0..2");
        }
    }
    let max_tokens = params.get("maxTokens").and_then(Value::as_u64);
    if let Some(value) = max_tokens {
        if value == 0 || value > 8192 {
            return BridgeResponse::err("invalid_params", "maxTokens must be within 1..8192");
        }
    }

    let mut body = json!({
        "model": model.model_id,
        "messages": normalized,
        "stream": false,
    });
    if let Some(value) = temperature {
        body["temperature"] = json!(value);
    }
    if let Some(value) = max_tokens {
        body["max_tokens"] = json!(value);
    }

    let request = crate::plugins::llm::post_chat_completion_with_retry(
        &state.client,
        &model.api_url,
        &model.api_key,
        &body,
        2,
        None,
    );
    let outcome = tokio::select! {
        _ = token.cancelled() => return BridgeResponse::err("cancelled", "cancelled"),
        result = request => result,
    };
    let (response, is_anthropic) = match outcome {
        Ok(value) => value,
        Err(message) => return BridgeResponse::err("upstream_error", message),
    };
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        return BridgeResponse::err(
            "upstream_error",
            format!(
                "HTTP {status}: {}",
                text.chars().take(300).collect::<String>()
            ),
        );
    }
    let parsed: Value = match response.json().await {
        Ok(value) => value,
        Err(error) => return BridgeResponse::err("upstream_error", error.to_string()),
    };
    let text = crate::plugins::llm::chat_text_content(&parsed, is_anthropic);
    BridgeResponse::ok(json!({
        "text": text,
        "usage": parsed.get("usage").cloned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::apps::store::AppsStore;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn state() -> (AppsState, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("aio-apps-bridge-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let registry = crate::commands::apps::registry::RegistryState::new(&dir);
        let state = AppsState {
            data_dir: dir.clone(),
            store: AppsStore::init(&dir).expect("store"),
            client: crate::core::http::client_builder().build().expect("client"),
            rate: parking_lot::Mutex::new(BTreeMap::new()),
            registry,
        };
        (state, dir)
    }

    /// The capability gate is the security boundary: an undeclared capability must be
    /// refused before any storage or model call happens.
    #[tokio::test]
    async fn undeclared_capability_is_denied() {
        let (state, dir) = state();
        let reply = dispatch(
            None,
            &state,
            "io.a.one",
            &["ai.chat".to_string()],
            "storage/kv/set",
            &json!({ "key": "k", "value": "v" }),
            None,
            &CancellationToken::new(),
        )
        .await;
        assert!(!reply.ok);
        assert_eq!(reply.error.expect("error").code, "capability_denied");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Declared capabilities are namespaced by the hosting app id, so two apps sharing a
    /// key never observe each other's values.
    #[tokio::test]
    async fn storage_calls_are_namespaced() {
        let (state, dir) = state();
        let caps = ["storage.kv".to_string()];
        let token = CancellationToken::new();
        let write = dispatch(
            None,
            &state,
            "io.a.one",
            &caps,
            "storage/kv/set",
            &json!({ "key": "note", "value": "one" }),
            None,
            &token,
        )
        .await;
        assert!(write.ok);
        let read_other = dispatch(
            None,
            &state,
            "io.b.two",
            &caps,
            "storage/kv/get",
            &json!({ "key": "note" }),
            None,
            &token,
        )
        .await;
        assert!(read_other.ok);
        assert!(read_other.result.expect("result")["entry"].is_null());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Without a host-selected model, `ai/chat` refuses instead of guessing a provider.
    #[tokio::test]
    async fn chat_requires_a_host_model() {
        let (state, dir) = state();
        let reply = dispatch(
            None,
            &state,
            "io.a.one",
            &["ai.chat".to_string()],
            "ai/chat",
            &json!({ "messages": [{ "role": "user", "content": "hi" }] }),
            None,
            &CancellationToken::new(),
        )
        .await;
        assert!(!reply.ok);
        assert_eq!(reply.error.expect("error").code, "model_unavailable");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `storage.file` round-trips text and base64 and is gated by its own capability.
    #[tokio::test]
    async fn file_storage_round_trips_and_is_capability_gated() {
        let (state, dir) = state();
        let token = CancellationToken::new();
        let denied = dispatch(
            None,
            &state,
            "io.a.one",
            &["storage.kv".to_string()],
            "storage/file/write",
            &json!({ "name": "a.txt", "text": "x" }),
            None,
            &token,
        )
        .await;
        assert_eq!(denied.error.expect("error").code, "capability_denied");

        let caps = ["storage.file".to_string()];
        let write = dispatch(
            None,
            &state,
            "io.a.one",
            &caps,
            "storage/file/write",
            &json!({ "name": "a.txt", "text": "hello" }),
            None,
            &token,
        )
        .await;
        assert!(write.ok);
        let binary = dispatch(
            None,
            &state,
            "io.a.one",
            &caps,
            "storage/file/write",
            &json!({ "name": "b.bin", "base64": "AAEC" }),
            None,
            &token,
        )
        .await;
        assert!(binary.ok);
        let list = dispatch(
            None,
            &state,
            "io.a.one",
            &caps,
            "storage/file/list",
            &json!({}),
            None,
            &token,
        )
        .await;
        assert_eq!(
            list.result.expect("list")["items"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let read = dispatch(
            None,
            &state,
            "io.a.one",
            &caps,
            "storage/file/read",
            &json!({ "name": "a.txt" }),
            None,
            &token,
        )
        .await;
        let encoded = read.result.expect("read")["base64"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
            b"hello"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn capability_labels_cover_the_v1_methods() {
        assert_eq!(capability_of("ai/chat"), "ai.chat");
        assert_eq!(capability_of("storage/kv/list"), "storage.kv");
        assert_eq!(capability_of("net/fetch"), "net.fetch");
        assert_eq!(capability_of("ui/theme"), "ui.theme");
        assert_eq!(capability_of("vector/list"), "vector.self");
        assert_eq!(capability_of("nope"), "unknown");
    }
}
