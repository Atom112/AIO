//! BTW (By The Way) side-question commands.
//!
//! These commands answer quick contextual questions without modifying the main conversation.

use crate::core::events as ev;
use crate::core::models::AgentMode;
use crate::core::state::DbState;
use crate::ierr;
use futures_util::StreamExt;
use serde_json::json;
use tauri::{AppHandle, Emitter, Window};

/// `/btw` side-question command: answers a short question from the current conversation context (no tool execution, streaming, leaves conversation history untouched).
///
/// Takes a message list built by the frontend (same system/history stack as the main turn + the btw question),
/// calls the LLM over SSE streaming, and pushes each chunk to the target frontend overlay via the `btw-chunk` event.
///
/// # Parameters
/// - `assistant_id`: the assistant whose persisted agent mode selects the attached tool catalog
/// - `project_id`: active project (tool catalog + project-root resolution)
/// - `web_search_enabled`: whether the main turn would carry web tools
/// - `skills`: enabled skills (their `read_skill` tool is attached when non-empty)
///
/// `tools` is sent with `tool_choice: "none"` on purpose: providers that emit native
/// DSML tool-call tokens only parse them when a tool catalog is present, so a catalog-less
/// request leaks raw `<｜DSML｜tool_calls>` markup into visible text. Declaring the catalog
/// keeps the model on the protocol channel; `none` plus the frontend's no-tools reminder
/// keeps this turn tool-free, and any structured call is discarded by the parser below.
#[tauri::command]
#[allow(
    clippy::too_many_arguments,
    reason = "Tauri IPC: the flat signature is the command surface"
)]
pub async fn ask_btw_question(
    app: AppHandle,
    window: Window,
    db_state: tauri::State<'_, DbState>,
    api_url: String,
    api_key: String,
    model: String,
    overlay_id: String,
    assistant_id: String,
    project_id: Option<String>,
    web_search_enabled: bool,
    skills: Vec<crate::core::models::SkillConfig>,
    messages_json: String,
) -> Result<(), String> {
    let mut messages: Vec<serde_json::Value> = serde_json::from_str(&messages_json)
        .map_err(|e| format!("Invalid messages JSON: {}", e))?;

    // Normalize camelCase keys from frontend → snake_case for OpenAI-compatible API.
    // buildApiMessages() outputs `toolCallId` / `toolCalls`; the LLM expects `tool_call_id` / `tool_calls`.
    for msg in &mut messages {
        if let Some(obj) = msg.as_object_mut() {
            if let Some(v) = obj.remove("toolCallId") {
                obj.insert("tool_call_id".to_string(), v);
            }
            if let Some(v) = obj.remove("toolCalls") {
                obj.insert("tool_calls".to_string(), v);
            }
        }
        // Strip aio-image generated-image tokens so they do not leak to the LLM
        if let Some(serde_json::Value::String(s)) = msg.get_mut("content") {
            *s = crate::utils::generated_images::strip_generated_image_tokens(s);
        }
    }

    // SSRF protection
    crate::utils::url_validation::validate_http_url(
        &api_url,
        &crate::utils::url_validation::HttpUrlOptions::local_engine(),
    )?;

    // Attach the main turn's tool catalog (without executing anything). See the
    // command doc: providers only parse DSML tool-call tokens when tools are declared.
    // The mode comes from the persisted assistant record, matching run_agent_turn
    // (MCP-13: the frontend-supplied mode is not authoritative).
    let agent_mode = {
        let conn = db_state.0.lock();
        crate::commands::config::load_assistant_agent_mode(&conn, &assistant_id)
            .unwrap_or(AgentMode::Off)
    };
    let memory_enabled = crate::core::config::load_app_config(&app)
        .map(|cfg| cfg.memory_enabled)
        .unwrap_or(false);
    let tool_set = super::tool_dispatch::build_main_tool_set(
        &app,
        &agent_mode,
        web_search_enabled,
        project_id.as_deref(),
        &skills,
        memory_enabled,
        None,
    );

    // SEC-7: pinned resolution (key-bearing request; local/LAN allowed, metadata refused)
    let client = super::client::streaming_http_client_pinned(&api_url).await?;
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if !tool_set.tools.is_empty() {
        body["tools"] = json!(tool_set.tools);
        // No tool execution this turn. The provider still parses native tool-call
        // tokens instead of leaking them into `content`; structured calls are ignored.
        body["tool_choice"] = json!("none");
        // DeepSeek V4 Thinking rejects `tool_choice`; a side question does not need
        // thinking anyway, so the provider's None arm disables it (no-op elsewhere).
        if let Some(obj) = body.as_object_mut() {
            crate::plugins::provider::ProviderManager::new()
                .for_url(&api_url)
                .adjust_chat_body(obj, None);
        }
    }

    let (res, is_anthropic) = match tokio::time::timeout(
        std::time::Duration::from_secs(60),
        // No conversation identity at this layer (frontend sends only messages);
        // the plugin substitutes its stable session for session-keyed gateways.
        super::client::post_chat_completion(&client, &api_url, &api_key, &body, None),
    )
    .await
    {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => {
            let _ = window.emit(
                ev::BTW_CHUNK,
                json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": e.to_string() }),
            );
            return Err(e.to_string());
        }
        Err(_) => {
            let err = ierr!("BTW 请求超时（60s）", "BTW request timed out (60s)");
            let _ = window.emit(
                ev::BTW_CHUNK,
                json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": err.clone() }),
            );
            return Err(err);
        }
    };

    let status = res.status();
    if !status.is_success() {
        let body_text = res.text().await.unwrap_or_default();
        let truncated = if body_text.len() > 512 {
            &body_text[..body_text.floor_char_boundary(512)]
        } else {
            &body_text
        };
        let _ = window.emit(
            ev::BTW_CHUNK,
            json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": format!("LLM API {}: {}", status, truncated) }),
        );
        return Err(format!("LLM API {}", status));
    }

    let mut stream = res.bytes_stream();
    // PROV-1/LOOP-9: byte-level line buffering with a hard cap — shared with the
    // main agent stream (sse_lines module). The historic per-chunk
    // `from_utf8_lossy` corrupted multi-byte UTF-8 split across chunks (Chinese
    // BTW answers garbled) and had no runaway-line cap.
    const BTW_LINE_BUFFER_LIMIT: usize = 4 * 1024 * 1024;
    let mut line_buffer = super::sse_lines::SseLineBuffer::new(BTW_LINE_BUFFER_LIMIT);
    // Backstop for gateways that still leak DSML tool-call markup into `content`
    // despite the attached catalog (see the command doc).
    let mut dsml_filter = DsmlFilter::default();
    let emit_content = |text: &str| {
        if !text.is_empty() {
            let _ = window.emit(
                ev::BTW_CHUNK,
                json!({ "overlay_id": overlay_id, "content": text, "done": false }),
            );
        }
    };

    loop {
        let next = tokio::select! {
            item = stream.next() => item,
            _ = tokio::time::sleep(std::time::Duration::from_secs(120)) => {
                let err = ierr!(
                    "BTW 流超时：120 秒未收到数据",
                    "BTW stream timed out: no data for 120s"
                );
                let _ = window.emit(
                    ev::BTW_CHUNK,
                    json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": err.clone() }),
                );
                return Err(err);
            }
        };

        let chunk = match next {
            Some(Ok(c)) => c,
            Some(Err(e)) => {
                let _ = window.emit(
                    ev::BTW_CHUNK,
                    json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": e.to_string() }),
                );
                return Err(e.to_string());
            }
            None => break,
        };

        if let Err(e) = line_buffer.push(&chunk) {
            let _ = window.emit(
                ev::BTW_CHUNK,
                json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": e }),
            );
            return Err(e);
        }

        while let Some(line) = line_buffer.next_line() {
            if line.is_empty() {
                continue;
            }
            if line == "data: [DONE]" {
                let tail = dsml_filter.finish();
                emit_content(&tail);
                let _ = window.emit(
                    ev::BTW_CHUNK,
                    json!({ "overlay_id": overlay_id, "content": "", "done": true }),
                );
                return Ok(());
            }
            if let Some(json_str) = line.strip_prefix("data: ") {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
                    if let Some(err) = val.get("error") {
                        let msg = err
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("API Error");
                        let _ = window.emit(
                            ev::BTW_CHUNK,
                            json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": msg }),
                        );
                        return Err(msg.to_string());
                    }
                    if is_anthropic {
                        // Anthropic stream parsing reuses the provider plugin's shared helpers
                        // (single implementation shared with handle_anthropic_stream_event, avoiding drift)
                        use crate::plugins::provider::anthropic as anth;
                        if let Some(content) = anth::anthropic_sse_text_delta(&val) {
                            let visible = dsml_filter.push(content);
                            emit_content(&visible);
                        } else if anth::anthropic_sse_is_message_stop(&val) {
                            let tail = dsml_filter.finish();
                            emit_content(&tail);
                            let _ = window.emit(
                                ev::BTW_CHUNK,
                                json!({ "overlay_id": overlay_id, "content": "", "done": true }),
                            );
                            return Ok(());
                        }
                    } else if let Some(content) = val["choices"][0]["delta"]["content"].as_str() {
                        let visible = dsml_filter.push(content);
                        emit_content(&visible);
                    }
                } else {
                    // PROV-1 companion (parity with the main loop): malformed SSE
                    // data lines are logged, never silently dropped.
                    tracing::warn!(
                        "[btw] 无法解析的 SSE 数据行: {}",
                        json_str.chars().take(120).collect::<String>()
                    );
                }
            }
        }
    }

    // Stream ended without [DONE] — emit terminal event
    let tail = dsml_filter.finish();
    emit_content(&tail);
    let _ = window.emit(
        ev::BTW_CHUNK,
        json!({ "overlay_id": overlay_id, "content": "", "done": true }),
    );
    Ok(())
}
