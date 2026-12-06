/**
 * Single-row model display (LobeHub v2 style, acrylic theme)
 * Data source: catalog `ModelMeta` (displayName, releaseDate, contextWindow, capabilities, pricing, status)
 * Enabled state: passed in by the caller via the `enabled` prop
 */
import { Component, Show } from 'solid-js';
import type { ModelMeta } from '@aio/models-data';
import { formatContextWindow, formatReleaseDate } from '../../core/utils/models';
import Icon from './Icon';
import Switch from './Switch';
import { t } from '../../core/i18n';

const ModelRow: Component<{
  meta: ModelMeta;
  enabled: boolean;
  onToggle: () => void;
  /** Hide pricing (shown by default on detail pages; list/orphan rows may hide it) */
  showPricing?: boolean;
}> = (props) => {
  const m = () => props.meta;
  const caps = () => m().capabilities ?? {};
  return (
    <div class="transition-all duration-200 hover:bg-pri-5 hover:border-pri relative bg-[rgba(var(--overlay-rgb),0.025)] border border-[rgba(var(--border-rgb),0.05)] rounded-[10px] transition-all duration-[250ms] hover:bg-pri-5 hover:border-pri hover:translate-x-0.5  active:translate-x-0.5 active:scale-[0.995] flex items-center gap-3 px-3 py-2.5">
      <div class="grow min-w-0">
        <div class="text-sm text-[rgb(var(--text-base-rgb))] truncate font-medium">
          {m().displayName || m().id}
        </div>
        <div class="flex items-center gap-1.5 text-[10px] text-[rgba(var(--text-base-rgb),0.65)] font-mono mt-1 flex-wrap">
          <Show when={m().releaseDate}>
            <span>{t('model.released', { date: formatReleaseDate(m().releaseDate) })}</span>
          </Show>
          <Show when={m().contextWindow > 0}>
            <span class="inline-flex items-center gap-0.5">
              <Icon name="bolt" size={10} /> {formatContextWindow(m().contextWindow)}
            </span>
          </Show>
          <Show when={caps().vision}>
            <span
              title={t('model.capability.vision')}
              class="opacity-70 hover:opacity-100 transition-opacity inline-flex"
            >
              <Icon name="eye" size={12} />
            </span>
          </Show>
          <Show when={caps().tools}>
            <span
              title={t('model.capability.tools')}
              class="opacity-70 hover:opacity-100 transition-opacity inline-flex"
            >
              <Icon name="wrench" size={12} />
            </span>
          </Show>
          <Show when={caps().reasoning}>
            <span
              title={t('model.capability.reasoning')}
              class="opacity-70 hover:opacity-100 transition-opacity inline-flex"
            >
              <Icon name="brain" size={12} />
            </span>
          </Show>
          <Show when={caps().streaming}>
            <span
              title={t('model.capability.streaming')}
              class="opacity-70 hover:opacity-100 transition-opacity inline-flex"
            >
              <Icon name="bolt" size={12} />
            </span>
          </Show>
          <Show when={caps().json_mode}>
            <span
              title={t('model.capability.json')}
              class="opacity-70 hover:opacity-100 transition-opacity inline-flex"
            >
              <Icon name="code" size={12} />
            </span>
          </Show>
          <Show when={m().status && m().status !== 'active'}>
            <span
              class="chip rounded p-0.5"
              classList={{
                'chip-warn': m().status === 'deprecated',
                chip: m().status === 'experimental' || m().status === 'alpha',
              }}
              style={(() => {
                if (m().status === 'preview' || m().status === 'beta')
                  return {
                    background: 'rgba(var(--primary-rgb), 0.15)',
                    color: 'rgba(var(--primary-rgb), 1)',
                    border: '1px solid rgba(var(--primary-rgb), 0.25)',
                    borderRadius: '4px',
                  };
                if (m().status === 'experimental' || m().status === 'alpha')
                  return {
                    background: 'rgba(var(--color-experimental-rgb), 0.15)',
                    color: 'var(--color-experimental)',
                    border: '1px solid rgba(var(--color-experimental-rgb), 0.25)',
                    borderRadius: '4px',
                  };
                return undefined;
              })()}
            >
              {m().status}
            </span>
          </Show>
        </div>
        <Show when={props.showPricing !== false && m().pricing}>
          <div class="text-[10px] text-[rgba(var(--text-base-rgb),0.65)] mt-1.5 font-mono">
            <span class="text-[rgba(var(--text-base-rgb),0.65)]">{t('model.price.input')}</span> $
            {m().pricing!.input}/M
            <span class="text-[rgba(var(--text-base-rgb),0.5)] mx-1.5">·</span>
            <span class="text-[rgba(var(--text-base-rgb),0.65)]">{t('model.price.output')}</span> $
            {m().pricing!.output}/M
            <Show when={m().pricing!.cacheRead != null}>
              <span class="text-[rgba(var(--text-base-rgb),0.5)] mx-1.5">·</span>
              <span class="text-[rgba(var(--text-base-rgb),0.65)]">
                {t('model.price.cacheRead')}
              </span>{' '}
              ${m().pricing!.cacheRead}/M
            </Show>
          </div>
        </Show>
      </div>
      {/* The glow switch is the shared component (was a hand-copied inline variant; settings boilerplate convergence) */}
      <Switch
        variant="glow"
        checked={props.enabled}
        onChange={() => props.onToggle()}
        stopPropagation
        label={props.enabled ? t('common.disable') : t('common.enable')}
      />
    </div>
  );
};

export default ModelRow;
