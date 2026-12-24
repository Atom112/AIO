/**
 * Shared harness tool presentation helpers: the brand-logo chip (custom tools
 * fall back to an initials chip) and the availability state label/dot shared
 * by the tool selector, the workspace sidebar and the settings page.
 */
import { Component, Show } from 'solid-js';
import { t } from '../../../core/i18n';
import { getHarnessLogo } from '../utils/harnessLogos';

export const stateLabel = (state: string) =>
  state === 'ready'
    ? t('harness.tool.ready')
    : state === 'installable'
      ? t('harness.tool.installable')
      : t('harness.tool.missing');

/** Brand logo; custom tools fall back to an initials chip. */
export const ToolLogo: Component<{ tool: { id: string; name: string }; size: number }> = (p) => {
  const logo = () => getHarnessLogo(p.tool.id);
  return (
    <Show
      when={logo()}
      fallback={
        <span
          class="flex items-center justify-center rounded-[5px] bg-[rgba(var(--overlay-rgb),0.08)] text-[rgba(var(--text-base-rgb),0.7)] font-semibold shrink-0"
          style={{
            width: `${Math.round(p.size * 0.85)}px`,
            height: `${Math.round(p.size * 0.85)}px`,
            'font-size': `${Math.round(p.size * 0.42)}px`,
          }}
          title={p.tool.name}
        >
          {p.tool.name.slice(0, 2).toUpperCase()}
        </span>
      }
    >
      <img
        src={logo()!}
        alt={p.tool.name}
        class="shrink-0 object-contain"
        style={{ width: `${p.size}px`, height: `${p.size}px` }}
      />
    </Show>
  );
};
