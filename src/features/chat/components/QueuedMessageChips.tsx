/**
 * Queued user-message chips (omp-style steering).
 *
 * Messages the user sent while a turn was running: each waits in the backend queue
 * for injection before the next LLM call (round boundary). Mirrors PendingFileChips:
 * one chip per queued message (clock icon + text + remove button). Removal is
 * UI-level only — a message that already crossed the round boundary may still be
 * injected (v1 accepts the race; the transcript bubble stays either way).
 */
import { For, type Component } from 'solid-js';
import type { QueuedUserMessage } from '../../../core/store/stream';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

export interface QueuedMessageChipsProps {
  messages: () => QueuedUserMessage[];
  onRemove: (id: string) => void;
}

/** Chip text truncation length (full text stays in the title tooltip). */
const CHIP_TEXT_LIMIT = 40;

const QueuedMessageChips: Component<QueuedMessageChipsProps> = (props) => {
  return (
    <div class="flex flex-wrap gap-[3px] bg-transparent pt-[3px] relative z-0">
      <For each={props.messages()}>
        {(m) => (
          <div
            class="flex items-center rounded-[16px] text-[12px] px-[10px] py-1 transition-all duration-200"
            title={t('chat.queuedForNextRound')}
            style={{
              background: 'rgba(var(--primary-rgb),0.08)',
              border: '1px solid rgba(var(--primary-rgb),0.12)',
              color: 'rgba(var(--primary-rgb),0.6)',
            }}
          >
            <span class="mr-1 inline-flex" title={m.text}>
              <Icon name="clock" size={12} class="opacity-60" />
            </span>
            {m.text.length > CHIP_TEXT_LIMIT ? m.text.slice(0, CHIP_TEXT_LIMIT) + '…' : m.text}
            <button
              class="flex items-center bg-none border-none text-[rgba(var(--text-base-rgb),0.6)] cursor-pointer text-lg leading-none ml-2 transition-colors duration-200 hover:text-[var(--color-danger)]"
              onClick={() => props.onRemove(m.id)}
            >
              <Icon name="x" size={12} />
            </button>
          </div>
        )}
      </For>
    </div>
  );
};

export default QueuedMessageChips;
