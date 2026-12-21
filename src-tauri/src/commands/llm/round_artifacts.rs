//! Shared machinery of the agent loop (phase 4 item 1, sub-goal 5/5: extract a
//! common agent_loop from subagents and the main loop — converging the
//! character-for-character duplicated artifact construction and compression guard).
//!
//! Slice 1 (artifact construction): assistant-message append / role:tool messages
//! (×3 inlined in the main loop + ×1 in the subagent loop) / `[Error]` text —
//! converged into a single implementation.
//! Slice 2 (truncation continuation guard): the `finish_reason="length"` continuation block.
//! Slice 3 (tool-result display triple): text/JSON-value/is_error normalization (main loop ×3 + subagent private).
//! Slice 4 (compression guard): `CompressCtx` — the two loops' 4 take/call/restore
//! sites + the 12-parameter compression call + the overflow-recovery gate (budget +
//! error classification + minimum length) converged into a single implementation.
//!
//! The control-flow layer (the three-stage tool-execution dispatch) was NOT
//! forcibly unified: the main loop's delegation/ask_user/task board and the
//! subagent's profile gating/worktree are **domain semantics**, not boilerplate —
//! extracting them would need a policy object with dozens of hooks, costing more
//! than the duplication. This module carries all the truly isomorphic machinery.

use super::streaming::{RoundResult, ToolCallAccum};
use crate::core::models::ToolResult;
use serde_json::{json, Value};

/// Extracts a tool result's first text content (serializes the whole content when
/// no text part exists). Shared by both loops — the main loop previously inlined
/// this 8-line extraction at its serial and parallel dispatch sites, the subagent
/// loop under a private helper of the identical body.
pub(crate) fn tool_result_text(tr: &ToolResult) -> String {
    tr.content
        .iter()
        .find(|c| c.kind == "text")
        .and_then(|c| c.data.get("text"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| serde_json::to_string(&tr.content).unwrap_or_default())
}

/// Normalizes a tool outcome to the display triple both loops consume:
/// (frontend text, structured JSON value, is_error). Errors map to the shared
/// `[Error] {e}` text + `{ "error": e }` value + `true` — the main loop previously
/// duplicated this triple-conversion at both dispatch sites.
pub(crate) fn tool_result_display(result: &Result<ToolResult, String>) -> (String, Value, bool) {
    match result {
        Ok(tr) => {
            let text = tool_result_text(tr);
            let result_value = serde_json::to_value(&tr.content).unwrap_or(json!([]));
            (text, result_value, tr.is_error)
        }
        Err(e) => (tool_error_text(e), json!({ "error": e }), true),
    }
}

/// Appends the round's assistant message (`role/content[/tool_calls]`) to the context.
///
/// Shared by the main loop and the subagent loop. `null_content` selects the main
/// loop's convention: an empty string content serializes as JSON null (the subagent
/// loop keeps the empty string as-is).
///
/// `roundtrip_reasoning` (DeepSeek's documented tool-call contract): the round's
/// `reasoning_content` rides the assistant message back — it is the model's
/// cross-round WORKING MEMORY; dropping it made every round re-think from
/// scratch and re-read files (harness round 3's "re-reads dozens of files,
/// never acts" report). The flag comes from the provider plugin
/// ([`crate::plugins::provider::ProviderPlugin::roundtrip_reasoning_content`]) —
/// OpenAI's strict schema rejects the field, so it stays provider-scoped.
pub(crate) fn append_assistant_message(
    messages: &mut Vec<Value>,
    rr: &RoundResult,
    null_content: bool,
    roundtrip_reasoning: bool,
) {
    let mut asst_obj = serde_json::Map::new();
    asst_obj.insert("role".into(), json!("assistant"));
    asst_obj.insert(
        "content".into(),
        if null_content {
            match &rr.api_content {
                Value::String(s) if s.is_empty() => json!(null),
                other => other.clone(),
            }
        } else {
            rr.api_content.clone()
        },
    );
    if roundtrip_reasoning && !rr.reasoning.is_empty() {
        asst_obj.insert("reasoning_content".into(), json!(rr.reasoning));
    }
    if !rr.tool_calls.is_empty() {
        asst_obj.insert("tool_calls".into(), json!(tool_calls_json(&rr.tool_calls)));
    }
    messages.push(Value::Object(asst_obj));
}

/// tool_calls → OpenAI tool_calls JSON array (id/type/function shape).
pub(crate) fn tool_calls_json(tool_calls: &[ToolCallAccum]) -> Vec<Value> {
    tool_calls
        .iter()
        .map(|tc| {
            json!({
                "id": tc.id,
                "type": "function",
                "function": { "name": tc.name, "arguments": tc.arguments },
            })
        })
        .collect()
}

/// Pushes one `role:tool` response message (the 4-field shape both loops build).
pub(crate) fn push_tool_message(
    messages: &mut Vec<Value>,
    tool_call_id: &str,
    name: &str,
    content: &str,
) {
    let mut tool_msg = serde_json::Map::new();
    tool_msg.insert("role".into(), json!("tool"));
    tool_msg.insert("content".into(), json!(content));
    tool_msg.insert("tool_call_id".into(), json!(tool_call_id));
    tool_msg.insert("name".into(), json!(name));
    messages.push(Value::Object(tool_msg));
}

/// Maps a tool error to the shared `[Error] {e}` display text (both loops' convention).
pub(crate) fn tool_error_text(e: &str) -> String {
    format!("[Error] {}", e)
}

/// Truncation-continuation guard (shared by both loops).
///
/// When the round ended truncated (`finish_reason="length"`) with no tool calls and
/// the retry budget allows, appends the standard continuation instruction and bumps
/// the counter. Returns `true` when the caller should `continue` the loop; the
/// retry cap (`max_retries`) differs per loop (main: MAX_LENGTH_RETRIES, subagent: 1).
///
/// The instruction carries an **anchor** — the tail of the truncated reply
/// (harness feedback round 2, P2-3): the bare "continue" prompt regularly lost
/// the thread on multi-section structured output (the continuation restarted a
/// list, repeated a heading, or dropped the mixed-language sentence mid-way).
/// With the last ~200 chars quoted back, the model resumes exactly at the seam.
pub(crate) fn try_length_continuation(
    messages: &mut Vec<Value>,
    finish_reason: Option<&str>,
    tool_calls_empty: bool,
    retries: &mut u32,
    max_retries: u32,
) -> bool {
    if finish_reason == Some("length") && tool_calls_empty && *retries < max_retries {
        *retries += 1;
        let anchor = last_assistant_text_tail(messages, 200)
            .map(|tail| format!("上一条回复的结尾是：「{tail}」请从此处无缝继续，不要重复。"))
            .unwrap_or_default();
        messages.push(json!({
            "role": "system",
            "content": format!("[输出被截断] 请直接继续完成上一条回复中未完成的内容，不要重复已经输出的部分。{anchor}")
        }));
        return true;
    }
    false
}

/// Tail of the LAST assistant message's text content (concatenating multimodal
/// text parts), at most `max_chars` characters on char boundaries. None when the
/// message is missing or carries no text.
fn last_assistant_text_tail(messages: &[Value], max_chars: usize) -> Option<String> {
    let last = messages
        .iter()
        .rev()
        .find(|m| m.get("role") == Some(&json!("assistant")))?;
    let mut text = String::new();
    match last.get("content") {
        Some(Value::String(s)) => text.push_str(s),
        Some(Value::Array(parts)) => {
            for p in parts {
                if p.get("type") == Some(&json!("text")) {
                    if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                        text.push_str(t);
                    }
                }
            }
        }
        _ => return None,
    }
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= max_chars {
        return Some(trimmed.to_string());
    }
    let start = trimmed
        .char_indices()
        .nth(trimmed.chars().count() - max_chars)
        .map(|(i, _)| i)
        .unwrap_or(0);
    Some(trimmed[start..].to_string())
}

// ===== Compression guard (agent_loop slice 4): overflow recovery and budget gating shared by both loops =====

/// Borrowed compression-execution context shared by both loops.
///
/// The two loops invoke the same `compress_context` with different ids/tag
/// ("main" vs "subagent"); the take/call/restore + 12-argument invocation
/// pattern was previously duplicated at **4 sites** (main: budget gate +
/// overflow gate; sub: budget gate + overflow gate via a private wrapper).
pub(crate) struct CompressCtx<'a> {
    pub window: &'a tauri::Window,
    pub client: &'a reqwest::Client,
    pub api_url: &'a str,
    pub api_key: &'a str,
    pub model: &'a str,
    /// Owning agent/topic ids (the subagent loop passes its PARENT ids — the
    /// compression events/summaries attribute to the main conversation).
    pub assistant_id: &'a str,
    pub topic_id: &'a str,
    pub token: &'a tokio_util::sync::CancellationToken,
    pub keep_recent_tokens: usize,
    /// Compression source tag: "main" | "subagent" (drives event/summary semantics).
    pub tag: &'a str,
    pub locale: &'a str,
}

impl CompressCtx<'_> {
    /// Runs the shared compression over `messages` in place (take/call/restore).
    pub(crate) async fn compress(&self, messages: &mut Vec<Value>) -> Result<(), String> {
        let mut msgs = std::mem::take(messages);
        let r = super::compress::compress_context(
            self.window,
            self.client,
            self.api_url,
            self.api_key,
            self.model,
            &mut msgs,
            self.assistant_id,
            self.topic_id,
            self.token,
            self.keep_recent_tokens,
            self.tag,
            self.locale,
        )
        .await;
        *messages = msgs;
        r
    }

    /// Context-overflow auto-recovery gate (shared by both loops).
    ///
    /// When the round errored with a context-overflow classification and the retry
    /// budget allows, compresses in place. Returns `true` when the caller should
    /// `continue` the loop; `false` leaves the caller's failure path in charge.
    pub(crate) async fn try_overflow_recovery(
        &self,
        error: &str,
        message_count: usize,
        retries: &mut u32,
        max_retries: u32,
        messages: &mut Vec<Value>,
    ) -> bool {
        if overflow_recoverable(error, message_count, *retries, max_retries) {
            *retries += 1;
            if self.compress(messages).await.is_ok() {
                return true; // recovered -> caller continues the loop
            }
        }
        false
    }
}

/// Pure predicate of the overflow gate: retry budget + error classification +
/// minimum-length floor (context of <=4 messages cannot shrink usefully).
pub(crate) fn overflow_recoverable(
    error: &str,
    message_count: usize,
    retries: u32,
    max_retries: u32,
) -> bool {
    retries < max_retries && super::budget::is_context_overflow_error(error) && message_count > 4
}

/// One pre-computed tool result held between phase 1/2 collection and phase 3
/// (or cancellation backfill) emission.
#[derive(Clone)]
pub(crate) struct ToolExecResult {
    pub content_text: String,
    pub result_value: serde_json::Value,
    pub is_error: bool,
}

impl ToolExecResult {
    fn cancelled() -> Self {
        Self {
            content_text: "[cancelled]".to_string(),
            result_value: serde_json::json!({"status": "cancelled"}),
            is_error: true,
        }
    }
}

/// Per-round ledger: stores pre-computed results and records which tool-call
/// indices have already emitted a `role:"tool"` message/event.
pub(crate) struct ToolResultState {
    results: Vec<Option<ToolExecResult>>,
    emitted: Vec<bool>,
}

impl ToolResultState {
    pub(crate) fn new(count: usize) -> Self {
        Self {
            results: vec![None; count],
            emitted: vec![false; count],
        }
    }

    pub(crate) fn store(&mut self, index: usize, result: ToolExecResult) {
        self.results[index] = Some(result);
    }

    /// Mark an immediately-emitted result (phase 1 or phase 2) as handled.
    pub(crate) fn mark_emitted(&mut self, index: usize) {
        self.emitted[index] = true;
    }

    /// Take a stored result for normal phase-3 emission, but never emit an
    /// index that was already emitted immediately.
    pub(crate) fn take_for_emit(&mut self, index: usize) -> Option<ToolExecResult> {
        if self.emitted[index] {
            return None;
        }
        let result = self.results[index].take()?;
        self.emitted[index] = true;
        Some(result)
    }

    /// Backfill an index that did not emit before cancellation: use the
    /// stored result when present, otherwise a cancelled placeholder. Returns
    /// None when the index was already emitted.
    pub(crate) fn take_for_backfill(&mut self, index: usize) -> Option<ToolExecResult> {
        if self.emitted[index] {
            return None;
        }
        let result = self.results[index]
            .take()
            .unwrap_or_else(ToolExecResult::cancelled);
        self.emitted[index] = true;
        Some(result)
    }

    #[cfg(test)]
    pub(crate) fn is_emitted(&self, index: usize) -> bool {
        self.emitted[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::llm::streaming::RoundResult;

    fn rr(content: &str, api_content: Value, tcs: Vec<ToolCallAccum>) -> RoundResult {
        rr_with_reasoning(content, "", api_content, tcs)
    }

    /// Same as [`rr`] with the round's reasoning_content (DeepSeek round-trip tests).
    fn rr_with_reasoning(
        content: &str,
        reasoning: &str,
        api_content: Value,
        tcs: Vec<ToolCallAccum>,
    ) -> RoundResult {
        RoundResult {
            content: content.to_string(),
            reasoning: reasoning.to_string(),
            tool_calls: tcs,
            input_tokens: 0,
            output_tokens: 0,
            cached_input_tokens: 0,
            ttft_ms: None,
            images: Vec::new(),
            api_content,
            finish_reason: None,
        }
    }

    fn tc(id: &str, name: &str, args: &str) -> ToolCallAccum {
        ToolCallAccum {
            id: id.to_string(),
            name: name.to_string(),
            arguments: args.to_string(),
        }
    }

    #[test]
    fn assistant_message_shape_with_tool_calls() {
        let mut msgs = vec![json!({"role": "user", "content": "go"})];
        append_assistant_message(
            &mut msgs,
            &rr("", json!("working"), vec![tc("a1", "read_file", "{}")]),
            false,
            false,
        );
        let asst = msgs.last().unwrap();
        assert_eq!(asst["role"], "assistant");
        assert_eq!(asst["content"], "working");
        let tcs = asst["tool_calls"].as_array().unwrap();
        assert_eq!(tcs[0]["id"], "a1");
        assert_eq!(tcs[0]["type"], "function");
        assert_eq!(tcs[0]["function"]["name"], "read_file");
        assert_eq!(tcs[0]["function"]["arguments"], "{}");
    }

    #[test]
    fn assistant_message_no_tool_calls_omits_the_field() {
        let mut msgs = Vec::new();
        append_assistant_message(&mut msgs, &rr("hi", json!("hi"), Vec::new()), false, false);
        assert!(msgs[0].get("tool_calls").is_none());
    }

    #[test]
    fn main_loop_null_content_convention() {
        let mut msgs = Vec::new();
        // Empty string api_content -> JSON null (main loop convention)
        append_assistant_message(&mut msgs, &rr("", json!(""), Vec::new()), true, false);
        assert_eq!(msgs[0]["content"], Value::Null);
        // Non-empty stays a string
        let mut msgs2 = Vec::new();
        append_assistant_message(&mut msgs2, &rr("x", json!("x"), Vec::new()), true, false);
        assert_eq!(msgs2[0]["content"], "x");
    }

    /// DeepSeek tool-call contract (harness round 3): with the roundtrip flag the
    /// round's reasoning rides the assistant message back as `reasoning_content`
    /// (cross-round working memory); without it the field never appears (strict
    /// schemas); empty reasoning stays absent either way.
    #[test]
    fn assistant_message_roundtrips_reasoning_when_flagged() {
        let r_with = rr_with_reasoning(
            "content",
            "思考中……结论",
            json!("content"),
            vec![tc("a1", "read_file", "{}")],
        );
        let mut msgs = Vec::new();
        append_assistant_message(&mut msgs, &r_with, true, true);
        assert_eq!(msgs[0]["reasoning_content"], "思考中……结论");

        // Flag off: field absent (OpenAI strict schema never sees it)
        let mut msgs2 = Vec::new();
        append_assistant_message(&mut msgs2, &r_with, true, false);
        assert!(msgs2[0].get("reasoning_content").is_none());

        // Flag on but empty reasoning: absent (DeepSeek treats missing == no thinking)
        let r_empty = rr("", json!("content"), Vec::new());
        let mut msgs3 = Vec::new();
        append_assistant_message(&mut msgs3, &r_empty, true, true);
        assert!(msgs3[0].get("reasoning_content").is_none());
    }

    #[test]
    fn tool_message_four_field_shape() {
        let mut msgs = Vec::new();
        push_tool_message(&mut msgs, "t9", "write_file", "done");
        let tm = &msgs[0];
        assert_eq!(tm["role"], "tool");
        assert_eq!(tm["content"], "done");
        assert_eq!(tm["tool_call_id"], "t9");
        assert_eq!(tm["name"], "write_file");
        assert_eq!(tm.as_object().unwrap().len(), 4, "恰好 4 字段，无多余键");
    }

    #[test]
    fn error_text_convention() {
        assert_eq!(tool_error_text("boom"), "[Error] boom");
    }

    /// Overflow-recovery predicate (agent_loop slice 4): budget + error
    /// classification + minimum length, three conditions.
    #[test]
    fn overflow_recoverable_gates_on_all_three_conditions() {
        // Typical overflow error + budget available + enough messages -> recoverable
        assert!(overflow_recoverable("context length exceeded", 5, 0, 1));
        assert!(overflow_recoverable(
            "Maximum context window exceeded",
            8,
            0,
            2
        ));
        // Budget exhausted -> not recoverable
        assert!(!overflow_recoverable("context length exceeded", 5, 1, 1));
        // Non-overflow error -> not recoverable
        assert!(!overflow_recoverable("connection reset by peer", 5, 0, 1));
        // Not enough messages (<=4 can't shrink effectively) -> not recoverable
        assert!(!overflow_recoverable("context length exceeded", 4, 0, 1));
        // Combined: a non-overflow error is not recoverable even with budget left
        assert!(!overflow_recoverable("rate limited", 20, 0, 1));
    }

    #[test]
    fn length_continuation_appends_and_consumes_budget() {
        let mut msgs: Vec<Value> = Vec::new();
        let mut retries = 0;
        // Truncated with no tool calls, budget available -> continue
        assert!(try_length_continuation(
            &mut msgs,
            Some("length"),
            true,
            &mut retries,
            1
        ));
        assert_eq!(retries, 1);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["role"], "system");
        assert!(msgs[0]["content"].as_str().unwrap().contains("继续完成"));
        // Budget exhausted -> no second continuation
        assert!(!try_length_continuation(
            &mut msgs,
            Some("length"),
            true,
            &mut retries,
            1
        ));
        assert_eq!(msgs.len(), 1);
    }

    #[test]
    fn length_continuation_requires_length_and_no_tools() {
        let mut msgs: Vec<Value> = Vec::new();
        let mut retries = 0;
        // finish_reason != "length" -> no continuation
        assert!(!try_length_continuation(
            &mut msgs,
            Some("stop"),
            true,
            &mut retries,
            1
        ));
        // tool calls present -> no continuation (model is still working)
        assert!(!try_length_continuation(
            &mut msgs,
            Some("length"),
            false,
            &mut retries,
            1
        ));
        assert!(msgs.is_empty());
        assert_eq!(retries, 0);
    }

    /// P2-3 (harness feedback round 2): the continuation instruction must carry a
    /// tail anchor from the truncated reply — a bare "please continue" on
    /// multi-part structured output often loses the thread (list numbering
    /// restarting / paragraphs restarting).
    #[test]
    fn length_continuation_carries_tail_anchor() {
        let mut msgs: Vec<Value> = vec![
            json!({"role": "user", "content": "写报告"}),
            json!({"role": "assistant", "content": "## 报告\n\n1. 第一项内容……\n2. 第二项内容进行到一半：正在测"}),
        ];
        let mut retries = 0;
        assert!(try_length_continuation(
            &mut msgs,
            Some("length"),
            true,
            &mut retries,
            1
        ));
        let instr = msgs.last().unwrap()["content"].as_str().unwrap();
        assert!(
            instr.contains("继续完成"),
            "instruction body must be kept: {instr}"
        );
        assert!(
            instr.contains("正在测」"),
            "must carry the tail anchor (short content anchors on the full text, ending with '…正在测'): {instr}"
        );

        // Multimodal array content: concatenate the text parts, then take the tail
        let mut msgs2: Vec<Value> = vec![json!({
            "role": "assistant",
            "content": [
                {"type": "text", "text": "前段长文……"},
                {"type": "text", "text": "结尾锚点句子XYZ"}
            ]
        })];
        let mut retries2 = 0;
        assert!(try_length_continuation(
            &mut msgs2,
            Some("length"),
            true,
            &mut retries2,
            1
        ));
        let instr2 = msgs2.last().unwrap()["content"].as_str().unwrap();
        assert!(instr2.contains("句子XYZ"), "数组内容也应取到锚点: {instr2}");

        // Overlong content truncated to 200 chars (char-boundary safe)
        let long = "长".repeat(500);
        let mut msgs3: Vec<Value> = vec![json!({"role": "assistant", "content": long})];
        let mut retries3 = 0;
        assert!(try_length_continuation(
            &mut msgs3,
            Some("length"),
            true,
            &mut retries3,
            1
        ));
        let instr3 = msgs3.last().unwrap()["content"].as_str().unwrap();
        let anchor_len = instr3.chars().count();
        assert!(
            anchor_len < 300,
            "锚点应截断在 200 字符级别（含指令前缀）: {anchor_len}"
        );

        // No assistant message (theoretically unreachable): continuation still works without an anchor
        let mut msgs4: Vec<Value> = vec![json!({"role": "user", "content": "x"})];
        let mut retries4 = 0;
        assert!(try_length_continuation(
            &mut msgs4,
            Some("length"),
            true,
            &mut retries4,
            1
        ));
        assert!(msgs4.last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("继续完成"));
    }

    /// Shared display-triple: text part wins over serialization; error maps to [Error].
    #[test]
    fn tool_result_display_normalizes_both_loops() {
        use crate::core::models::{ToolResult, ToolResultContent};
        let tr = ToolResult {
            content: vec![ToolResultContent {
                kind: "text".into(),
                data: json!({ "text": "hello" }),
            }],
            is_error: false,
        };
        let (text, value, is_err) = tool_result_display(&Ok(tr));
        assert_eq!(text, "hello");
        // ToolResultContent serializes with its serde field names ({type, text}), not the Rust struct fields
        assert_eq!(value, json!([{ "type": "text", "text": "hello" }]));
        assert!(!is_err);

        // No text part -> whole-content serialization
        let tr2 = ToolResult {
            content: vec![ToolResultContent {
                kind: "image".into(),
                data: json!({"url": "u"}),
            }],
            is_error: true,
        };
        let (text2, _, is_err2) = tool_result_display(&Ok(tr2));
        assert!(text2.contains("image"));
        assert!(is_err2);

        // Error -> shared [Error] text
        let (text3, value3, is_err3) = tool_result_display(&Err("boom".into()));
        assert_eq!(text3, "[Error] boom");
        assert_eq!(value3, json!({ "error": "boom" }));
        assert!(is_err3);
    }

    #[test]
    fn cancellation_backfill_skips_already_emitted_results() {
        let mut state = ToolResultState::new(3);
        // Index 0 emitted immediately in phase 1; index 1 emitted immediately in phase 2.
        state.mark_emitted(0);
        state.mark_emitted(1);
        // Index 2 was never started when cancellation broke the round.
        assert!(state.take_for_backfill(0).is_none());
        assert!(state.take_for_backfill(1).is_none());
        let backfilled = state
            .take_for_backfill(2)
            .expect("placeholder for unemitted index");
        assert_eq!(backfilled.content_text, "[cancelled]");
        assert!(state.is_emitted(2));
        // Exactly-once: a second call is a no-op.
        assert!(state.take_for_backfill(2).is_none());
    }

    #[test]
    fn cancellation_backfill_preserves_a_stored_unemitted_result() {
        let mut state = ToolResultState::new(1);
        state.store(
            0,
            ToolExecResult {
                content_text: "disabled by circuit breaker".to_string(),
                result_value: serde_json::json!({"error": "disabled"}),
                is_error: true,
            },
        );
        // Cancellation arrived before phase 3 emitted the stored result.
        let result = state.take_for_backfill(0).expect("stored result");
        assert_eq!(result.content_text, "disabled by circuit breaker");
        assert!(result.is_error);
        assert!(state.take_for_backfill(0).is_none());
    }

    #[test]
    fn phase_three_emit_and_backfill_never_double_emit() {
        let mut state = ToolResultState::new(2);
        state.store(
            0,
            ToolExecResult {
                content_text: "first".to_string(),
                result_value: serde_json::json!([]),
                is_error: false,
            },
        );
        state.store(
            1,
            ToolExecResult {
                content_text: "second".to_string(),
                result_value: serde_json::json!([]),
                is_error: false,
            },
        );
        assert_eq!(state.take_for_emit(0).expect("first").content_text, "first");
        // Simulate phase-3 break before index 1.
        assert!(state.take_for_backfill(0).is_none());
        assert_eq!(
            state.take_for_backfill(1).expect("second").content_text,
            "second"
        );
    }
}
