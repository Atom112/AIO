/**
 * Shared sidebar chrome for the workbench shell: the 40px brand header with
 * the mode-switch dropdown and the bottom settings entry. ProjectSidebar
 * (chat), HarnessSidebar and AppsSidebar all render these so the three pages
 * share one sidebar skeleton; collapsed rails reuse WorkbenchModeMenu.
 */
import { Component, Show, type JSX } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from './Icon';
import Dropdown, { type DropdownOption } from './Dropdown';
import { sidebarRow } from './buttonStyles';
import { t } from '../../core/i18n';

export type WorkbenchSection = 'chat' | 'harness' | 'apps';

/** Menu order matches how the three modes are presented in the UI. */
const MODE_ORDER: WorkbenchSection[] = ['chat', 'harness', 'apps'];

const MODE_LABEL = {
  chat: 'nav.chat',
  harness: 'harness.sidebar.toolsSection',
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

/** Rail trigger sizing/colors: closed matches a rail button, open becomes a compact pill. */
function railTriggerClass(isOpen: boolean): string {
  if (!isOpen) {
    return 'w-8 h-8 p-0 rounded-lg border-0 bg-transparent text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))]';
  }
  return 'w-10 h-8 rounded-full border border-[rgba(var(--primary-rgb),0.3)] bg-[rgba(var(--primary-rgb),0.12)] text-[rgb(var(--primary-rgb))] shadow-[0_2px_8px_rgba(0,0,0,0.12)]';
}

/** Header trigger sizing/colors: closed is a bare icon; open expands into the selected pill. */
function headerTriggerClass(isOpen: boolean): string {
  if (!isOpen) {
    return 'w-8 h-8 p-0 rounded-md border-0 bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] [app-region:no-drag]';
  }
  return 'h-8 rounded-full px-2.5 border border-[rgba(var(--primary-rgb),0.3)] bg-[rgba(var(--primary-rgb),0.12)] text-[rgb(var(--primary-rgb))] shadow-[0_2px_8px_rgba(0,0,0,0.12)] [app-region:no-drag]';
}

/**
 * Mode-switch dropdown shared by the brand header and collapsed rails. While
 * open the trigger itself morphs into the selected item (a capsule), and the
 * menu below/above it lists only the other modes.
 */
export const WorkbenchModeMenu: Component<{
  section: WorkbenchSection;
  inRail?: boolean;
}> = (props) => {
  const navigate = useNavigate();
  const options = (): DropdownOption<WorkbenchSection>[] =>
    MODE_ORDER.map((id) => ({
      value: id,
      label: t(MODE_LABEL[id]),
      ...(id === 'chat'
        ? { icon: 'chat' as const }
        : {
            iconSrc:
              id === 'apps' ? '/icons/app-logo/app-grid.svg' : '/icons/app-logo/terminal.svg',
          }),
    }));

  return (
    <Dropdown
      variant="capsule"
      class="shrink-0"
      value={props.section}
      onChange={(mode) => {
        if (mode !== props.section) navigate(NAV_PATH[mode]);
      }}
      options={options()}
      trigger={(current, isOpen) => (
        <span class="flex items-center">
          {modeIcon(current?.value ?? props.section)}
          <Show when={!props.inRail}>
            <span
              class="inline-block overflow-hidden whitespace-nowrap text-xs transition-all duration-200"
              classList={{
                'max-w-0 opacity-0': !isOpen(),
                'max-w-[8rem] opacity-100 ml-1.5': isOpen(),
              }}
            >
              {current?.label}
            </span>
          </Show>
        </span>
      )}
      triggerClass={props.inRail ? railTriggerClass : headerTriggerClass}
      triggerTitle={t(MODE_LABEL[props.section])}
      align={props.inRail ? 'left' : 'right'}
      menuUp={props.inRail}
      hideSelected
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
