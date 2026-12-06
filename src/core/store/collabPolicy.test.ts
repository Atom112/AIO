import { describe, expect, it } from 'vitest';
import type { CollabRoom } from '../api/collab';
import {
  canHostCollab,
  canPromptInCollab,
  canRequestCollab,
  canResolveCollabApproval,
  collabRoleFor,
} from './collabPolicy';

const session = { signedIn: true, userId: 'me', workspaceId: 'ws1' };
const guestSession = { signedIn: true, userId: 'guest', workspaceId: 'ws1' };
const sharedTopic = { visibility: 'workspace' as const, ownerUserId: 'me' };
const foreignTopic = { visibility: 'workspace' as const, ownerUserId: 'other' };

function room(overrides: Partial<CollabRoom> = {}): CollabRoom {
  return {
    id: 'room1',
    threadId: 'th1',
    status: 'live',
    hostUserId: 'other',
    hostName: 'Other',
    expiresAt: new Date(Date.now() + 3_600_000).toISOString(),
    participant: null,
    ...overrides,
  };
}

describe('collab role matrix', () => {
  it('gives the host the host role and keeps guests out until approved', () => {
    expect(collabRoleFor(sharedTopic, session, room({ hostUserId: 'me' }))).toBe('host');
    expect(collabRoleFor(sharedTopic, session, room())).toBe('none');
    expect(
      collabRoleFor(
        sharedTopic,
        guestSession,
        room({ participant: { access: 'view', status: 'pending' } }),
      ),
    ).toBe('pending');
    expect(
      collabRoleFor(
        sharedTopic,
        guestSession,
        room({ participant: { access: 'view', status: 'approved' } }),
      ),
    ).toBe('viewer');
    expect(
      collabRoleFor(
        sharedTopic,
        guestSession,
        room({ participant: { access: 'control', status: 'approved' } }),
      ),
    ).toBe('controller');
  });

  it('treats denied, revoked and left as "not in the room" so a guest may ask again', () => {
    for (const status of ['denied', 'revoked', 'left'] as const) {
      expect(
        collabRoleFor(
          sharedTopic,
          guestSession,
          room({ participant: { access: 'control', status } }),
        ),
      ).toBe('none');
    }
  });

  it('has no role without a live room or a signed-in bound session', () => {
    expect(collabRoleFor(sharedTopic, session, null)).toBe('none');
    expect(collabRoleFor(sharedTopic, session, room({ status: 'stopped' }))).toBe('none');
    expect(collabRoleFor(sharedTopic, session, room({ status: 'expired' }))).toBe('none');
    expect(collabRoleFor(null, session, room())).toBe('none');
    expect(
      collabRoleFor(sharedTopic, { signedIn: false, userId: null, workspaceId: null }, room()),
    ).toBe('none');
    expect(
      collabRoleFor(sharedTopic, { signedIn: true, userId: null, workspaceId: 'ws1' }, room()),
    ).toBe('none');
  });

  it('lets only the owner of a shared conversation host it', () => {
    expect(canHostCollab(sharedTopic, session)).toBe(true);
    expect(canHostCollab(foreignTopic, session)).toBe(false);
    expect(canHostCollab({ visibility: 'private', ownerUserId: 'me' }, session)).toBe(false);
    expect(canHostCollab(sharedTopic, { ...session, workspaceId: null })).toBe(false);
    expect(canHostCollab(sharedTopic, { ...session, signedIn: false })).toBe(false);
  });

  it('lets a member request to join a live room only once', () => {
    expect(canRequestCollab(foreignTopic, guestSession, room())).toBe(true);
    expect(
      canRequestCollab(
        foreignTopic,
        guestSession,
        room({ participant: { access: 'view', status: 'pending' } }),
      ),
    ).toBe(false);
    expect(canRequestCollab(foreignTopic, guestSession, room({ status: 'stopped' }))).toBe(false);
    // The host never "requests to join" their own room.
    expect(canRequestCollab(sharedTopic, session, room({ hostUserId: 'me' }))).toBe(false);
    expect(canRequestCollab(foreignTopic, guestSession, null)).toBe(false);
  });

  it('allows prompting only for an approved controller while the host is idle', () => {
    expect(canPromptInCollab('controller', false)).toBe(true);
    expect(canPromptInCollab('controller', true)).toBe(false);
    expect(canPromptInCollab('viewer', false)).toBe(false);
    expect(canPromptInCollab('host', false)).toBe(false);
    expect(canPromptInCollab('pending', false)).toBe(false);
    expect(canPromptInCollab('none', false)).toBe(false);
  });

  it('reserves tool approvals for the host', () => {
    expect(canResolveCollabApproval('host')).toBe(true);
    expect(canResolveCollabApproval('controller')).toBe(false);
    expect(canResolveCollabApproval('viewer')).toBe(false);
    expect(canResolveCollabApproval('none')).toBe(false);
  });
});
