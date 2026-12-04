/**
 * Stream-event batching core (CHAT-7 / CHAT-9 / H-1), extracted from
 * `chatEventListeners.ts` so the reducer logic is unit-testable.
 *
 * The listeners in `registerChatStreamListeners` stay thin (decode the tauri
 * event, forward here); the batching semantics — per-stream batch keying,
 * flush-time message re-resolution, one-flush content+reasoning merge, and the
 * subagent delta batches — live in this module as a pure state machine over an
 * injected store snapshot/setter pair. `Date.now`, `setTimeout` and
 * `clearTimeout` are injectable for deterministic tests.
 *
 * Behavior is IDENTICAL to the previous inline closures (mechanical move; see
 * the per-function comments for the history they carry).
 */

import { produce, type SetStoreFunction } from 'solid-js/store';
import type { LlmToolResultPayload } from '../../../core/api/streamPayloads';
import type {
  AgentStep,
  DatasState,
  Message,
  SubagentStep,
  ToolCallDisplay,
} from '../../../core/store/store';

/** One pending main-stream batch (assistant::topic keyed). */
export interface StreamBatch {
  assistantId: string;
  topicId: string;
  messageId: string;
  content: string;
  agentStepsContent: string;
  reasoning: string;
  timer: number;
}

export const streamKey = (assistantId: string, topicId: string) => `${assistantId}::${topicId}`;

/** Flush window shared by the main-stream and subagent batches (CHAT-9 / H-1). */
export const FLUSH_MS = 80;

/** Subagent batch key: one slot per (parent stream, subagent, kind). */
export const subagentBatchKey = (
  assistantId: string,
  topicId: string,
  subagentId: string,
  kind: string,
) => `${assistantId}::${topicId}::${subagentId}::${kind}`;

/** Injected store access + clock + timers (tests pass fakes). */
export interface BatchingDeps {
  /** Read-only view of the chat store (assistants -> topics -> history). */
  getDatas: () => DatasState;
  /** The store setter (Solid `setDatas` path form used by the flush). */
  setDatas: SetStoreFunction<DatasState>;
  /** Monotonic-ish wall clock for step timestamps/durations. */
  now: () => number;
  /** Schedules the flush; returns a handle `clearTimeout` accepts. */
  setTimeout: (fn: () => void, ms: number) => unknown;
  /** Cancels a `setTimeout` handle. */
  clearTimeout: (handle: unknown) => void;
}

/**
 * CHAT-9: shared timeline appender (thinking/content step runs) — the last
 * running step of the same type absorbs the text; otherwise the previous
 * running step closes and a new running step opens.
 */
export const appendTimelineStep = (
  steps: AgentStep[],
  type: 'thinking' | 'content',
  textField: 'thinkingText' | 'contentText',
  text: string,
): AgentStep[] => {
  const lastStep = steps[steps.length - 1];
  if (lastStep && lastStep.type === type && lastStep.status === 'running') {
    return [
      ...steps.slice(0, -1),
      { ...lastStep, [textField]: (lastStep[textField] || '') + text },
    ];
  }
  const now = Date.now();
  const closed: AgentStep[] =
    lastStep && lastStep.status === 'running'
      ? [
          ...steps.slice(0, -1),
          { ...lastStep, status: 'complete', duration: now - lastStep.timestamp },
        ]
      : steps;
  return [
    ...closed,
    { id: crypto.randomUUID(), type, timestamp: now, status: 'running', [textField]: text },
  ];
};

/**
 * Batching state machine for the main stream + subagent deltas of one
 * registration scope (the app has exactly one: the root Layout).
 *
 * Mirrors the closures that used to live inside `registerChatStreamListeners`:
 * `streamBatches`, `pushToBatch`, `flushStreamBatch`, `subagentBatches`,
 * `handleSubagentDelta`, `flushSubagentBatch(esFor)` and the
 * `mutateSubagentSteps`/`applySubagentDelta` pair.
 */
export class StreamBatchState {
  private readonly streamBatches = new Map<string, StreamBatch>();
  private readonly subagentBatches = new Map<string, SubagentBatch>();

  constructor(private readonly deps: BatchingDeps) {}

  /** Number of pending main-stream batches (test observability). */
  pendingStreamBatches(): number {
    return this.streamBatches.size;
  }

  /** Flush one main-stream batch (public: the done/round-start handlers call it). */
  flushStreamBatch(key: string): void {
    const batch = this.streamBatches.get(key);
    if (!batch) return;
    this.streamBatches.delete(key);
    this.deps.clearTimeout(batch.timer);
    // CHAT-7: resolve the target message FRESH by id at flush time (the history may
    // have been trimmed/shifted since the chunk arrived)
    const asst = this.deps.getDatas().assistants.find((a) => a.id === batch.assistantId);
    const topic = asst?.topics.find((tp) => tp.id === batch.topicId);
    const idx = topic?.history.findIndex((m) => m.id === batch.messageId) ?? -1;
    if (!topic || idx < 0) return; // message gone (mid-window compaction) — drop
    // UI-flicker fix (round-11 feedback): mutate the message IN PLACE via produce.
    // Solid path setters rebuild every object along the path, so the previous three
    // setDatas calls produced a fresh message reference per flush — the streaming
    // row remounted under <For> every ~80ms, replaying every CSS entrance animation
    // (stream fade-in, ThinkBlock expand-width) and resetting inner scroll positions:
    // the "thinking chain flickers per token" symptom. produce keeps the message
    // identity stable; fine-grained store proxies still notify every reader.
    this.deps.setDatas(
      'assistants',
      (a) => a.id === batch.assistantId,
      'topics',
      (tp) => tp.id === batch.topicId,
      'history',
      idx,
      produce((msg) => {
        const m = msg as Message;
        if (batch.content)
          m.content = (typeof m.content === 'string' ? m.content : '') + batch.content;
        if (batch.reasoning)
          m.reasoning = (typeof m.reasoning === 'string' ? m.reasoning : '') + batch.reasoning;
        if (batch.agentStepsContent || batch.reasoning) {
          let steps: AgentStep[] = Array.isArray(m.agentSteps) ? m.agentSteps : [];
          if (batch.reasoning)
            steps = appendTimelineStep(steps, 'thinking', 'thinkingText', batch.reasoning);
          if (batch.agentStepsContent)
            steps = appendTimelineStep(steps, 'content', 'contentText', batch.agentStepsContent);
          m.agentSteps = steps;
        }
      }),
    );
  }

  /**
   * Append one chunk (content or reasoning) to the stream's batch, creating the
   * batch (and its flush timer) when absent. If the target message changed
   * mid-window (new round/turn reset the message), the stale batch flushes first.
   */
  pushToBatch(
    assistantId: string,
    topicId: string,
    piece: 'content' | 'reasoning',
    text: string,
  ): void {
    const asst = this.deps.getDatas().assistants.find((a) => a.id === assistantId);
    const topic = asst?.topics.find((tp) => tp.id === topicId);
    if (!topic) return;
    const lastIdx = topic.history.length - 1;
    if (lastIdx < 0) return;
    const messageId = topic.history[lastIdx]?.id;
    if (!messageId) return;
    const key = streamKey(assistantId, topicId);
    let batch = this.streamBatches.get(key);
    if (batch && batch.messageId !== messageId) {
      this.flushStreamBatch(key);
      batch = undefined;
    }
    if (batch) {
      if (piece === 'content') {
        batch.content += text;
        batch.agentStepsContent += text;
      } else {
        batch.reasoning += text;
      }
      return;
    }
    const fresh: StreamBatch = {
      assistantId,
      topicId,
      messageId,
      content: piece === 'content' ? text : '',
      agentStepsContent: piece === 'content' ? text : '',
      reasoning: piece === 'reasoning' ? text : '',
      timer: 0,
    };
    const keyFn = key;
    fresh.timer = this.deps.setTimeout(
      () => this.flushStreamBatch(keyFn),
      FLUSH_MS,
    ) as unknown as number;
    this.streamBatches.set(key, fresh);
  }

  /** Shared mutator: applies fn to the subagentSteps array of the given subagent
   * inside the last assistant message of the (assistant, topic). */
  mutateSubagentSteps(
    parentAssistantId: string,
    parentTopicId: string,
    subagentId: string,
    mutate: (steps: SubagentStep[]) => SubagentStep[],
  ): void {
    this.deps.setDatas(
      'assistants',
      (a) => a.id === parentAssistantId,
      'topics',
      (t) => t.id === parentTopicId,
      'history',
      produce((h) => {
        const list = h as Message[];
        const lastIdx = list.length - 1;
        if (lastIdx < 0 || list[lastIdx]?.role !== 'assistant') return;
        const msg = list[lastIdx];
        const steps: AgentStep[] = msg.agentSteps || [];
        const subIdx = steps.findIndex((s) => s.subagentId === subagentId);
        if (subIdx < 0) return;
        const subStep = steps[subIdx];
        // Solid-store produce mutates in place. Assign the property directly instead of
        // rebuilding the slot object ({...subStep}): the store keeps `steps[subIdx]`'s
        // reference stable across streamed deltas, so StepCard's props.step identity
        // persists and the running-state animations (stepCardPulse / spinner icon) are
        // not cancelled and replayed per 80ms token batch (the per-token "twitch").
        subStep.subagentSteps = mutate(subStep.subagentSteps || []);
      }),
    );
  }

  /** Append accumulated text to the round's RUNNING stream step — one step per
   * (round, kind) accumulates the full text. */
  private applySubagentDelta(
    parentAssistantId: string,
    parentTopicId: string,
    subagentId: string,
    kind: 'content' | 'thinking',
    round: number,
    content: string,
  ): void {
    if (!content) return;
    this.mutateSubagentSteps(parentAssistantId, parentTopicId, subagentId, (steps) => {
      for (let i = steps.length - 1; i >= 0; i--) {
        const s = steps[i];
        if (s.round !== round) break; // steps are appended in round order
        if (s.type === kind && s.status === 'running') {
          const next = steps.slice();
          next[i] = { ...next[i], summary: (next[i].summary || '') + content };
          return next;
        }
      }
      return [
        ...steps,
        {
          id: `sub${kind}-${round}-${this.deps.now()}`,
          type: kind,
          timestamp: this.deps.now(),
          status: 'running' as const,
          summary: content,
          round,
        },
      ];
    });
  }

  /** Flush one subagent batch (drops the batch even if the target vanished). */
  private flushSubagentBatch(key: string): void {
    const batch = this.subagentBatches.get(key);
    if (!batch) return;
    this.subagentBatches.delete(key);
    this.deps.clearTimeout(batch.timer);
    // key = assistant::topic::subagent::kind
    const [assistantId, topicId, subagentId, kind] = key.split('::');
    this.applySubagentDelta(
      assistantId,
      topicId,
      subagentId,
      kind as 'content' | 'thinking',
      batch.round,
      batch.text,
    );
  }

  /** Flush every batch of one subagent (done/error/status-change ordering). */
  flushSubagentBatchesFor(assistantId: string, topicId: string, subagentId: string): void {
    for (const key of [...this.subagentBatches.keys()]) {
      if (key.startsWith(`${assistantId}::${topicId}::${subagentId}::`)) {
        this.flushSubagentBatch(key);
      }
    }
  }

  /** Live streaming delta (text / reasoning): batched per (assistant, topic,
   * subagent, kind); a round change flushes the previous round's batch first so
   * text lands in round order. */
  handleSubagentDelta(
    kind: 'content' | 'thinking',
    payload: {
      parent_assistant_id: string;
      parent_topic_id: string;
      subagent_id: string;
      round: number;
      content: string;
    },
  ): void {
    const { parent_assistant_id, parent_topic_id, subagent_id, round, content } = payload;
    if (!content) return;
    const key = subagentBatchKey(parent_assistant_id, parent_topic_id, subagent_id, kind);
    const batch = this.subagentBatches.get(key);
    if (batch && batch.round !== round) {
      this.flushSubagentBatch(key);
    } else if (batch) {
      batch.text += content;
      return;
    }
    const fresh: SubagentBatch = { kind, round, text: content, timer: 0 };
    const keyFn = key;
    fresh.timer = this.deps.setTimeout(
      () => this.flushSubagentBatch(keyFn),
      FLUSH_MS,
    ) as unknown as number;
    this.subagentBatches.set(key, fresh);
  }
}

/** One pending subagent delta batch. */
export interface SubagentBatch {
  kind: 'content' | 'thinking';
  round: number;
  text: string;
  timer: number;
}

/**
 * `llm-tool-result` reducer (H-2): searches the history BACKWARD for the
 * message whose toolCalls (or agentSteps tool_call step) matches the
 * tool_call_id, updates that one message in place, and returns the hit
 * message's id (the caller persists exactly that message). Undefined when no
 * message matches (nothing mutated).
 */
export function applyToolResult(
  deps: Pick<BatchingDeps, 'setDatas'>,
  payload: LlmToolResultPayload,
): string | undefined {
  const { assistant_id, topic_id, tool_call_id } = payload;
  const { content, result, is_error, file_changes, full_content } = payload;
  let hitMessageId: string | undefined;
  deps.setDatas(
    'assistants',
    (a) => a.id === assistant_id,
    'topics',
    (t) => t.id === topic_id,
    'history',
    produce((hDraft) => {
      // In-place: only the hit message mutates (field assignment on the draft);
      // no history/message reference churn, no row remounts.
      const h = hDraft as Message[];
      for (let i = h.length - 1; i >= 0; i--) {
        const m = h[i];
        if (m.role !== 'assistant' || !m.toolCalls) continue;
        const hitToolCall = m.toolCalls.some((tc) => tc.id === tool_call_id);
        const hitStep = (m.agentSteps || []).some(
          (s) => s.type === 'tool_call' && s.toolCall?.id === tool_call_id,
        );
        if (!hitToolCall && !hitStep) continue;
        if (m.id) hitMessageId = m.id;
        m.toolCalls = m.toolCalls.map((tc): ToolCallDisplay =>
          tc.id === tool_call_id
            ? {
                ...tc,
                state: is_error ? 'error' : 'success',
                result,
                content,
                fullContent: full_content ?? content,
                error: is_error ? content : undefined,
                fileChanges: file_changes,
              }
            : tc,
        );
        // Also update the matching tool_call step in agentSteps
        const now = Date.now();
        m.agentSteps = (m.agentSteps || []).map((s): AgentStep => {
          if (s.type === 'tool_call' && s.toolCall?.id === tool_call_id) {
            return {
              ...s,
              status: is_error ? 'error' : 'complete',
              fullResult: full_content ?? s.fullResult,
              duration: now - s.timestamp,
              toolCall: {
                ...s.toolCall,
                state: is_error ? 'error' : 'success',
                result,
                content,
                fullContent: full_content ?? content,
                error: is_error ? content : undefined,
                fileChanges: file_changes,
              },
            };
          }
          return s;
        });
        break; // tool_call_id lives in exactly one message
      }
    }),
  );
  return hitMessageId;
}
