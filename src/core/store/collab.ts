// Collaboration room state: the room bound to the visible topic, its participants, the
// guest's own turn lifecycle and the frames the host's app publishes.
//
// The server is the source of truth; this module keeps only what the UI needs to render
// the room strip/banner and to drive the host orchestration. Frames are reduced in one
// place (`handleFrame`) so `seq` ordering, host-only audiences and terminal states cannot
// drift between surfaces. Guests never execute anything from here: a guest's only write
// is `sendCollabPrompt`, and even that is a queue request the host must accept.
import { createSignal } from 'solid-js';
import { listen } from '@tauri-apps/api/event';
import { EVENTS } from '../api/events';
import {
  cloudCollabAbort,
  cloudCollabAcceptPrompt,
  cloudCollabActive,
  cloudCollabApprove,
  cloudCollabDeny,
  cloudCollabDenyPrompt,
  cloudCollabJoin,
  cloudCollabLeave,
  cloudCollabParticipants,
  cloudCollabPrompt,
  cloudCollabPublish,
  cloudCollabRevoke,
  cloudCollabRoom,
  cloudCollabStart,
  cloudCollabStartEvents,
  cloudCollabStop,
  cloudCollabStopEvents,
  type ActiveCollabRoom,
  type CollabAccess,
  type CollabFrameEvent,
  type CollabParticipant,
  type CollabRoom,
} from '../api/collab';
import type { PendingApproval } from './stream';

export type { ActiveCollabRoom, CollabAccess, CollabParticipant, CollabRoom } from '../api/collab';
import { isThinking } from './stream';
import { cloudSession, syncNow } from './cloud';

/** One guest prompt waiting for the host's decision. */
export interface CollabPromptRequest {
  frameId: number;
  userId: string;
  name: string;
  text: string;
}

export type CollabStatus = 'idle' | 'connecting' | 'live' | 'ended' | 'error';
/** What the guest's own prompt is doing, from the guest's point of view. */
export type CollabGuestTurn = 'idle' | 'pending' | 'running' | 'failed';

/** Room of the currently visible topic (host or guest), `null` when there is none. */
export const [collabRoom, setCollabRoom] = createSignal<CollabRoom | null>(null);
/** Participants of the visible room; only the host can read the full list. */
export const [collabParticipants, setCollabParticipants] = createSignal<CollabParticipant[]>([]);
/** Pending join requests (host). */
export const [collabPendingRequests, setCollabPendingRequests] = createSignal<CollabParticipant[]>(
  [],
);
/** Guest prompt waiting for the host's decision (host). */
export const [collabPendingPrompt, setCollabPendingPrompt] =
  createSignal<CollabPromptRequest | null>(null);
/** Live rooms the caller can discover (guest discovery list). */
export const [collabActiveRooms, setCollabActiveRooms] = createSignal<ActiveCollabRoom[]>([]);
/** Stream/room lifecycle for the visible topic. */
export const [collabStatus, setCollabStatus] = createSignal<CollabStatus>('idle');
/** The guest's own turn state while the host executes the prompt. */
export const [collabGuestTurn, setCollabGuestTurn] = createSignal<CollabGuestTurn>('idle');
/** Last host-reported turn state (`thinking` / `tool` / …) for the guest banner. */
export const [collabGuestTurnState, setCollabGuestTurnState] = createSignal<string | null>(null);
/** Reason a guest prompt was denied (shown until the next attempt). */
export const [collabGuestError, setCollabGuestError] = createSignal<string | null>(null);
/** True while the host's app is running a guest turn (guests disable the composer). */
export const [collabHostBusy, setCollabHostBusy] = createSignal(false);
/**
 * Approval the host is currently deciding, as seen by a guest. Rendered as a disabled
 * card: only the host's app can answer a tool call.
 */
export const [collabGuestApproval, setCollabGuestApproval] = createSignal<PendingApproval | null>(
  null,
);

/** Last applied frame id per room, so a reconnect replay cannot double-apply a frame. */
const lastSeqByRoom = new Map<string, number>();
/** Poll timer used while a guest waits for approval (the server streams nothing yet). */
let pendingPollTimer: number | undefined;
/** The topic whose room the signals describe. */
let trackedTopicId: string | null = null;
let listenersInstalled = false;

function errorText(error: unknown): string {
  return typeof error === 'string' ? error : error instanceof Error ? error.message : String(error);
}

/** Stops the approval poll (room change, leave, sign-out). */
function stopPendingPoll(): void {
  if (pendingPollTimer !== undefined) {
    window.clearInterval(pendingPollTimer);
    pendingPollTimer = undefined;
  }
}

/** Reads the room of `threadId` and refreshes everything derived from it. */
export async function refreshCollabRoom(threadId: string | null): Promise<void> {
  trackedTopicId = threadId;
  stopPendingPoll();
  if (!threadId || !cloudSession().signedIn) {
    resetCollabState();
    return;
  }
  try {
    const room = await cloudCollabRoom(threadId);
    if (trackedTopicId !== threadId) return; // F5: a newer switch superseded this fetch
    setCollabRoom(room);
    if (!room) {
      setCollabStatus('idle');
      setCollabParticipants([]);
      setCollabPendingRequests([]);
      return;
    }
    setCollabStatus(room.status === 'live' ? 'live' : 'ended');
    if (room.status !== 'live') return;

    // The host reads the full membership; a guest only ever knows their own row.
    if (room.hostUserId === cloudSession().userId) {
      await refreshCollabParticipants(room.id);
      if (trackedTopicId !== threadId) return; // F5: bail before applying later state
    }
    const participant = room.participant;
    if (participant?.status === 'pending') {
      startPendingPoll(threadId);
    } else if (participant?.status === 'approved') {
      // Guest without the frame stream has a broken feature; the banner error
      // channel is the surface for exactly this.
      await cloudCollabStartEvents(room.id).catch((e) => {
        setCollabGuestError(errorText(e));
      });
    }
  } catch (error) {
    setCollabStatus('error');
    setCollabGuestError(errorText(error));
  }
}

/** Reloads the participant list (host view) and derives the pending queue. */
async function refreshCollabParticipants(roomId: string): Promise<void> {
  try {
    const list = await cloudCollabParticipants(roomId);
    setCollabParticipants(list);
    setCollabPendingRequests(list.filter((item) => item.status === 'pending'));
  } catch {
    // A revoked host loses this read; the stream closes and the banner explains why.
    setCollabParticipants([]);
    setCollabPendingRequests([]);
  }
}

/**
 * Polls the room while the caller's join request is pending: the server deliberately
 * streams nothing to an unapproved participant, so approval can only be observed.
 */
function startPendingPoll(threadId: string): void {
  stopPendingPoll();
  pendingPollTimer = window.setInterval(() => {
    void (async () => {
      try {
        const room = await cloudCollabRoom(threadId);
        if (trackedTopicId !== threadId) return; // F5: poll from a stale topic — drop
        setCollabRoom(room);
        if (!room || room.status !== 'live') {
          stopPendingPoll();
          setCollabStatus('ended');
          return;
        }
        if (room.participant?.status === 'approved') {
          stopPendingPoll();
          await cloudCollabStartEvents(room.id).catch((e) => {
            setCollabGuestError(errorText(e));
          });
        } else if (
          room.participant?.status === 'denied' ||
          room.participant?.status === 'revoked'
        ) {
          stopPendingPoll();
          setCollabStatus('ended');
        }
      } catch {
        stopPendingPoll();
      }
    })();
  }, 2_000);
}

/** Clears every room signal (sign-out, no room, topic without collaboration). */
export function resetCollabState(): void {
  stopPendingPoll();
  void cloudCollabStopEvents().catch(
    () => undefined,
  ); /* teardown is idempotent best-effort; failures here have no user surface */
  setCollabRoom(null);
  setCollabParticipants([]);
  setCollabPendingRequests([]);
  setCollabPendingPrompt(null);
  setCollabStatus('idle');
  setCollabGuestTurn('idle');
  setCollabGuestTurnState(null);
  setCollabHostBusy(false);
  setCollabGuestApproval(null);
}

/** Live rooms the caller can discover; refreshed when the sidebar opens or a frame says so. */
export async function refreshCollabActive(): Promise<void> {
  if (!cloudSession().signedIn || !cloudSession().workspaceId) {
    setCollabActiveRooms([]);
    return;
  }
  try {
    setCollabActiveRooms(await cloudCollabActive());
  } catch {
    setCollabActiveRooms([]);
  }
}

// ----- Actions -----

/** Host opens the room of the visible topic. */
export async function startCollab(threadId: string): Promise<void> {
  setCollabStatus('connecting');
  try {
    const room = await cloudCollabStart(threadId);
    setCollabStatus('live');
    setCollabRoom(room);
    await refreshCollabParticipants(room.id);
    await cloudCollabStartEvents(room.id);
    await refreshCollabActive();
  } catch (error) {
    setCollabStatus('error');
    setCollabGuestError(errorText(error));
  }
}

/** Host ends the visible room. */
export async function stopCollab(): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  try {
    await cloudCollabStop(room.id);
  } catch (error) {
    setCollabGuestError(errorText(error));
  } finally {
    resetCollabState();
    await refreshCollabActive();
  }
}

/** Guest asks to join the visible room. */
export async function joinCollab(access: CollabAccess): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  setCollabStatus('connecting');
  try {
    const participant = await cloudCollabJoin(room.id, access);
    setCollabRoom({
      ...room,
      participant: { access: participant.access, status: participant.status },
    });
    setCollabStatus('live');
    if (participant.status === 'pending' && trackedTopicId) startPendingPoll(trackedTopicId);
  } catch (error) {
    setCollabStatus('error');
    setCollabGuestError(errorText(error));
  }
}

/** Guest leaves the visible room. */
export async function leaveCollab(): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  try {
    await cloudCollabLeave(room.id);
  } catch (error) {
    setCollabGuestError(errorText(error));
  } finally {
    resetCollabState();
    await refreshCollabActive();
  }
}

/** Host approves a pending guest. */
export async function approveCollabUser(userId: string, access: CollabAccess): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  try {
    await cloudCollabApprove(room.id, userId, access);
  } catch (error) {
    setCollabGuestError(errorText(error));
  } finally {
    await refreshCollabParticipants(room.id);
  }
}

/** Host denies a pending guest. */
export async function denyCollabUser(userId: string): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  try {
    await cloudCollabDeny(room.id, userId);
  } catch (error) {
    setCollabGuestError(errorText(error));
  } finally {
    await refreshCollabParticipants(room.id);
  }
}

/** Host revokes an approved guest. */
export async function revokeCollabUser(userId: string): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  try {
    await cloudCollabRevoke(room.id, userId);
  } catch (error) {
    setCollabGuestError(errorText(error));
  } finally {
    await refreshCollabParticipants(room.id);
  }
}

/** Host accepts the queued guest prompt (execution happens in `useCollabHost`). */
export async function acceptCollabPrompt(prompt: CollabPromptRequest): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  await cloudCollabAcceptPrompt(room.id, prompt.frameId).catch((error) =>
    setCollabGuestError(errorText(error)),
  );
  setCollabPendingPrompt(null);
}

/** Host denies the queued guest prompt. */
export async function denyCollabPrompt(
  prompt: CollabPromptRequest,
  reason?: string,
): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  await cloudCollabDenyPrompt(room.id, prompt.frameId, reason).catch((error) =>
    setCollabGuestError(errorText(error)),
  );
  setCollabPendingPrompt(null);
}

/** Control guest queues a prompt for the host. */
export async function sendCollabPrompt(text: string): Promise<void> {
  const room = collabRoom();
  const trimmed = text.trim();
  if (!room || !trimmed) return;
  setCollabGuestError(null);
  setCollabGuestTurn('pending');
  try {
    await cloudCollabPrompt(room.id, trimmed);
  } catch (error) {
    setCollabGuestTurn('failed');
    setCollabGuestError(errorText(error));
  }
}

/**
 * Host publishes one allowlisted frame of the running guest turn.
 *
 * `roomId` pins the frame to the room the turn started in: the host may switch topics
 * mid-turn (the room stays live and heartbeating), and a frame must never land in the room
 * of the newly visible conversation.
 */
export async function publishCollabTurn(
  kind: string,
  payload: Record<string, unknown>,
  roomId?: string | null,
): Promise<void> {
  const target = roomId ?? collabRoom()?.id;
  if (!target) return;
  // The host's local turn is unaffected by a failed frame; the diagnostic is
  // the only signal that guests' view stopped following.
  await cloudCollabPublish(target, kind, payload).catch((e) => {
    console.error('[collab] frame publish failed:', e);
  });
}

/** Guest asks the host to abort the running turn. */
export async function abortCollab(): Promise<void> {
  const room = collabRoom();
  if (!room) return;
  await cloudCollabAbort(room.id).catch((error) => setCollabGuestError(errorText(error)));
}

// ----- Frame reducer -----

/**
 * Applies one frame.
 *
 * `seq` is monotonic per room and the stream replays after a reconnect, so anything at
 * or below the last applied id is dropped. `turn.failed` is reported as a `turn.completed`
 * status by the host contract; both are accepted so a failure still ends the guest's spinner.
 */
function handleFrame(frame: CollabFrameEvent): void {
  const last = lastSeqByRoom.get(frame.roomId) ?? 0;
  if (frame.seq > 0) {
    if (frame.seq <= last) return;
    lastSeqByRoom.set(frame.roomId, frame.seq);
  }

  const payload = frame.payload ?? {};
  switch (frame.type) {
    case 'room.started':
    case 'room.stopped':
      setCollabStatus(frame.type === 'room.started' ? 'live' : 'ended');
      if (frame.type === 'room.stopped') {
        setCollabGuestTurn('idle');
        setCollabHostBusy(false);
        setCollabGuestApproval(null);
        void cloudCollabStopEvents().catch(
          () => undefined,
        ); /* teardown is idempotent best-effort */
      }
      if (trackedTopicId) void refreshCollabRoom(trackedTopicId);
      void refreshCollabActive();
      break;
    case 'participant.requested':
      setCollabPendingRequests((current) => [
        ...current.filter((item) => item.userId !== String(payload.userId ?? '')),
        {
          userId: String(payload.userId ?? ''),
          name: String(payload.name ?? ''),
          access: payload.access === 'control' ? 'control' : 'view',
          status: 'pending',
        },
      ]);
      break;
    case 'participant.approved':
    case 'participant.denied':
    case 'participant.revoked':
    case 'participant.left': {
      setCollabPendingRequests((current) =>
        current.filter((item) => item.userId !== String(payload.userId ?? '')),
      );
      const room = collabRoom();
      if (room) void refreshCollabParticipants(room.id);
      // The caller's own membership changed: re-read the room so the banner follows.
      if (trackedTopicId) void refreshCollabRoom(trackedTopicId);
      void refreshCollabActive();
      break;
    }
    case 'prompt.submitted': {
      const room = collabRoom();
      const isHost = room !== null && room.hostUserId === cloudSession().userId;
      if (!isHost) break;
      const request: CollabPromptRequest = {
        frameId: Number(payload.frameId ?? frame.seq),
        userId: String(payload.userId ?? ''),
        name: String(payload.name ?? ''),
        text: String(payload.text ?? ''),
      };
      // Busy host: answer immediately instead of queueing a prompt it cannot run.
      if (isThinking()) {
        void denyCollabPrompt(request, 'host_busy');
      } else {
        setCollabPendingPrompt(request);
      }
      break;
    }
    case 'prompt.accepted':
      setCollabGuestTurn('running');
      setCollabGuestError(null);
      break;
    case 'prompt.denied':
      setCollabGuestTurn('failed');
      setCollabGuestError(
        typeof payload.reason === 'string' && payload.reason ? payload.reason : 'denied',
      );
      break;
    case 'turn.started':
      setCollabGuestTurn('running');
      setCollabHostBusy(true);
      break;
    case 'turn.status':
      setCollabGuestTurnState(typeof payload.state === 'string' ? payload.state : null);
      break;
    case 'turn.completed':
    case 'turn.failed':
      setCollabGuestTurn(frame.type === 'turn.completed' ? 'idle' : 'failed');
      setCollabHostBusy(false);
      setCollabGuestTurnState(null);
      // The committed transcript only arrives through the normal sync pull; a failed
      // pull surfaces via the sync-pending state on the next pass.
      void syncNow().catch(() => undefined);
      break;
    case 'approval.requested':
      // Guests render a disabled card; the host's own queue is authoritative there.
      setCollabGuestTurnState('awaiting_approval');
      setCollabGuestApproval({
        approvalId: String(payload.approvalId ?? ''),
        serverId: '',
        toolName: String(payload.toolName ?? ''),
        arguments: {},
        reason: String(payload.reason ?? ''),
      });
      break;
    case 'approval.resolved':
      setCollabGuestTurnState('thinking');
      setCollabGuestApproval(null);
      break;
    default:
      // `stream.closed` / `heartbeat.failed` are transport-level notices.
      if (frame.type === 'stream.closed') setCollabStatus('ended');
      break;
  }
}

/**
 * Routes one transport event to the reducer.
 *
 * Only frames of the room the UI is looking at are reduced; other rooms still refresh the
 * discovery list so the sidebar stays accurate.
 */
function dispatchCollabFrame(frame: CollabFrameEvent): void {
  const room = collabRoom();
  if (room && room.id !== frame.roomId) {
    if (frame.type === 'room.started' || frame.type === 'room.stopped') {
      void refreshCollabActive();
    }
    return;
  }
  if (!room) return;
  handleFrame(frame);
}

/** Tauri event handler for `collab-event` (module-level: the listener is process-wide). */
function onCollabEvent(event: { payload: CollabFrameEvent }): void {
  if (event.payload) dispatchCollabFrame(event.payload);
}

/** Registers the collab frame listener once (after sign-in). */
export async function installCollabListeners(): Promise<void> {
  if (listenersInstalled) return;
  listenersInstalled = true;
  await listen<CollabFrameEvent>(EVENTS.collabEvent, onCollabEvent);
}
