/**
 * Host-side collaboration orchestration.
 *
 * The host's app is the only place a guest prompt is executed. This hook watches the
 * prompt queue (a host-only frame), turns an accepted prompt into a normal local user
 * message plus one agent turn, and publishes the turn's progress as frames so guests can
 * see what is happening without receiving tokens.
 *
 * Load-bearing invariants:
 * - A guest prompt runs under `approvalPolicy: { askAll: true }`, so every tool call of
 *   that turn — reads included — stops at the host's approval bubble. The policy is
 *   tighten-only by construction (`core::permission::TurnApprovalPolicy`).
 * - The guest's text is persisted with `displayText: "<name>: <text>"`; only the bare
 *   prompt text reaches the model (`content`), so attribution is durable through sync
 *   without adding message fields the sync protocol would drop.
 * - Frames are per-turn and bounded: `prompt.accepted` (server), `turn.started`,
 *   `turn.status`, approval pairs, and exactly one terminal frame.
 */
import { createEffect, createSignal } from 'solid-js';
import {
  acceptCollabPrompt,
  collabRoom,
  denyCollabPrompt,
  publishCollabTurn,
  type CollabPromptRequest,
} from '../../../core/store/collab';
import { appendMessage } from '../../../core/api/chat';
import { pendingApprovals, isThinking } from '../../../core/store/stream';
import { setDatas, type Assistant, type Topic } from '../../../core/store/store';
import { buildOutgoingMessages } from '../utils/sendMessagePrep';
import type { StartAgentTurnOptions } from './useChatSend';
import type { Message } from '../../../core/store/types';

/** Context the chat page provides for guest-prompt execution. */
export interface CollabHostDeps {
  activeTopic: () => Topic | null | undefined;
  currentAssistant: () => Assistant | null | undefined;
  /** Active project (agent system prompt); null in global mode / chat mode. */
  projectInfo: () => { path: string; name: string } | null;
  agentMode: () => StartAgentTurnOptions['agentMode'];
  skills: () => StartAgentTurnOptions['skills'];
  profileModelOverrides: () => StartAgentTurnOptions['profileModelOverrides'];
  customSubagentProfiles: () => StartAgentTurnOptions['customSubagentProfiles'];
  startAgentTurn: (options: StartAgentTurnOptions) => Promise<void>;
  reasoningLevel: () => string;
  webSearchEnabled: () => boolean;
  isChatMode: () => boolean;
}

export function useCollabHost(deps: CollabHostDeps) {
  /** True while a guest prompt is being executed by this host (frames only then). */
  const [guestTurnActive, setGuestTurnActive] = createSignal(false);
  /** Approval ids already announced to guests for the current guest turn. */
  let announcedApprovals = new Set<string>();
  /**
   * Room the running guest turn belongs to. Pinned at approval time because the host may
   * switch topics while the turn runs: the room stays live, but the visible conversation
   * (and therefore `collabRoom()`) changes, and frames must follow the turn, not the view.
   */
  let guestTurnRoomId: string | null = null;

  /**
   * Runs one accepted guest prompt: persist the attributed message, then start the turn.
   *
   * The persistence step is awaited before the turn starts because the agent reads the
   * topic history from SQLite — running first would make the model miss the prompt.
   */
  const approveGuestPrompt = async (request: CollabPromptRequest): Promise<void> => {
    const asst = deps.currentAssistant();
    const topic = deps.activeTopic();
    if (!asst || !topic) {
      await denyCollabPrompt(request, 'host_has_no_active_topic');
      return;
    }
    const attribution = `${request.name}: ${request.text}`;
    const { newUserMsg, messagesForAI } = buildOutgoingMessages({
      currentAsst: asst,
      currentTopic: topic,
      outgoingText: request.text,
      outgoingFiles: [],
      userInput: attribution,
      reasoningLevel: deps.reasoningLevel(),
      webSearchEnabled: deps.webSearchEnabled(),
      isChatMode: false,
      projectInfo: deps.projectInfo(),
    });

    try {
      await appendMessage(topic.id, newUserMsg as Message);
    } catch (error) {
      console.error('collab prompt persist failed:', error);
      await denyCollabPrompt(request, 'host_failed_to_persist');
      return;
    }
    setDatas(
      'assistants',
      (a: Assistant) => a.id === asst.id,
      'topics',
      (t: Topic) => t.id === topic.id,
      'history',
      (h: Message[]) => [...h, newUserMsg as Message],
    );

    // Announce the acceptance first: the guest's spinner starts before the model runs.
    guestTurnRoomId = collabRoom()?.id ?? null;
    await acceptCollabPrompt(request);
    announcedApprovals = new Set();
    await publishCollabTurn('turn.started', { guestUserId: request.userId }, guestTurnRoomId);
    await publishCollabTurn('turn.status', { state: 'thinking' }, guestTurnRoomId);

    await deps.startAgentTurn({
      messages: messagesForAI,
      agentMode: deps.agentMode(),
      skills: deps.skills(),
      profileModelOverrides: deps.profileModelOverrides(),
      customSubagentProfiles: deps.customSubagentProfiles(),
      approvalPolicy: { askAll: true, reasonPrefix: `[协作] ${request.name}: ` },
      onInvokeError: () => {
        // The primitive already tore down the placeholder; the guests need the verdict.
        void publishCollabTurn('turn.completed', { status: 'failed' }, guestTurnRoomId);
        setGuestTurnActive(false);
        guestTurnRoomId = null;
      },
    });

    // Only now: `startAgentTurn` has flipped `isThinking`, so the completion effect
    // cannot mistake the pre-turn window for a finished turn.
    setGuestTurnActive(true);
  };

  /** Host denies a queued guest prompt. */
  const rejectGuestPrompt = async (
    request: CollabPromptRequest,
    reason?: string,
  ): Promise<void> => {
    await denyCollabPrompt(request, reason);
  };

  /**
   * Publishes the outcome of one tool approval to the guests.
   *
   * Called by the host's approval bubble with the actual decision (an entry merely
   * disappearing does not say whether it was approved or denied).
   */
  const publishApprovalDecision = (approvalId: string, approved: boolean): void => {
    if (!guestTurnActive()) return;
    announcedApprovals.delete(approvalId);
    void publishCollabTurn('approval.resolved', { approvalId, approved }, guestTurnRoomId);
  };

  // New approval requests of a guest turn become frames so guests see the wait.
  createEffect(() => {
    if (!guestTurnActive()) return;
    for (const approval of pendingApprovals()) {
      if (announcedApprovals.has(approval.approvalId)) continue;
      announcedApprovals.add(approval.approvalId);
      void publishCollabTurn(
        'approval.requested',
        {
          approvalId: approval.approvalId,
          toolName: approval.toolName,
          reason: approval.reason,
        },
        guestTurnRoomId,
      );
      void publishCollabTurn('turn.status', { state: 'awaiting_approval' }, guestTurnRoomId);
    }
  });

  // The turn ending is the only terminal signal guests get.
  createEffect(() => {
    const busy = isThinking();
    if (!guestTurnActive() || busy) return;
    setGuestTurnActive(false);
    void publishCollabTurn('turn.completed', { status: 'done' }, guestTurnRoomId);
    guestTurnRoomId = null;
  });

  return { approveGuestPrompt, rejectGuestPrompt, publishApprovalDecision, guestTurnActive };
}
