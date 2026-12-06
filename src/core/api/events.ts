// Backend → frontend event-name constants (one-to-one with src-tauri/src/core/events.rs; kebab-case enforced by the backend gatekeeping test).
// Convention: register new events on both sides in sync; listeners must use these constants, never raw strings.
export const EVENTS = {
  /** Engine start progress (generic) */
  engineProgress: 'engine-progress',
  /** Legacy llama.cpp event name (kept for backward compatibility) */
  llamaProgress: 'llama-progress',
  /** Model download progress */
  modelDownloadProgress: 'model-download-progress',
  /** Local GGUF model download progress (market downloader) */
  localModelDownloadProgress: 'local-model-download-progress',
  /** Embedding-model index rebuild progress */
  reindexProgress: 'reindex-progress',
  /** Codebase indexing progress */
  codeIndexProgress: 'code-index-progress',
  /** App update download progress */
  appUpdateProgress: 'app-update-progress',
  /** Memory auto fact extraction lifecycle (running / done / error) */
  memoryExtractProgress: 'memory-extract-progress',
  /** Memory consolidation lifecycle (running / done / error) */
  memoryConsolidateProgress: 'memory-consolidate-progress',
  /** Long-running agent shell command lifecycle (running heartbeat / terminal) */
  commandProgress: 'command-progress',

  /** Start of one LLM call round */
  llmRoundStart: 'llm-round-start',
  /** Streaming delta (text) */
  llmChunk: 'llm-chunk',
  /** Streaming delta (reasoning/thinking content) */
  llmReasoning: 'llm-reasoning',
  /** Tool call started */
  llmToolCall: 'llm-tool-call',
  /** Tool call result */
  llmToolResult: 'llm-tool-result',
  /** Context compression completed */
  llmCompression: 'llm-compression',
  /** Context compression failed */
  llmCompressionFailed: 'llm-compression-failed',
  /** Handoff document generated for an unfinished task */
  llmHandoff: 'llm-handoff',

  /** Subagent started / stepped / done / error */
  subagentStart: 'subagent-start',
  subagentStep: 'subagent-step',
  /** Subagent live streaming deltas (text / reasoning) */
  subagentChunk: 'subagent-chunk',
  subagentReasoning: 'subagent-reasoning',
  subagentDone: 'subagent-done',
  subagentError: 'subagent-error',

  /** MCP server status change / stderr / tool-list change */
  mcpServerStatus: 'mcp-server-status',
  mcpServerStderr: 'mcp-server-stderr',
  mcpToolsChanged: 'mcp-tools-changed',

  /** Tool approval request */
  toolApprovalRequested: 'tool-approval-requested',

  /** Tool approval expired (backend timed out; the bubble removes itself) */
  toolApprovalExpired: 'tool-approval-expired',

  /** Agent task board changed (create_tasks / update_task) */
  agentTasksChanged: 'agent-tasks-changed',

  /** Agent asks the user clarification questions (options + custom input) */
  agentQuestionRequested: 'agent-question-requested',
  /** Agent question expired (backend timed out / cancelled; the bubble removes itself) */
  agentQuestionExpired: 'agent-question-expired',

  /** BTW side-question streaming delta */
  btwChunk: 'btw-chunk',

  /** LSP diagnostics updated / server stderr / server status */
  lspDiagnosticsUpdated: 'lsp-diagnostics-updated',
  lspServerStderr: 'lsp-server-stderr',
  lspServerStatus: 'lsp-server-status',

  /** Models catalog updated (fresh fetch persisted) */
  modelsCatalogUpdated: 'models-catalog-updated',

  /** Harness workbench (CLI-agent GUI compatibility layer) */
  /** Normalized harness event stream */
  harnessEvent: 'harness-event',
  /** Harness session run-state change (connecting / running / idle / error) */
  harnessState: 'harness-state',
  /** Harness approval request (the CLI agent is waiting on the user) */
  harnessApprovalRequested: 'harness-approval-requested',
  /** Harness approval expired (bubble removes itself) */
  harnessApprovalExpired: 'harness-approval-expired',

  /** Cloud sync change notification: `{ workspaceId, cursor }` (no entity data) */
  cloudSyncEvent: 'cloud-sync-event',
  /** One cloud-run event: `{ runId, seq, type, payload }` */
  cloudRunEvent: 'cloud-run-event',
  /** One collaboration room frame: `{ roomId, seq, type, payload }` */
  collabEvent: 'collab-event',
} as const;

export type EventName = (typeof EVENTS)[keyof typeof EVENTS];
