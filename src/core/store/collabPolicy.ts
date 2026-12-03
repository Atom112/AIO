// Collaboration role rules for a shared conversation.
//
// Pure functions so the composer, the room strip and the tests share one definition of
// who may do what. The host is the conversation owner; everyone else needs an approved
// participant row, and only an approved `control` guest may prompt.
import type { CollabRoom } from '../api/collab';

export type CollabRole = 'none' | 'pending' | 'viewer' | 'controller' | 'host';

export interface CollabTopicInput {
  visibility?: 'private' | 'workspace';
  ownerUserId?: string | null;
}

export interface CollabSessionInput {
  signedIn: boolean;
  userId: string | null;
  workspaceId: string | null;
}

/**
 * Who the current user is in this conversation's room.
 *
 * `none` = no room / no participation (a guest may request to join); `host` = the
 * conversation owner running the room; `pending` = asked, waiting for the host; `viewer`
 * / `controller` = approved guest at that access level.
 */
export function collabRoleFor(
  topic: CollabTopicInput | null | undefined,
  session: CollabSessionInput,
  room: CollabRoom | null | undefined,
): CollabRole {
  if (!topic || !session.signedIn || !session.userId || !room) return 'none';
  if (room.status !== 'live') return 'none';
  if (room.hostUserId === session.userId) return 'host';
  const participant = room.participant;
  if (!participant) return 'none';
  if (participant.status === 'approved') {
    return participant.access === 'control' ? 'controller' : 'viewer';
  }
  if (participant.status === 'pending') return 'pending';
  // denied / revoked / left: treated as "not in the room", so asking again is allowed.
  return 'none';
}

/** Only the owner of a conversation shared with the workspace can host a room on it. */
export function canHostCollab(
  topic: CollabTopicInput | null | undefined,
  session: CollabSessionInput,
): boolean {
  if (!session.signedIn || !session.workspaceId || !session.userId) return false;
  if (!topic || topic.visibility !== 'workspace') return false;
  return topic.ownerUserId === session.userId;
}

/** A member may ask to join a live room of someone else's conversation, once. */
export function canRequestCollab(
  topic: CollabTopicInput | null | undefined,
  session: CollabSessionInput,
  room: CollabRoom | null | undefined,
): boolean {
  if (!session.signedIn || !session.workspaceId || !session.userId) return false;
  if (!room || room.status !== 'live') return false;
  if (!topic || topic.visibility !== 'workspace') return false;
  if (room.hostUserId === session.userId) return false;
  return room.participant === null;
}

/** Only an approved controller may prompt, and never while the host is mid-turn. */
export function canPromptInCollab(role: CollabRole, roomBusy: boolean): boolean {
  return role === 'controller' && !roomBusy;
}

/** Tool approvals are resolved by the host's app only; guests watch. */
export function canResolveCollabApproval(role: CollabRole): boolean {
  return role === 'host';
}
