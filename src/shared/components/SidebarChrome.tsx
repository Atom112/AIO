/**
 * Shared sidebar chrome for the workbench shell: the 40px brand header with
 * the mode-switch card and the bottom settings entry. ProjectSidebar
 * (chat), HarnessSidebar and AppsSidebar all render these so the three pages
 * share one sidebar skeleton; collapsed rails reuse WorkbenchModeMenu.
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

/** Card geometry: the rail uses a tighter pad so 32px rows stay square in the 36px card. */
const CARD_PAD_PX = 4;
const RAIL_CARD_PAD_PX = 2;
const ROW_HEIGHT_PX = 32;
const ROW_GAP_PX = 2;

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
  iconOnly?: boolean;
  onSelect: (mode: WorkbenchSection) => void;
}> = (props) => (
  <button
    type="button"
    role="option"
    aria-selected={props.selected}
    tabIndex={props.tabIndex}
    class={`h-8 w-full flex items-center rounded-lg cursor-pointer transition-colors duration-150 ${
      props.iconOnly ? 'justify-center px-0' : 'gap-1 px-1 text-left'
    } ${
      props.selected
        ? 'bg-[rgba(var(--primary-rgb),0.16)] text-[rgb(var(--text-base-rgb))] hover:bg-[rgba(var(--primary-rgb),0.22)]'
        : 'bg-transparent text-[rgba(var(--text-base-rgb),0.75)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]'
    }`}
    title={t(MODE_LABEL[props.mode])}
    onClick={() => props.onSelect(props.mode)}
  >
    <span
      class={`flex items-center justify-center shrink-0 ${
        props.selected ? 'text-[rgb(var(--primary-rgb))]' : 'text-[rgba(var(--text-base-rgb),0.6)]'
      }`}
    >
      {modeIcon(props.mode)}
    </span>
    <Show when={!props.iconOnly}>
      <span class="flex-1 min-w-0 truncate text-xs font-medium">{t(MODE_LABEL[props.mode])}</span>
      <span class="w-3 shrink-0 flex items-center justify-center">
        <Show when={props.selected}>
          <Icon name="check" size={12} class="text-pri" />
        </Show>
      </span>
    </Show>
  </button>
);

/**
 * Fixed-width, fixed-position mode switcher card used both in the expanded
 * header (brand logo + current section label + chevron; section icons appear
 * only in the option list) and below the logo in collapsed rails (icon + bottom
 * chevron, options as icon-only rows). Opening expands the same card downward
 * in place with all modes in fixed order.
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

  const padPx = () => (props.inRail ? RAIL_CARD_PAD_PX : CARD_PAD_PX);
  const closedHeightPx = () => ROW_HEIGHT_PX + 2 * padPx();
  const openHeightPx = () =>
    MODE_ORDER.length * ROW_HEIGHT_PX + (MODE_ORDER.length - 1) * ROW_GAP_PX + 2 * padPx();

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
      classList={{
        '[app-region:no-drag]': !props.inRail,
        'w-9': props.inRail,
      }}
      style={{
        height: `${closedHeightPx()}px`,
        // Align the expanded brand mark with the collapsed rail logo: panel
        // roots expose their current horizontal padding, so undo any extra
        // inset beyond the 6px logo offset.
        'margin-left': props.inRail ? undefined : 'calc(6px - var(--sidebar-brand-pad-left, 6px))',
        // Keep the expanded mark locked to the collapsed logo position while the
        // panel padding eases during collapse/expand (same curve as the panel).
        transition: props.inRail ? undefined : 'margin-left 0.3s cubic-bezier(0.4, 0, 0.2, 1)',
      }}
    >
      {/* Invisible flow sizer mirroring the trigger for every label and the
          widest option row (including card/button insets), so the pill keeps
          one fixed width sized for the 36px brand mark and opening never
          stretches it. */}
      <Show when={!props.inRail}>
        <div class="invisible grid w-max h-9 overflow-hidden" aria-hidden="true">
          <For each={MODE_ORDER}>
            {(mode) => (
              <div class="flex h-9 items-center gap-1 pl-0 pr-1 text-xs font-medium whitespace-nowrap">
                <img
                  src="/icons/app-logo/logo.svg"
                  alt=""
                  class="w-9 h-9 shrink-0 object-contain"
                />
                <span>{t(MODE_LABEL[mode])}</span>
                <span class="w-3 shrink-0" />
              </div>
            )}
          </For>
          <For each={MODE_ORDER}>
            {(mode) => (
              <div class="flex h-8 items-center gap-1 px-2 text-xs font-medium whitespace-nowrap">
                <span class="flex items-center justify-center shrink-0">{modeIcon(mode)}</span>
                <span>{t(MODE_LABEL[mode])}</span>
                <span class="w-3 shrink-0" />
              </div>
            )}
          </For>
        </div>
      </Show>

      <div
        class="absolute top-0 rounded-xl overflow-hidden will-change-[height]"
        classList={{
          'left-0': props.inRail,
          'right-0': !props.inRail,
          'z-20 bg-transparent hover:bg-[var(--hover-bg)] cursor-pointer': !open(),
          'z-40 bg-[rgb(var(--surface-bg))] shadow-[var(--shadow-acrylic)]': open(),
        }}
        style={{
          height: open() ? `${openHeightPx()}px` : `${closedHeightPx()}px`,
          width: props.inRail || !open() ? '100%' : 'max-content',
          'min-width': '100%',
          padding: `${padPx()}px`,
          transition:
            'height 300ms cubic-bezier(0.16, 1, 0.3, 1), box-shadow 300ms cubic-bezier(0.16, 1, 0.3, 1), background-color 200ms ease-out',
        }}
      >
        <button
          ref={triggerRef}
          id={triggerId}
          type="button"
          tabIndex={open() ? -1 : 0}
          class="absolute flex items-center rounded-lg border-0 bg-transparent cursor-pointer transition-all duration-150"
          classList={{
            'h-8 justify-center': props.inRail,
            'h-9 gap-1 text-left': !props.inRail,
            'opacity-0 pointer-events-none': open(),
            // Rail variant: no explicit pointer-events — the panel layer owns
            // hit-testing (expanded panel pe:none must hide this ghost button;
            // forcing auto here made the invisible rail icon swallow clicks
            // that overlap expanded content at the same coordinates).
            'opacity-100': props.inRail && !open(),
            'opacity-100 pointer-events-auto': !props.inRail && !open(),
          }}
          style={{
            // Expanded: 36px logo sits at x=card left, y=card top + 2 so its
            // absolute box matches SidebarBrandLogo in the collapsed rail.
            top: props.inRail ? `${padPx()}px` : '2px',
            left: props.inRail ? `${padPx()}px` : '0px',
            right: `${padPx()}px`,
          }}
          onClick={() => setOpen(!open())}
          aria-haspopup="listbox"
          aria-expanded={open()}
          aria-controls={listId}
          title={currentLabel()}
        >
          <Show
            when={props.inRail}
            fallback={
              <img
                src="/icons/app-logo/logo.svg"
                alt=""
                class="w-9 h-9 shrink-0 object-contain select-none pointer-events-none"
              />
            }
          >
            <span class="flex items-center justify-center shrink-0 text-[rgba(var(--text-base-rgb),0.7)]">
              {modeIcon(props.section)}
            </span>
          </Show>
          <Show when={!props.inRail}>
            <span class="flex-1 min-w-0 truncate text-xs font-medium text-[rgb(var(--text-base-rgb))]">
              {currentLabel()}
            </span>
            <Icon name="chevron-down" size={12} class="shrink-0 opacity-60" />
          </Show>
        </button>

        <div
          id={listId}
          class="relative z-[1] flex flex-col gap-[2px] transition-opacity duration-200"
          classList={{
            // Branches must stay mutually exclusive: Tailwind's opacity-100
            // outranks opacity-0 in the stylesheet, so a combined class list
            // shows the closed menu (that ghost row was overlapping the pill).
            'opacity-0 pointer-events-none': !open(),
            // Rail variant: no explicit pointer-events — the panel layer owns
            // hit-testing (an expanded panel's rail layer is pe:none — a forced
            // auto here would render a clickable invisible menu).
            'opacity-100': props.inRail && open(),
            'opacity-100 pointer-events-auto': !props.inRail && open(),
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
                iconOnly={props.inRail}
                onSelect={selectMode}
              />
            )}
          </For>
        </div>
      </div>

      {/* Rail chevron lives outside the trigger card so the current icon stays
          centered in the same grid slot as the expanded option rows. */}
      <Show when={props.inRail}>
        <span
          aria-hidden="true"
          class="absolute left-0 right-0 flex justify-center pointer-events-none text-[rgba(var(--text-base-rgb),0.55)]"
          style={{ top: `${closedHeightPx() + 1}px` }}
        >
          <Icon name="chevron-down" size={10} />
        </span>
      </Show>
    </div>
  );
};

/**
 * Brand logo used by the collapsed rail: rendered once at a fixed offset inside
 * the sidebar panel root so it stays put while the panel is collapsed. The
 * expanded header embeds the same asset inside the merged mode-switch pill.
 * `topPx` lets a sidebar whose horizontal inset differs from the default match
 * its visual top and left margins.
 */
export const SidebarBrandLogo: Component<{ topPx?: number }> = (props) => (
  <img
    src="/icons/app-logo/logo.svg"
    alt="AIO"
    class="absolute left-[6px] w-9 h-9 object-contain block select-none pointer-events-none z-20 [app-region:no-drag]"
    style={{ top: `${props.topPx ?? 24}px` }}
  />
);

/**
 * Brand header: one left-aligned pill merging the app logo with the mode
 * switcher (logo + current section label + chevron opens the section list),
 * plus optional right-aligned action buttons. Mirrors the tab strip's 40px/34px
 * row so icons and tab labels share one horizontal centre line.
 */
export const SidebarBrandHeader: Component<{ section: WorkbenchSection; actions?: JSX.Element }> = (
  props,
) => (
  <div class="h-10 shrink-0 flex items-end mb-2 [app-region:drag]">
    <div class="h-9 w-full flex items-center gap-1">
      <WorkbenchModeMenu section={props.section} />
      <div class="flex-1 h-full [app-region:drag]" />
      <Show when={props.actions}>
        <div class="shrink-0 flex items-center gap-1 [app-region:no-drag]">{props.actions}</div>
      </Show>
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
