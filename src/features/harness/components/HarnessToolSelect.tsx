/**
 * Harness CLI-tool selector — the sidebar dropdown above the workspace list:
 * the shared WorkbenchModeMenu interaction language (row trigger with the
 * current tool's logo + name + chevron, opens downward in place as a
 * listbox-style card with one row per detected tool, availability state dot
 * and a check mark on the active one). Switching the tool applies to the whole
 * workbench: the sidebar's workspace view and every session that spawns
 * afterwards.
 */
import { Component, createSignal, For, Show, createUniqueId, onCleanup, onMount } from 'solid-js';
import { Portal } from 'solid-js/web';
import Icon from '../../../shared/components/Icon';
import { currentHarnessToolId, harnessTools, selectHarnessTool } from '../../../core/store/harness';
import { t } from '../../../core/i18n';
import { ToolLogo, stateLabel } from './HarnessToolList';

/** Availability dot color per tool state (shared with the settings page). */
const stateDot = (state: string) =>
  state === 'ready'
    ? 'rgba(74,222,128,0.9)'
    : state === 'installable'
      ? 'rgba(250,204,21,0.85)'
      : 'rgba(var(--text-base-rgb),0.35)';

/** Milliseconds of the close animation before the card unmounts. */
const CLOSE_ANIM_MS = 140;

const HarnessToolSelect: Component = () => {
  const [open, setOpen] = createSignal(false);
  /** Plays the contextMenuOut animation before the card unmounts. */
  const [closing, setClosing] = createSignal(false);
  let closeTimer: ReturnType<typeof setTimeout> | undefined;
  const listId = createUniqueId();
  const triggerId = createUniqueId();
  let rootRef: HTMLDivElement | undefined;
  let triggerRef: HTMLButtonElement | undefined;
  let cardRef: HTMLDivElement | undefined;

  const currentTool = () => harnessTools().find((x) => x.id === currentHarnessToolId());
  const currentLabel = () => currentTool()?.name ?? t('harness.chat.noTool');
  const currentDot = () => (currentTool() ? stateDot(currentTool()!.state) : undefined);

  /** Close with the out animation; safe to call from any state. */
  const closeCard = () => {
    if (!open()) return;
    setClosing(true);
    clearTimeout(closeTimer);
    closeTimer = setTimeout(() => {
      setOpen(false);
      setClosing(false);
    }, CLOSE_ANIM_MS);
  };
  const toggle = () => (closing() ? setOpen(false) : open() ? closeCard() : setOpen(true));

  const onDocClick = (e: MouseEvent) => {
    if (!open()) return;
    if (rootRef?.contains(e.target as Node)) return;
    if (cardRef?.contains(e.target as Node)) return;
    closeCard();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (!open()) return;
    if (e.key === 'Escape') {
      closeCard();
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
    clearTimeout(closeTimer);
  });

  return (
    <div ref={rootRef} class="relative shrink-0 mb-2 [app-region:no-drag]">
      {/* Trigger row: current tool's logo + name + chevron; opens downward in
          place. Hover highlight via a CSS class swap (not the Tailwind
          hover: variant): repaint-under-cursor hit-testing (WebView2) turns
          hover-transitioned backgrounds into missed clicks, so the highlight
          is applied instantly and without a transition on the trigger. The
          button also swallows its events so the header's app-region:drag
          never turns a click into a window drag. */}
      <button
        ref={triggerRef}
        id={triggerId}
        type="button"
        class="h-9 w-full flex items-center gap-2 px-2 rounded-lg border-0 cursor-pointer text-left hover:bg-[var(--hover-bg)]"
        classList={{ 'bg-[var(--hover-bg)]': open() }}
        onClick={(e) => {
          e.stopPropagation();
          toggle();
        }}
        onMouseDown={(e) => e.stopPropagation()}
        onMouseUp={(e) => e.stopPropagation()}
        aria-haspopup="listbox"
        aria-expanded={open()}
        aria-controls={listId}
        title={currentLabel()}
      >
        <span
          class="flex items-center justify-center shrink-0 text-[rgba(var(--text-base-rgb),0.7)]"
          classList={{ 'text-[rgb(var(--primary-rgb))]': !!currentTool() }}
        >
          <Show when={currentTool()} fallback={<Icon name="terminal" class="w-4 h-4" />}>
            <ToolLogo tool={currentTool()!} size={16} />
          </Show>
        </span>
        <span class="flex-1 min-w-0 truncate text-xs font-medium text-[rgb(var(--text-base-rgb))]">
          {currentLabel()}
        </span>
        <Show when={currentDot()}>
          <span
            class="w-2 h-2 rounded-full shrink-0"
            style={{ background: currentDot()! }}
            title={currentTool() ? stateLabel(currentTool()!.state) : undefined}
          />
        </Show>
        <span
          class="shrink-0 transition-transform duration-200 ease-out"
          classList={{ 'rotate-180': open() }}
        >
          <Icon name="chevron-down" size={12} class="opacity-60" />
        </span>
      </button>

      {/* Option card: portaled to body and fixed-positioned at the trigger's
          rect. The sidebar's curtain-reveal layer (overflow-hidden + mask)
          would clip an absolutely-positioned card — that truncation both cut
          the card's visual and made its lower rows unclickable. Open/close
          ride the shared context-menu keyframes (scale + slide + fade). */}
      <Show when={open()}>
        <Portal>
          <div
            ref={cardRef}
            id={listId}
            class="fixed z-[60] rounded-xl overflow-hidden flex flex-col origin-top-left"
            role="listbox"
            aria-labelledby={triggerId}
            style={{
              top: `${(triggerRef?.getBoundingClientRect().bottom ?? 0) + 4}px`,
              left: `${triggerRef?.getBoundingClientRect().left ?? 0}px`,
              width: `${triggerRef?.getBoundingClientRect().width ?? 220}px`,
              background: 'var(--popup-bg)',
              border: '1px solid var(--border-dim)',
              'backdrop-filter': 'var(--popup-blur)',
              'box-shadow': 'var(--shadow-acrylic)',
              'max-height': '300px',
              animation: closing()
                ? 'contextMenuOut 0.14s ease-in forwards'
                : 'contextMenuIn 0.18s cubic-bezier(0.2, 0.8, 0.2, 1) forwards',
            }}
          >
            <div
              class="px-2.5 py-1.5 text-[10px] font-bold uppercase tracking-widest shrink-0"
              style={{
                color: 'rgba(var(--text-base-rgb),0.45)',
                'border-bottom': '1px solid var(--border-dim)',
              }}
            >
              {t('harness.sidebar.toolsSection')}
            </div>
            <div class="flex flex-col overflow-y-auto scrollbar-thin p-1">
              <For each={harnessTools()}>
                {(tool) => (
                  <button
                    type="button"
                    role="option"
                    aria-selected={currentHarnessToolId() === tool.id}
                    tabIndex={0}
                    class="h-8 w-full flex items-center gap-2 px-1.5 rounded-lg cursor-pointer border-0 bg-transparent transition-colors duration-150 text-left"
                    classList={{
                      'bg-[rgba(var(--primary-rgb),0.16)] text-[rgb(var(--text-base-rgb))] hover:bg-[rgba(var(--primary-rgb),0.22)]':
                        currentHarnessToolId() === tool.id,
                      'bg-transparent text-[rgba(var(--text-base-rgb),0.75)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]':
                        currentHarnessToolId() !== tool.id,
                    }}
                    title={`${tool.name} (${stateLabel(tool.state)})`}
                    onClick={() => {
                      selectHarnessTool(tool.id);
                      closeCard();
                    }}
                  >
                    <span class="flex items-center justify-center shrink-0">
                      <ToolLogo tool={tool} size={16} />
                    </span>
                    <span class="flex-1 min-w-0 truncate text-xs font-medium">{tool.name}</span>
                    <span
                      class="w-2 h-2 rounded-full shrink-0"
                      style={{ background: stateDot(tool.state) }}
                      title={stateLabel(tool.state)}
                    />
                    <span class="w-3 shrink-0 flex items-center justify-center">
                      <Show when={currentHarnessToolId() === tool.id}>
                        <Icon name="check" size={12} class="text-pri" />
                      </Show>
                    </span>
                  </button>
                )}
              </For>
              <Show when={harnessTools().length === 0}>
                <div class="px-2.5 py-2 text-xs text-[rgba(var(--text-base-rgb),0.4)]">
                  {t('harness.sidebar.noTools')}
                </div>
              </Show>
            </div>
          </div>
        </Portal>
      </Show>
    </div>
  );
};

export default HarnessToolSelect;
