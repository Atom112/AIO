/**
 * Harness CLI-tool selector — the same visual language as the chat page's
 * ModelSelector and the harness model select (icon-only trigger in a white
 * circle showing the CURRENT tool's logo, upward acrylic popup with a header
 * row and logo rows, check mark on the active one, availability state dot on
 * each row). Switching the tool applies to the whole workbench: the sidebar's
 * workspace view and every session that spawns afterwards.
 */
import { Component, createSignal, For, Show } from 'solid-js';
import Icon from '../../../shared/components/Icon';
import {
  currentHarnessToolId,
  harnessTools,
  selectHarnessTool,
  type HarnessToolInfo,
} from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import { ToolLogo, stateLabel } from './HarnessToolList';

/** Availability dot color per tool state (shared with the old tool list). */
const stateDot = (state: string) =>
  state === 'ready'
    ? 'rgba(74,222,128,0.9)'
    : state === 'installable'
      ? 'rgba(250,204,21,0.85)'
      : 'rgba(var(--text-base-rgb),0.35)';

const HarnessToolSelect: Component = () => {
  const [open, setOpen] = createSignal(false);

  const currentTool = () => harnessTools().find((x) => x.id === currentHarnessToolId());

  return (
    <div class="relative">
      {/* Trigger: the current tool's logo in a white circle (chat ModelSelector
          parity; no selection → the generic terminal icon) */}
      <button
        type="button"
        class="flex items-center justify-center bg-transparent border-none rounded-md cursor-pointer p-1 transition-all duration-200"
        title={currentTool()?.name ?? t('harness.chat.noTool')}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((o) => !o);
        }}
      >
        <Show when={currentTool()} fallback={<Icon name="terminal" size={18} class="opacity-50" />}>
          <div class="w-[22px] h-[22px] bg-white rounded-full flex items-center justify-center shrink-0 shadow-sm overflow-hidden">
            <ToolLogo tool={currentTool()!} size={15} />
          </div>
        </Show>
      </button>

      {/* Overlay catches outside clicks while open */}
      <Show when={open()}>
        <div class="fixed inset-0 z-[40]" onClick={() => setOpen(false)} />
      </Show>

      {/* Popup panel (ModelSelector replica: upward, acrylic, scrollable) */}
      <div
        class="menu-surface absolute bottom-full left-0 mb-2 z-[41] w-[280px] rounded-xl overflow-hidden flex flex-col transition-all duration-200 ease-out origin-bottom"
        classList={{
          'opacity-0 scale-95 translate-y-1 pointer-events-none': !open(),
          'opacity-100 scale-100 translate-y-0 pointer-events-auto': open(),
        }}
        style={{
          background: 'var(--popup-bg)',
          border: '1px solid var(--border-dim)',
          'backdrop-filter': 'var(--popup-blur)',
          'box-shadow': '0 -8px 30px rgba(0,0,0,0.4)',
          'max-height': '340px',
        }}
      >
        <div
          class="px-3 py-2 text-[11px] font-bold uppercase tracking-widest sticky top-0 shrink-0"
          style={{
            color: 'rgba(var(--text-base-rgb),0.45)',
            background: 'rgba(var(--text-base-rgb),0.04)',
            'border-bottom': '1px solid var(--border-dim)',
          }}
        >
          {t('harness.sidebar.toolsSection')}
        </div>
        <div class="flex flex-col overflow-y-auto scrollbar-thin">
          <div class="p-1.5">
            <For each={harnessTools()}>
              {(tool: HarnessToolInfo) => (
                <div
                  class="flex items-center gap-2 p-2 rounded-lg cursor-pointer select-none transition-all"
                  style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}
                  classList={{
                    '!bg-[rgba(var(--primary-rgb),0.12)]': currentHarnessToolId() === tool.id,
                  }}
                  title={`${tool.name} (${stateLabel(tool.state)})`}
                  onClick={() => {
                    selectHarnessTool(tool.id);
                    setOpen(false);
                  }}
                  onMouseEnter={(e) => {
                    if (currentHarnessToolId() !== tool.id) {
                      e.currentTarget.style.background = 'var(--hover-bg)';
                      e.currentTarget.style.color = 'rgb(var(--text-base-rgb))';
                    }
                  }}
                  onMouseLeave={(e) => {
                    if (currentHarnessToolId() !== tool.id) {
                      e.currentTarget.style.background = 'transparent';
                      e.currentTarget.style.color = 'rgba(var(--text-base-rgb),0.6)';
                    }
                  }}
                >
                  <div class="w-6 h-6 bg-white rounded-full flex items-center justify-center shrink-0 overflow-hidden">
                    <ToolLogo tool={tool} size={16} />
                  </div>
                  <div class="flex-1 min-w-0">
                    <div class="text-[13px] text-[rgb(var(--text-base-rgb))] font-medium truncate">
                      {tool.name}
                    </div>
                  </div>
                  <span
                    class="w-2 h-2 rounded-full shrink-0"
                    style={{ background: stateDot(tool.state) }}
                    title={stateLabel(tool.state)}
                  />
                  <Show when={currentHarnessToolId() === tool.id}>
                    <Icon
                      name="check"
                      size={14}
                      class="shrink-0"
                      style={{ color: 'rgba(var(--primary-rgb),0.9)' }}
                    />
                  </Show>
                </div>
              )}
            </For>
          </div>
        </div>
      </div>
    </div>
  );
};

export default HarnessToolSelect;
