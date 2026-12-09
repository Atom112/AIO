//! BTW (By The Way) side-question commands.
//!
//! These commands answer quick contextual questions without modifying the main conversation.

use super::btw_history::BtwStatus;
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
/// - `overlay_id`: frontend overlay id; doubles as the persisted record id
/// - `topic_id`: owning topic (history is listed/deleted per topic)
/// - `question`: the typed side question, persisted verbatim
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
    topic_id: String,
    question: String,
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

    let provider = crate::plugins::provider::ProviderManager::new().for_url(&api_url);
    // DeepSeek tool-call contract: when the request carries tools, assistant
    // messages must replay their reasoning as `reasoning_content` (the main path
    // does the same in message_metadata_for_api). `buildApiMessages` emits it as
    // `reasoning`, which the OpenAI-compatible wire format ignores.
    if provider.roundtrip_reasoning_content(&model) {
        for msg in &mut messages {
            if msg.get("role").and_then(|v| v.as_str()) != Some("assistant") {
                continue;
            }
            let Some(obj) = msg.as_object_mut() else {
                continue;
            };
            if let Some(reasoning) = obj.remove("reasoning") {
                if reasoning.as_str().is_some_and(|r| !r.is_empty()) {
                    obj.insert("reasoning_content".to_string(), reasoning);
                }
            }
        }
    }

    // SSRF protection
    crate::utils::url_validation::validate_http_url(
        &api_url,
        &crate::utils::url_validation::HttpUrlOptions::local_engine(),
    )?;

    // Persist the side turn before any network work: failures are history too.
    // The overlay id is the record id, so the panel and the live overlay agree.
    // A draft topic has no row yet -> FK failure; the answer still streams, just
    // without a history entry until the topic is materialized.
    {
        let conn = db_state.0.lock();
        if let Err(e) = super::btw_history::start_turn(
            &conn,
            &overlay_id,
            &assistant_id,
            &topic_id,
            &question,
            &model,
        ) {
            tracing::warn!("[btw] 写入侧问记录失败（继续回答）: {e}");
        }
    }
    // Visible text accumulated for progress checkpoints and the final row.
    let mut answer = String::new();
    let mut last_checkpoint = std::time::Instant::now();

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
    let client = match super::client::streaming_http_client_pinned(&api_url).await {
        Ok(client) => client,
        Err(e) => {
            finish_record(
                db_state.inner(),
                &overlay_id,
                &answer,
                BtwStatus::Error,
                Some(&e),
            );
            return Err(e);
        }
    };
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if !tool_set.tools.is_empty() {
        body["tools"] = json!(tool_set.tools);
        // No tool execution this turn. The provider still parses native tool-call
        // tokens instead of leaking them into `content`; structured calls are ignored.
        body["tool_choice"] = json!("none");
        // DeepSeek V4 Thinking rejects `tool_choice`; a side question does not need
        // thinking anyway, so the provider's None arm disables it (no-op elsewhere).
        if let Some(obj) = body.as_object_mut() {
            provider.adjust_chat_body(obj, None);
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
            let msg = e.to_string();
            finish_record(
                db_state.inner(),
                &overlay_id,
                &answer,
                BtwStatus::Error,
                Some(&msg),
            );
            let _ = window.emit(
                ev::BTW_CHUNK,
                json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": msg }),
            );
            return Err(msg);
        }
        Err(_) => {
            let err = ierr!("BTW 请求超时（60s）", "BTW request timed out (60s)");
            finish_record(
                db_state.inner(),
                &overlay_id,
                &answer,
                BtwStatus::Error,
                Some(&err),
            );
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
        let error_text = format!("LLM API {}: {}", status, truncated);
        finish_record(
            db_state.inner(),
            &overlay_id,
            &answer,
            BtwStatus::Error,
            Some(&error_text),
        );
        let _ = window.emit(
            ev::BTW_CHUNK,
            json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": error_text }),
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
                finish_record(
                    db_state.inner(),
                    &overlay_id,
                    &answer,
                    BtwStatus::Error,
                    Some(&err),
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
                let msg = e.to_string();
                finish_record(
                    db_state.inner(),
                    &overlay_id,
                    &answer,
                    BtwStatus::Error,
                    Some(&msg),
                );
                let _ = window.emit(
                    ev::BTW_CHUNK,
                    json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": msg }),
                );
                return Err(msg);
            }
            None => break,
        };

        if let Err(e) = line_buffer.push(&chunk) {
            finish_record(
                db_state.inner(),
                &overlay_id,
                &answer,
                BtwStatus::Error,
                Some(&e),
            );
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
                if !tail.is_empty() {
                    answer.push_str(&tail);
                }
                finish_record(
                    db_state.inner(),
                    &overlay_id,
                    &answer,
                    BtwStatus::Complete,
                    None,
                );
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
                            .unwrap_or("API Error")
                            .to_string();
                        finish_record(
                            db_state.inner(),
                            &overlay_id,
                            &answer,
                            BtwStatus::Error,
                            Some(&msg),
                        );
                        let _ = window.emit(
                            ev::BTW_CHUNK,
                            json!({ "overlay_id": overlay_id, "content": "", "done": true, "error": msg }),
                        );
                        return Err(msg);
                    }
                    if is_anthropic {
                        // Anthropic stream parsing reuses the provider plugin's shared helpers
                        // (single implementation shared with handle_anthropic_stream_event, avoiding drift)
                        use crate::plugins::provider::anthropic as anth;
                        if let Some(content) = anth::anthropic_sse_text_delta(&val) {
                            let visible = dsml_filter.push(content);
                            if !visible.is_empty() {
                                answer.push_str(&visible);
                                if last_checkpoint.elapsed() >= std::time::Duration::from_secs(2) {
                                    last_checkpoint = std::time::Instant::now();
                                    checkpoint_record(db_state.inner(), &overlay_id, &answer);
                                }
                                emit_content(&visible);
                            }
                        } else if anth::anthropic_sse_is_message_stop(&val) {
                            let tail = dsml_filter.finish();
                            if !tail.is_empty() {
                                answer.push_str(&tail);
                            }
                            finish_record(
                                db_state.inner(),
                                &overlay_id,
                                &answer,
                                BtwStatus::Complete,
                                None,
                            );
                            emit_content(&tail);
                            let _ = window.emit(
                                ev::BTW_CHUNK,
                                json!({ "overlay_id": overlay_id, "content": "", "done": true }),
                            );
                            return Ok(());
                        }
                    } else if let Some(content) = val["choices"][0]["delta"]["content"].as_str() {
                        let visible = dsml_filter.push(content);
                        if !visible.is_empty() {
                            answer.push_str(&visible);
                            if last_checkpoint.elapsed() >= std::time::Duration::from_secs(2) {
                                last_checkpoint = std::time::Instant::now();
                                checkpoint_record(db_state.inner(), &overlay_id, &answer);
                            }
                            emit_content(&visible);
                        }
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
    if !tail.is_empty() {
        answer.push_str(&tail);
    }
    finish_record(
        db_state.inner(),
        &overlay_id,
        &answer,
        BtwStatus::Complete,
        None,
    );
    emit_content(&tail);
    let _ = window.emit(
        ev::BTW_CHUNK,
        json!({ "overlay_id": overlay_id, "content": "", "done": true }),
    );
    Ok(())
}

fn checkpoint_record(db: &DbState, id: &str, answer: &str) {
    let conn = db.0.lock();
    if let Err(e) = super::btw_history::update_answer(&conn, id, answer) {
        tracing::warn!("[btw] 保存侧问进度失败: {e}");
    }
}

fn finish_record(db: &DbState, id: &str, answer: &str, status: BtwStatus, error: Option<&str>) {
    let conn = db.0.lock();
    if let Err(e) = super::btw_history::finish_turn(&conn, id, answer, status, error) {
        tracing::warn!("[btw] 保存侧问记录失败: {e}");
    }
}

/// Which DSML envelope is currently being suppressed.
#[derive(Clone, Copy)]
enum DsmlBlock {
    ToolCalls,
    Invoke,
}

/// Fullwidth (U+FF5C) and ASCII spellings of the DeepSeek DSML markers.
///
/// Reference: `docs/toolconv/deepseek.md` in oh-my-pi — newer DeepSeek models emit
/// `<｜​DSML｜tool_calls>` / `<｜​DSML｜invoke …>` envelopes, and OpenAI-compatible
/// gateways may leak them into `content` instead of structured `tool_calls`.
const DSML_TOOL_CALLS_OPEN: [&str; 2] = ["<\u{FF5C}DSML\u{FF5C}tool_calls>", "<|DSML|tool_calls>"];
const DSML_TOOL_CALLS_CLOSE: [&str; 2] =
    ["</\u{FF5C}DSML\u{FF5C}tool_calls>", "</|DSML|tool_calls>"];
const DSML_INVOKE_OPEN: [&str; 2] = ["<\u{FF5C}DSML\u{FF5C}invoke ", "<|DSML|invoke "];
const DSML_INVOKE_CLOSE: [&str; 2] = ["</\u{FF5C}DSML\u{FF5C}invoke>", "</|DSML|invoke>"];
const DSML_OPENERS: [(&str, DsmlBlock); 4] = [
    (DSML_TOOL_CALLS_OPEN[0], DsmlBlock::ToolCalls),
    (DSML_TOOL_CALLS_OPEN[1], DsmlBlock::ToolCalls),
    (DSML_INVOKE_OPEN[0], DsmlBlock::Invoke),
    (DSML_INVOKE_OPEN[1], DsmlBlock::Invoke),
];
/// Safety valve for an unclosed envelope: beyond this the buffer is dropped rather
/// than growing without bound (the SSE line buffer already caps the wire itself).
const DSML_BLOCK_LIMIT: usize = 256 * 1024;

fn close_markers(block: DsmlBlock) -> &'static [&'static str] {
    match block {
        DsmlBlock::ToolCalls => &DSML_TOOL_CALLS_CLOSE,
        DsmlBlock::Invoke => &DSML_INVOKE_CLOSE,
    }
}

fn find_first(haystack: &str, markers: &[&str]) -> Option<(usize, usize)> {
    markers
        .iter()
        .filter_map(|marker| haystack.find(marker).map(|idx| (idx, marker.len())))
        .min_by_key(|(idx, _)| *idx)
}

fn find_open(haystack: &str) -> Option<(usize, &'static str, DsmlBlock)> {
    let mut best: Option<(usize, &'static str, DsmlBlock)> = None;
    for (marker, block) in DSML_OPENERS {
        if let Some(idx) = haystack.find(marker) {
            if best.is_none_or(|(found, _, _)| idx < found) {
                best = Some((idx, marker, block));
            }
        }
    }
    best
}

/// Length of the longest suffix that is a strict prefix of an opener: it must be
/// held back until the next chunk proves whether the marker completes.
fn partial_opener_len(buf: &str) -> usize {
    DSML_OPENERS.iter().fold(0, |best, (marker, _)| {
        let max = marker.len().min(buf.len());
        (1..=max)
            .rev()
            .find(|&n| marker.is_char_boundary(n) && buf.ends_with(&marker[..n]))
            .map_or(best, |n| best.max(n))
    })
}

/// Streaming filter for DSML envelopes that leak into visible text.
///
/// Kept as a stream filter because content reaches the overlay token by token;
/// an end-of-stream removal would already have rendered the markup.
#[derive(Default)]
struct DsmlFilter {
    pending: String,
    block: Option<DsmlBlock>,
}

impl DsmlFilter {
    /// Feeds one content delta and returns the visible text it completes.
    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            if let Some(block) = self.block {
                let Some((idx, len)) = find_first(&self.pending, close_markers(block)) else {
                    if self.pending.len() > DSML_BLOCK_LIMIT {
                        self.pending.clear();
                        self.block = None;
                    }
                    break;
                };
                self.pending.drain(..idx + len);
                self.block = None;
                continue;
            }
            let Some((idx, marker, block)) = find_open(&self.pending) else {
                let split = self.pending.len() - partial_opener_len(&self.pending);
                out.push_str(&self.pending[..split]);
                self.pending.drain(..split);
                break;
            };
            out.push_str(&self.pending[..idx]);
            self.pending.drain(..idx + marker.len());
            self.block = Some(block);
        }
        out
    }

    /// Flushes at end of stream: an unfinished envelope is dropped, a pending
    /// partial marker is not prose, everything else is returned.
    fn finish(&mut self) -> String {
        if self.block.is_some() {
            self.pending.clear();
            self.block = None;
            return String::new();
        }
        if self.pending.len() == partial_opener_len(&self.pending) {
            self.pending.clear();
            return String::new();
        }
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULLWIDTH_BLOCK: &str = "<\u{FF5C}DSML\u{FF5C}tool_calls>\n\
<\u{FF5C}DSML\u{FF5C}invoke name=\"execute_command\">\n\
<\u{FF5C}DSML\u{FF5C}parameter name=\"command\" string=\"true\">git status</\u{FF5C}DSML\u{FF5C}parameter>\n\
</\u{FF5C}DSML\u{FF5C}invoke>\n\
</\u{FF5C}DSML\u{FF5C}tool_calls>";

    #[test]
    fn strips_fullwidth_envelope_and_keeps_surrounding_text() {
        let mut filter = DsmlFilter::default();
        let visible = filter.push("答案：");
        assert_eq!(visible, "答案：");
        let visible = filter.push(FULLWIDTH_BLOCK);
        assert_eq!(visible, "");
        let visible = filter.push("完成。");
        assert_eq!(visible, "完成。");
        assert_eq!(filter.finish(), "");
    }

    #[test]
    fn strips_ascii_envelope_and_standalone_invoke() {
        let mut filter = DsmlFilter::default();
        let out = filter.push(
            "a <|DSML|tool_calls><|DSML|invoke name=\"t\"><|DSML|parameter name=\"x\">1</|DSML|parameter></|DSML|invoke></|DSML|tool_calls> b",
        );
        assert_eq!(out, "a  b");

        let mut filter = DsmlFilter::default();
        let out = filter
            .push("x <\u{FF5C}DSML\u{FF5C}invoke name=\"t\">y</\u{FF5C}DSML\u{FF5C}invoke> z");
        assert_eq!(out, "x  z");
    }

    /// The envelope can be split at any char boundary; the reassembled visible
    /// text must match the whole-input result (streaming contract).
    #[test]
    fn strips_envelope_across_every_char_boundary() {
        let input = format!("前置{FULLWIDTH_BLOCK}后置");
        let expected = "前置后置";
        for split in 0..=input.len() {
            if !input.is_char_boundary(split) {
                continue;
            }
            let mut filter = DsmlFilter::default();
            let mut out = filter.push(&input[..split]);
            out.push_str(&filter.push(&input[split..]));
            out.push_str(&filter.finish());
            assert_eq!(out, expected, "split at byte {split}");
        }
    }

    #[test]
    fn holds_partial_opener_until_next_chunk() {
        let mut filter = DsmlFilter::default();
        assert_eq!(filter.push("hello<"), "hello");
        assert_eq!(
            filter.push("|DSML|tool_calls>gone</|DSML|tool_calls>!"),
            "!"
        );
        assert_eq!(filter.finish(), "");
    }

    #[test]
    fn ordinary_text_is_unchanged() {
        let mut filter = DsmlFilter::default();
        assert_eq!(filter.push("a < b & c"), "a < b & c");
        assert_eq!(filter.finish(), "");
    }
}
