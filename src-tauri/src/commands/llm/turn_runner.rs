//! AgentTurnRunner: the main agent's single-turn autonomous-loop runner (phase 4
//! item 1, sub-goal 4/5: main-loop closure → AgentTurnRunner).
//!
//! Historical shape: a ~1230-line `async move` closure inside `run_agent_turn_inner`
//! capturing 24 free variables (window/app handles, cancellation token, stream
//! manager, identity and context, model connection params, budgets, ...) —
//! structureless, untestable, silently growing with each new captured field. The
//! capture set is now explicit as the `AgentTurnRunner` struct:
//! - mod.rs constructs it once (replacing the line-by-line let-clone capture list);
//!   `run()` yields the original body future;
//! - the top of `run()` destructures back into the original names
//!   (`app: app_c`, `token: token_inner`, ...); the 1230-line loop body moved
//!   verbatim, zero changes;
//! - later sub-goals (subagents and extracting a shared agent_loop from the main
//!   loop) converge on this as the seam.

use crate::core::events as ev;
use crate::core::models::*;
use crate::core::state::StreamManager;
use crate::ierr;
use crate::utils::file_tools;
use crate::utils::git_tools;
use crate::utils::truncate::{truncate_chars_head, truncate_tool_result};
use futures_util::stream::FuturesUnordered;
use futures_util::StreamExt as _;
use serde_json::json;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, Window};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::budget::estimate_context_tokens_offload;
use super::checkpoints::finalize_checkpoints;
use super::client::streaming_http_client_pinned;
use super::handoff::{build_extract_transcript, consume_handoff_doc, write_handoff_doc};
use super::subagents::{
    drain_pending_subagent_notices, execute_get_subagent_result, handle_delegate_task,
    handle_delegate_tasks, record_subagent_outcome, register_running_subagent,
};
use super::tasks::{execute_ask_user, execute_task_board_tool};
use super::tool_dispatch::{
    build_main_tool_set, classify_outcome, is_parallel_safe, ToolFailureBreaker,
};
use super::tool_specs::{execute_artifact_read, execute_skill_read};
use super::usage::insert_usage_log;
use super::DelegateContext;
use super::{execute_builtin_tool, execute_tool_with_retry};
use crate::core::tool_names;

/// Subagent concurrency-cap resolution: config -1 means unlimited → use the tokio
/// semaphore's legal maximum `Semaphore::MAX_PERMITS` (usize::MAX exceeds
/// MAX_PERMITS and `Semaphore::new` would panic, crashing every agent turn in the
/// unlimited tier right at startup); 0 is invalid and falls back to 1; None defaults to 5.
fn resolve_subagent_concurrency(configured: Option<i32>) -> usize {
    match configured {
        Some(n) if n < 0 => Semaphore::MAX_PERMITS,
        Some(0) => 1,
        Some(n) => n.max(1) as usize,
        None => 5,
    }
}

/// Main-loop runner: all inputs of the single-turn autonomous loop (the old async-move closure's capture set).
pub(crate) struct AgentTurnRunner {
    pub(crate) window: Window,
    pub(crate) app: AppHandle,
    /// This turn's cancellation token (was token_inner; the parent token is for StreamManager registration)
    pub(crate) token: CancellationToken,
    /// Stream-task manager handle (was state_inner)
    pub(crate) streams: StreamManager,
    /// Structured (assistant_id, topic_id) task key (was task_key_inner)
    pub(crate) task_key: (String, String),
    pub(crate) assistant_id: String,
    pub(crate) topic_id: String,
    /// LOOP-1 turn generation id (identity-matched deregistration in the epilogue; was turn_id_c)
    pub(crate) turn_gen_id: String,
    /// This turn's ID (checkpoints and logs; was turn_id)
    pub(crate) turn_id: String,
    pub(crate) project_id: Option<String>,
    pub(crate) profile_overrides: Vec<ProfileModelOverride>,
    pub(crate) custom_profiles: Vec<CustomSubagentProfile>,
    pub(crate) mcp_server_ids: Vec<String>,
    pub(crate) locale: String,
    pub(crate) agent_mode: AgentMode,
    pub(crate) skills: Option<Vec<SkillConfig>>,
    pub(crate) messages_for_api: Vec<serde_json::Value>,
    pub(crate) api_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) web_search_enabled: bool,
    pub(crate) keep_recent_tokens: usize,
    pub(crate) max_output_tokens: Option<u32>,
    pub(crate) context_budget: usize,
    /// Reasoning effort for reasoning-capable models ("low"/"medium"/"high"); None = no reasoning parameter
    pub(crate) reasoning_level: Option<String>,
    /// Crashed-turn assistant text recovered from the checkpoint snapshot (empty on a
    /// normal turn). Seeds `accumulated_content` so the resumed turn's terminal done
    /// rewrites the bubble with pre-crash + post-resume text combined — otherwise the
    /// done rewrite would drop the pre-crash text from the visible message.
    pub(crate) resume_seed: String,
    /// Turn-scoped approval guard (collab guest prompts force approval for every tool
    /// call); subagents spawned by this turn inherit it.
    pub(crate) approval_policy: crate::core::permission::TurnApprovalPolicy,
}

impl AgentTurnRunner {
    /// Runs the autonomous turn loop to completion (epilogue included). The returned
    /// future is exactly the historic body_fut; the caller wraps it in catch_unwind.
    pub(crate) async fn run(self) {
        // Destructure back into the original local names (1230-line loop body unchanged;
        // historical run_agent_turn_inner naming preserved)
        let Self {
            window,
            app: app_c,
            token: token_inner,
            streams: state_inner,
            task_key: task_key_inner,
            assistant_id: assistant_id_c,
            topic_id: topic_id_c,
            turn_gen_id: turn_id_c,
            turn_id,
            project_id: project_id_c,
            profile_overrides: profile_overrides_c,
            custom_profiles: custom_profiles_c,
            mcp_server_ids: mcp_server_ids_c,
            locale: locale_c,
            agent_mode,
            skills,
            mut messages_for_api,
            api_url,
            api_key,
            model,
            web_search_enabled,
            keep_recent_tokens,
            max_output_tokens,
            context_budget,
            reasoning_level,
            resume_seed,
            approval_policy,
        } = self;

        // Vision-route material for computer control: main-model triple + UI locale +
        // the "vision" tier override. The actual route resolution (model directory +
        // keyring) happens only when the model requests a screenshot (see
        // execute_builtin_tool).
        let computer_vision = crate::commands::llm::vision::ComputerVisionCtx::new(
            &api_url,
            &api_key,
            &model,
            Some(locale_c.as_str()),
            &profile_overrides_c,
        );

        // Unwrap Skills (the frontend passes them only in Agent mode; empty in chat mode)
        let skills = skills.unwrap_or_default();
        // Load the app config (incl. auto-retry, subagent concurrency cap, memory toggle);
        // reads fall back to defaults on failure
        let app_config = crate::core::config::load_app_config_or_default(&app_c);

        // Subagent concurrency cap (-1 = unlimited, full-autonomy opt-in; 0 is
        // invalid and clamps to 1; the per-subagent round/context budgets and the
        // stop button remain the backstops)
        let max_concurrent = resolve_subagent_concurrency(app_config.max_concurrent_subagents);
        let subagent_semaphore = Arc::new(Semaphore::new(max_concurrent));

        // DeepSeek tool-call contract (harness round 3): the provider needs the
        // round's reasoning_content round-tripped as the model's cross-round
        // working memory — computed once per turn from the provider dispatch.
        let roundtrip_reasoning = crate::plugins::provider::ProviderManager::new()
            .for_url(&api_url)
            .roundtrip_reasoning_content(&model);

        // SEC-7: resolve + judge + pin the provider endpoint once per turn (the
        // chat path carries the real API key). A policy violation (metadata /
        // rebinding target) fails the turn outright — the request must not go out.
        // Localhost / LAN endpoints (engines, gateways) stay legitimate. The
        // early-exit mirrors the epilogue's terminal shape: done+error chunk so
        // the frontend resets, plus the registry cleanup; no checkpoint rows
        // exist yet, so there is nothing to finalize.
        let client = match streaming_http_client_pinned(&api_url).await {
            Ok(c) => c,
            Err(ssrf_err) => {
                tracing::error!("[SSRF] Provider endpoint refused: {ssrf_err}");
                let _ = window.emit(
                    ev::LLM_CHUNK,
                    StreamPayload {
                        assistant_id: assistant_id_c.clone(),
                        topic_id: topic_id_c.clone(),
                        content: format!("\n[Error: {}]", ssrf_err),
                        done: true,
                        error: Some(ssrf_err),
                        input_tokens: None,
                        output_tokens: None,
                        context_tokens: None,
                        cached_input_tokens: None,
                        ttft_ms: None,
                        images: None,
                    },
                );
                state_inner.remove_own(&task_key_inner, &turn_id_c);
                return;
            }
        };

        // Tool selection: inject a different tool set per agent mode
        // - Plan: research tools only (think + project_map + web)
        // - Normal/Auto: orchestration tools only (delegate_task + think + web + project_map)
        // - Chat + web search: web tools only
        // - Pure chat: no tools
        // MCP tool pass-through: in Agent mode, inject connected tools from the assistant's selected servers.
        // Only connected servers are pulled (unconnected ones are skipped with the existing warning semantics);
        // tool name conflicts (built-in tools or another server) are renamed at merge time, see build_main_tool_set.
        let mcp_tools: Option<crate::core::models::AssistantTools> =
            if agent_mode != AgentMode::Off && !mcp_server_ids_c.is_empty() {
                let mgr = app_c.state::<crate::plugins::mcp::McpServerManager>();
                let mcp_state = app_c.state::<crate::plugins::mcp::McpServerState>();
                crate::commands::mcp::list_mcp_tools_for_assistant_inner(
                    &app_c,
                    mgr.inner(),
                    mcp_state.inner(),
                    mcp_server_ids_c.clone(),
                    project_id_c.clone(),
                )
                .await
                .ok()
            } else {
                None
            };

        // Tool set assembly (mode matrix + MCP/memory/skill/archive injection), see build_main_tool_set
        let tool_set = build_main_tool_set(
            &app_c,
            &agent_mode,
            web_search_enabled,
            project_id_c.as_deref(),
            &skills,
            app_config.memory_enabled,
            mcp_tools.as_ref(),
        );
        let tools = tool_set.tools;
        let tool_server_map = tool_set.tool_server_map;
        let memory_effective = tool_set.memory_effective;
        let tools_slice: Option<&[ToolSpec]> = if tools.is_empty() { None } else { Some(&tools) };

        // Phase 4 item 1 (agent_loop slice 4): shared compression-guard context (budget gating + overflow recovery)
        let compress_ctx = super::round_artifacts::CompressCtx {
            window: &window,
            client: &client,
            api_url: &api_url,
            api_key: &api_key,
            model: &model,
            assistant_id: &assistant_id_c,
            topic_id: &topic_id_c,
            token: &token_inner,
            keep_recent_tokens,
            tag: "main",
            locale: &locale_c,
        };

        let mut round: u32 = 0;
        let mut final_error: Option<String> = None;
        let mut was_cancelled = false;
        // Token usage accumulated across rounds (for cost stats)
        let mut total_input_tokens: u32 = 0;
        let mut total_output_tokens: u32 = 0;
        let mut total_cached_tokens: u32 = 0;
        // Prefix-stability regression check: flag that compression just happened, to record cache hits on the first post-compression round
        let mut compressed_this_run: bool = false;
        // Unfinished-task tracking (handoff doc): forced stop (round limit) or error
        let mut incomplete_stop: bool = false;
        let mut last_finish_reason: Option<String> = None;
        // Peak context tokens: input_tokens of the last API call (for the context-window display)
        let mut context_input_tokens: u32 = 0;
        // TTFT of the most recent round (ms): request start -> first streamed token. Drives
        // the input-bar latency readout; None until a round produces its first token.
        let mut last_ttft_ms: Option<u32> = None;
        // Final text and generated images accumulated across rounds (sent once at done; idempotently replaces frontend chunk accumulation)
        // Resume turns start from the crashed turn's recovered text (see resume_seed).
        let mut accumulated_content = resume_seed;
        let mut all_images: Vec<GeneratedImage> = Vec::new();
        // Per-turn tool circuit breaker (harness finding: environment-blocked
        // retries can burn the whole round budget probing). Threshold is
        // configurable via `toolBreakerThreshold` (0 = default 6).
        let mut tool_breaker = ToolFailureBreaker::new(app_config.tool_breaker_threshold);

        // Project memory auto-injection: retrieve once from the first user message and insert at the stable prefix slot (index=1)
        if memory_effective && app_config.memory_auto_inject {
            if let Some(pid) = &project_id_c {
                if let Ok(project_root) = file_tools::resolve_project_root(&app_c, Some(pid)) {
                    if let Ok(store) = app_c
                        .state::<crate::services::memory::MemoryStoreManager>()
                        .open(&project_root)
                    {
                        let query = messages_for_api
                            .iter()
                            .find(|m| m.get("role").and_then(|v| v.as_str()) == Some("user"))
                            .and_then(|m| m.get("content").and_then(|v| v.as_str()))
                            .unwrap_or("")
                            .to_string();
                        let budget = app_config.memory_injection_budget_tokens as usize;
                        if !query.is_empty() && budget > 0 {
                            // Project-level embedding config (same as the write side) + dimension guard; then hybrid retrieval -> project-level rerank -> budget trim
                            let query_vec = crate::services::memory::retrieve::embed_query(
                                &app_c, &store, &query,
                            )
                            .await;
                            if let Some(block) = crate::services::memory::retrieve::inject_block(
                                &app_c, &store, &query, query_vec, budget,
                            )
                            .await
                            {
                                messages_for_api.insert(
                                    1,
                                    serde_json::json!({
                                        "role": "system",
                                        "content": format!("[项目记忆]\n{}", block)
                                    }),
                                );
                            }
                        }
                    }
                }
            }
        }
        // Previous-turn handoff re-injection: if the last turn ended unfinished (round limit / error / truncation),
        // consume its handoff doc and inject it as a system message so the new turn directly gets the completed work
        // and touched files instead of relying on the user's retelling. Consume-once: deleted after read, never injected twice.
        if let Some(handoff) = consume_handoff_doc(&app_c, &assistant_id_c, &topic_id_c) {
            // The insert point must not go past the last message (the user message must stay at the end)
            let insert_at = 2.min(messages_for_api.len().saturating_sub(1));
            messages_for_api.insert(
                insert_at,
                serde_json::json!({
                    "role": "system",
                    "content": format!("[上回合交接] 上一回合任务未完成，以下是交接文档（含已完成内容与涉及文件），请据此继续：
{}", handoff),
                }),
            );
            tracing::info!(
                "[handoff] 已回注上回合交接文档 ({} 字符)",
                handoff.chars().count()
            );
        }
        // Background-subagent completion notices (push channel): tasks that reached a
        // terminal state before this turn started are injected consume-once as one
        // merged system message (covers "background finished while the main agent was idle").
        if let Some(notice) =
            drain_pending_subagent_notices(&app_c, &assistant_id_c, &topic_id_c, &locale_c)
        {
            let insert_at = 2.min(messages_for_api.len().saturating_sub(1));
            messages_for_api.insert(
                insert_at,
                serde_json::json!({
                    "role": "system",
                    "content": notice,
                }),
            );
            tracing::info!(
                "[subagent-notice] 回合开始注入后台子智能体通知 ({} 字符)",
                notice.chars().count()
            );
        }
        // Context budget tracking: token-level and model-aware (threshold/reserve budgets derived from the window before task start)
        // Configurable max tool-call rounds per turn (LOOP-15: default 50 per
        // DEFAULT_MAX_TOOL_ROUNDS — the historic comment claimed 25); -1 = unlimited
        // (full-autonomy opt-in, see AgentLimits::effective_max_rounds)
        let max_rounds = super::effective_max_rounds(
            app_config.max_tool_rounds,
            crate::core::models::DEFAULT_MAX_TOOL_ROUNDS,
        );
        // Max continuation retries when output is truncated (finish_reason="length")
        const MAX_LENGTH_RETRIES: u32 = 2;
        let mut length_retries: u32 = 0;
        // Context overflow auto-recovery attempts: compress then retry
        const MAX_OVERFLOW_RETRIES: u32 = 1;
        let mut overflow_retries: u32 = 0;

        'outer: loop {
            round += 1;
            if token_inner.is_cancelled() {
                was_cancelled = true;
                break;
            }

            // Max tool-call rounds reached -> graceful stop (no abort; emit a note and end)
            if round > max_rounds {
                incomplete_stop = true;
                let note = "\n\n⚠️ 已达本轮最大工具调用轮数，任务未完成。如需继续，请再次发送。";
                accumulated_content.push_str(note);
                let _ = window.emit(
                    ev::LLM_CHUNK,
                    StreamPayload {
                        assistant_id: assistant_id_c.clone(),
                        topic_id: topic_id_c.clone(),
                        content: note.into(),
                        done: false,
                        error: None,
                        input_tokens: None,
                        output_tokens: None,
                        context_tokens: None,
                        cached_input_tokens: None,
                        ttft_ms: None,
                        images: None,
                    },
                );
                break 'outer;
            }

            // Notify frontend: a new round starts; it pushes an empty assistant placeholder
            let _ = window.emit(
                ev::LLM_ROUND_START,
                RoundStartPayload {
                    assistant_id: assistant_id_c.clone(),
                    topic_id: topic_id_c.clone(),
                    round,
                },
            );

            // Queued user messages (omp-style steering): deliver at the round boundary —
            // after the previous round's tool results landed, before this LLM call.
            // Plain role:"user" injection is safe here: the loop only reaches this point
            // after all role:tool messages for the previous round's calls were backfilled
            // (no tool_use/tool pairing violation). First round is skipped: nothing is
            // queued before the turn starts (frontend gates the enqueue on the running stream).
            let queued = if round == 1 {
                Vec::new()
            } else {
                app_c
                    .state::<crate::core::state::PendingUserMessages>()
                    .drain(&task_key_inner)
            };
            if !queued.is_empty() {
                for text in &queued {
                    messages_for_api.push(serde_json::json!({
                        "role": "user",
                        "content": text,
                    }));
                }
                tracing::info!("[steer] 轮边界注入排队用户消息 ({} 条)", queued.len());
                // The frontend already inserted the user bubbles when the messages were
                // queued (persisted via append_message then); its transcript stays ahead of
                // the model context here, matching the normal send-then-stream ordering.
            }

            // Background-subagent completion notices (push channel, in-turn): tasks
            // that reached a terminal state while this turn was running are injected
            // consume-once as a trailing system message (after this round's
            // role:tool messages are filled in, before the next LLM call — a safe
            // position; system messages may appear anywhere in the message stream).
            if let Some(notice) =
                drain_pending_subagent_notices(&app_c, &assistant_id_c, &topic_id_c, &locale_c)
            {
                messages_for_api.push(serde_json::json!({
                    "role": "system",
                    "content": notice,
                }));
                tracing::info!(
                    "[subagent-notice] 轮内注入后台子智能体通知 ({} 字符)",
                    notice.chars().count()
                );
            }

            // No hard round limit below the cap above: complex tasks may need many rounds of tool
            // calls; the loop ends only when the model stops issuing tool calls (task done) or the user stops it.
            let (round_msgs, round_tools) = (messages_for_api.as_slice(), tools_slice);

            let round_result = super::streaming::stream_one_round(
                &window,
                &token_inner,
                &client,
                api_url.clone(),
                &api_key,
                &model,
                round_msgs,
                round_tools,
                &assistant_id_c,
                &topic_id_c,
                false,
                None, // main conversation: deltas emit llm-chunk / llm-reasoning directly
                Some(&app_c),
                true,
                max_output_tokens,
                app_config.model_call_retries,
                reasoning_level.as_deref(),
            )
            .await;

            let round_result = match round_result {
                Ok(r) => r,
                Err(e) => {
                    if e == "cancelled" {
                        was_cancelled = true;
                        break 'outer;
                    }
                    // Context overflow auto-recovery: compress earlier messages and retry once so long sessions don't fail outright
                    // (shared gate; on false the failure path below stands)
                    if compress_ctx
                        .try_overflow_recovery(
                            &e,
                            messages_for_api.len(),
                            &mut overflow_retries,
                            MAX_OVERFLOW_RETRIES,
                            &mut messages_for_api,
                        )
                        .await
                    {
                        tracing::warn!("[overflow] 上下文溢出，已压缩并重试: {}", e);
                        continue;
                    }
                    incomplete_stop = true;
                    final_error = Some(e);
                    break 'outer;
                }
            };

            // Accumulate token usage
            total_input_tokens += round_result.input_tokens;
            total_output_tokens += round_result.output_tokens;
            total_cached_tokens += round_result.cached_input_tokens;
            last_finish_reason = round_result.finish_reason.clone();

            // Prefix-stability regression check: cache hit rate on the first round after compression (stable prefix blocks should still hit)
            if compressed_this_run {
                compressed_this_run = false;
                let hit_pct = if round_result.input_tokens > 0 {
                    (round_result.cached_input_tokens as f64 / round_result.input_tokens as f64)
                        * 100.0
                } else {
                    0.0
                };
                tracing::info!(
                    "[cache] 压缩后首轮 input_tokens={}, cached_input_tokens={}（命中率 {:.1}%）",
                    round_result.input_tokens,
                    round_result.cached_input_tokens,
                    hit_pct
                );
            }
            // Record peak context (input_tokens of the last round)
            context_input_tokens = round_result.input_tokens;
            // Latest measured TTFT (only rounds that actually produced a token have one)
            if round_result.ttft_ms.is_some() {
                last_ttft_ms = round_result.ttft_ms;
            }
            // Per-round usage ping (no content): lets the frontend context bar track the
            // growing prompt across a multi-round turn (mainstream agent harnesses update
            // context per API call, not only at turn end). input/output carry the running
            // turn totals so the mid-turn display matches the final done event.
            // ttft_ms carries the LATEST round's latency so the readout updates per round.
            let _ = window.emit(
                ev::LLM_CHUNK,
                StreamPayload {
                    assistant_id: assistant_id_c.clone(),
                    topic_id: topic_id_c.clone(),
                    content: String::new(),
                    done: false,
                    error: None,
                    input_tokens: Some(total_input_tokens),
                    output_tokens: Some(total_output_tokens),
                    context_tokens: Some(context_input_tokens),
                    cached_input_tokens: Some(total_cached_tokens),
                    ttft_ms: last_ttft_ms,
                    images: None,
                },
            );
            // Accumulate final text and generated images (incl. aio-image markers, returned with done)
            accumulated_content.push_str(&round_result.content);
            all_images.extend(round_result.images.clone());

            // Persist this round's token usage to usage_log
            insert_usage_log(
                &app_c,
                &assistant_id_c,
                &topic_id_c,
                &model,
                round,
                round_result.input_tokens,
                round_result.output_tokens,
                round_result.cached_input_tokens,
            );

            // Append this round's assistant message (incl. tool_calls) to the context.
            // Phase 4 item 1 (shared agent_loop foundation): construction shared with
            // the subagent loop.
            // roundtrip_reasoning: DeepSeek contract — the chain of thought travels
            // back with messages (the model's cross-round working memory).
            super::round_artifacts::append_assistant_message(
                &mut messages_for_api,
                &round_result,
                true,
                roundtrip_reasoning,
            );

            // Output truncated (finish_reason="length") with no tool calls: append a continuation
            // instruction and retry (bounded) instead of ending mid-reply.
            if super::round_artifacts::try_length_continuation(
                &mut messages_for_api,
                round_result.finish_reason.as_deref(),
                round_result.tool_calls.is_empty(),
                &mut length_retries,
                MAX_LENGTH_RETRIES,
            ) {
                continue;
            }

            // No tool calls -> task complete, end the whole turn
            if round_result.tool_calls.is_empty() {
                break 'outer;
            }

            // Tool-call execution: three phases
            // Phase 1 - collect concurrent futures (delegate_task(s) delegation + read-only built-in tools);
            //           mutating tools (file writes / commands / git writes / MCP - side effects unknown) run serially in original order
            // Phase 2 - await all futures concurrently via FuturesUnordered, emitting each result on completion
            // Phase 3 - emit serial results in original index order + backfill all role:tool messages
            // (semantics follow Claude Code / Codex CLI parallel tool calling; backfill keeps index order, API semantics unchanged)

            /// B6: downcasts a caught panic payload to its message (&str/String payloads
            /// carry it directly; anything else is opaque). Mirrors the inline downcast in
            /// the LOOP-6 epilogue (commands/llm/mod.rs) — kept local because the mod.rs
            /// site inlines it once.
            fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
                payload
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string())
            }

            // Per-round ledger: pre-computed results plus emitted-index tracking so
            // each tool call emits exactly one role:tool message/event even when a
            // stop arrives between phases (shared implementation in round_artifacts).
            let mut tool_results =
                super::round_artifacts::ToolResultState::new(round_result.tool_calls.len());

            // Collect concurrently executable futures (subagent delegation + read-only built-in tools) with their indices
            let mut parallel_futures: Vec<(
                usize,
                futures_util::future::BoxFuture<'static, Result<ToolResult, String>>,
            )> = Vec::new();

            for (i, tc) in round_result.tool_calls.iter().enumerate() {
                if token_inner.is_cancelled() {
                    was_cancelled = true;
                    break;
                }
                let server_id = tool_server_map.get(&tc.name).cloned();
                let args_val: serde_json::Value =
                    serde_json::from_str(&tc.arguments).unwrap_or(json!({}));

                // Circuit breaker: a tool that failed CONSECUTIVELY (environment
                // blocking signature) is disabled for the rest of the turn —
                // short-circuit with an explanation instead of executing again
                // (harness finding: a tester subagent burned all 25 rounds probing).
                if tool_breaker.is_disabled(&tc.name) {
                    let blocked = tool_breaker.blocked_message(&tc.name);
                    tool_results.store(
                        i,
                        super::round_artifacts::ToolExecResult {
                            content_text: blocked.clone(),
                            result_value: json!({"error": blocked}),
                            is_error: true,
                        },
                    );
                    continue;
                }

                if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                    && tc.name == tool_names::DELEGATE_TASK
                {
                    // Check the wait argument: false = run in the background (fire-and-forget)
                    let wait_for_result = args_val
                        .get("wait")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    if !wait_for_result {
                        // Fire-and-forget: the subagent runs in the background, the main agent continues immediately.
                        // Dual channel: outcome cached for get_subagent_result (pull) + completion notice
                        // queued for system-message injection (push).
                        let args_val_clone = args_val.clone();
                        // Child token: parent cancellation cascades; stop_subagent can cancel this background subagent by ID
                        let token_clone = token_inner.child_token();
                        let token_for_registry = token_clone.clone();
                        let subagent_id = uuid::Uuid::new_v4().to_string();
                        let sid = subagent_id.clone();
                        let app_c2 = app_c.clone();
                        // Register the Running state (queryable immediately by get_subagent_result)
                        let bg_profile = args_val_clone["profile"]
                            .as_str()
                            .unwrap_or("general")
                            .to_string();
                        let bg_task =
                            truncate_chars_head(args_val_clone["task"].as_str().unwrap_or(""), 100);
                        register_running_subagent(&app_c, &subagent_id, bg_profile, bg_task);
                        // Phase 4 item 1 (sub-goal 3/5): inherited context packed once, replacing the 17-item clone waterfall
                        let bg_ctx = DelegateContext {
                            window: window.clone(),
                            app: app_c.clone(),
                            client: client.clone(),
                            api_url: api_url.clone(),
                            api_key: api_key.clone(),
                            model: model.clone(),
                            parent_assistant_id: assistant_id_c.clone(),
                            parent_topic_id: topic_id_c.clone(),
                            project_id: project_id_c.clone(),
                            agent_mode: agent_mode.clone(),
                            token: token_clone,
                            profile_model_overrides: profile_overrides_c.clone(),
                            custom_profiles: custom_profiles_c.clone(),
                            mcp_server_ids: mcp_server_ids_c.clone(),
                            semaphore: subagent_semaphore.clone(),
                            locale: locale_c.clone(),
                            approval_policy: approval_policy.clone(),
                        };
                        // Ownership info for the background completion notice (moved into the spawn)
                        let assistant_id_clone = assistant_id_c.clone();
                        let topic_id_clone = topic_id_c.clone();
                        let locale_clone = locale_c.clone();
                        let jh = tokio::spawn(async move {
                            // B6 (LOOP-6 pattern): a panic in the delegation chain must
                            // not wedge the subagent id forever — the handle is removed
                            // and a Failed outcome recorded on the panic path too.
                            use futures_util::FutureExt as _;
                            let result = std::panic::AssertUnwindSafe(handle_delegate_task(
                                &bg_ctx,
                                &args_val_clone,
                            ))
                            .catch_unwind()
                            .await
                            .unwrap_or_else(|payload| {
                                let msg = panic_message(&payload);
                                tracing::error!("[subagent:{sid}] panicked: {msg}");
                                Err(format!("panic: {msg}"))
                            });
                            // Remove handle from registry on completion
                            if let Some(handles) =
                                app_c2.try_state::<crate::core::state::SubagentHandles>()
                            {
                                handles.0.remove(&sid);
                            }
                            // Dual-channel completion: the single write point for the
                            // terminal state (Done/Failed/Cancelled) + enqueueing the
                            // notice + waking get_subagent_result waiters; errors also
                            // keep tracing visibility.
                            let (profile_name, task_summary) = {
                                let completions =
                                    app_c2.state::<crate::core::state::SubagentCompletions>();
                                completions
                                    .outcomes
                                    .get(&sid)
                                    .map(|e| (e.profile_name.clone(), e.task_summary.clone()))
                                    .unwrap_or_default()
                            };
                            record_subagent_outcome(
                                &app_c2,
                                &assistant_id_clone,
                                &topic_id_clone,
                                &sid,
                                &profile_name,
                                &task_summary,
                                &locale_clone,
                                &result,
                            );
                            if let Err(e) = &result {
                                tracing::error!("[subagent:{sid}] 后台子智能体失败: {e}");
                            }
                        });
                        // Register the handle and token so stop_subagent can cancel this subagent by ID.
                        if let Some(handles) =
                            app_c.try_state::<crate::core::state::SubagentHandles>()
                        {
                            handles
                                .0
                                .insert(subagent_id.clone(), (jh, token_for_registry));
                        }
                        // Immediate result: acknowledge the fire-and-forget
                        let content_text = format!(
                            "子智能体已在后台启动 (ID: {})，完成后将自动通知；可随时用 get_subagent_result 查询",
                            subagent_id
                        );
                        tool_results.store(
                            i,
                            super::round_artifacts::ToolExecResult {
                                content_text: content_text.clone(),
                                result_value: json!({"status": "started", "subagent_id": subagent_id}),
                                is_error: false,
                            },
                        );
                    } else {
                        // Subagent delegation: collect the future, run it in parallel later.
                        // Phase 4 item 1 (sub-goal 3/5): inherited context packed once (delegate_ctx).
                        let args_val_clone = args_val.clone();
                        let ctx = super::delegate_ctx::DelegateContext {
                            window: window.clone(),
                            app: app_c.clone(),
                            client: client.clone(),
                            api_url: api_url.clone(),
                            api_key: api_key.clone(),
                            model: model.clone(),
                            parent_assistant_id: assistant_id_c.clone(),
                            parent_topic_id: topic_id_c.clone(),
                            project_id: project_id_c.clone(),
                            agent_mode: agent_mode.clone(),
                            token: token_inner.clone(),
                            profile_model_overrides: profile_overrides_c.clone(),
                            custom_profiles: custom_profiles_c.clone(),
                            mcp_server_ids: mcp_server_ids_c.clone(),
                            semaphore: subagent_semaphore.clone(),
                            locale: locale_c.clone(),
                            approval_policy: approval_policy.clone(),
                        };

                        let fut =
                            Box::pin(
                                async move { handle_delegate_task(&ctx, &args_val_clone).await },
                            );
                        parallel_futures.push((i, fut));
                    }
                } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                    && tc.name == tool_names::DELEGATE_TASKS
                {
                    // Batch parallel: collect one future into parallel_futures.
                    // Phase 4 item 1 (sub-goal 3/5): inherited context packed once (delegate_ctx).
                    let args_val_clone = args_val.clone();
                    let ctx = super::delegate_ctx::DelegateContext {
                        window: window.clone(),
                        app: app_c.clone(),
                        client: client.clone(),
                        api_url: api_url.clone(),
                        api_key: api_key.clone(),
                        model: model.clone(),
                        parent_assistant_id: assistant_id_c.clone(),
                        parent_topic_id: topic_id_c.clone(),
                        project_id: project_id_c.clone(),
                        agent_mode: agent_mode.clone(),
                        token: token_inner.clone(),
                        profile_model_overrides: profile_overrides_c.clone(),
                        custom_profiles: custom_profiles_c.clone(),
                        mcp_server_ids: mcp_server_ids_c.clone(),
                        semaphore: subagent_semaphore.clone(),
                        locale: locale_c.clone(),
                        approval_policy: approval_policy.clone(),
                    };

                    let fut =
                        Box::pin(async move { handle_delegate_tasks(&ctx, &args_val_clone).await });
                    parallel_futures.push((i, fut));
                } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                    && tc.name == tool_names::GET_SUBAGENT_RESULT
                {
                    // Pull channel: query/wait for background-subagent results. Joins
                    // the delegate family in the phase-2 parallel pool (multiple
                    // background tasks can be awaited in parallel within one round;
                    // itself side-effect-free).
                    let app_clone = app_c.clone();
                    let args_val_clone = args_val.clone();
                    let token_clone = token_inner.clone();
                    let fut = Box::pin(async move {
                        execute_get_subagent_result(&app_clone, &args_val_clone, &token_clone).await
                    });
                    parallel_futures.push((i, fut));
                } else {
                    // Non-delegate tool: execute immediately in order
                    // Extract the file path before tool execution (args_val may be moved into the MCP call)
                    let file_path_for_diff: Option<String> = if [
                        tool_names::WRITE_FILE,
                        tool_names::REPLACE_IN_FILE,
                        tool_names::DELETE_FILE,
                    ]
                    .contains(&tc.name.as_str())
                    {
                        args_val["path"].as_str().map(|s| s.to_string())
                    } else {
                        None
                    };
                    let tool_result = if server_id.as_deref()
                        == Some(crate::core::ids::BUILTIN_SERVER_ID)
                        && tc.name == "read_artifact"
                    {
                        execute_artifact_read(
                            &app_c,
                            args_val["artifact_id"].as_str().unwrap_or(""),
                        )
                    } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                        && tc.name == "read_skill"
                    {
                        execute_skill_read(&skills, args_val["name"].as_str().unwrap_or(""))
                    } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                        && matches!(
                            tc.name.as_str(),
                            tool_names::CREATE_TASKS | tool_names::UPDATE_TASK | "list_tasks"
                        )
                    {
                        // Orchestrator task board: in-memory metadata + frontend mirror,
                        // dispatched before the permission path (read_artifact precedent)
                        Ok(execute_task_board_tool(
                            &app_c,
                            &assistant_id_c,
                            &topic_id_c,
                            &tc.name,
                            &args_val,
                        ))
                    } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                        && tc.name == tool_names::ASK_USER
                    {
                        // Clarification questions: pauses the loop until the user answers
                        // (respond_agent_question), the token cancels, or the timeout fires
                        execute_ask_user(
                            &app_c,
                            &assistant_id_c,
                            &topic_id_c,
                            &args_val,
                            &token_inner,
                        )
                        .await
                    } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID)
                        && app_config.parallel_tool_execution
                        && is_parallel_safe(&tc.name)
                    {
                        // Read-only built-in tool: execute concurrently (semantics follow Claude Code /
                        // Codex CLI parallel tool calling). Collected as a future that shares the phase-2
                        // FuturesUnordered with subagent delegations, emitting on completion; mutating tools
                        // are unaffected (still serial in original order), role:tool backfill keeps index order.
                        let app_c2 = app_c.clone();
                        let tn = tc.name.clone();
                        let args_val_c = args_val.clone();
                        let pid = project_id_c.clone();
                        let mode = agent_mode.clone();
                        let tok = token_inner.clone();
                        let vision_c = computer_vision.clone();
                        let policy = approval_policy.clone();
                        let net = web_search_enabled;
                        let fut = Box::pin(async move {
                            execute_builtin_tool(
                                &app_c2,
                                &tn,
                                &args_val_c,
                                pid.as_deref(),
                                &mode,
                                &tok,
                                "main-agent",
                                None,
                                Some(&vision_c),
                                &policy,
                                net,
                            )
                            .await
                        });
                        parallel_futures.push((i, fut));
                        continue;
                    } else if server_id.as_deref() == Some(crate::core::ids::BUILTIN_SERVER_ID) {
                        execute_builtin_tool(
                            &app_c,
                            &tc.name,
                            &args_val,
                            project_id_c.as_deref(),
                            &agent_mode,
                            &token_inner,
                            "main-agent",
                            None,
                            Some(&computer_vision),
                            &approval_policy,
                            web_search_enabled,
                        )
                        .await
                    } else {
                        // MCP tools go through the auto-retry wrapper (network errors are retried, permission/argument errors are not)
                        let tc_name = tc.name.clone();
                        let sid_opt = server_id.clone();
                        let app_c2 = app_c.clone();
                        let args_val_c = args_val.clone();
                        let pid = project_id_c.clone();
                        let mode = agent_mode.clone();
                        let tok = token_inner.clone();
                        let ac = app_config.clone();
                        let policy_c = approval_policy.clone();
                        execute_tool_with_retry(
                            || {
                                let app = app_c2.clone();
                                let args = args_val_c.clone();
                                let pid_c = pid.clone();
                                let mode_c = mode.clone();
                                let tok_c = tok.clone();
                                let sid = sid_opt.clone();
                                let tn = tc_name.clone();
                                let policy = policy_c.clone();
                                async move {
                                    match sid {
                                        Some(s) => {
                                            crate::commands::mcp::execute_tool_call(
                                                &app, &s, &tn, args, pid_c.as_deref(), &mode_c, &tok_c,
                                                &policy,
                                            ).await
                                        }
                                        None => Err(ierr!(
                                            "工具 {} 的 MCP server 未连接或意外断开，请检查 MCP 服务器状态",
                                            "The MCP server for tool {} is not connected or dropped unexpectedly; check the MCP server status",
                                            tn
                                        )),
                                    }
                                }
                            },
                            &ac,
                            &tok,
                        ).await
                    };

                    // Shared display-triple conversion (round_artifacts)
                    let (mut content_text, result_value, is_error) =
                        super::round_artifacts::tool_result_display(&tool_result);
                    // Circuit breaker v2 (harness round 3): only ENV-class failures
                    // count toward the disable; from the warning band an early-
                    // warning line rides along with the result text.
                    let outcome = classify_outcome(is_error, &content_text);
                    if let Some(n) = tool_breaker.record(&tc.name, outcome) {
                        content_text.push_str(&tool_breaker.warn_message(&tc.name, n));
                    }
                    // For file-modifying tools, capture the diff for frontend display
                    let file_changes = file_path_for_diff
                        .and_then(|path| {
                            file_tools::resolve_project_root(&app_c, project_id_c.as_deref())
                                .ok()
                                .and_then(|root| git_tools::capture_file_diff(&root, &path))
                        })
                        .map(|fc| vec![fc]);
                    // Emit the result immediately (without waiting for other tools)
                    let _ = window.emit(
                        ev::LLM_TOOL_RESULT,
                        ToolResultPayload {
                            assistant_id: assistant_id_c.clone(),
                            topic_id: topic_id_c.clone(),
                            tool_call_id: tc.id.clone(),
                            name: tc.name.clone(),
                            content: content_text.clone(),
                            result: result_value.clone(),
                            is_error,
                            file_changes,
                            full_content: Some(content_text.clone()),
                        },
                    );

                    // Backfill the role:tool message immediately (shared construction)
                    super::round_artifacts::push_tool_message(
                        &mut messages_for_api,
                        &tc.id,
                        &tc.name,
                        &truncate_tool_result(&content_text),
                    );
                    tool_results.mark_emitted(i);
                }
            }

            // Phase 2 - run subagent delegations and read-only built-in tools concurrently (FuturesUnordered)
            if !parallel_futures.is_empty() {
                let mut unordered = FuturesUnordered::new();
                for (i, fut) in parallel_futures {
                    unordered.push(async move {
                        let result = fut.await;
                        (i, result)
                    });
                }

                // LOOP-5: the wait itself must honor cancellation — a queued
                // delegation (or any slow parallel tool) must not pin the turn open
                // for minutes after the user pressed stop. On cancel the remaining
                // futures are dropped; their inner tasks share the token and wind
                // down, and the round's bookkeeping below still runs.
                loop {
                    let (i, result) = tokio::select! {
                        _ = token_inner.cancelled() => {
                            was_cancelled = true;
                            break;
                        }
                        next = unordered.next() => match next {
                            Some(pair) => pair,
                            None => break,
                        },
                    };
                    // Shared display-triple conversion (round_artifacts)
                    let (mut content_text, result_value, is_error) =
                        super::round_artifacts::tool_result_display(&result);
                    // Circuit breaker v2 (harness round 3): env-class counting + warning band
                    let outcome = classify_outcome(is_error, &content_text);
                    if let Some(n) = tool_breaker.record(&round_result.tool_calls[i].name, outcome)
                    {
                        content_text.push_str(
                            &tool_breaker.warn_message(&round_result.tool_calls[i].name, n),
                        );
                    }
                    // Emit this delegate result immediately
                    let tc = &round_result.tool_calls[i];
                    let _ = window.emit(
                        ev::LLM_TOOL_RESULT,
                        ToolResultPayload {
                            assistant_id: assistant_id_c.clone(),
                            topic_id: topic_id_c.clone(),
                            tool_call_id: tc.id.clone(),
                            name: tc.name.clone(),
                            content: content_text.clone(),
                            result: result_value.clone(),
                            is_error,
                            file_changes: None,
                            full_content: Some(content_text.clone()),
                        },
                    );

                    // Backfill the role:tool message immediately (shared construction)
                    super::round_artifacts::push_tool_message(
                        &mut messages_for_api,
                        &tc.id,
                        &tc.name,
                        &truncate_tool_result(&content_text),
                    );
                    tool_results.mark_emitted(i);
                }
            }

            // Emit results in original index order + backfill role:tool messages
            for (i, tc) in round_result.tool_calls.iter().enumerate() {
                if token_inner.is_cancelled() {
                    was_cancelled = true;
                    break;
                }
                if let Some(result) = tool_results.take_for_emit(i) {
                    let _ = window.emit(
                        ev::LLM_TOOL_RESULT,
                        ToolResultPayload {
                            assistant_id: assistant_id_c.clone(),
                            topic_id: topic_id_c.clone(),
                            tool_call_id: tc.id.clone(),
                            name: tc.name.clone(),
                            content: result.content_text.clone(),
                            result: result.result_value,
                            is_error: result.is_error,
                            file_changes: None,
                            full_content: Some(result.content_text.clone()),
                        },
                    );

                    super::round_artifacts::push_tool_message(
                        &mut messages_for_api,
                        &tc.id,
                        &tc.name,
                        &truncate_tool_result(&result.content_text),
                    );
                }
            }

            // B3: a cancelled round leaves some tool-call indices without an emitted
            // role:tool message (e.g. phase 2 futures dropped at the select! break);
            // the checkpoint must not persist assistant tool_calls without role:tool
            // responses — providers reject that sequence on resume (400) and the
            // checkpoint/resume feature breaks for the most common crash window
            // (long tool work). Backfill every unemitted index exactly once: a
            // stored-but-unemitted result keeps its real content, otherwise a terse
            // cancelled placeholder keeps the saved sequence valid. Indices already
            // emitted immediately are skipped.
            if was_cancelled {
                for (i, tc) in round_result.tool_calls.iter().enumerate() {
                    let Some(result) = tool_results.take_for_backfill(i) else {
                        continue;
                    };
                    let _ = window.emit(
                        ev::LLM_TOOL_RESULT,
                        ToolResultPayload {
                            assistant_id: assistant_id_c.clone(),
                            topic_id: topic_id_c.clone(),
                            tool_call_id: tc.id.clone(),
                            name: tc.name.clone(),
                            content: result.content_text.clone(),
                            result: result.result_value,
                            is_error: result.is_error,
                            file_changes: None,
                            full_content: Some(result.content_text.clone()),
                        },
                    );
                    super::round_artifacts::push_tool_message(
                        &mut messages_for_api,
                        &tc.id,
                        &tc.name,
                        &truncate_tool_result(&result.content_text),
                    );
                }
            }

            // Context budget check (token-level, model-aware): estimate the context, compress past the threshold
            // LOOP-8: the estimate (near-budget: exact tiktoken over the whole context) runs on the blocking pool.
            let estimated_tokens: usize =
                estimate_context_tokens_offload(&model, &messages_for_api, context_budget).await;
            if estimated_tokens > context_budget && messages_for_api.len() > 4 {
                // Phase 4 item 1 (agent_loop slice 4): the compression call goes through the shared CompressCtx (events still emitted here — main-loop only)
                // Token-guarded: the summarization call is a non-streaming LLM request
                // (up to 60s) — the stop button must stay responsive through it.
                let compressed = tokio::select! {
                    _ = token_inner.cancelled() => None,
                    r = compress_ctx.compress(&mut messages_for_api) => Some(r),
                };
                match compressed {
                    None => {
                        was_cancelled = true;
                        break;
                    }
                    Some(Ok(_)) => {
                        compressed_this_run = true;
                        let _ = window.emit(
                            ev::LLM_COMPRESSION,
                            json!({
                                "round": round,
                                "result": "ok",
                                "estimated_tokens": estimated_tokens,
                                "keep_recent_tokens": keep_recent_tokens,
                            }),
                        );
                    }
                    Some(Err(e)) => {
                        let _ = window.emit(ev::LLM_COMPRESSION_FAILED, json!({"error": e}));
                    }
                }
            }

            // Checkpoint: persist a snapshot at the end of EACH round (LOOP-2: this
            // block used to sit after the loop — a crash mid-turn then had NO active
            // checkpoint and resume always restarted the turn from scratch, despite
            // the module doc and retention policy promising per-round snapshots).
            // The turn's context is settled here: tool backfill + compression done.
            // LOOP-7: serialize BEFORE taking the global SQLite lock — serializing
            // a multi-MB context under `DbState` blocked every other database user.
            // (review fix M-2) the write itself also moved off the async worker: the
            // synchronous INSERT/DELETE of a multi-MB snapshot executed inline would
            // block a tokio worker for tens of ms (WAL busy_timeout worst case 5s).
            // spawn_blocking + await: the worker is released during the blocking
            // write; ordering semantics unchanged (this round's snapshot must be on
            // disk before the next round starts).
            {
                let messages_json = serde_json::to_string(&messages_for_api).unwrap_or_default();
                let app_for_ckpt = app_c.clone();
                let topic = topic_id_c.clone();
                let turn = turn_id.clone();
                let round_c = round;
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let conn = app_for_ckpt.state::<crate::core::state::DbState>();
                    crate::commands::llm::checkpoints::save_checkpoint_json(
                        &conn.0.lock(),
                        &topic,
                        &turn,
                        round_c,
                        &messages_json,
                    );
                })
                .await;
            }
        }

        // ===== Incomplete task -> handoff document =====
        // Triggered by: forced stop (round limit), error, or a truncated final response (length)
        let ended_incomplete = !was_cancelled
            && (incomplete_stop
                || final_error.is_some()
                || last_finish_reason.as_deref() == Some("length"));
        if ended_incomplete {
            match write_handoff_doc(
                &app_c,
                &assistant_id_c,
                &topic_id_c,
                &accumulated_content,
                &messages_for_api,
                &final_error,
            ) {
                Ok(path) => {
                    let reason = if final_error.is_some() {
                        "error"
                    } else if incomplete_stop {
                        "max_rounds"
                    } else {
                        "incomplete"
                    };
                    let _ = window.emit(
                        ev::LLM_HANDOFF,
                        json!({
                            "assistant_id": assistant_id_c,
                            "topic_id": topic_id_c,
                            "path": path,
                            "reason": reason,
                        }),
                    );
                    // The doc is consume-once (read and deleted by the next turn), so a
                    // transcript note announcing it would outlive the file and mislead the
                    // user ("handoff doc generated" with no doc left to open) — the visible
                    // transcript therefore only carries the real error, while the structured
                    // record stays in the LLM_HANDOFF timeline step.
                    tracing::info!("[handoff] 未完成任务已生成交接文档: {}", path);
                }
                Err(err) => tracing::warn!("[handoff] 生成交接文档失败: {}", err),
            }
        }

        // Background automatic fact extraction (sleep-time compute) - does not block the main flow
        if memory_effective && app_config.memory_auto_extract {
            if let Some(pid) = &project_id_c {
                if let Ok(project_root) = file_tools::resolve_project_root(&app_c, Some(pid)) {
                    let transcript = build_extract_transcript(&messages_for_api);
                    let app_x = app_c.clone();
                    let root_x = project_root;
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = crate::services::memory::extract::extract_and_store(
                            &app_x,
                            &root_x,
                            &transcript,
                        )
                        .await
                        {
                            tracing::warn!("[memory] 自动事实提取失败: {e}");
                        }
                    });
                }
            }
        }

        // ===== Epilogue (guaranteed): always emit terminal done on normal stop, cancel, or error =====
        // Reaching the epilogue = non-crash termination -> checkpoints get marked terminal;
        // only crash leftovers (status still active) are the "recoverable" signal.
        {
            let status = if was_cancelled {
                "cancelled"
            } else {
                "completed"
            };
            let conn = app_c.state::<crate::core::state::DbState>();
            finalize_checkpoints(&conn.0.lock(), &topic_id_c, &turn_id, status);
        }
        let error_payload = if was_cancelled {
            None
        } else {
            final_error.clone()
        };
        let _ = window.emit(
            ev::LLM_CHUNK,
            StreamPayload {
                assistant_id: assistant_id_c.clone(),
                topic_id: topic_id_c.clone(),
                content: if let Some(ref e) = final_error {
                    format!("\n[Error: {}]", e)
                } else if !all_images.is_empty() {
                    std::mem::take(&mut accumulated_content)
                } else {
                    "".into()
                },
                done: true,
                error: error_payload,
                input_tokens: if total_input_tokens > 0 {
                    Some(total_input_tokens)
                } else {
                    None
                },
                output_tokens: if total_output_tokens > 0 {
                    Some(total_output_tokens)
                } else {
                    None
                },
                context_tokens: if context_input_tokens > 0 {
                    Some(context_input_tokens)
                } else {
                    None
                },
                cached_input_tokens: if total_cached_tokens > 0 {
                    Some(total_cached_tokens)
                } else {
                    None
                },
                ttft_ms: last_ttft_ms,
                images: if all_images.is_empty() {
                    None
                } else {
                    Some(std::mem::take(&mut all_images))
                },
            },
        );

        // Remove self from global state (LOOP-1: identity-matched remove — after a
        // replacement raced past the 10s wait, this entry may already belong to the
        // NEW task, and a keyed remove would orphan it)
        // Phase 5: protocol on StreamManager
        state_inner.remove_own(&task_key_inner, &turn_id_c);
    }
}

#[cfg(test)]
mod concurrency_tests {
    use super::*;

    /// The unlimited tier (-1) maps to the tokio semaphore's legal maximum, not
    /// usize::MAX (usize::MAX > MAX_PERMITS would make Semaphore::new panic).
    #[test]
    fn unlimited_maps_to_max_permits() {
        assert_eq!(
            resolve_subagent_concurrency(Some(-1)),
            Semaphore::MAX_PERMITS
        );
        // Defensive: the config layer already normalizes < -1 to -1; the consumer
        // backstops it once more
        assert_eq!(
            resolve_subagent_concurrency(Some(-9)),
            Semaphore::MAX_PERMITS
        );
    }

    /// Regular tiers: default 5, 0 invalid falls back to 1, positives pass through.
    #[test]
    fn bounded_values_pass_through() {
        assert_eq!(resolve_subagent_concurrency(None), 5);
        assert_eq!(resolve_subagent_concurrency(Some(0)), 1);
        assert_eq!(resolve_subagent_concurrency(Some(3)), 3);
    }
}
