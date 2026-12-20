/**
 * Guest discovery list: every live collaboration room of the workspace.
 *
 * A shared conversation created by a teammate lives under the host's assistant, which the
 * guest's sidebar tree cannot reach, so this list is the only entry point into a room.
 * Selecting a row switches to the synced topic; the room banner there then offers the
 * join request. Nothing is copied into the local store: the transcript stays the normal
 * read-only synced topic, and collaboration is only the banner/composer state on top.
 */
import { Component, For, Show, createSignal, onMount } from 'solid-js';
import {
  collabActiveRooms,
  refreshCollabActive,
  type ActiveCollabRoom,
} from '../../../core/store/collab';
import {
  datas,
  setCurrentAssistantId,
  setCurrentTopicId,
  setSettingsTabActive,
} from '../../../core/store/store';
import { syncNow } from '../../../core/store/cloud';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';
import { sidebarRow, sidebarSectionLabel } from '../../../shared/components/buttonStyles';

/** Localized one-word state of the caller's participation in a room. */
function stateLabel(room: ActiveCollabRoom): string {
  if (room.myStatus === 'approved') {
    return room.myAccess === 'control'
      ? t('chat.collab.access.control')
      : t('chat.collab.access.view');
  }
  if (room.myStatus === 'pending') return t('chat.collab.pending');
  return t('chat.collab.join');
}

const CollabRoomList: Component = () => {
  // The synced topic may not have arrived yet on a fresh install; the hint stays until
  // the next sync instead of fabricating a placeholder conversation.
  const [syncPending, setSyncPending] = createSignal(false);

  const openRoom = async (room: ActiveCollabRoom): Promise<void> => {
    const present = () =>
      datas.assistants.some(
        (asst) =>
          asst.id === room.assistantId && asst.topics.some((topic) => topic.id === room.threadId),
      );
    if (!present()) {
      // Best-effort prefetch; the store's sync-pending state covers the failure.
      await syncNow().catch(() => undefined);
    }
    if (!present()) {
      setSyncPending(true);
      return;
    }
    setSyncPending(false);
    setSettingsTabActive(false);
    setCurrentAssistantId(room.assistantId);
    setCurrentTopicId(room.threadId);
  };

  onMount(() => {
    void refreshCollabActive();
  });

  return (
    <Show when={collabActiveRooms().length > 0}>
      <div class="mt-3 space-y-0.5">
        <div class={sidebarSectionLabel}>
          <Icon name="users" size={12} />
          <span>{t('chat.collab.section')}</span>
        </div>
        <For each={collabActiveRooms()}>
          {(room) => (
            <div class={sidebarRow + ' !h-auto py-1.5'} onClick={() => void openRoom(room)}>
              <Icon name="users" size={14} class="shrink-0 text-pri" />
              <div class="flex flex-col min-w-0 flex-1">
                <span class="text-[0.85rem] truncate">
                  {room.title || t('chat.untitledTopic', { time: '' })}
                </span>
                <span class="text-[11px] truncate text-[rgba(var(--text-base-rgb),0.5)]">
                  {`${t('chat.collab.host')}: ${room.hostName} · ${stateLabel(room)}`}
                </span>
              </div>
            </div>
          )}
        </For>
        <Show when={syncPending()}>
          <div class="px-3 text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
            {t('chat.collab.syncPending')}
          </div>
        </Show>
      </div>
    </Show>
  );
};

export default CollabRoomList;
