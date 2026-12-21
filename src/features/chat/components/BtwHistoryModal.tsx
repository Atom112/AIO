/**
 * /btw history panel: the persisted side questions of one topic.
 *
 * Read-only transcript data: the main conversation never sees these rows (they
 * live in `btw_messages`, not `messages`). Each turn shows its question, status,
 * timestamp and answer; a turn can be deleted individually or the topic's whole
 * history cleared.
 */
import { Component, For, Show, createEffect, createSignal, onCleanup, onMount } from 'solid-js';
import { Portal } from 'solid-js/web';
import Markdown from '../../../shared/components/Markdown';
import Icon from '../../../shared/components/Icon';
import {
  btnClose,
  btnDangerOutline,
  btnSecondarySm,
} from '../../../shared/components/buttonStyles';
import { locale, t } from '../../../core/i18n';
import { clearBtwMessages, deleteBtwMessage, listBtwMessages } from '../../../core/api/chat';
import type { BtwMessage, BtwMessageStatus } from '../../../core/types/btw';

interface BtwHistoryModalProps {
  open: boolean;
  /** Topic whose history is shown; null closes the content (draft/no topic). */
  topicId: string | null;
  onClose: () => void;
  /** Called after a deletion/clear so the opener can refresh button visibility. */
  onChanged?: () => void;
}

function formatTime(unixSecs: number): string {
  return new Date(unixSecs * 1000).toLocaleString(locale(), { hour12: false });
}

function statusLabel(status: BtwMessageStatus): string | null {
  if (status === 'complete') return null;
  if (status === 'running') return t('chat.btwHistory.status.running');
  if (status === 'error') return t('chat.btwHistory.status.error');
  return t('chat.btwHistory.status.interrupted');
}

const BtwHistoryModal: Component<BtwHistoryModalProps> = (props) => {
  const [items, setItems] = createSignal<BtwMessage[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let loadSeq = 0;

  const load = async () => {
    const topicId = props.topicId;
    if (!topicId) {
      setItems([]);
      return;
    }
    const seq = ++loadSeq;
    setLoading(true);
    setError(null);
    try {
      const rows = await listBtwMessages(topicId);
      if (seq === loadSeq) setItems(rows);
    } catch (e) {
      if (seq === loadSeq) setError(String(e));
    } finally {
      if (seq === loadSeq) setLoading(false);
    }
  };

  createEffect(() => {
    if (props.open && props.topicId) void load();
  });

  const remove = async (id: string) => {
    try {
      await deleteBtwMessage(id);
      setItems((prev) => prev.filter((item) => item.id !== id));
      props.onChanged?.();
    } catch (e) {
      setError(String(e));
    }
  };

  const clearAll = async () => {
    const topicId = props.topicId;
    if (!topicId || !confirm(t('chat.btwHistory.clearConfirm'))) return;
    try {
      await clearBtwMessages(topicId);
      setItems([]);
      props.onChanged?.();
    } catch (e) {
      setError(String(e));
    }
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && props.open) props.onClose();
  };
  onMount(() => document.addEventListener('keydown', onKeyDown));
  onCleanup(() => document.removeEventListener('keydown', onKeyDown));

  return (
    <Show when={props.open}>
      <Portal>
        <div
          class="fixed inset-0 z-[2000] flex items-center justify-center bg-black/25"
          onClick={(e) => {
            if (e.target === e.currentTarget) props.onClose();
          }}
        >
          <div
            class="flex flex-col w-[min(780px,92vw)] max-h-[80vh] rounded-xl border border-[rgba(var(--border-rgb),0.15)] shadow-2xl overflow-hidden"
            style={{ background: 'var(--dialog-bg)', 'backdrop-filter': 'var(--popup-blur)' }}
            onClick={(e) => e.stopPropagation()}
          >
            <div class="flex items-center gap-2 px-5 py-3 border-b border-[rgba(var(--border-rgb),0.12)] shrink-0">
              <Icon name="clock" class="w-4 h-4 text-[rgba(var(--text-base-rgb),0.6)]" />
              <h2 class="flex-1 text-[15px] font-semibold text-[rgb(var(--text-base-rgb))]">
                {t('chat.btwHistory.title')}
              </h2>
              <button class={btnSecondarySm} onClick={() => void load()} disabled={loading()}>
                {t('chat.btwHistory.refresh')}
              </button>
              <Show when={items().length > 0}>
                <button class={btnDangerOutline} onClick={() => void clearAll()}>
                  {t('chat.btwHistory.clear')}
                </button>
              </Show>
              <button class={btnClose} onClick={() => props.onClose()} title={t('chat.btw.close')}>
                <Icon name="x" class="w-4 h-4" />
              </button>
            </div>

            <div class="flex-1 overflow-y-auto px-4 py-3 space-y-2.5">
              <Show when={error()}>
                <p class="text-danger text-xs px-1">{error()}</p>
              </Show>
              <Show when={loading() && items().length === 0}>
                <p class="text-center text-sm py-8 text-[rgba(var(--text-base-rgb),0.5)]">
                  {t('chat.btw.thinking')}
                </p>
              </Show>
              <Show when={!loading() && items().length === 0}>
                <p class="text-center text-sm py-8 text-[rgba(var(--text-base-rgb),0.5)]">
                  {t('chat.btwHistory.empty')}
                </p>
              </Show>
              <For each={items()}>
                {(item) => (
                  <div
                    class="rounded-lg border border-[rgba(var(--border-rgb),0.12)] px-3.5 py-3"
                    style={{ background: 'rgba(var(--overlay-rgb),0.04)' }}
                  >
                    <div class="flex items-start gap-2">
                      <div class="flex-1 min-w-0">
                        <p class="text-[13px] font-medium text-[rgb(var(--text-base-rgb))] whitespace-pre-wrap break-words">
                          {item.question || t('chat.btw.empty')}
                        </p>
                        <div class="flex items-center gap-2 mt-1 text-[11px] text-[rgba(var(--text-base-rgb),0.45)]">
                          <span>{formatTime(item.createdAt)}</span>
                          <Show when={statusLabel(item.status)}>
                            <span
                              classList={{
                                'text-danger': item.status === 'error',
                                'text-warn': item.status === 'interrupted',
                                'text-pri': item.status === 'running',
                              }}
                            >
                              {statusLabel(item.status)}
                            </span>
                          </Show>
                          <Show when={item.modelId}>
                            <span class="truncate">{item.modelId}</span>
                          </Show>
                        </div>
                      </div>
                      <button
                        class="shrink-0 w-6 h-6 flex items-center justify-center rounded-md bg-transparent border-none cursor-pointer text-[rgba(var(--text-base-rgb),0.45)] hover:text-danger hover:bg-[var(--hover-bg)]"
                        title={t('chat.btwHistory.delete')}
                        onClick={() => void remove(item.id)}
                      >
                        <Icon name="trash" class="w-3.5 h-3.5" />
                      </button>
                    </div>

                    <div class="mt-2 text-[13px] leading-relaxed text-[rgba(var(--text-base-rgb),0.85)]">
                      <Show
                        when={item.answer}
                        fallback={
                          <span class="text-[rgba(var(--text-base-rgb),0.45)] italic">
                            {item.status === 'running'
                              ? t('chat.btw.thinking')
                              : t('chat.btwHistory.emptyAnswer')}
                          </span>
                        }
                      >
                        <Markdown content={item.answer} />
                      </Show>
                      <Show when={item.error}>
                        <p class="mt-1 text-danger text-xs break-words">{item.error}</p>
                      </Show>
                    </div>
                  </div>
                )}
              </For>
            </div>
          </div>
        </div>
      </Portal>
    </Show>
  );
};

export default BtwHistoryModal;
