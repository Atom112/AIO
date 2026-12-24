/**
 * Harness project-workspace view — the sidebar body mirroring the chat page's
 * ProjectSidebar layout: every workspace registered under the current tool
 * (or all tools when none is selected) as an expandable row with its topic
 * submenu (HarnessTopicList inside). No separate tool pane and no pure-chat
 * topic view — topic lists always live under a workspace.
 */
import { Component, createSignal, For, Show, createEffect } from 'solid-js';
import Icon from '../../../shared/components/Icon';
import {
  currentHarnessToolId,
  currentHarnessWorkspaceId,
  harnessTopicsByWorkspace,
  harnessTools,
  harnessWorkspaces,
  selectHarnessWorkspace,
  type HarnessTopic,
  type HarnessWorkspace,
} from '../../../core/store/harness';
import {
  loadHarnessWorkspaceFoldState,
  saveHarnessWorkspaceFoldState,
} from '../../../core/store/layout';
import { t } from '../../../core/i18n';
import HarnessTopicList from './HarnessTopicList';
import { ToolLogo } from './HarnessToolList';
import { sidebarRow, sidebarSectionLabel } from '../../../shared/components/buttonStyles';

interface HarnessWorkspaceSidebarProps {
  onAddWorkspace: () => void;
  onRemoveWorkspace: (workspaceId: string) => void;
  onEditInstruction: (workspaceId: string) => void;
  onSelectTopic: (topic: HarnessTopic) => void;
  onAddTopic: (workspaceId: string) => void;
  onRenameTopic: (id: string, title: string) => void;
  onDeleteTopic: (id: string) => void;
  onToolSettings: (toolId: string, toolName: string) => void;
}

/** Muted one-line placeholder for an empty workspace submenu. */
const sidebarEmptyHint =
  'px-2.5 py-2 text-[0.75rem] select-none leading-relaxed text-[rgba(var(--text-base-rgb),0.4)]';

/** Round icon button used for the section "+" actions. */
const sectionAddButton =
  'flex items-center justify-center shrink-0 w-7 h-7 rounded-full bg-transparent text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors cursor-pointer';

// ---- Fold state (module scope: survives sidebar remounts; persisted) ----
// The same storage slot as the retired tool-list fold: workspaces that folded
// under a tool stay folded when shown in the unified view.
const [foldedWorkspaceIds, setFoldedWorkspaceIds] = createSignal<Set<string>>(
  loadHarnessWorkspaceFoldState(),
);

const toggleFold = (workspaceId: string) =>
  setFoldedWorkspaceIds((prev) => {
    const next = new Set(prev);
    if (next.has(workspaceId)) next.delete(workspaceId);
    else next.add(workspaceId);
    return next;
  });

createEffect(() => saveHarnessWorkspaceFoldState(foldedWorkspaceIds()));

const HarnessWorkspaceSidebar: Component<HarnessWorkspaceSidebarProps> = (props) => {
  // Active workspace always expands so the current context is visible after
  // startup/workspace switches (ProjectSidebar parity).
  createEffect(() => {
    const id = currentHarnessWorkspaceId();
    if (!id) return;
    setFoldedWorkspaceIds((prev) => (prev.has(id) ? prev : new Set(prev).add(id)));
  });

  /** Workspaces shown: the current tool's, or all tools' when none is selected. */
  const visibleWorkspaces = () => {
    const toolId = currentHarnessToolId();
    const list = harnessWorkspaces();
    return toolId ? list.filter((w) => w.toolId === toolId) : list;
  };

  /** Workspaces of one tool share its logo; unknown tools fall back to the id. */
  const workspaceTool = (ws: HarnessWorkspace) => harnessTools().find((x) => x.id === ws.toolId);

  return (
    <div class="flex-1 flex flex-col min-h-0 overflow-hidden">
      <div class="flex items-center gap-2 shrink-0 pr-1">
        <div class={sidebarSectionLabel + ' flex-1'}>{t('harness.sidebar.workspacesSection')}</div>
        <button
          type="button"
          class={sectionAddButton}
          title={t('harness.sidebar.addWorkspace')}
          aria-label={t('harness.sidebar.addWorkspace') as string}
          onClick={() => props.onAddWorkspace()}
        >
          <Icon name="plus" size={14} stroke-width={2.6} />
        </button>
      </div>

      <div class="flex-1 min-h-0 overflow-y-auto mt-2 space-y-0.5">
        <Show when={visibleWorkspaces().length === 0}>
          <div class={sidebarEmptyHint}>{t('harness.sidebar.noWorkspaces')}</div>
        </Show>
        <For each={visibleWorkspaces()}>
          {(ws) => {
            const isCurrent = () => currentHarnessWorkspaceId() === ws.id;
            const isFolded = () => foldedWorkspaceIds().has(ws.id);
            const tool = () => workspaceTool(ws);
            const topics = () => harnessTopicsByWorkspace()[ws.id] ?? [];
            return (
              <div>
                <div
                  class={sidebarRow}
                  classList={{ 'active-glow text-[rgb(var(--text-base-rgb))]': isCurrent() }}
                  title={ws.path}
                  onClick={() => selectHarnessWorkspace(ws.id)}
                >
                  <button
                    type="button"
                    class="flex items-center justify-center shrink-0 w-5 h-5 -ml-1 rounded-md border-none bg-transparent cursor-pointer text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150"
                    title={
                      isFolded()
                        ? t('harness.sidebar.expandTopics')
                        : t('harness.sidebar.collapseTopics')
                    }
                    aria-expanded={!isFolded()}
                    onClick={(e) => {
                      e.stopPropagation();
                      toggleFold(ws.id);
                    }}
                  >
                    <Icon
                      name="caret-down"
                      size={12}
                      class={
                        'transition-transform duration-200 ' + (isFolded() ? '' : '-rotate-90')
                      }
                    />
                  </button>
                  <Show
                    when={tool()}
                    fallback={<Icon name="folder" size={15} class="shrink-0 -ml-1" />}
                  >
                    <span class="flex items-center justify-center shrink-0 -ml-1">
                      <ToolLogo tool={tool()!} size={15} />
                    </span>
                  </Show>
                  <span class="flex-1 min-w-0 truncate -ml-1 select-none">{ws.name}</span>
                  <div class="flex items-center gap-0.5 shrink-0">
                    {/* Tool settings shortcut on the workspace row (the tool pane
                        is gone; its settings entry moves here + the settings page). */}
                    <Show when={tool()}>
                      <button
                        type="button"
                        class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                        style={{ width: '22px', height: '22px' }}
                        title={t('harness.sidebar.toolSettings')}
                        onClick={(e) => {
                          e.stopPropagation();
                          props.onToolSettings(tool()!.id, tool()!.name);
                        }}
                      >
                        <Icon name="gear" size={13} />
                      </button>
                    </Show>
                    {/* Workspace instruction file (AGENTS.md / CLAUDE.md / ...). */}
                    <button
                      type="button"
                      class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                      style={{ width: '22px', height: '22px' }}
                      title={t('harness.sidebar.editInstruction')}
                      onClick={(e) => {
                        e.stopPropagation();
                        props.onEditInstruction(ws.id);
                      }}
                    >
                      <Icon name="pen-line" size={12} />
                    </button>
                    <button
                      type="button"
                      class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-danger hover:bg-[var(--hover-bg)] transition-colors duration-150 opacity-0 group-hover:opacity-100"
                      style={{ width: '22px', height: '22px' }}
                      title={t('harness.sidebar.removeWorkspace')}
                      onClick={(e) => {
                        e.stopPropagation();
                        if (confirm(t('harness.sidebar.removeConfirm', { name: ws.name }))) {
                          props.onRemoveWorkspace(ws.id);
                        }
                      }}
                    >
                      <Icon name="x" size={13} />
                    </button>
                  </div>
                </div>

                {/* Topic submenu (child-topic parity): mounted, animated fold. */}
                <div
                  class="grid transition-[grid-template-rows,opacity] duration-200 ease-out"
                  style={{
                    'grid-template-rows': isFolded() ? '0fr' : '1fr',
                    opacity: isFolded() ? '0' : '1',
                  }}
                  inert={isFolded()}
                >
                  <div class="overflow-hidden min-h-0">
                    <div class="ml-3 pl-1.5 pb-1">
                      <Show
                        when={topics().length > 0}
                        fallback={
                          <div class={sidebarEmptyHint}>{t('harness.sidebar.noTopics')}</div>
                        }
                      >
                        <HarnessTopicList
                          topics={topics()}
                          onSelectTopic={props.onSelectTopic}
                          onAddTopic={() => props.onAddTopic(ws.id)}
                          onRenameTopic={props.onRenameTopic}
                          onDeleteTopic={props.onDeleteTopic}
                        />
                      </Show>
                    </div>
                  </div>
                </div>
              </div>
            );
          }}
        </For>
      </div>
    </div>
  );
};

export default HarnessWorkspaceSidebar;
