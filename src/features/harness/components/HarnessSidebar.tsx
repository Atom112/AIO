/**
 * Harness workbench sidebar: shared SidebarBrandHeader, a draggable vertical
 * split of the topic list (top) and CLI tool list (bottom), and the shared
 * settings row. Collapsed rail shows new-topic, tool logos and page navigation.
 */
import { Component, For, createSignal } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from '../../../shared/components/Icon';
import WorkbenchSidebarPanel from '../../../shared/components/WorkbenchSidebarPanel';
import { SidebarBrandHeader, SidebarSettingsRow } from '../../../shared/components/SidebarChrome';
import { openSettingsTab } from '../../../core/store/store';
import {
  currentHarnessToolId,
  harnessTools,
  selectHarnessTool,
  type HarnessTopic,
} from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import HarnessTopicList from './HarnessTopicList';
import HarnessToolList, { ToolLogo, stateLabel } from './HarnessToolList';

interface HarnessSidebarProps {
  width: number;
  isCollapsed: boolean;
  revealMinPx?: number;
  isResizing: boolean;
  onToggle: (e: MouseEvent) => void;
  onResize: (e: MouseEvent) => void;
  onSelectTopic: (topic: HarnessTopic) => void;
  onAddTopic: () => void;
  onImportSession: () => void;
  onRenameTopic: (id: string, title: string) => void;
  onDeleteTopic: (id: string) => void;
  onAddWorkspace: () => void;
  onRemoveWorkspace: (workspaceId: string) => void;
  onAddCustomAgent: () => void;
  onDeleteCustomAgent: (agentId: string, name: string) => void;
  onToolSettings: (toolId: string, toolName: string) => void;
  onEditInstruction: (workspaceId: string) => void;
}

/** Height of the draggable divider between the topics and tools panes. */
const SPLITTER_PX = 12;
/** Both panes keep at least this many pixels when the divider is dragged. */
const MIN_SPLIT_PANE_PX = 150;

/** Icon rail button (matches ProjectSidebar's collapsed rail). */
const railButton =
  'flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]';

const HarnessSidebar: Component<HarnessSidebarProps> = (props) => {
  const navigate = useNavigate();
  // Local-only split ratio (not persisted), default slightly favouring topics.
  const [topicsRatio, setTopicsRatio] = createSignal(0.45);
  let splitAreaRef: HTMLDivElement | undefined;

  const startSplitResize = (e: MouseEvent) => {
    e.preventDefault();
    const area = splitAreaRef;
    if (!area) return;
    const rect = area.getBoundingClientRect();
    const usable = Math.max(rect.height - SPLITTER_PX, 1);
    const minRatio = Math.min(MIN_SPLIT_PANE_PX / usable, 0.5);
    const onMove = (ev: MouseEvent) => {
      const ratio = (ev.clientY - rect.top) / usable;
      setTopicsRatio(Math.min(Math.max(ratio, minRatio), 1 - minRatio));
    };
    const onUp = () => {
      document.removeEventListener('mousemove', onMove);
      document.removeEventListener('mouseup', onUp);
      document.body.style.cursor = '';
    };
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseup', onUp);
    document.body.style.cursor = 'row-resize';
  };

  return (
    <WorkbenchSidebarPanel
      width={props.width}
      isCollapsed={props.isCollapsed}
      revealMinPx={props.revealMinPx}
      isResizing={props.isResizing}
      onToggle={props.onToggle}
      onResize={props.onResize}
      expandTitle={t('harness.sidebar.expand')}
      collapseTitle={t('harness.sidebar.collapse')}
      expanded={
        <>
          <SidebarBrandHeader section="harness" />

          <div ref={splitAreaRef} class="flex-1 flex flex-col min-h-0 overflow-hidden">
            <div
              class="flex flex-col shrink-0 min-h-0"
              style={{
                height: `calc(${topicsRatio() * 100}% - ${topicsRatio() * SPLITTER_PX}px)`,
                'min-height': `${MIN_SPLIT_PANE_PX}px`,
              }}
            >
              <HarnessTopicList
                onSelectTopic={props.onSelectTopic}
                onAddTopic={props.onAddTopic}
                onImportSession={props.onImportSession}
                onRenameTopic={props.onRenameTopic}
                onDeleteTopic={props.onDeleteTopic}
              />
            </div>

            {/* Draggable divider: topics above, CLI tools below; both keep a minimum height. */}
            <div
              class="group h-3 shrink-0 flex items-center cursor-row-resize select-none"
              onMouseDown={startSplitResize}
            >
              <div class="w-full border-t border-[rgba(var(--border-rgb),0.1)] group-hover:border-[rgba(var(--border-rgb),0.25)]" />
            </div>

            <div
              class="flex flex-col flex-1 min-h-0"
              style={{ 'min-height': `${MIN_SPLIT_PANE_PX}px` }}
            >
              <HarnessToolList
                onAddWorkspace={props.onAddWorkspace}
                onRemoveWorkspace={props.onRemoveWorkspace}
                onAddCustomAgent={props.onAddCustomAgent}
                onDeleteCustomAgent={props.onDeleteCustomAgent}
                onToolSettings={props.onToolSettings}
                onEditInstruction={props.onEditInstruction}
              />
            </div>
          </div>

          <SidebarSettingsRow
            onOpen={() => {
              navigate('/chat');
              openSettingsTab();
            }}
          />
        </>
      }
      rail={
        <div class="flex flex-col items-center gap-3 py-2 h-full">
          <div class="h-10 shrink-0 w-full flex items-center justify-center">
            <img src="/icons/app-logo/logo.svg" alt="AIO" class="w-9 h-9 object-contain block" />
          </div>
          <div class="flex flex-col items-center gap-1 flex-1 w-full overflow-y-auto">
            <button
              class={railButton}
              onClick={() => props.onAddTopic()}
              title={t('harness.topic.newTopic')}
            >
              <Icon name="plus" size={16} />
            </button>
            <For each={harnessTools()}>
              {(tool) => (
                <div
                  class={railButton + ' cursor-pointer select-none'}
                  classList={{
                    'active-glow text-[rgb(var(--text-base-rgb))]':
                      currentHarnessToolId() === tool.id,
                  }}
                  onClick={() => selectHarnessTool(tool.id)}
                  title={`${tool.name} (${stateLabel(tool.state)})`}
                >
                  <ToolLogo tool={tool} size={16} />
                </div>
              )}
            </For>
            <button
              class={railButton}
              onClick={() => props.onAddCustomAgent()}
              title={t('harness.sidebar.addCustomTool')}
            >
              <Icon name="plus" size={16} />
            </button>
          </div>
          <button
            class={railButton}
            onClick={() => navigate('/chat')}
            title={t('nav.chat') as string}
          >
            <Icon name="chat" size={16} />
          </button>
          <button
            class={railButton}
            onClick={() => navigate('/apps')}
            title={t('nav.apps') as string}
          >
            <Icon src="/icons/app-logo/app-grid.svg" class="w-5 h-5" />
          </button>
          <button
            class={railButton}
            onClick={() => {
              navigate('/chat');
              openSettingsTab();
            }}
            title={t('nav.settings') as string}
          >
            <Icon src="/icons/app-logo/settings-gear.svg" class="w-5 h-5" />
          </button>
        </div>
      }
    />
  );
};

export default HarnessSidebar;
