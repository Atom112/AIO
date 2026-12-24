/**
 * Harness workbench sidebar: shared SidebarBrandHeader, the project-workspace
 * view (workspaces of the selected tool, each expanding into its topic
 * submenu), and the shared settings row (opens Settings → CLI tools).
 * Collapsed rail shows new-topic, workspace logos and page navigation.
 */
import { Component, For } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from '../../../shared/components/Icon';
import WorkbenchSidebarPanel from '../../../shared/components/WorkbenchSidebarPanel';
import {
  SidebarBrandHeader,
  SidebarSettingsRow,
  WorkbenchModeMenu,
} from '../../../shared/components/SidebarChrome';
import { openSettingsTab } from '../../../core/store/store';
import {
  currentHarnessToolId,
  harnessWorkspaces,
  selectHarnessWorkspace,
  type HarnessTopic,
} from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import HarnessWorkspaceSidebar from './HarnessWorkspaceSidebar';
import { ToolLogo } from './HarnessToolList';

interface HarnessSidebarProps {
  width: number;
  isCollapsed: boolean;
  revealMinPx?: number;
  /** Narrowest settled expanded width as a percentage of the page width (fixed 230px floor at the current window size). */
  minWidthPct?: number;
  isResizing: boolean;
  onToggle: (e: MouseEvent) => void;
  onResize: (e: MouseEvent) => void;
  onSelectTopic: (topic: HarnessTopic) => void;
  onAddTopic: (workspaceId: string) => void;
  onImportSession: () => void;
  onRenameTopic: (id: string, title: string) => void;
  onDeleteTopic: (id: string) => void;
  onAddWorkspace: () => void;
  onRemoveWorkspace: (workspaceId: string) => void;
  onToolSettings: (toolId: string, toolName: string) => void;
  onEditInstruction: (workspaceId: string) => void;
}

/** Icon rail button (matches ProjectSidebar's collapsed rail). */
const railButton =
  'flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]';

const HarnessSidebar: Component<HarnessSidebarProps> = (props) => {
  const navigate = useNavigate();

  return (
    <WorkbenchSidebarPanel
      width={props.width}
      isCollapsed={props.isCollapsed}
      revealMinPx={props.revealMinPx}
      minWidthPct={props.minWidthPct}
      isResizing={props.isResizing}
      onToggle={props.onToggle}
      onResize={props.onResize}
      expandTitle={t('harness.sidebar.expand')}
      collapseTitle={t('harness.sidebar.collapse')}
      expanded={
        <>
          <SidebarBrandHeader section="harness" />

          <HarnessWorkspaceSidebar
            onAddWorkspace={props.onAddWorkspace}
            onRemoveWorkspace={props.onRemoveWorkspace}
            onEditInstruction={props.onEditInstruction}
            onSelectTopic={props.onSelectTopic}
            onAddTopic={props.onAddTopic}
            onRenameTopic={props.onRenameTopic}
            onDeleteTopic={props.onDeleteTopic}
            onToolSettings={props.onToolSettings}
          />

          <SidebarSettingsRow
            onOpen={() => {
              navigate('/chat');
              openSettingsTab({ section: 'cli-tools' });
            }}
          />
        </>
      }
      rail={
        <div class="flex flex-col items-center gap-3 pt-[59px] pb-2 h-full">
          <WorkbenchModeMenu section="harness" inRail />
          <div class="flex flex-col items-center gap-1 flex-1 w-full overflow-y-auto">
            <button
              class={railButton}
              onClick={() => {
                const ws = harnessWorkspaces().find(
                  (w) => !currentHarnessToolId() || w.toolId === currentHarnessToolId(),
                );
                if (ws) props.onAddTopic(ws.id);
              }}
              title={t('harness.topic.newTopic')}
            >
              <Icon name="plus" size={16} />
            </button>
            <For each={harnessWorkspaces()}>
              {(ws) => (
                <div
                  class={railButton + ' cursor-pointer select-none'}
                  classList={{ 'active-glow text-[rgb(var(--text-base-rgb))]': false }}
                  onClick={() => selectHarnessWorkspace(ws.id)}
                  title={ws.name}
                >
                  <ToolLogo tool={ws} size={16} />
                </div>
              )}
            </For>
          </div>
          <button
            class={railButton}
            onClick={() => {
              navigate('/chat');
              openSettingsTab({ section: 'cli-tools' });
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
