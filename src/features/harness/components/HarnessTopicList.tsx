/**
 * Harness topic list (upper section of the harness sidebar): section header with
 * new-topic / import-session actions, topic rows with inline rename, dot menu
 * and delete confirmation. Panel chrome lives in HarnessSidebar.
 */
import { Component, createSignal, For, Show, onCleanup, onMount } from 'solid-js';
import { Portal } from 'solid-js/web';
import Icon from '../../../shared/components/Icon';
import {
  currentHarnessTopicId,
  currentHarnessWorkspaceId,
  harnessTopics,
  type HarnessTopic,
} from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import { menuItem, menuItemDanger, sidebarRow } from '../../../shared/components/buttonStyles';

interface HarnessTopicListProps {
  onSelectTopic: (topic: HarnessTopic) => void;
  onAddTopic: () => void;
  onImportSession: () => void;
  onRenameTopic: (id: string, title: string) => void;
  onDeleteTopic: (id: string) => void;
}

/** Muted one-line placeholder for an empty topic list. */
const sidebarEmptyHint =
  'px-2.5 py-2 text-[0.75rem] select-none leading-relaxed text-[rgba(var(--text-base-rgb),0.4)]';

/** Larger section heading matching ProjectSidebar's topics / projects panes. */
const sidebarSectionTitle =
  'flex items-center h-7 px-2.5 text-[0.9rem] font-medium text-[rgba(var(--text-base-rgb),0.6)] select-none';

/** Round icon button used for the section header actions. */
const sectionAddButton =
  'flex items-center justify-center shrink-0 w-7 h-7 rounded-full bg-transparent text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors cursor-pointer';

const HarnessTopicList: Component<HarnessTopicListProps> = (props) => {
  const [editingId, setEditingId] = createSignal<string | null>(null);
  const [menu, setMenu] = createSignal<{ open: boolean; x: number; y: number; id: string | null }>({
    open: false,
    x: 0,
    y: 0,
    id: null,
  });
  const [menuAnimatingOut, setMenuAnimatingOut] = createSignal(false);
  const [menuDivShown, setMenuDivShown] = createSignal(false);

  const closeMenu = () => {
    setMenu((p) => ({ ...p, open: false }));
    setMenuAnimatingOut(true);
    setTimeout(() => {
      setMenuDivShown(false);
      setMenuAnimatingOut(false);
    }, 200);
  };

  onMount(() => {
    const h = () => {
      if (menu().open) closeMenu();
    };
    window.addEventListener('click', h);
    onCleanup(() => window.removeEventListener('click', h));
  });

  const openMenu = (e: MouseEvent, topicId: string) => {
    e.stopPropagation();
    setMenuAnimatingOut(false);
    setMenuDivShown(true);
    const rect = (e.currentTarget as Element).getBoundingClientRect();
    setMenu({ open: true, x: rect.left - 100, y: rect.top + rect.height, id: topicId });
  };

  const startEdit = (id: string) => setEditingId(id);

  const commitEdit = (topic: { id: string; title: string }, value: string) => {
    const text = value.trim();
    if (text) props.onRenameTopic(topic.id, text);
    setEditingId(null);
  };

  return (
    <div class="flex flex-col flex-1 min-h-0">
      <div class="flex items-center gap-1 shrink-0 pr-1">
        <div class={sidebarSectionTitle + ' flex-1'}>{t('harness.sidebar.topicsSection')}</div>
        <button
          type="button"
          class={sectionAddButton}
          title={t('harness.topic.newTopic')}
          aria-label={t('harness.topic.newTopic')}
          onClick={() => props.onAddTopic()}
        >
          <Icon name="plus" size={14} stroke-width={2.6} />
        </button>
        <button
          type="button"
          class={sectionAddButton}
          title={t('harness.import.button')}
          aria-label={t('harness.import.button')}
          onClick={() => props.onImportSession()}
        >
          <Icon name="download" size={14} stroke-width={2.6} />
        </button>
      </div>

      <div class="flex-1 min-h-0 overflow-y-auto mt-2 space-y-0.5">
        <Show when={harnessTopics().length === 0 && currentHarnessWorkspaceId()}>
          <div class={sidebarEmptyHint}>{t('harness.sidebar.noTopics')}</div>
        </Show>
        <For each={harnessTopics()}>
          {(topic) => {
            const isCurrent = () => currentHarnessTopicId() === topic.id;
            return (
              <div
                class={sidebarRow}
                classList={{ 'active-glow text-[rgb(var(--text-base-rgb))]': isCurrent() }}
                onClick={() => props.onSelectTopic(topic)}
              >
                <Show
                  when={editingId() === topic.id}
                  fallback={
                    <span
                      class="flex-1 min-w-0 truncate pr-2 select-none"
                      style={{
                        color: 'rgba(var(--text-base-rgb),0.75)',
                        'font-size': '0.9rem',
                      }}
                    >
                      {topic.title}
                    </span>
                  }
                >
                  <input
                    class="rounded px-2 py-0.5 text-[0.85rem] h-6 outline-none w-[80%]"
                    style={{
                      background: 'rgba(var(--overlay-rgb),0.06)',
                      border: '1px solid var(--border-dim)',
                      color: 'rgba(var(--text-base-rgb),0.85)',
                    }}
                    value={topic.title}
                    ref={(el) => {
                      setTimeout(() => {
                        el.focus();
                        el.select();
                      }, 0);
                    }}
                    onBlur={(e) => commitEdit(topic, e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') commitEdit(topic, e.currentTarget.value);
                      else if (e.key === 'Escape') setEditingId(null);
                    }}
                    onClick={(e) => e.stopPropagation()}
                  />
                </Show>
                <button
                  class="flex items-center justify-center shrink-0 border-none rounded-full cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                  style={{ width: '24px', height: '24px' }}
                  onClick={(e) => openMenu(e as MouseEvent, topic.id)}
                >
                  <Icon src="/icons/app-logo/dot-menu.svg" class="w-4 h-4" />
                </button>
              </div>
            );
          }}
        </For>
      </div>

      {/* Context menu (chat page's acrylic menu with the same animations) */}
      {menuDivShown() && (
        <Portal>
          <div
            class="menu-surface fixed z-[1500] min-w-[150px] p-1 origin-top-left"
            style={{
              top: `${menu().y}px`,
              left: `${menu().x}px`,
              background: 'var(--acrylic-bg)',
              'backdrop-filter': 'blur(24px) saturate(150%)',
              border: '1px solid var(--acrylic-border)',
              animation: menuAnimatingOut()
                ? 'contextMenuOut 0.14s ease-in forwards'
                : 'contextMenuIn 0.18s cubic-bezier(0.2, 0.8, 0.2, 1) forwards',
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              class={menuItem}
              onClick={() => {
                const id = menu().id;
                if (id) startEdit(id);
                closeMenu();
              }}
            >
              {t('harness.topic.rename')}
            </button>
            <button
              class={menuItemDanger}
              onClick={() => {
                const target = harnessTopics().find((x) => x.id === menu().id);
                if (target && confirm(t('harness.topic.deleteConfirm', { name: target.title }))) {
                  props.onDeleteTopic(target.id);
                }
                closeMenu();
              }}
            >
              {t('harness.topic.delete')}
            </button>
          </div>
        </Portal>
      )}
    </div>
  );
};

export default HarnessTopicList;
