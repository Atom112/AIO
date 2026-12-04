/**
 * Collaboration surfaces of the chat page.
 *
 * `CollabRoomStrip` sits in the top action bar and is the host's control panel (start /
 * stop / approve / revoke) plus the guest's room badge. `CollabComposerBanner` sits right
 * above the composer and carries what the current user must act on: the join request, the
 * waiting state of their own prompt, or — for the host — the guest prompt awaiting a
 * decision.
 *
 * Both read the collab store directly and never invoke anything: every action goes through
 * `core/store/collab`, and prompt execution is owned by `useCollabHost` (host side only).
 */
import { Component, For, Show, createMemo, createSignal } from 'solid-js';
import type { CollabAccess } from '../../../core/api/collab';
import {
  approveCollabUser,
  collabGuestApproval,
  collabGuestError,
  collabGuestTurn,
  collabHostBusy,
  collabParticipants,
  collabPendingPrompt,
  collabPendingRequests,
  collabRoom,
  collabStatus,
  denyCollabUser,
  joinCollab,
  leaveCollab,
  revokeCollabUser,
  startCollab,
  stopCollab,
  type CollabPromptRequest,
} from '../../../core/store/collab';
import {
  canHostCollab,
  canPromptInCollab,
  canRequestCollab,
  collabRoleFor,
} from '../../../core/store/collabPolicy';
import { cloudSession } from '../../../core/store/cloud';
import { isThinking } from '../../../core/store/stream';
import type { Topic } from '../../../core/store/store';
import Icon from '../../../shared/components/Icon';
import {
  btnSecondarySm,
  btnSuccessOutline,
  btnDangerOutline,
  btnPrimaryOutlineSm,
} from '../../../shared/components/buttonStyles';
import { t } from '../../../core/i18n';
import ToolApprovalBubble from './ToolApprovalBubble';

interface TopicProps {
  topic: () => Topic | null | undefined;
}

/** One access choice pair used by both the join request and the approval decision. */
const AccessChoice: Component<{
  onPick: (access: CollabAccess) => void;
  primary?: boolean;
}> = (props) => (
  <div class="flex items-center gap-1.5">
    <button
      type="button"
      class={props.primary ? btnPrimaryOutlineSm : btnSecondarySm}
      onClick={() => props.onPick('view')}
    >
      {t('chat.collab.access.view')}
    </button>
    <button
      type="button"
      class={props.primary ? btnPrimaryOutlineSm : btnSecondarySm}
      onClick={() => props.onPick('control')}
    >
      {t('chat.collab.access.control')}
    </button>
  </div>
);

/** Host control panel / guest room badge for the top action bar. */
export const CollabRoomStrip: Component<TopicProps> = (props) => {
  const [panelOpen, setPanelOpen] = createSignal(false);
  const session = createMemo(() => cloudSession());
  const role = createMemo(() => collabRoleFor(props.topic(), session(), collabRoom()));
  const hostable = createMemo(() => canHostCollab(props.topic(), session()));
  const room = createMemo(() => collabRoom());
  const isHost = createMemo(() => role() === 'host');
  const approvedGuests = createMemo(() =>
    collabParticipants().filter((item) => item.status === 'approved'),
  );
  const pendingCount = createMemo(() => collabPendingRequests().length);
  const visible = createMemo(
    () => hostable() || (room() !== null && room()?.status === 'live' && !isHost()),
  );

  return (
    <Show when={visible()}>
      <div class="flex items-center gap-1.5 mr-2">
        {/* Host: no live room yet */}
        <Show when={hostable() && (!room() || room()?.status !== 'live')}>
          <button
            type="button"
            class={btnSecondarySm}
            title={t('chat.collab.start')}
            onClick={() => void startCollab(props.topic()!.id)}
          >
            <Icon name="users" size={13} />
            <span class="ml-1">{t('chat.collab.start')}</span>
          </button>
        </Show>

        {/* Live room badge (host and guest) */}
        <Show when={room() && room()?.status === 'live'}>
          <button
            type="button"
            class={btnSecondarySm}
            title={t('chat.collab.live')}
            onClick={() => setPanelOpen(!panelOpen())}
          >
            <span
              class="inline-block w-1.5 h-1.5 rounded-full mr-1.5"
              style={{ background: 'var(--color-success)' }}
            />
            <Icon name="users" size={13} />
            <Show when={isHost()}>
              <span class="ml-1">
                {t('chat.collab.participants', { count: String(approvedGuests().length) })}
              </span>
            </Show>
            <Show when={isHost() && pendingCount() > 0}>
              <span class="ml-1 text-[11px] text-warn">{`+${pendingCount()}`}</span>
            </Show>
          </button>
          <Show when={isHost()}>
            <button type="button" class={btnDangerOutline} onClick={() => void stopCollab()}>
              {t('chat.collab.stop')}
            </button>
          </Show>
        </Show>

        {/* Host: participant management */}
        <Show when={isHost() && panelOpen() && room()?.status === 'live'}>
          <div
            class="absolute right-4 top-[52px] z-[1200] w-[320px] rounded-xl p-3 space-y-3 shadow-lg"
            style={{
              background: 'var(--dialog-bg)',
              'backdrop-filter': 'var(--popup-blur)',
              border: '1px solid var(--border-dim)',
            }}
          >
            <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
              {t('chat.collab.participants', { count: String(approvedGuests().length) })}
            </div>
            <For each={collabPendingRequests()}>
              {(request) => (
                <div class="flex items-center justify-between gap-2">
                  <span class="text-xs text-[rgba(var(--text-base-rgb),0.8)] truncate">
                    {request.name}
                  </span>
                  <div class="flex items-center gap-1.5">
                    <button
                      type="button"
                      class={btnSuccessOutline}
                      onClick={() => void approveCollabUser(request.userId, 'view')}
                    >
                      {t('chat.collab.access.view')}
                    </button>
                    <button
                      type="button"
                      class={btnSuccessOutline}
                      onClick={() => void approveCollabUser(request.userId, 'control')}
                    >
                      {t('chat.collab.access.control')}
                    </button>
                    <button
                      type="button"
                      class={btnDangerOutline}
                      onClick={() => void denyCollabUser(request.userId)}
                    >
                      {t('chat.collab.deny')}
                    </button>
                  </div>
                </div>
              )}
            </For>
            <For each={approvedGuests()}>
              {(participant) => (
                <div class="flex items-center justify-between gap-2">
                  <span class="text-xs text-[rgba(var(--text-base-rgb),0.8)] truncate">
                    {`${participant.name} · ${
                      participant.access === 'control'
                        ? t('chat.collab.access.control')
                        : t('chat.collab.access.view')
                    }`}
                  </span>
                  <button
                    type="button"
                    class={btnDangerOutline}
                    onClick={() => void revokeCollabUser(participant.userId)}
                  >
                    {t('chat.collab.revoke')}
                  </button>
                </div>
              )}
            </For>
          </div>
        </Show>
      </div>
    </Show>
  );
};

/**
 * Composer-adjacent collaboration state.
 *
 * Guests get the join/pending/viewer/controller banner; the host gets the pending guest
 * prompt card and the disabled approval card mirroring what guests can see.
 */
export const CollabComposerBanner: Component<
  TopicProps & {
    onApprovePrompt: (request: CollabPromptRequest) => void;
    onDenyPrompt: (request: CollabPromptRequest) => void;
  }
> = (props) => {
  const session = createMemo(() => cloudSession());
  const role = createMemo(() => collabRoleFor(props.topic(), session(), collabRoom()));
  const room = createMemo(() => collabRoom());
  const hostBusy = createMemo(() => isThinking() || collabHostBusy());
  const canPrompt = createMemo(() => canPromptInCollab(role(), hostBusy()));
  const requestable = createMemo(() => canRequestCollab(props.topic(), session(), room()));

  return (
    <>
      {/* Guest: room participation */}
      <Show when={room() && role() !== 'host'}>
        <div class="mb-2 rounded-lg border border-[var(--border-dim)] bg-[rgba(var(--overlay-rgb),0.04)] px-3 py-2 text-xs text-[rgba(var(--text-base-rgb),0.6)] flex items-center gap-2 flex-wrap">
          <Icon name="users" size={13} />
          <Show when={room()?.status !== 'live' || collabStatus() === 'ended'}>
            <span>{t('chat.collab.ended')}</span>
          </Show>
          <Show when={room()?.status === 'live'}>
            <Show when={requestable()}>
              <span>{t('chat.collab.join')}</span>
              <AccessChoice onPick={(access) => void joinCollab(access)} primary />
            </Show>
            <Show when={role() === 'pending'}>
              <span>{t('chat.collab.pending')}</span>
            </Show>
            <Show when={role() === 'viewer'}>
              <span>{t('chat.collab.viewer')}</span>
            </Show>
            <Show when={role() === 'controller' || canPrompt()}>
              <span>{t('chat.collab.access.control')}</span>
              <Show when={!canPrompt()}>
                <span class="text-[rgba(var(--text-base-rgb),0.4)]">
                  {t('chat.collab.waitingHost')}
                </span>
              </Show>
            </Show>
            <Show when={role() !== 'none' && role() !== 'pending'}>
              <button type="button" class={btnSecondarySm} onClick={() => void leaveCollab()}>
                {t('chat.collab.leave')}
              </button>
            </Show>
          </Show>
          <Show when={collabGuestError()}>
            <span class="text-danger">{t('chat.collab.error')}</span>
          </Show>
        </div>
      </Show>

      {/* Guest: the host's tool approval, mirrored read-only */}
      <Show when={role() !== 'host' && collabGuestApproval()}>
        {(approval) => (
          <ToolApprovalBubble approval={approval()} disabled onResolved={() => undefined} />
        )}
      </Show>

      {/* Host: a guest prompt is waiting for a decision */}
      <Show when={role() === 'host' && collabPendingPrompt()}>
        {(request) => (
          <div class="mb-2 rounded-lg border border-[var(--border-dim)] bg-[rgba(var(--overlay-rgb),0.04)] px-3 py-2">
            <div class="text-xs text-[rgba(var(--text-base-rgb),0.7)]">
              {t('chat.collab.guestPrompt', { name: request().name })}
            </div>
            <div class="text-sm text-[rgba(var(--text-base-rgb),0.85)] whitespace-pre-wrap line-clamp-4 my-1.5">
              {request().text}
            </div>
            <Show when={hostBusy()}>
              <div class="text-[11px] text-warn mb-1.5">{t('chat.collab.busy')}</div>
            </Show>
            <div class="flex items-center gap-2 justify-end">
              <button
                type="button"
                class={btnDangerOutline}
                onClick={() => props.onDenyPrompt(request())}
              >
                {t('chat.collab.deny')}
              </button>
              <button
                type="button"
                class={btnSuccessOutline}
                disabled={hostBusy()}
                onClick={() => props.onApprovePrompt(request())}
              >
                {t('chat.collab.approve')}
              </button>
            </div>
          </div>
        )}
      </Show>

      {/* Guest: own prompt lifecycle */}
      <Show when={role() === 'controller'}>
        <Show when={collabGuestTurn() === 'pending' || collabGuestTurn() === 'running'}>
          <div class="mb-2 text-xs text-[rgba(var(--text-base-rgb),0.5)]">
            {t('chat.collab.waitingHost')}
          </div>
        </Show>
        <Show when={collabGuestTurn() === 'failed'}>
          <div class="mb-2 text-xs text-danger">{t('chat.collab.error')}</div>
        </Show>
      </Show>
    </>
  );
};
