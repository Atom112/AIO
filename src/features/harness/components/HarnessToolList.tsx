/**
 * Harness CLI tool list (lower section of the harness sidebar): tool rows with
 * brand logos + availability dots, foldable workspace trees, hover actions and
 * the "Add custom ACP tool" entry. Panel chrome lives in HarnessSidebar; the
 * collapsed rail reuses ToolLogo.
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

interface HarnessToolListProps {
  onAddWorkspace: () => void;
  onRemoveWorkspace: (workspaceId: string) => void;
  onAddCustomAgent: () => void;
  onDeleteCustomAgent: (agentId: string, name: string) => void;
  /** Open the tool settings modal (auth/API key/docs). */
  onToolSettings: (toolId: string, toolName: string) => void;
  /** Open the workspace instruction-file editor. */
  onEditInstruction: (workspaceId: string) => void;
}

/** Availability dot color per tool state. */
const stateDot = (state: string) =>
  state === 'ready'
    ? 'rgba(74,222,128,0.9)'
    : state === 'installable'
      ? 'rgba(250,204,21,0.85)'
      : 'rgba(var(--text-base-rgb),0.35)';

export const stateLabel = (state: string) =>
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

// ---- Fold state (module scope: survives sidebar remounts; persisted) ----
// prevWsCounts is null until the first effect run: the first run only snapshots
// (restored persisted folds must not be auto-unfolded by the initial 0→N jump).
const [foldedToolIds, setFoldedToolIds] = createSignal<Set<string>>(loadHarnessToolFoldState());
let prevWsCounts: Map<string, number> | null = null;

const toggleFold = (toolId: string) =>
  setFoldedToolIds((prev) => {
    const next = new Set(prev);
    if (next.has(toolId)) next.delete(toolId);
    else next.add(toolId);
    return next;
  });

const HarnessToolList: Component<HarnessToolListProps> = (props) => {
  // Auto-unfold: a tool that gains a workspace while folded unfolds. Write-through persistence follows.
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

  return (
    <div class="flex-1 min-h-0 overflow-y-auto">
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
                  {/* Fold caret (child-topic parity): hover-visible, only when the tool has workspaces. */}
                  <Show when={hasWs()}>
                    <button
                      type="button"
                      class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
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
                    class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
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
                    class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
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
                      class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-danger hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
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

              {/* Workspace block (child-topic parity): visible when unfolded, independent
                  of selection; fold animates via grid-rows. */}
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
                            class="group relative flex items-center gap-1 cursor-pointer rounded-md ml-5 h-7 px-1.5 text-[0.78rem] text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.8)] hover:bg-[var(--hover-bg)] transition-colors duration-150 select-none"
                            classList={{
                              'active-glow-sm text-[rgba(var(--text-base-rgb),0.9)]': isCurrent(),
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
                              style={c.upExt() ? { 'margin-top': `-${c.upExt()}px` } : undefined}
                              fill="none"
                              stroke="rgba(var(--text-base-rgb),0.45)"
                              stroke-width="1.5"
                              stroke-linecap="round"
                              aria-hidden="true"
                            >
                              <path d={c.path()} />
                            </svg>
                            <span
                              class="flex-1 min-w-0 truncate pr-2 select-none"
                              style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                            >
                              {ws.name}
                            </span>
                            {/* Workspace instruction file (AGENTS.md / CLAUDE.md / ... per tool convention). */}
                            <button
                              class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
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
                              class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-danger hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                              style={{ width: '20px', height: '20px' }}
                              title={t('harness.sidebar.removeWorkspace')}
                              onClick={(e) => {
                                e.stopPropagation();
                                if (
                                  confirm(t('harness.sidebar.removeConfirm', { name: ws.name }))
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
  );
};

export default HarnessToolList;
