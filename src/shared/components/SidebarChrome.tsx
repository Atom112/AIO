/**
 * Shared sidebar chrome for the workbench shell: the 40px brand header with
 * page-navigation buttons and the bottom settings entry. ProjectSidebar (chat),
 * HarnessSidebar and AppsSidebar all render these so the three pages share one
 * sidebar skeleton.
 */
import { Component, For, type JSX } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from './Icon';
import { sidebarRow } from './buttonStyles';
import { t } from '../../core/i18n';

export type WorkbenchSection = 'chat' | 'harness' | 'apps';

/** Navigation entries rendered in the header, in fixed order per section. */
const NAV_ORDER: Record<WorkbenchSection, Array<'chat' | 'apps' | 'harness'>> = {
  chat: ['apps', 'harness'],
  harness: ['chat', 'apps'],
  apps: ['chat', 'harness'],
};

const NAV_TITLE = {
  chat: 'nav.chat',
  apps: 'nav.apps',
  harness: 'nav.harness',
} as const;

const NAV_PATH: Record<'chat' | 'apps' | 'harness', string> = {
  chat: '/chat',
  apps: '/apps',
  harness: '/harness',
};

/** Fresh icon element per render (shared JSX nodes would be moved between mounts). */
function navIcon(id: 'chat' | 'apps' | 'harness'): JSX.Element {
  if (id === 'chat') return <Icon name="chat" class="w-5 h-5" />;
  if (id === 'apps') return <Icon src="/icons/app-logo/app-grid.svg" class="w-5 h-5" />;
  return <Icon src="/icons/app-logo/terminal.svg" class="w-5 h-5" />;
}

/**
 * Brand header: logo on the left, page-navigation buttons on the right.
 * Mirrors the tab strip's 40px/34px row so icons and tab labels share one
 * horizontal centre line.
 */
export const SidebarBrandHeader: Component<{ section: WorkbenchSection }> = (props) => {
  const navigate = useNavigate();
  return (
    <div class="h-10 shrink-0 flex items-end mb-2 [app-region:drag]">
      <div class="h-9 w-full flex items-center gap-1">
        <img
          src="/icons/app-logo/logo.svg"
          alt="AIO"
          class="w-9 h-9 ml-1 object-contain block [app-region:no-drag]"
        />
        <div class="flex-1 h-full [app-region:drag]" />
        <For each={NAV_ORDER[props.section]}>
          {(id) => (
            <button
              type="button"
              class="flex items-center justify-center w-8 h-8 rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors [app-region:no-drag]"
              title={t(NAV_TITLE[id])}
              onClick={() => navigate(NAV_PATH[id])}
            >
              {navIcon(id)}
            </button>
          )}
        </For>
      </div>
    </div>
  );
};

/** Bottom-left settings entry (divider + sidebar row with the gear icon). */
export const SidebarSettingsRow: Component<{ onOpen: () => void }> = (props) => (
  <div class="shrink-0 mt-1 pt-2 border-t" style={{ 'border-color': 'var(--border-dim)' }}>
    <div class={sidebarRow + ' my-0.5'} onClick={() => props.onOpen()}>
      <Icon src="/icons/app-logo/settings-gear.svg" class="w-4 h-4 shrink-0" />
      <span class="flex-1 min-w-0 truncate">{t('nav.settings')}</span>
    </div>
  </div>
);
