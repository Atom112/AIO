/**
 * Queued user-message section inside the agent status bar (omp-style steering).
 *
 * Messages the user sent while a turn was running: each waits in the backend queue
 * for injection before the next LLM call (round boundary). Rendered like
 * TaskBoardPanel — a status-bar strip section: a summary/toggle row ("N queued")
 * that expands to the detailed rows; each row carries a remove button. Removal is
 * UI-level only — a message that already crossed the round boundary may still be
 * injected (v1 accepts the race; the transcript bubble stays either way).
 *
 * The section only renders in agent mode (the status bar lives inside
 * `!isChatMode()`); the store helpers are shared with the turn-done listener.
 */
import { For, Show, type Component } from 'solid-js';
import type { QueuedUserMessage } from '../../../core/store/stream';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

export interface QueuedMessageSectionProps {
  messages: () => QueuedUserMessage[];
  onRemove: (id: string) => void;
}

/** Row text truncation length (full text stays in the title tooltip). */
const ROW_TEXT_LIMIT = 80;

const QueuedMessageChips: Component<QueuedMessageSectionProps> = (props) => {
  return (
    <Show when={props.messages().length > 0}>
      <div class="border-b" style={{ 'border-color': 'rgba(var(--border-rgb), 0.15)' }}>
        {/* Summary row: queued count + hint; no toggle (the queue is transient —
            it clears at the round boundary or turn end, so a collapse affordance
            outlives its content). Rows stay always-expanded for the same reason. */}
        <div class="flex items-center gap-2 px-3 py-1.5">
          <Icon
            name="clock"
            size={12}
            class="shrink-0"
            style={{ color: 'rgba(var(--primary-rgb),0.7)' }}
          />
          <span class="font-medium truncate" style={{ color: 'rgba(var(--text-base-rgb),0.7)' }}>
            {t('chat.queuedCount', { count: props.messages().length })}
          </span>
          <span class="truncate" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
            {t('chat.queuedForNextRound')}
          </span>
        </div>
        <div class="px-2 pb-2 space-y-1 max-h-[200px] overflow-y-auto scrollbar-thin">
          <For each={props.messages()}>
            {(m) => (
              <div
                class="flex items-center gap-2 rounded-md px-2 py-1 text-[11px] select-none"
                title={m.text}
                style={{
                  background: 'rgba(var(--text-base-rgb),0.03)',
                  'border-left': '2px solid rgba(var(--primary-rgb),0.45)',
                }}
              >
                <span class="truncate" style={{ color: 'rgba(var(--text-base-rgb),0.75)' }}>
                  {m.text.length > ROW_TEXT_LIMIT ? m.text.slice(0, ROW_TEXT_LIMIT) + '…' : m.text}
                </span>
                <button
                  type="button"
                  class="flex items-center bg-none border-none text-[rgba(var(--text-base-rgb),0.5)] cursor-pointer leading-none p-1 transition-colors duration-200 hover:text-[var(--color-danger)]"
                  onClick={() => props.onRemove(m.id)}
                  title={t('chat.queuedRemove')}
                >
                  <Icon name="x" size={12} />
                </button>
              </div>
            )}
          </For>
        </div>
      </div>
    </Show>
  );
};

export default QueuedMessageChips;
