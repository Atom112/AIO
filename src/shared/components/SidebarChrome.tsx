/**
 * Shared sidebar chrome for the workbench shell: the 40px brand header with
 * the mode-switch card and the bottom settings entry. ProjectSidebar (chat),
 * HarnessSidebar and AppsSidebar all render these so the three pages share
 * one sidebar skeleton; collapsed rails reuse WorkbenchModeMenu.
 */
import {
  Component,
  For,
  Show,
  createSignal,
  createUniqueId,
  onCleanup,
  onMount,
  type JSX,
} from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from './Icon';
import { sidebarRow } from './buttonStyles';
import { t } from '../../core/i18n';

export type WorkbenchSection = 'chat' | 'harness' | 'apps';

/** Fixed list order: mode switching never reorders the menu. */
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

/** Card geometry shared by the closed trigger and the expanded menu track. */
const CARD_PAD_PX = 3;
const ROW_HEIGHT_PX = 32;
const ROW_GAP_PX = 2;
const CARD_BORDER_PX = 1;
const CLOSED_HEIGHT_PX = ROW_HEIGHT_PX + 2 * (CARD_PAD_PX + CARD_BORDER_PX);
const OPEN_HEIGHT_PX =
  MODE_ORDER.length * ROW_HEIGHT_PX +
  (MODE_ORDER.length - 1) * ROW_GAP_PX +
  2 * (CARD_PAD_PX + CARD_BORDER_PX);

/** Fresh icon element per render (shared JSX nodes would be moved between mounts). */
function modeIcon(id: WorkbenchSection): JSX.Element {
  if (id === 'chat') return <Icon name="chat" class="w-4 h-4" />;
  if (id === 'apps') return <Icon src="/icons/app-logo/app-grid.svg" class="w-4 h-4" />;
  return <Icon src="/icons/app-logo/terminal.svg" class="w-4 h-4" />;
}

/** One row of the mode list; the active row stays highlighted in its fixed slot. */
const ModeOptionRow: Component<{
  mode: WorkbenchSection;
  selected: boolean;
  tabIndex: number;
  onSelect: (mode: WorkbenchSection) => void;
}> = (props) => (
  <button
    type="button"
    role="option"
    aria-selected={props.selected}
    tabIndex={props.tabIndex}
    class={`h-8 w-full flex items-center gap-2 px-1.5 rounded-lg border cursor-pointer text-left transition-colors duration-150 ${
      props.selected
        ? 'bg-[rgba(var(--primary-rgb),0.16)] border-[rgba(var(--primary-rgb),0.38)] text-[rgb(var(--text-base-rgb))] hover:bg-[rgba(var(--primary-rgb),0.22)]'
        : 'bg-transparent border-transparent text-[rgba(var(--text-base-rgb),0.75)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]'
    }`}
    title={t(MODE_LABEL[props.mode])}
    onClick={() => props.onSelect(props.mode)}
  >
    <span
      class={`w-6 h-6 rounded-md flex items-center justify-center shrink-0 border ${
        props.selected
          ? 'bg-[rgba(var(--primary-rgb),0.2)] border-[rgba(var(--primary-rgb),0.35)] text-[rgb(var(--primary-rgb))]'
          : 'bg-[rgba(var(--text-base-rgb),0.06)] border-[rgba(var(--text-base-rgb),0.08)] text-[rgba(var(--text-base-rgb),0.7)]'
      }`}
    >
      {modeIcon(props.mode)}
    </span>
    <span class="flex-1 min-w-0 truncate text-xs font-medium">{t(MODE_LABEL[props.mode])}</span>
    <span class="w-3 shrink-0 flex items-center justify-center">
      <Show when={props.selected}>
        <Icon name="check" size={12} class="text-pri" />
      </Show>
    </span>
  </button>
);

/**
 * Fixed-width, fixed-position mode switcher: the closed card shows the current
 * mode row; opening expands the same card downward in place and reveals all
 * modes in fixed order, with the current one kept highlighted in its slot.
 */
export const WorkbenchModeMenu: Component<{
  section: WorkbenchSection;
  inRail?: boolean;
}> = (props) => {
  const navigate = useNavigate();
  const [open, setOpen] = createSignal(false);
  const listId = createUniqueId();
  const triggerId = createUniqueId();
  let rootRef: HTMLDivElement | undefined;
  let triggerRef: HTMLButtonElement | undefined;

  const currentLabel = () => t(MODE_LABEL[props.section]);

  const selectMode = (mode: WorkbenchSection) => {
    setOpen(false);
    if (mode !== props.section) navigate(NAV_PATH[mode]);
    else triggerRef?.focus();
  };

  const onDocClick = (e: MouseEvent) => {
    if (!open()) return;
    if (rootRef?.contains(e.target as Node)) return;
    setOpen(false);
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (!open()) return;
    if (e.key === 'Escape') {
      setOpen(false);
      e.preventDefault();
      triggerRef?.focus();
    }
  };

  onMount(() => {
    document.addEventListener('click', onDocClick);
    document.addEventListener('keydown', onKeyDown);
  });
  onCleanup(() => {
    document.removeEventListener('click', onDocClick);
    document.removeEventListener('keydown', onKeyDown);
  });

  return (
    <div
      ref={rootRef}
      class="relative shrink-0"
      classList={{ 'w-2/3 h-10 [app-region:no-drag]': !props.inRail }}
    >
      <Show
        when={props.inRail}
        fallback={
          <div
            class="absolute top-0 left-0 w-full rounded-xl border bg-[rgb(var(--surface-bg))] overflow-hidden will-change-[height]"
            classList={{
              'z-20 border-[var(--border-dim)]': !open(),
              'z-40 border-[rgba(var(--text-base-rgb),0.16)] shadow-[var(--shadow-acrylic)]':
                open(),
            }}
            style={{
              height: open() ? `${OPEN_HEIGHT_PX}px` : `${CLOSED_HEIGHT_PX}px`,
              padding: `${CARD_PAD_PX}px`,
              transition:
                'height 300ms cubic-bezier(0.16, 1, 0.3, 1), border-color 200ms ease-out, box-shadow 300ms cubic-bezier(0.16, 1, 0.3, 1)',
            }}
          >
            <button
              ref={triggerRef}
              id={triggerId}
              type="button"
              tabIndex={open() ? -1 : 0}
              class="absolute top-[3px] left-[3px] right-[3px] h-8 flex items-center gap-2 px-1.5 rounded-lg border-0 bg-transparent cursor-pointer text-left transition-all duration-150 hover:bg-[var(--hover-bg)]"
              classList={{
                'opacity-0 pointer-events-none': open(),
                'opacity-100 pointer-events-auto': !open(),
              }}
              onClick={() => setOpen(!open())}
              aria-haspopup="listbox"
              aria-expanded={open()}
              aria-controls={listId}
              title={currentLabel()}
            >
              <span class="w-6 h-6 rounded-md flex items-center justify-center shrink-0 border bg-[rgba(var(--text-base-rgb),0.06)] border-[rgba(var(--text-base-rgb),0.08)] text-[rgba(var(--text-base-rgb),0.7)]">
                {modeIcon(props.section)}
              </span>
              <span class="flex-1 min-w-0 truncate text-xs font-medium text-[rgb(var(--text-base-rgb))]">
                {currentLabel()}
              </span>
              <Icon name="chevron-down" size={12} class="shrink-0 opacity-60" />
            </button>

            <div
              id={listId}
              class="relative z-[1] flex flex-col gap-[2px] transition-opacity duration-200"
              classList={{
                'opacity-0 pointer-events-none': !open(),
                'opacity-100 pointer-events-auto': open(),
              }}
              role="listbox"
              aria-labelledby={triggerId}
            >
              <For each={MODE_ORDER}>
                {(mode) => (
                  <ModeOptionRow
                    mode={mode}
                    selected={mode === props.section}
                    tabIndex={open() ? 0 : -1}
                    onSelect={selectMode}
                  />
                )}
              </For>
            </div>
          </div>
        }
      >
        <button
          ref={triggerRef}
          id={triggerId}
          type="button"
          class="flex items-center justify-center w-8 h-8 gap-px rounded-lg border-0 bg-transparent cursor-pointer text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] transition-colors duration-150"
          onClick={() => setOpen(!open())}
          aria-haspopup="listbox"
          aria-expanded={open()}
          aria-controls={listId}
          title={currentLabel()}
        >
          {modeIcon(props.section)}
          <Icon name="chevron-down" size={10} class="shrink-0 opacity-70" />
        </button>

        <div
          id={listId}
          class="absolute bottom-full left-0 mb-1.5 w-[176px] p-[3px] rounded-xl border border-[rgba(var(--text-base-rgb),0.16)] bg-[rgb(var(--surface-bg))] shadow-[var(--shadow-acrylic)] z-50 origin-bottom transition-all duration-200"
          classList={{
            'invisible opacity-0 scale-95 translate-y-1 pointer-events-none': !open(),
            'visible opacity-100 scale-100 translate-y-0 pointer-events-auto': open(),
          }}
          role="listbox"
          aria-labelledby={triggerId}
        >
          <div class="flex flex-col gap-[2px]">
            <For each={MODE_ORDER}>
              {(mode) => (
                <ModeOptionRow
                  mode={mode}
                  selected={mode === props.section}
                  tabIndex={open() ? 0 : -1}
                  onSelect={selectMode}
                />
              )}
            </For>
          </div>
        </div>
      </Show>
    </div>
  );
};

/**
 * Brand header: logo on the left, fixed-width mode-switch card on the right.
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
