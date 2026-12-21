/**
 * Global stream-state signals (CHAT-12).
 *
 * These signals previously lived in the ChatPage component scope together with the
 * event listeners that drive them. Leaving the chat page (e.g. switching to Settings
 * mid-generation) destroyed the listeners: the backend kept streaming but nothing
 * reached the store — the assistant message silently stopped updating and the final
 * `done` listener (which persists the assistant) never ran, losing the whole turn on
 * the next app start. Stream state must live for the whole app lifetime, so it is a
 * module-level singleton here and the stream listeners register from the root Layout.
 */

import { createSignal } from 'solid-js';

/** One pending tool-call approval pushed by the backend (tool-approval-requested). */
export interface PendingApproval {
  approvalId: string;
  serverId: string;
  toolName: string;
  // Tool arguments arrive as a raw JSON value from the backend payload; the any
  // budget stays capped by the repo-wide any-ratchet (scripts/check-gates.mjs).
  arguments: any;
  reason: string;
  /** File-change preview (unified diff) */
  previewDiff?: string;
  /** Path of the affected file */
  filePath?: string;
  /** Project-bound calls persist "always allow" into .aio/permissions.json; project-less ones stay session-scoped */
  projectBound?: boolean;
}

/** One option of an ask_user question. */
export interface QuestionOptionPayload {
  label: string;
  description?: string;
  recommended?: boolean;
}

/** One question of an ask_user request. */
export interface QuestionPayload {
  questionId: string;
  question: string;
  options: QuestionOptionPayload[];
  allowCustom: boolean;
}

/** One pending ask_user request. */
export interface PendingQuestion {
  requestId: string;
  questions: QuestionPayload[];
}

/** Whether the AI is thinking/generating (drives the loading animation and stop button). */
export const [isThinking, setIsThinking] = createSignal(false);

/** Index of the message currently shown with the typewriter effect; null = none. */
export const [typingIndex, setTypingIndex] = createSignal<number | null>(null);

/** Pending tool approvals awaiting the user's decision. */
export const [pendingApprovals, setPendingApprovals] = createSignal<PendingApproval[]>([]);

/** Pending ask_user requests awaiting the user's answers. */
export const [pendingQuestions, setPendingQuestions] = createSignal<PendingQuestion[]>([]);

// ---- Queued user messages (omp-style steering) ----
// A turn is running and the user sends more input: the message is persisted as a
// normal user row + enqueued on the backend, and the running turn's loop injects
// it before the next LLM call (round boundary). These signals mirror the backend
// queue for the chip row; the turn-done listener clears them (undelivered
// messages are re-sent as a fresh turn).

/** Queued user message entry for the chip row. */
export interface QueuedUserMessage {
  id: string;
  text: string;
  /** Enqueue timestamp (display only). */
  sentAt: number;
}

/** Queued user messages for running turns, keyed by `assistantId::topicId`. */
export const [queuedUserMessages, setQueuedUserMessages] = createSignal<
  Map<string, QueuedUserMessage[]>
>(new Map());

const queuedKey = (assistantId: string, topicId: string) => `${assistantId}::${topicId}`;

export function appendQueuedUserMessage(assistantId: string, topicId: string, text: string) {
  setQueuedUserMessages((prev) => {
    const next = new Map(prev);
    const list = next.get(queuedKey(assistantId, topicId)) ?? [];
    next.set(queuedKey(assistantId, topicId), [
      ...list,
      { id: crypto.randomUUID(), text, sentAt: Date.now() },
    ]);
    return next;
  });
}

export function removeQueuedUserMessage(assistantId: string, topicId: string, id: string) {
  setQueuedUserMessages((prev) => {
    const list = prev.get(queuedKey(assistantId, topicId));
    if (!list?.some((m) => m.id === id)) return prev;
    const next = new Map(prev);
    next.set(
      queuedKey(assistantId, topicId),
      list.filter((m) => m.id !== id),
    );
    return next;
  });
}

/** Read the queue for one stream without mutating it (turn-done follow-up check). */
export function getQueuedUserMessages(assistantId: string, topicId: string): QueuedUserMessage[] {
  return queuedUserMessages().get(queuedKey(assistantId, topicId)) ?? [];
}

/** Clear the queue for one stream (turn done/stop path). */
export function clearQueuedUserMessages(assistantId: string, topicId: string) {
  setQueuedUserMessages((prev) => {
    if (!prev.has(queuedKey(assistantId, topicId))) return prev;
    const next = new Map(prev);
    next.delete(queuedKey(assistantId, topicId));
    return next;
  });
}
