/**
 * Chat history search dialog: a centered modal opened from the sidebar's search
 * button. Empty query lists every conversation of the chat and project
 * assistants; a query searches message text across them and jumps to the
 * matching message on selection.
 */
import { Component, For, Show, createMemo, createSignal, onCleanup, onMount } from 'solid-js';
import { Portal } from 'solid-js/web';
import type { Assistant } from '../../../core/store/types';
import { t } from '../../../core/i18n';
import Icon from '../../../shared/components/Icon';
import { btnClose } from '../../../shared/components/buttonStyles';
import { searchAllChatHistories, type ChatSearchMatch } from '../utils/searchHistory';

interface TopicSearchModalProps {
  /** Assistants whose conversations are listed and searched (chat + project assistants). */
  assistants: Assistant[];
  /** Project name for a project assistant; undefined for the plain chat assistant. */
  projectNameFor?: (assistantId: string) => string | undefined;
  onClose: () => void;
  /** Open a conversation from the empty-query list. */
  onSelectTopic: (assistantId: string, topicId: string) => void;
  /** Jump to the matching message inside its conversation. */
  onSelectMatch: (match: ChatSearchMatch) => void;
}

/** Matches `duration-200` on the overlay and dialog, plus a frame of slack. */
const CLOSE_TRANSITION_MS = 210;

const TopicSearchModal: Component<TopicSearchModalProps> = (props) => {
  const [query, setQuery] = createSignal('');
  /** Matches for the debounced query; null when the query is empty. */
  const [results, setResults] = createSignal<ChatSearchMatch[] | null>(null);
  const [isEntering, setIsEntering] = createSignal(true);
  const [isExiting, setIsExiting] = createSignal(false);
  let searchDebounce: number | undefined;
  let closeTimer: number | undefined;
  let inputRef: HTMLInputElement | undefined;

  /** Play the fade/scale-out transition before unmounting via `after`. */
  const animateClose = (after: () => void) => {
    if (isExiting()) return;
    setIsExiting(true);
    closeTimer = window.setTimeout(() => {
      closeTimer = undefined;
      after();
    }, CLOSE_TRANSITION_MS);
  };

  const handleClose = () => {
    const onClose = props.onClose;
    animateClose(() => onClose());
  };

  /** All conversations across the search scope, in assistant order. */
  const allTopics = createMemo(() =>
    props.assistants.flatMap((asst) =>
      (asst.topics ?? []).map((topic) => ({
        assistantId: asst.id,
        topicId: topic.id,
        topicName: topic.name,
      })),
    ),
  );

  const runSearch = (q: string) => {
    if (!q.trim()) {
      setResults(null);
      return;
    }
    setResults(searchAllChatHistories(props.assistants, q));
  };

  const onSearchInput = (v: string) => {
    setQuery(v);
    window.clearTimeout(searchDebounce);
    if (!v.trim()) {
      setResults(null);
      return;
    }
    // Debounce fires untracked: the assistant scope is read at fire time so a
    // context switch inside the 150ms window searches the current scope.
    // eslint-disable-next-line solid/reactivity
    searchDebounce = window.setTimeout(() => runSearch(v), 150);
  };

  onMount(() => {
    // Two frames: the first commits the entering style, the second starts the
    // transition, otherwise the modal would pop in without animating.
    let rafId = requestAnimationFrame(() => {
      rafId = requestAnimationFrame(() => setIsEntering(false));
    });
    inputRef?.focus();
    // Capture phase at the window so Escape is seen before the global keyboard
    // handler (document capture) stops propagation for editable targets.
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') handleClose();
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    onCleanup(() => {
      cancelAnimationFrame(rafId);
      window.removeEventListener('keydown', onKeyDown, { capture: true });
      window.clearTimeout(searchDebounce);
      window.clearTimeout(closeTimer);
    });
  });

  const selectTopic = (assistantId: string, topicId: string) => {
    window.clearTimeout(searchDebounce);
    const onSelectTopic = props.onSelectTopic;
    animateClose(() => onSelectTopic(assistantId, topicId));
  };

  const selectMatch = (match: ChatSearchMatch) => {
    window.clearTimeout(searchDebounce);
    const onSelectMatch = props.onSelectMatch;
    animateClose(() => onSelectMatch(match));
  };

  return (
    <Portal>
      <div
        class="fixed inset-0 z-[2000] flex items-start justify-center bg-black/25 backdrop-blur-sm px-4 pt-[12vh] transition-all duration-200 ease-out"
        classList={{
          'opacity-0 pointer-events-none': isEntering() || isExiting(),
          'opacity-100': !isEntering() && !isExiting(),
        }}
        onClick={(e) => e.target === e.currentTarget && handleClose()}
      >
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t('chat.historyTitle') as string}
          class="flex flex-col w-full max-w-[640px] max-h-[70vh] rounded-xl overflow-hidden shadow-2xl transition-all duration-200 ease-out transform"
          classList={{
            'scale-95 opacity-0': isEntering() || isExiting(),
            'scale-100 opacity-100': !isEntering() && !isExiting(),
          }}
          style={{
            background: 'var(--dialog-bg)',
            'backdrop-filter': 'var(--popup-blur)',
            border: '1px solid var(--border-dim)',
          }}
        >
          <div class="flex items-center justify-between px-5 pt-4 pb-2 shrink-0">
            <h2 class="m-0 text-base font-semibold text-[rgba(var(--text-base-rgb),0.9)]">
              {t('chat.historyTitle')}
            </h2>
            <button
              type="button"
              class={btnClose}
              onClick={handleClose}
              aria-label={t('common.close') as string}
            >
              <Icon name="x" size={18} class="stroke-[2.5]" />
            </button>
          </div>

          <div class="px-5 pb-3 shrink-0">
            <div
              class="w-full flex items-center rounded-lg"
              style={{
                background: 'rgba(var(--overlay-rgb),0.05)',
                border: '1px solid var(--border-dim)',
              }}
            >
              <Icon
                name="search"
                size={15}
                class="w-[15px] h-[15px] shrink-0 ml-3"
                style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
              />
              <input
                ref={inputRef}
                class="flex-1 min-w-0 bg-transparent border-none outline-none px-2 h-10 text-sm"
                style={{ color: 'rgba(var(--text-base-rgb),0.85)' }}
                placeholder={t('chat.searchHistory')}
                value={query()}
                onInput={(e) => onSearchInput(e.currentTarget.value)}
              />
              <Show when={query()}>
                <button
                  type="button"
                  class="flex items-center justify-center shrink-0 mr-2 w-5 h-5 rounded-md border-none bg-transparent cursor-pointer transition-all duration-150 hover:bg-[rgba(var(--text-base-rgb),0.08)] active:scale-90"
                  style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  title={t('common.cancel')}
                  aria-label={t('common.cancel') as string}
                  onClick={() => onSearchInput('')}
                >
                  <Icon name="x" size={11} />
                </button>
              </Show>
            </div>
          </div>

          <div class="flex-1 min-h-0 overflow-y-auto px-3 pb-4">
            <Show when={query().trim()}>
              <Show
                when={(results()?.length ?? 0) > 0}
                fallback={
                  <div
                    class="px-3 py-4 text-xs"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {t('chat.searchNoResults')}
                  </div>
                }
              >
                <For each={results() ?? []}>
                  {(m) => (
                    <button
                      type="button"
                      class="w-full text-left px-3 py-2 rounded-md border-none bg-transparent cursor-pointer transition-colors duration-150 hover:bg-[var(--hover-bg)]"
                      onClick={() => selectMatch(m)}
                    >
                      <div
                        class="flex items-center gap-1.5 text-[11px] truncate mb-0.5"
                        style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                      >
                        <Show when={props.projectNameFor?.(m.assistantId)}>
                          {(name) => (
                            <>
                              <span class="shrink-0">{name()}</span>
                              <span class="shrink-0 opacity-60">/</span>
                            </>
                          )}
                        </Show>
                        <span class="truncate">{m.topicName}</span>
                      </div>
                      <div
                        class="text-xs leading-relaxed line-clamp-2 break-words"
                        style={{ color: 'rgba(var(--text-base-rgb),0.75)' }}
                      >
                        {m.snippet.before}
                        <span class="font-medium" style={{ color: 'rgb(var(--primary-rgb))' }}>
                          {m.snippet.hit}
                        </span>
                        {m.snippet.after}
                      </div>
                    </button>
                  )}
                </For>
              </Show>
            </Show>
            <Show when={!query().trim()}>
              <Show
                when={allTopics().length > 0}
                fallback={
                  <div
                    class="px-3 py-4 text-xs"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {t('chat.sidebar.noTopics')}
                  </div>
                }
              >
                <For each={allTopics()}>
                  {(entry) => (
                    <button
                      type="button"
                      class="w-full text-left px-3 py-2.5 rounded-md border-none bg-transparent cursor-pointer text-sm text-[rgba(var(--text-base-rgb),0.8)] hover:bg-[var(--hover-bg)] transition-colors duration-150 flex items-center gap-1.5 min-w-0"
                      onClick={() => selectTopic(entry.assistantId, entry.topicId)}
                    >
                      <Show when={props.projectNameFor?.(entry.assistantId)}>
                        {(name) => (
                          <>
                            <span
                              class="shrink-0 text-[11px]"
                              style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                            >
                              {name()}
                            </span>
                            <span
                              class="shrink-0 text-[11px] opacity-60"
                              style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                            >
                              /
                            </span>
                          </>
                        )}
                      </Show>
                      <span class="truncate">{entry.topicName}</span>
                    </button>
                  )}
                </For>
              </Show>
            </Show>
          </div>
        </div>
      </div>
    </Portal>
  );
};

export default TopicSearchModal;
