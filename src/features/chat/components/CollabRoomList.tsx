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
import { datas, setCurrentAssistantId, setCurrentTopicId } from '../../../core/store/store';
import { syncNow } from '../../../core/store/cloud';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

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
      await syncNow().catch(() => undefined);
    }
    if (!present()) {
      setSyncPending(true);
      return;
    }
    setSyncPending(false);
    setCurrentAssistantId(room.assistantId);
    setCurrentTopicId(room.threadId);
  };

  onMount(() => {
    void refreshCollabActive();
  });

  return (
    <Show when={collabActiveRooms().length > 0}>
      <div class="mt-[15px] space-y-1">
        <div
          class="flex items-center gap-1.5 px-3 text-[11px]"
          style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
        >
          <Icon name="users" size={13} />
          <span>{t('chat.collab.section')}</span>
        </div>
        <For each={collabActiveRooms()}>
          {(room) => (
            <div
              class="group flex items-center gap-2 cursor-pointer px-3 h-12 rounded-3xl bg-white/[0.03] border border-white/[0.04] transition-all duration-200 text-white/75 hover:bg-white/[0.06]"
              onClick={() => void openRoom(room)}
            >
              <Icon name="users" size={15} class="shrink-0 text-pri" />
              <div class="flex flex-col min-w-0 flex-1">
                <span
                  class="text-[0.9rem] truncate"
                  style={{ color: 'rgba(var(--text-base-rgb),0.75)' }}
                >
                  {room.title || t('chat.untitledTopic', { time: '' })}
                </span>
                <span
                  class="text-[11px] truncate"
                  style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                >
                  {`${t('chat.collab.host')}: ${room.hostName} · ${stateLabel(room)}`}
                </span>
              </div>
            </div>
          )}
        </For>
        <Show when={syncPending()}>
          <div class="px-3 text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
            {t('chat.collab.syncPending')}
          </div>
        </Show>
      </div>
    </Show>
  );
};

export default CollabRoomList;
