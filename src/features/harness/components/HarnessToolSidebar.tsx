/**
 * Harness tool sidebar — strict replica of the chat page's ProjectSidebar /
 * TopicSidebar mechanics and visual language, extended per user requests:
 * - Dual-layer layout (expanded curtain-reveal layer + collapsed icon rail);
 * - Drag-resize strip with the floating pill handle (always draggable; the
 *   pill click toggles collapse);
 * - CLI tool rows: chat project-card style with each tool's BRAND LOGO
 *   (lobehub icons; badge chips / hand-drawn marks for the rest; custom tools
 *   fall back to initials) + availability state dot;
 * - Each tool's workspace list folds/unfolds exactly like the chat page's
 *   child-topic branches: a hover-visible caret on the parent row toggles the
 *   fold (grid-rows 0fr↔1fr + opacity), fold state persists per tool, and a
 *   tool gaining a workspace auto-unfolds (chat's new-branch auto-expand
 *   parity). Workspace rows reuse the child-topic style with the elbow
 *   connector rail;
 * - The hover "+" on a tool row adds a workspace for THAT tool (selects it,
 *   then opens the modal).
 */
import { Component, createEffect, createSignal, For, Show } from 'solid-js';
import Icon from '../../../shared/components/Icon';
import {
  currentHarnessToolId,
  currentHarnessWorkspaceId,
  harnessTools,
  harnessWorkspaces,
  selectHarnessTool,
  selectHarnessWorkspace,
} from '../../../core/store/harness';
import { loadHarnessToolFoldState, saveHarnessToolFoldState } from '../../../core/store/layout';
import { t } from '../../../core/i18n';
import { getHarnessLogo } from '../utils/harnessLogos';
import {
  sidebarNewItem,
  sidebarRow,
  sidebarSectionLabel,
} from '../../../shared/components/buttonStyles';

interface HarnessToolSidebarProps {
  width: number;
  isCollapsed: boolean;
  revealMinPx?: number;
  onToggle: (e: MouseEvent) => void;
  onResize: (e: MouseEvent) => void;
  isResizing: boolean;
  onAddWorkspace: () => void;
  onRemoveWorkspace: (workspaceId: string) => void;
  onAddCustomAgent: () => void;
  onDeleteCustomAgent: (agentId: string, name: string) => void;
  /** Open the tool settings modal (auth/API key/docs). */
  onToolSettings: (toolId: string, toolName: string) => void;
  /** Open the workspace instruction-file editor. */
  onEditInstruction: (workspaceId: string) => void;
}

/** Page container left inset (page root px-[6px]) — compensates right padding. */
const PAGE_SIDE_INSET_PX = 6;
/** Collapsed rail width: matches the chat page's ProjectSidebar. */
const RAIL_WIDTH_PX = 54;

/** Availability dot color per tool state. */
const stateDot = (state: string) =>
  state === 'ready'
    ? 'rgba(74,222,128,0.9)'
    : state === 'installable'
      ? 'rgba(250,204,21,0.85)'
      : 'rgba(var(--text-base-rgb),0.25)';

const stateLabel = (state: string) =>
  state === 'ready'
    ? t('harness.tool.ready')
    : state === 'installable'
      ? t('harness.tool.installable')
      : t('harness.tool.missing');

/** Elbow-connector geometry for one workspace row (TopicSidebar child rows). */
function connectorFor(index: () => number, total: () => number) {
  const upExt = () => (index() === 0 ? 4 : 2);
  const stemOn = () => index() < total() - 1;
  const railH = () => 28 + upExt() + (stemOn() ? 2 : 0);
  const midY = () => upExt() + 14;
  const path = () =>
    stemOn()
      ? `M5 0 V${railH()} M5 ${upExt() + 10} Q5 ${midY()} 9 ${midY()} H22`
      : `M5 0 V${upExt() + 10} Q5 ${midY()} 9 ${midY()} H22`;
  return { upExt, railH, path };
}

// ---- Fold state (module scope: survives sidebar remounts; persisted) ----
// Same pattern as the chat TopicSidebar's collapsedTopicIds. prevWsCounts is
// null until the first effect run: the first run only snapshots (restored
// persisted folds must not be auto-unfolded by the initial 0→N count jump).
const [foldedToolIds, setFoldedToolIds] = createSignal<Set<string>>(loadHarnessToolFoldState());
let prevWsCounts: Map<string, number> | null = null;

const toggleFold = (toolId: string) =>
  setFoldedToolIds((prev) => {
    const next = new Set(prev);
    if (next.has(toolId)) next.delete(toolId);
    else next.add(toolId);
    return next;
  });

const HarnessToolSidebar: Component<HarnessToolSidebarProps> = (props) => {
  /** Expansion ratio 0-1: interpolates padding and fades content in by width. */
  const expandRatio = () => Math.min(Math.max(props.width / 15, 0), 1);
  /** Expanded-content opacity: meets the rail icons' fade-out curve end to end. */
  const expandedOpacity = () => Math.min(Math.max((props.width - 4) / 1, 0), 1);
  /** Curtain soft-transition mask (same math as ProjectSidebar). */
  const revealMask = () => {
    const w = props.width;
    if (props.isCollapsed || w >= 15) return 'none';
    const revealMin = props.revealMinPx ?? 0;
    if (revealMin <= 0) return 'none';
    const base = (revealMin + 38) / 0.15;
    const contentPx = (w / 100) * base - 2 * padX() - PAGE_SIDE_INSET_PX;
    const overflowPx = revealMin - contentPx;
    if (overflowPx <= 0.5) return 'none';
    const fadePx = Math.min(overflowPx + 20, contentPx * 0.6);
    return `linear-gradient(to right, black calc(100% - ${fadePx}px), transparent 100%)`;
  };
  const padY = () => (props.isCollapsed ? 6 : 6 + 9 * expandRatio());
  const padX = () => (props.isCollapsed ? 4 : 4 + 11 * expandRatio());

  // Auto-unfold: a tool that gains a workspace while folded unfolds (chat's
  // new-branch auto-expand parity). Write-through persistence follows.
  createEffect(() => {
    const list = harnessWorkspaces();
    const counts = new Map<string, number>();
    for (const w of list) counts.set(w.toolId, (counts.get(w.toolId) ?? 0) + 1);
    if (prevWsCounts !== null) {
      let changed = false;
      const next = new Set(foldedToolIds());
      for (const [tid, n] of counts) {
        if (n > (prevWsCounts.get(tid) ?? 0) && next.has(tid)) {
          next.delete(tid);
          changed = true;
        }
      }
      if (changed) setFoldedToolIds(next);
    }
    prevWsCounts = counts;
  });
  createEffect(() => saveHarnessToolFoldState(foldedToolIds()));

  /** Workspaces registered under one tool. */
  const workspacesOf = (toolId: string) => harnessWorkspaces().filter((w) => w.toolId === toolId);

  /** Brand logo; custom tools fall back to an initials chip. */
  const ToolLogo: Component<{ tool: { id: string; name: string }; size: number }> = (p) => {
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

  return (
    <div
      class="relative flex flex-col flex-shrink-0 min-w-0 z-10 h-full"
      style={{
        'min-width': `${RAIL_WIDTH_PX}px`,
        '--reveal-min': `${props.revealMinPx ?? 0}px`,
        width: props.isCollapsed ? `${RAIL_WIDTH_PX}px` : `${props.width}%`,
        padding: `${padY()}px ${padX() + PAGE_SIDE_INSET_PX}px ${padY()}px ${padX()}px`,
        transition: props.isResizing ? 'none' : 'all 0.3s cubic-bezier(0.4, 0, 0.2, 1)',
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      {/* ===== Expanded layer: curtain-style soft reveal ===== */}
      <div class="relative flex-1 min-h-0">
        <div
          class="absolute inset-0 overflow-hidden transition-opacity ease-out"
          style={{
            opacity: props.isCollapsed ? 0 : expandedOpacity(),
            'pointer-events': props.isCollapsed || expandedOpacity() < 0.5 ? 'none' : 'auto',
            'mask-image': revealMask(),
            transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
          }}
        >
          <div
            class="h-full w-full overflow-hidden hover:overflow-y-auto"
            style={{ 'min-width': 'var(--reveal-min, 0px)' }}
          >
            {/* Section header (shared sidebar section label) */}
            <div class={sidebarSectionLabel}>{t('harness.sidebar.toolsSection')}</div>

            <For each={harnessTools()}>
              {(tool) => {
                const isSelected = () => currentHarnessToolId() === tool.id;
                const wsList = () => workspacesOf(tool.id);
                const hasWs = () => wsList().length > 0;
                const isFolded = () => foldedToolIds().has(tool.id);
                const addChild = () => {
                  // Select first so the add-workspace modal targets this tool.
                  selectHarnessTool(tool.id);
                  props.onAddWorkspace();
                };
                return (
                  <div>
                    {/* Tool row: sidebar row primitive + brand logo */}
                    <div
                      class={sidebarRow}
                      classList={{ 'active-glow text-[rgb(var(--text-base-rgb))]': isSelected() }}
                      onClick={() => selectHarnessTool(tool.id)}
                      title={`${tool.name} (${stateLabel(tool.state)})`}
                    >
                      <span
                        class="flex-1 min-w-0 inline-flex items-center gap-2 overflow-hidden"
                        style={{ color: 'rgba(var(--text-base-rgb),0.85)' }}
                      >
                        <ToolLogo tool={tool} size={16} />
                        <span class="truncate">{tool.name}</span>
                      </span>
                      <div class="flex items-center gap-0.5 shrink-0">
                        <span
                          class="w-2 h-2 rounded-full shrink-0"
                          style={{ background: stateDot(tool.state) }}
                          title={stateLabel(tool.state)}
                        />
                        {/* Fold caret (child-topic parity): hover-visible, only
                            when the tool has workspaces. Caret icons indicate
                            the click action: down = folded (click expands),
                            up = expanded (click folds up). */}
                        <Show when={hasWs()}>
                          <button
                            type="button"
                            class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                            style={{ width: '22px', height: '22px' }}
                            title={
                              isFolded()
                                ? t('harness.sidebar.expandWorkspaces')
                                : t('harness.sidebar.collapseWorkspaces')
                            }
                            aria-expanded={!isFolded()}
                            onClick={(e) => {
                              e.stopPropagation();
                              toggleFold(tool.id);
                            }}
                          >
                            <Icon name={isFolded() ? 'caret-down' : 'caret-up'} size={14} />
                          </button>
                        </Show>
                        {/* Tool settings (auth / API key / docs) — hover-visible. */}
                        <button
                          type="button"
                          class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                          style={{ width: '22px', height: '22px' }}
                          title={t('harness.sidebar.toolSettings')}
                          onClick={(e) => {
                            e.stopPropagation();
                            props.onToolSettings(tool.id, tool.name);
                          }}
                        >
                          <Icon name="gear" size={13} />
                        </button>
                        {/* Add workspace for THIS tool (hover-visible). */}
                        <button
                          type="button"
                          class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                          style={{ width: '22px', height: '22px' }}
                          title={t('harness.sidebar.addWorkspace')}
                          onClick={(e) => {
                            e.stopPropagation();
                            addChild();
                          }}
                        >
                          <Icon name="plus" size={13} />
                        </button>
                        <Show when={tool.custom}>
                          <button
                            class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.45)] hover:text-danger hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                            style={{ width: '22px', height: '22px' }}
                            title={t('harness.sidebar.deleteCustomTool')}
                            onClick={(e) => {
                              e.stopPropagation();
                              props.onDeleteCustomAgent(tool.id, tool.name);
                            }}
                          >
                            <Icon name="x" size={13} />
                          </button>
                        </Show>
                      </div>
                    </div>

                    {/* Workspace block (child-topic parity): visible when
                        unfolded, independent of selection; fold animates via
                        grid-rows; the connector rail bridges the 4px gap. */}
                    <div
                      class="grid transition-[grid-template-rows] duration-200 ease-out"
                      style={{ 'grid-template-rows': isFolded() ? '0fr' : '1fr' }}
                    >
                      <div class="overflow-hidden min-h-0">
                        <div
                          class="space-y-0.5 my-1 transition-opacity duration-200"
                          style={{ opacity: isFolded() ? '0' : '1' }}
                        >
                          <For each={wsList()}>
                            {(ws) => {
                              const idx = () => wsList().findIndex((x) => x.id === ws.id);
                              const c = connectorFor(idx, () => wsList().length);
                              const isCurrent = () => currentHarnessWorkspaceId() === ws.id;
                              return (
                                <div
                                  class="group relative flex items-center gap-1 cursor-pointer rounded-md ml-5 h-7 px-1.5 text-[0.78rem] text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.8)] hover:bg-[var(--hover-bg)] transition-colors duration-150 select-none"
                                  classList={{
                                    'active-glow-sm text-[rgba(var(--text-base-rgb),0.9)]':
                                      isCurrent(),
                                  }}
                                  onClick={() => {
                                    // A workspace click implies its tool.
                                    selectHarnessTool(tool.id);
                                    selectHarnessWorkspace(ws.id);
                                  }}
                                  title={ws.path}
                                >
                                  <svg
                                    viewBox={`0 0 22 ${c.railH()}`}
                                    width="22"
                                    height={c.railH()}
                                    class="shrink-0 self-start"
                                    style={
                                      c.upExt() ? { 'margin-top': `-${c.upExt()}px` } : undefined
                                    }
                                    fill="none"
                                    stroke="rgba(var(--text-base-rgb),0.35)"
                                    stroke-width="1.5"
                                    stroke-linecap="round"
                                    aria-hidden="true"
                                  >
                                    <path d={c.path()} />
                                  </svg>
                                  <span
                                    class="flex-1 min-w-0 truncate pr-2 select-none"
                                    style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                                  >
                                    {ws.name}
                                  </span>
                                  {/* Workspace instruction file (AGENTS.md /
                                      CLAUDE.md / ... per tool convention). */}
                                  <button
                                    class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                                    style={{ width: '20px', height: '20px' }}
                                    title={t('harness.sidebar.editInstruction')}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      props.onEditInstruction(ws.id);
                                    }}
                                  >
                                    <Icon name="pen-line" size={12} />
                                  </button>
                                  <button
                                    class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.45)] hover:text-danger hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                                    style={{ width: '20px', height: '20px' }}
                                    title={t('harness.sidebar.removeWorkspace')}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      if (
                                        confirm(
                                          t('harness.sidebar.removeConfirm', { name: ws.name }),
                                        )
                                      ) {
                                        props.onRemoveWorkspace(ws.id);
                                      }
                                    }}
                                  >
                                    <Icon name="x" size={12} />
                                  </button>
                                </div>
                              );
                            }}
                          </For>
                        </div>
                      </div>
                    </div>
                  </div>
                );
              }}
            </For>

            {/* Add custom tool: dashed ghost (shared sidebar primitive) */}
            <button class={sidebarNewItem + ' mt-2'} onClick={() => props.onAddCustomAgent()}>
              <Icon name="plus" size={14} />
              {t('harness.sidebar.addCustomTool')}
            </button>
          </div>
        </div>
      </div>

      {/* ===== Collapsed layer (icon rail) ===== */}
      <div
        class="absolute ease-out"
        style={{
          inset: `0 ${PAGE_SIDE_INSET_PX}px 0 0`,
          opacity: props.isCollapsed ? 1 : Math.min(Math.max((4 - props.width) / 1, 0), 1),
          'pointer-events': props.isCollapsed ? 'auto' : 'none',
          transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
        }}
      >
        <div class="flex flex-col items-center gap-3 py-2 h-full">
          <div class="flex flex-col items-center gap-1 flex-1 w-full overflow-y-auto">
            <For each={harnessTools()}>
              {(tool) => {
                const isSelected = () => currentHarnessToolId() === tool.id;
                return (
                  <div
                    class="flex items-center justify-center w-8 h-8 rounded-lg cursor-pointer transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))] select-none"
                    classList={{ 'active-glow text-[rgb(var(--text-base-rgb))]': isSelected() }}
                    onClick={() => selectHarnessTool(tool.id)}
                    title={`${tool.name} (${stateLabel(tool.state)})`}
                  >
                    <ToolLogo tool={tool} size={16} />
                  </div>
                );
              }}
            </For>
            <button
              class="flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.5)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
              onClick={() => props.onAddCustomAgent()}
              title={t('harness.sidebar.addCustomTool')}
            >
              <Icon name="plus" size={16} />
            </button>
          </div>
        </div>
      </div>

      {/* Three-pane divider line (chat-page convention) */}
      <span
        aria-hidden="true"
        class="absolute top-0 bottom-0 w-px pointer-events-none"
        style={{ right: '-0.5px', background: 'rgba(var(--text-base-rgb),0.07)' }}
      />

      {/* Resize handle: always draggable (dragging out from the rail expands);
          the pill click toggles collapse — the expand affordance that survives
          the collapsed state. */}
      <div
        class="absolute top-0 bottom-0 right-[-3px] w-[6px] flex items-center justify-center cursor-ew-resize z-[1000] group"
        onMouseDown={(e) => props.onResize(e)}
      >
        <div
          class="absolute z-[1001] w-[10px] h-12 rounded-[20px] backdrop-blur-md cursor-pointer flex items-center justify-center text-xs font-bold transition-all duration-200 hover:scale-110"
          classList={{
            'opacity-0 group-hover:opacity-100': !props.isCollapsed,
            'opacity-60 group-hover:opacity-100': props.isCollapsed,
          }}
          style={{
            background: 'rgba(var(--text-base-rgb),0.08)',
            color: 'rgba(var(--text-base-rgb),0.6)',
            'box-shadow': '0 2px 8px rgba(0,0,0,0.3)',
          }}
          title={props.isCollapsed ? t('harness.sidebar.expand') : t('harness.sidebar.collapse')}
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

export default HarnessToolSidebar;
