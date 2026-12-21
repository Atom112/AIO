/**
 * Shared sidebar chrome for the workbench shell: the 40px brand header with
 * the mode-switch dropdown and the bottom settings entry. ProjectSidebar
 * (chat), HarnessSidebar and AppsSidebar all render these so the three pages
 * share one sidebar skeleton; collapsed rails reuse WorkbenchModeMenu.
 */
import { Component, type JSX } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from './Icon';
import Dropdown, { type DropdownOption } from './Dropdown';
import { sidebarRow } from './buttonStyles';
import { t } from '../../core/i18n';

export type WorkbenchSection = 'chat' | 'harness' | 'apps';

/** Menu order matches how the three modes are presented in the UI. */
const MODE_ORDER: WorkbenchSection[] = ['chat', 'harness', 'apps'];

const NAV_TITLE = {
  chat: 'nav.chat',
  harness: 'nav.harness',
  apps: 'nav.apps',
} as const;

const NAV_PATH: Record<WorkbenchSection, string> = {
  chat: '/chat',
  harness: '/harness',
  apps: '/apps',
};

/** Fresh icon element per render (shared JSX nodes would be moved between mounts). */
function modeIcon(id: WorkbenchSection): JSX.Element {
  if (id === 'chat') return <Icon name="chat" class="w-5 h-5" />;
  if (id === 'apps') return <Icon src="/icons/app-logo/app-grid.svg" class="w-5 h-5" />;
  return <Icon src="/icons/app-logo/terminal.svg" class="w-5 h-5" />;
}

/** Expanded-header trigger: ghost-like 32px icon button matching the old nav buttons. */
const HEADER_TRIGGER =
  'w-8 h-8 rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] [app-region:no-drag]';

/**
 * Mode-switch dropdown shared by the brand header and collapsed rails: the
 * trigger shows only the current mode icon, while the menu lists all three
 * modes with their icons/labels and marks the active one.
 */
export const WorkbenchModeMenu: Component<{
  section: WorkbenchSection;
  triggerClass?: string;
  menuUp?: boolean;
}> = (props) => {
  const navigate = useNavigate();
  const options = (): DropdownOption<WorkbenchSection>[] =>
    MODE_ORDER.map((id) => ({
      value: id,
      label: t(NAV_TITLE[id]),
      ...(id === 'chat'
        ? { icon: 'chat' as const }
        : {
            iconSrc:
              id === 'apps' ? '/icons/app-logo/app-grid.svg' : '/icons/app-logo/terminal.svg',
          }),
    }));

  return (
    <Dropdown
      variant="icon"
      class="shrink-0"
      value={props.section}
      onChange={(mode) => {
        if (mode !== props.section) navigate(NAV_PATH[mode]);
      }}
      options={options()}
      trigger={(current) => modeIcon(current?.value ?? props.section)}
      triggerClass={props.triggerClass ?? HEADER_TRIGGER}
      triggerTitle={t(NAV_TITLE[props.section])}
      menuUp={props.menuUp}
    />
  );
};

/**
 * Brand header: logo on the left, mode-switch dropdown on the right.
 * Mirrors the tab strip's 40px/34px row so icons and tab labels share one
 * horizontal centre line.
 */
export const SidebarBrandHeader: Component<{ section: WorkbenchSection }> = (props) => (
  <div class="h-10 shrink-0 flex items-end mb-2 [app-region:drag]">
    <div class="h-9 w-full flex items-center gap-1">
      <img
        src="/icons/app-logo/logo.svg"
        alt="AIO"
        class="w-9 h-9 ml-1 object-contain block [app-region:no-drag]"
      />
      <div class="flex-1 h-full [app-region:drag]" />
      <WorkbenchModeMenu section={props.section} />
    </div>
  </div>
);

/** Bottom-left settings entry (divider + sidebar row with the gear icon). */
export const SidebarSettingsRow: Component<{ onOpen: () => void }> = (props) => (
  <div class="shrink-0 mt-1 pt-2 border-t" style={{ 'border-color': 'var(--border-dim)' }}>
    <div class={sidebarRow + ' my-0.5'} onClick={() => props.onOpen()}>
      <Icon src="/icons/app-logo/settings-gear.svg" class="w-4 h-4 shrink-0" />
      <span class="flex-1 min-w-0 truncate">{t('nav.settings')}</span>
    </div>
  </div>
);
