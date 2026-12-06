//! Backend-to-frontend event-name constants - the single source of truth repo-wide.
//!
//! Convention: every new event must be registered here (kebab-case); the frontend `core/api/events.ts` uses matching constants.

/// Engine start progress (generic; default for all local engines)
pub const ENGINE_PROGRESS: &str = "engine-progress";
/// Legacy llama.cpp event name (kept for backward compatibility; new code uses ENGINE_PROGRESS)
pub const LLAMA_PROGRESS: &str = "llama-progress";
/// Model download progress
pub const MODEL_DOWNLOAD_PROGRESS: &str = "model-download-progress";
/// Local GGUF model download progress (market downloader)
pub const LOCAL_MODEL_DOWNLOAD_PROGRESS: &str = "local-model-download-progress";
/// Embedding model reindex progress
pub const REINDEX_PROGRESS: &str = "reindex-progress";
/// Codebase indexing progress
pub const CODE_INDEX_PROGRESS: &str = "code-index-progress";
/// App update download progress
pub const APP_UPDATE_PROGRESS: &str = "app-update-progress";
/// Memory auto fact extraction lifecycle (running / done / error; payload carries the project root)
pub const MEMORY_EXTRACT_PROGRESS: &str = "memory-extract-progress";
/// Memory consolidation lifecycle (running / done / error; payload carries the project root)
pub const MEMORY_CONSOLIDATE_PROGRESS: &str = "memory-consolidate-progress";
/// Long-running agent shell command lifecycle (running heartbeat / done / error / cancelled; payload carries the run id + command)
pub const COMMAND_PROGRESS: &str = "command-progress";

/// One LLM round starts (the frontend pushes an empty assistant placeholder)
pub const LLM_ROUND_START: &str = "llm-round-start";
/// Streaming delta (text)
pub const LLM_CHUNK: &str = "llm-chunk";
/// Streaming delta (reasoning/thinking content)
pub const LLM_REASONING: &str = "llm-reasoning";
/// Tool call starts (frontend shows a "running" bubble)
pub const LLM_TOOL_CALL: &str = "llm-tool-call";
/// Tool call result
pub const LLM_TOOL_RESULT: &str = "llm-tool-result";
/// Context compression completed
pub const LLM_COMPRESSION: &str = "llm-compression";
/// Context compression failed
pub const LLM_COMPRESSION_FAILED: &str = "llm-compression-failed";
/// Handoff document generated for an unfinished task (payload: assistant_id/topic_id/path/reason)
pub const LLM_HANDOFF: &str = "llm-handoff";

/// Subagent started
pub const SUBAGENT_START: &str = "subagent-start";
/// Subagent step progress
pub const SUBAGENT_STEP: &str = "subagent-step";
/// Subagent streaming delta (text) — DSH-parity live view (harness round 11)
pub const SUBAGENT_CHUNK: &str = "subagent-chunk";
/// Subagent streaming delta (reasoning/thinking content)
pub const SUBAGENT_REASONING: &str = "subagent-reasoning";
/// Subagent finished
pub const SUBAGENT_DONE: &str = "subagent-done";
/// Subagent error
pub const SUBAGENT_ERROR: &str = "subagent-error";

/// MCP server status change
pub const MCP_SERVER_STATUS: &str = "mcp-server-status";
/// MCP server stderr output
pub const MCP_SERVER_STDERR: &str = "mcp-server-stderr";
/// MCP server tool list changed (notifications/tools/list_changed)
pub const MCP_TOOLS_CHANGED: &str = "mcp-tools-changed";

/// Tool approval request (waiting for user confirmation)
pub const TOOL_APPROVAL_REQUESTED: &str = "tool-approval-requested";

/// Tool approval expired (backend wait timed out / channel closed; the bubble
/// must disappear instead of lingering until a button press errors out)
pub const TOOL_APPROVAL_EXPIRED: &str = "tool-approval-expired";

/// Agent task board changed (create_tasks / update_task)
pub const AGENT_TASKS_CHANGED: &str = "agent-tasks-changed";

/// Agent asks the user to answer clarification questions (recommended options + custom input)
pub const AGENT_QUESTION_REQUESTED: &str = "agent-question-requested";
/// Agent question expired (backend wait timed out / token cancelled; the bubble
/// must disappear instead of lingering at the queue head)
pub const AGENT_QUESTION_EXPIRED: &str = "agent-question-expired";

/// Streaming delta for BTW side-question answers (frontend overlay)
pub const BTW_CHUNK: &str = "btw-chunk";

/// LSP diagnostics updated (payload: languageId / project root)
pub const LSP_DIAGNOSTICS_UPDATED: &str = "lsp-diagnostics-updated";
/// LSP server stderr output
pub const LSP_SERVER_STDERR: &str = "lsp-server-stderr";
/// LSP server status change
pub const LSP_SERVER_STATUS: &str = "lsp-server-status";

// ===== Harness workbench (CLI-agent GUI compatibility layer) =====
/// Normalized harness event stream (payload: tool_id / session_row_id / event)
pub const HARNESS_EVENT: &str = "harness-event";
/// Harness session run-state change (connecting / running / idle / error)
pub const HARNESS_STATE: &str = "harness-state";
/// Harness approval request (the CLI agent is waiting on the user)
pub const HARNESS_APPROVAL_REQUESTED: &str = "harness-approval-requested";
/// Harness approval expired (session died / cancelled before answering)
pub const HARNESS_APPROVAL_EXPIRED: &str = "harness-approval-expired";

/// Models catalog updated (fresh fetch persisted to AppData)
pub const MODELS_CATALOG_UPDATED: &str = "models-catalog-updated";

/// Cloud sync change notification from the SSE feed: payload `{ workspaceId, cursor }`.
/// Carries no entity data — listeners pull through `cloud_sync_pull`.
pub const CLOUD_SYNC_EVENT: &str = "cloud-sync-event";
/// One cloud-run event (AG-UI naming): payload `{ runId, seq, type, payload }`.
pub const CLOUD_RUN_EVENT: &str = "cloud-run-event";
/// One collaboration room frame: payload `{ roomId, seq, type, payload }`. `type` is the
/// frame kind (`prompt.submitted`, `turn.status`, …); the desktop transport also emits the
/// synthetic `stream.closed` / `heartbeat.failed` kinds for local state, never a guest-visible frame.
pub const COLLAB_EVENT: &str = "collab-event";

#[cfg(test)]
mod tests {
    use super::*;

    /// Event names must stay kebab-case (frontend listeners rely on this convention).
    #[test]
    fn event_names_are_kebab_case() {
        for name in [
            ENGINE_PROGRESS,
            LLAMA_PROGRESS,
            MODEL_DOWNLOAD_PROGRESS,
            LOCAL_MODEL_DOWNLOAD_PROGRESS,
            REINDEX_PROGRESS,
            CODE_INDEX_PROGRESS,
            APP_UPDATE_PROGRESS,
            MEMORY_EXTRACT_PROGRESS,
            MEMORY_CONSOLIDATE_PROGRESS,
            COMMAND_PROGRESS,
            LLM_ROUND_START,
            LLM_CHUNK,
            LLM_REASONING,
            LLM_TOOL_CALL,
            LLM_TOOL_RESULT,
            LLM_COMPRESSION,
            LLM_COMPRESSION_FAILED,
            LLM_HANDOFF,
            SUBAGENT_START,
            SUBAGENT_STEP,
            SUBAGENT_CHUNK,
            SUBAGENT_REASONING,
            SUBAGENT_DONE,
            SUBAGENT_ERROR,
            MCP_SERVER_STATUS,
            MCP_SERVER_STDERR,
            MCP_TOOLS_CHANGED,
            TOOL_APPROVAL_REQUESTED,
            TOOL_APPROVAL_EXPIRED,
            AGENT_TASKS_CHANGED,
            AGENT_QUESTION_EXPIRED,
            BTW_CHUNK,
            LSP_DIAGNOSTICS_UPDATED,
            LSP_SERVER_STDERR,
            LSP_SERVER_STATUS,
            MODELS_CATALOG_UPDATED,
            HARNESS_EVENT,
            HARNESS_STATE,
            HARNESS_APPROVAL_REQUESTED,
            HARNESS_APPROVAL_EXPIRED,
            CLOUD_SYNC_EVENT,
            CLOUD_RUN_EVENT,
            COLLAB_EVENT,
        ] {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "事件名必须为 kebab-case: {name}"
            );
        }
    }
}
