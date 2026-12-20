/**
 * /btw side-question overlay logic (extracted from ChatPage for the sub-900-line target).
 *
 * Owns the ephemeral overlay list + the streaming ask: a side question runs over
 * the existing conversation context (no tool execution, no history changes); chunks
 * arrive via the `btw-chunk` event and update the overlay in place. The unlisten
 * fires on the done/error event, avoiding a race between the invoke resolve and
 * event delivery.
 *
 * The outgoing message stack mirrors the main turn (assistant prompt, style, skills,
 * agent-mode prompt, summary, history) so the answer uses the same context. A final
 * side-channel reminder (oh-my-pi /btw parity) declares tools unavailable for this
 * turn: the backend still attaches the main tool catalog so providers parse native
 * tool-call tokens instead of leaking them as visible text, then discards them.
 */
import { createSignal } from 'solid-js';
import { listen } from '@tauri-apps/api/event';
import { askBtwQuestion as askBtwQuestionCmd, llmCreds } from '../../../core/api/chat';
import { EVENTS } from '../../../core/api/events';
import { buildOutgoingMessages } from '../utils/sendMessagePrep';
import { resolveAssistantSkills } from '../../../core/store/store';
import { t } from '../../../core/i18n';
import type { Assistant, Topic } from '../../../core/store/types';

/** Deps the ChatPage component provides. */
export interface BtwQuestionDeps {
  selectedModel: () => any;
  currentAssistant: () => Assistant | undefined;
  activeTopic: () => Topic | null;
  /** Active project (agent system prompt); null in global mode / chat mode. */
  projectInfo: () => { path: string; name: string } | null;
  projectId: () => string | null;
  webSearchEnabled: () => boolean;
  isChatMode: () => boolean;
}

export interface BtwOverlay {
  id: string;
  question: string;
  answer: string | null;
  loading: boolean;
}

export function useBtwQuestion(deps: BtwQuestionDeps) {
  const { selectedModel, currentAssistant, activeTopic } = deps;
  const [btwOverlays, setBtwOverlays] = createSignal<BtwOverlay[]>([]);

  /** Streams one side-question answer into its overlay. */
  const askBtwQuestion = async (question: string, overlayId: string) => {
    const currentMdl = selectedModel();
    const asstObj = currentAssistant();
    const topicObj = activeTopic();
    if (!currentMdl || !asstObj || !topicObj) return;

    let resolved = false;

    // register the listener before invoke so the first chunk is never lost
    const unlisten = await listen<{
      overlay_id: string;
      content: string;
      done: boolean;
      error?: string;
    }>(EVENTS.btwChunk, (e) => {
      const { overlay_id, content, done, error } = e.payload;
      if (overlay_id !== overlayId) return;

      if (error) {
        resolved = true;
        setBtwOverlays((prev) =>
          prev.map((o) =>
            o.id === overlayId ? { ...o, answer: `[Error] ${error}`, loading: false } : o,
          ),
        );
        unlisten();
        return;
      }
      if (done) {
        resolved = true;
        setBtwOverlays((prev) =>
          prev.map((o) =>
            o.id === overlayId
              ? { ...o, loading: false, answer: o.answer || t('chat.btw.noAnswer') }
              : o,
          ),
        );
        unlisten();
        return;
      }
      setBtwOverlays((prev) =>
        prev.map((o) => (o.id === overlayId ? { ...o, answer: (o.answer || '') + content } : o)),
      );
    });

    try {
      // Same system/history stack as the main turn (compaction boundary included),
      // then a side-channel reminder immediately before the question. Mirrors
      // oh-my-pi's /btw: answer from what the model has already seen, never tools.
      const btwSystemPrompt = `[SIDE QUESTION — ephemeral side channel]
Answer the question below briefly and directly using the conversation context already provided.
This is a side question: do NOT continue, repeat, or redo any work from the conversation above.
Tools are NOT available for this turn, even if a tool catalog is attached. Do NOT emit tool calls of any kind; reply in plain text only. Tool calls are discarded without execution.
Do NOT ask follow-up questions.`;

      const built = buildOutgoingMessages({
        currentAsst: asstObj,
        currentTopic: topicObj,
        outgoingText: question,
        outgoingFiles: [],
        userInput: question,
        // No reasoning nudge: /btw sends no reasoning effort and should answer directly.
        reasoningLevel: 'off',
        reasoningParamApplies: true,
        webSearchEnabled: deps.webSearchEnabled(),
        isChatMode: deps.isChatMode(),
        projectInfo: deps.projectInfo(),
      });
      const messagesForAI = [...built.messagesForAI];
      // The reminder is the last system message before the side question (the
      // history stays byte-identical, keeping the provider prompt cache warm).
      messagesForAI.splice(messagesForAI.length - 1, 0, {
        role: 'system' as const,
        content: btwSystemPrompt,
      });

      await askBtwQuestionCmd(llmCreds(currentMdl), overlayId, JSON.stringify(messagesForAI), {
        assistantId: asstObj.id,
        topicId: topicObj.id,
        question,
        projectId: deps.projectId(),
        webSearchEnabled: deps.webSearchEnabled(),
        skills: deps.isChatMode() ? [] : resolveAssistantSkills(asstObj),
      });
    } catch (err) {
      if (!resolved) {
        setBtwOverlays((prev) =>
          prev.map((o) =>
            o.id === overlayId ? { ...o, answer: `[Error] ${err}`, loading: false } : o,
          ),
        );
        unlisten();
      }
    }
  };

  /** Opens a new overlay for the question and starts streaming its answer. */
  const openBtwQuestion = (question: string) => {
    const id = crypto.randomUUID();
    setBtwOverlays((prev) => [...prev, { id, question, answer: '', loading: true }]);
    void askBtwQuestion(question, id);
  };

  /** Dismisses one overlay. */
  const dismissBtwOverlay = (id: string) =>
    setBtwOverlays((prev) => prev.filter((o) => o.id !== id));

  return { btwOverlays, openBtwQuestion, dismissBtwOverlay };
}
