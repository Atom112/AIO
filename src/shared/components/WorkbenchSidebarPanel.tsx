/**
 * Outer panel mechanics shared by the workbench sidebars (chat ProjectSidebar,
 * HarnessSidebar, AppsSidebar): curtain-reveal expanded layer, collapsed icon
 * rail, right-edge divider, 6px drag-resize strip and floating collapse pill.
 */
import { Component, Show, type JSX } from 'solid-js';
import Icon from './Icon';
import { SidebarBrandHeader, SidebarBrandLogo } from './SidebarChrome';

export interface WorkbenchSidebarPanelProps {
  width: number;
  isCollapsed: boolean;
  revealMinPx?: number;
  /** Narrowest settled expanded width as a percentage of the page width (fixed 230px floor at the current window size). */
  minWidthPct?: number;
  isResizing: boolean;
  onToggle: (e: MouseEvent) => void;
  onResize: (e: MouseEvent) => void;
  /** Tooltip of the floating pill when collapsed. */
  expandTitle: string;
  /** Tooltip of the floating pill when expanded. */
  collapseTitle: string;
  /** Expanded content (without the outer panel chrome). */
  expanded: JSX.Element;
  /** Collapsed rail content. */
  rail: JSX.Element;
  /**
   * Brand header section slug + actions. When provided, the header renders above
   * the padded content wrapper using the chat sidebar's exact padding geometry,
   * so header action buttons (gear etc.) sit at the identical absolute position
   * across the chat/harness/apps pages.
   */
  brandSection?: 'chat' | 'harness' | 'apps';
  brandActions?: JSX.Element;
}

/** Page container left inset (page root px-[6px]). */
const PAGE_SIDE_INSET_PX = 6;
/** Collapsed rail width: 54px leaves 12px on each side of the icons. */
const RAIL_WIDTH_PX = 54;
/**
 * Static inner padding that keeps the expanded workbench content's side/bottom
 * inset while the panel chrome animates its padding with chat-page parity. The
 * top stays 0 so the brand row aligns with the chat sidebar.
 */
const CONTENT_PAD_X_PX = 9;
const CONTENT_PAD_BOTTOM_PX = 11;

/** Flexible add-button pill style shared by the workbench sidebars' resize handle. */
const pillClass =
  'absolute z-[1001] w-[10px] h-12 rounded-[20px] backdrop-blur-md cursor-pointer flex items-center justify-center text-xs font-bold transition-all duration-200 opacity-0 group-hover:opacity-100 hover:scale-110';

export const WorkbenchSidebarPanel: Component<WorkbenchSidebarPanelProps> = (props) => {
  /** Narrowest settled expanded width (%): defaults to the legacy 15% when no live floor is supplied. */
  const minWidthPct = () => props.minWidthPct ?? 15;
  /** Expansion ratio 0-1: interpolates padding and fades content in by width. */
  const expandRatio = () => Math.min(Math.max(props.width / minWidthPct(), 0), 1);
  /**
   * Expanded-content opacity: meets the rail icons' fade-out curve end to end
   * (crossing at 4%-5%), so at any width at least one of the two content layers
   * stays visible with no empty transition frames.
   */
  const expandedOpacity = () => Math.min(Math.max((props.width - 4) / 1, 0), 1);
  /**
   * Curtain soft-transition mask: computes the right-edge fade zone from the
   * exact overflow amount so no raw clip line is exposed. Container width is
   * derived from revealMin: revealMin = minWidth - 38 (same as ChatPage).
   */
  const revealMask = () => {
    if (props.isCollapsed) return 'none';
    const revealMin = props.revealMinPx ?? 0;
    if (revealMin <= 0) return 'none';
    const base = (revealMin + 38) / (minWidthPct() / 100);
    const contentPx =
      (props.width / 100) * base - 2 * padX() - PAGE_SIDE_INSET_PX - 2 * CONTENT_PAD_X_PX;
    const overflowPx = revealMin - contentPx;
    if (overflowPx <= 0.5) return 'none';
    const fadePx = Math.min(overflowPx + 20, contentPx * 0.6);
    return `linear-gradient(to right, black calc(100% - ${fadePx}px), transparent 100%)`;
  };
  // Panel padding animates with the same endpoints as ProjectSidebar (chat). The
  // expanded workbench content keeps its larger inset inside the inner wrapper.
  const padY = () => (props.isCollapsed ? 6 : 6 - 2 * expandRatio());
  const padX = () => (props.isCollapsed ? 4 : 4 + 2 * expandRatio());
  const padTop = () => (props.isCollapsed ? 6 : 6 + expandRatio());

  return (
    <div
      class="relative flex flex-col flex-shrink-0 min-w-0 z-10 h-full"
      style={{
        // CSS-level minimum width: the panel physically cannot be narrower than the collapsed rail
        'min-width': `${RAIL_WIDTH_PX}px`,
        // Curtain-reveal layout width (child content lays out at this width; narrowing clips it)
        '--reveal-min': `${props.revealMinPx ?? 0}px`,
        width: props.isCollapsed ? `${RAIL_WIDTH_PX}px` : `${props.width}%`,
        // Right padding exceeds the left by PAGE_SIDE_INSET_PX to compensate the page container's left inset
        padding: `${padTop()}px ${padX() + PAGE_SIDE_INSET_PX}px ${padY()}px ${padX()}px`,
        '--sidebar-brand-pad-left': `${padX()}px`,
        transition: props.isResizing ? 'none' : 'all 0.3s cubic-bezier(0.4, 0, 0.2, 1)',
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <Show when={props.isCollapsed}>
        <SidebarBrandLogo topPx={11} />
      </Show>
      <div class="relative flex-1 min-h-0">
        {/* Expanded layer — curtain-style soft reveal: content keeps its full layout
            without reflow, clipped at the panel edge with a soft mask fade. */}
        <div
          class="absolute inset-0 overflow-hidden transition-opacity ease-out"
          style={{
            opacity: props.isCollapsed ? 0 : expandedOpacity(),
            'pointer-events': props.isCollapsed || expandedOpacity() < 0.5 ? 'none' : 'auto',
            'mask-image': revealMask(),
            transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
          }}
        >
          <div class="h-full w-full flex flex-col overflow-hidden">
            {/* Brand header sits above the padded content wrapper and uses the panel's own
                horizontal padding (identical to the chat sidebar), so header action buttons
                keep the same absolute position as on the chat page. */}
            <Show when={props.brandSection} keyed>
              {(section) => <SidebarBrandHeader section={section} actions={props.brandActions} />}
            </Show>
            <div
              class="flex-1 min-h-0 flex flex-col overflow-hidden"
              style={{
                padding: `0 ${CONTENT_PAD_X_PX}px ${CONTENT_PAD_BOTTOM_PX}px ${CONTENT_PAD_X_PX}px`,
                'min-width': `calc(var(--reveal-min, 0px) + ${2 * CONTENT_PAD_X_PX}px)`,
              }}
            >
              {props.expanded}
            </div>
          </div>
        </div>
      </div>

      {/* Collapsed layer (icon rail) — attached to the panel root with right inset
          PAGE_SIDE_INSET_PX so icons center in the window-edge-to-panel-edge band. */}
      <div
        class="absolute ease-out"
        style={{
          inset: `0 ${PAGE_SIDE_INSET_PX}px 0 0`,
          opacity: props.isCollapsed ? 1 : Math.min(Math.max((4 - props.width) / 1, 0), 1),
          'pointer-events': props.isCollapsed ? 'auto' : 'none',
          transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
        }}
      >
        {props.rail}
      </div>

      {/* Resize handle: 6px grab strip centered on the panel edge; when collapsed it
          can still be dragged outward to expand. */}
      <div
        class="absolute top-0 bottom-0 right-[-3px] w-[6px] flex items-center justify-center cursor-ew-resize z-[1000] group"
        onMouseDown={(e) => props.onResize(e as MouseEvent)}
      >
        <div
          class={pillClass}
          style={{
            background: 'rgba(var(--text-base-rgb),0.08)',
            color: 'rgba(var(--text-base-rgb),0.6)',
            'box-shadow': '0 2px 8px rgba(0,0,0,0.3)',
          }}
          title={props.isCollapsed ? props.expandTitle : props.collapseTitle}
          onClick={(e) => {
            e.stopPropagation();
            props.onToggle(e);
          }}
        >
          <Icon name={props.isCollapsed ? 'chevron-right' : 'chevron-left'} size={10} />
        </div>
      </div>
    </div>
  );
};

export default WorkbenchSidebarPanel;
