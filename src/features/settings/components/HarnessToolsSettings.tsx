/**
 * Settings → CLI tools subpage: the list of detected CLI tools (click → the
 * tool's config page) plus custom-ACP-agent management (add / edit / delete in
 * a modal). Tool configuration itself lives in HarnessToolConfigPage, which
 * renders in place of this list while a tool is selected.
 */
import { Component, createSignal, For, Show } from 'solid-js';
import { Portal } from 'solid-js/web';
import Icon from '../../../shared/components/Icon';
import { btnSecondarySm } from '../../../shared/components/buttonStyles';
import { sidebarNewItem, sidebarRow } from '../../../shared/components/buttonStyles';
import {
  harnessDetectTools,
  harnessListCustomAgents,
  harnessDeleteCustomAgent,
  type HarnessCustomAgent,
} from '../../../core/api/harness';
import { harnessTools, setHarnessTools, harnessWorkspaces } from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import HarnessToolConfigPage from './HarnessToolConfigPage';
import HarnessCustomAgentModal from '../../harness/components/HarnessCustomAgentModal';
import { ToolLogo, stateLabel } from '../../harness/components/HarnessToolList';

/** Availability dot color per tool state (shared with the harness sidebar). */
const stateDot = (state: string) =>
  state === 'ready'
    ? 'rgba(74,222,128,0.9)'
    : state === 'installable'
      ? 'rgba(250,204,21,0.85)'
      : 'rgba(var(--text-base-rgb),0.35)';

const HarnessToolsSettings: Component = () => {
  /** Tool whose config page is open (null = the list). */
  const [selectedToolId, setSelectedToolId] = createSignal<string | null>(null);
  const [customAgentModal, setCustomAgentModal] = createSignal<{
    mode: 'create' | 'edit';
    agent: HarnessCustomAgent | null;
  } | null>(null);

  const reloadTools = async () => {
    try {
      setHarnessTools(await harnessDetectTools());
    } catch (e) {
      console.error('[cli-tools] detect failed:', e);
    }
  };

  /** Custom agents need the tool list refreshed after add/delete. */
  const afterCustomAgentChange = async () => {
    await reloadTools();
  };

  const selectedTool = () => harnessTools().find((x) => x.id === selectedToolId());

  const deleteCustomAgent = (agent: HarnessCustomAgent) => {
    if (!confirm(t('harness.sidebar.deleteCustomConfirm', { name: agent.name }))) return;
    void harnessDeleteCustomAgent(agent.id).then(afterCustomAgentChange).catch(console.error);
  };

  /** Workspace count registered under a tool (shown on the list row). */
  const workspaceCount = (toolId: string) =>
    harnessWorkspaces().filter((w) => w.toolId === toolId).length;

  return (
    <Show
      when={!selectedToolId()}
      fallback={
        <div class="h-full overflow-y-auto">
          {/* Page header with the back-to-list control */}
          <div
            class="flex items-center gap-3 px-2 pt-2 pb-3 sticky top-0 z-10"
            style={{ background: 'var(--popup-bg)' }}
          >
            <button
              type="button"
              class={btnSecondarySm}
              onClick={() => setSelectedToolId(null)}
              title={t('harness.conf.backToList')}
            >
              <Icon name="chevron-left" size={13} />
              <span>{t('harness.conf.backToList')}</span>
            </button>
            <span class="text-sm font-medium text-[rgba(var(--text-base-rgb),0.75)] truncate">
              {selectedTool()?.name ?? selectedToolId()}
            </span>
          </div>
          <HarnessToolConfigPage toolId={selectedToolId()!} />
        </div>
      }
    >
      <div class="p-2 pb-8">
        {/* Tool list */}
        <div class="flex flex-col gap-1">
          <For each={harnessTools()}>
            {(tool) => (
              <div
                class={sidebarRow + ' cursor-pointer'}
                onClick={() => setSelectedToolId(tool.id)}
                title={`${tool.name} (${stateLabel(tool.state)})`}
              >
                <span
                  class="flex-1 min-w-0 inline-flex items-center gap-2 overflow-hidden"
                  style={{ color: 'rgba(var(--text-base-rgb),0.85)' }}
                >
                  <ToolLogo tool={tool} size={16} />
                  <span class="truncate">{tool.name}</span>
                  <Show when={workspaceCount(tool.id) > 0}>
                    <span
                      class="text-[11px] shrink-0 text-[rgba(var(--text-base-rgb),0.4)]"
                      title={t('harness.conf.workspaceCount', { count: workspaceCount(tool.id) })}
                    >
                      {workspaceCount(tool.id)}
                    </span>
                  </Show>
                </span>
                <div class="flex items-center gap-2 shrink-0">
                  <span
                    class="w-2 h-2 rounded-full shrink-0"
                    style={{ background: stateDot(tool.state) }}
                    title={stateLabel(tool.state)}
                  />
                  <Icon
                    name="chevron-right"
                    size={13}
                    class="shrink-0 text-[rgba(var(--text-base-rgb),0.4)]"
                  />
                </div>
              </div>
            )}
          </For>
        </div>

        {/* Custom ACP agents: add (ghost row) + edit/delete on custom tool rows */}
        <button
          class={sidebarNewItem + ' mt-3'}
          onClick={() => setCustomAgentModal({ mode: 'create', agent: null })}
        >
          <Icon name="plus" size={14} />
          {t('harness.sidebar.addCustomTool')}
        </button>

        <Show when={harnessTools().some((x) => x.custom)}>
          <div class="mt-4">
            <div class="text-sm font-semibold text-[rgba(var(--text-base-rgb),0.85)] mb-2">
              {t('harness.conf.customAgents')}
            </div>
            <div class="flex flex-col gap-1">
              <For each={harnessTools().filter((x) => x.custom)}>
                {(tool) => (
                  <div
                    class={sidebarRow + ' cursor-pointer'}
                    onClick={() => setSelectedToolId(tool.id)}
                  >
                    <span
                      class="flex-1 min-w-0 inline-flex items-center gap-2 overflow-hidden"
                      style={{ color: 'rgba(var(--text-base-rgb),0.85)' }}
                    >
                      <ToolLogo tool={tool} size={16} />
                      <span class="truncate">{tool.name}</span>
                    </span>
                    <div class="flex items-center gap-0.5 shrink-0">
                      <button
                        type="button"
                        class="flex items-center justify-center shrink-0 border-none bg-transparent cursor-pointer rounded-md text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150"
                        style={{ width: '22px', height: '22px' }}
                        title={t('harness.conf.editCustomAgent')}
                        onClick={(e) => {
                          e.stopPropagation();
                          void harnessListCustomAgents().then((agents) => {
                            const agent = agents.find((a) => a.id === tool.id) ?? {
                              id: tool.id,
                              name: tool.name,
                              command: '',
                              args: [],
                            };
                            setCustomAgentModal({ mode: 'edit', agent });
                          });
                        }}
                      >
                        <Icon name="pen-line" size={12} />
                      </button>
                      <button
                        type="button"
                        class="flex items-center justify-center shrink-0 border-none rounded-md cursor-pointer bg-transparent text-[rgba(var(--text-base-rgb),0.55)] hover:text-danger hover:bg-[var(--hover-bg)] transition-colors duration-150"
                        style={{ width: '22px', height: '22px' }}
                        title={t('harness.sidebar.deleteCustomTool')}
                        onClick={(e) => {
                          e.stopPropagation();
                          deleteCustomAgent({
                            id: tool.id,
                            name: tool.name,
                            command: '',
                            args: [],
                          });
                        }}
                      >
                        <Icon name="x" size={13} />
                      </button>
                    </div>
                  </div>
                )}
              </For>
            </div>
          </div>
        </Show>
      </div>

      <Show when={customAgentModal()}>
        <Portal>
          <HarnessCustomAgentModal
            agent={customAgentModal()!.agent}
            onClose={() => setCustomAgentModal(null)}
            onSaved={() => {
              setCustomAgentModal(null);
              void afterCustomAgentChange();
            }}
          />
        </Portal>
      </Show>
    </Show>
  );
};

export default HarnessToolsSettings;
