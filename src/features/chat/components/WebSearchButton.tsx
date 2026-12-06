/**
 * Web search toggle button
 *
 * Sits right of ReasoningButton in the input toolbar; clicking toggles the web_fetch / web_search tools.
 * When enabled, the built-in web tools can fetch fresh online info even in plain chat mode.
 */
import { Component, Show } from 'solid-js';
import { webSearchEnabled, persistWebSearch } from '../../../core/store/store';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

const WebSearchButton: Component = () => {
  const isActive = () => webSearchEnabled();

  const toggle = () => {
    persistWebSearch(!webSearchEnabled());
  };

  const color = () =>
    isActive() ? 'var(--accent-websearch-on)' : 'rgba(var(--text-base-rgb),0.5)';

  return (
    <button
      type="button"
      class="flex items-center gap-1.5 px-2.5 h-8 rounded-md border-none cursor-pointer transition-all duration-200 select-none bg-transparent text-xs font-medium hover:bg-[var(--hover-bg)] hover:text-[var(--color-pri)]/60"
      title={isActive() ? t('chat.webSearchOff') : t('chat.webSearchOn')}
      onClick={toggle}
      style={{ color: color() }}
    >
      <span class="relative inline-flex items-center justify-center shrink-0 w-[15px] h-[15px]">
        <Icon name="globe" size={15} />
        <Show when={!isActive()}>
          <svg
            viewBox="0 0 24 24"
            class="absolute inset-0 w-full h-full pointer-events-none"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            aria-hidden="true"
          >
            <line x1="4" y1="20" x2="20" y2="4" />
          </svg>
        </Show>
      </span>
      <span class="leading-none">{t('chat.web')}</span>
    </button>
  );
};

export default WebSearchButton;
