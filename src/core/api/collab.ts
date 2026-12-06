// Collaboration room transport (Tauri command wrappers).
//
// A room is host-authoritative: the host's app opens it, heartbeats liveness and runs
// guest prompts locally; guests join, get approved and then follow the room's frame
// stream through `collab-event`. Components and stores must call these wrappers — never
// `invoke` directly — so the command names stay in one place.
import { invoke } from '@tauri-apps/api/core';

/** Latest room of a thread plus the caller's own participation state. */
export interface CollabRoom {
  id: string;
  threadId: string;
  status: 'live' | 'stopped' | 'expired';
  hostUserId: string;
  hostName: string;
  expiresAt: string;
  participant: { access: CollabAccess; status: CollabParticipantStatus } | null;
}

/** `view` = watch only; `control` = may queue prompts for the host to approve. */
export type CollabAccess = 'view' | 'control';
export type CollabParticipantStatus = 'pending' | 'approved' | 'denied' | 'revoked' | 'left';

/** One participant of a room (host view). */
export interface CollabParticipant {
  userId: string;
  name: string;
  access: CollabAccess;
  status: CollabParticipantStatus;
}

/** A live room the caller can discover in the sidebar. */
export interface ActiveCollabRoom {
  roomId: string;
  threadId: string;
  assistantId: string;
  title: string | null;
  hostName: string;
  status: 'live';
  myStatus: CollabParticipantStatus | null;
  myAccess: CollabAccess | null;
}

/** One frame of a room's stream (kind is `type` on the wire). */
export interface CollabFrameEvent {
  roomId: string;
  seq: number;
  type: string;
  payload: Record<string, unknown>;
}

/** Latest room of a thread; `null` when the thread was never hosted. */
export const cloudCollabRoom = (threadId: string) =>
  invoke<CollabRoom | null>('cloud_collab_room', { threadId });

/** Live rooms of this workspace the caller can see (guest discovery). */
export const cloudCollabActive = () => invoke<ActiveCollabRoom[]>('cloud_collab_active');

/** Host opens (or reopens) the room of a shared thread. */
export const cloudCollabStart = (threadId: string) =>
  invoke<CollabRoom>('cloud_collab_start', { threadId });

/** Host ends the room. */
export const cloudCollabStop = (roomId: string) => invoke<void>('cloud_collab_stop', { roomId });

/** Guest asks to join with the requested access level. */
export const cloudCollabJoin = (roomId: string, access: CollabAccess) =>
  invoke<CollabParticipant>('cloud_collab_join', { roomId, access });

/** Guest leaves the room. */
export const cloudCollabLeave = (roomId: string) => invoke<void>('cloud_collab_leave', { roomId });

/** Host approves a pending guest with the granted access level. */
export const cloudCollabApprove = (roomId: string, userId: string, access: CollabAccess) =>
  invoke<CollabParticipant>('cloud_collab_approve', { roomId, userId, access });

/** Host denies a pending guest. */
export const cloudCollabDeny = (roomId: string, userId: string) =>
  invoke<CollabParticipant>('cloud_collab_deny', { roomId, userId });

/** Host revokes an approved guest. */
export const cloudCollabRevoke = (roomId: string, userId: string) =>
  invoke<CollabParticipant>('cloud_collab_revoke', { roomId, userId });

/** Host view of the room membership. */
export const cloudCollabParticipants = (roomId: string) =>
  invoke<CollabParticipant[]>('cloud_collab_participants', { roomId });

/** Control guest queues a prompt for the host; returns the frame id the host answers. */
export const cloudCollabPrompt = (roomId: string, text: string) =>
  invoke<number>('cloud_collab_prompt', { roomId, text });

/** Host accepts a queued prompt (and runs it locally). */
export const cloudCollabAcceptPrompt = (roomId: string, frameId: number) =>
  invoke<void>('cloud_collab_accept_prompt', { roomId, frameId });

/** Host denies a queued prompt, optionally with a reason shown to the guest. */
export const cloudCollabDenyPrompt = (roomId: string, frameId: number, reason?: string) =>
  invoke<void>('cloud_collab_deny_prompt', { roomId, frameId, reason });

/** Asks the host to abort the running turn (advisory). */
export const cloudCollabAbort = (roomId: string) => invoke<void>('cloud_collab_abort', { roomId });

/** Host publishes one allowlisted turn frame; returns its frame id. */
export const cloudCollabPublish = (
  roomId: string,
  kind: string,
  payload: Record<string, unknown>,
) => invoke<number>('cloud_collab_publish', { roomId, kind, payload });

/** Starts the room's frame stream (idempotent per room). */
export const cloudCollabStartEvents = (roomId: string) =>
  invoke<void>('cloud_collab_start_events', { roomId });

/** Stops the room's frame stream (the host heartbeat keeps running). */
export const cloudCollabStopEvents = () => invoke<void>('cloud_collab_stop_events');
