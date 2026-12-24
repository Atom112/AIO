/**
 * Harness workbench sidebar: shared SidebarBrandHeader (settings gear rides
 * the header's right action slot, chat-page parity), the CLI-tool dropdown
 * below the header, and the project-workspace view (workspaces of the selected
 * tool, each expanding into its topic submenu). Collapsed rail shows
 * new-topic, workspace logos and page navigation.
 */
import { Component, For } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from '../../../shared/components/Icon';
import WorkbenchSidebarPanel from '../../../shared/components/WorkbenchSidebarPanel';
import { SidebarBrandHeader, WorkbenchModeMenu } from '../../../shared/components/SidebarChrome';
import { openSettingsTab } from '../../../core/store/store';
import {
  currentHarnessToolId,
  harnessWorkspaces,
  selectHarnessWorkspace,
  type HarnessTopic,
} from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import HarnessWorkspaceSidebar from './HarnessWorkspaceSidebar';
import HarnessToolSelect from './HarnessToolSelect';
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

/** Rounded-square icon button used for sidebar header actions (ProjectSidebar parity). */
const footerIconButton =
  'flex items-center justify-center shrink-0 w-9 h-9 rounded-lg border-none bg-transparent cursor-pointer transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)]';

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
          <SidebarBrandHeader
            section="harness"
            actions={
              <button
                type="button"
                class={footerIconButton}
                title={t('nav.settings')}
                aria-label={t('nav.settings') as string}
                onClick={() => {
                  navigate('/chat');
                  openSettingsTab({ section: 'cli-tools' });
                }}
              >
                <Icon src="/icons/app-logo/settings-gear.svg" class="w-[18px] h-[18px]" />
              </button>
            }
          />

          {/* Tool dropdown: between the brand header and the workspace list. */}
          <HarnessToolSelect />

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
