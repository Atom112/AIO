/**
 * Generic page tab strip for the workbench shell (Harness / Apps pages).
 *
 * Renders the same visual language as ChatTabs (same CSS classes, sliding active
 * indicator, scrollable strip) without drag reordering: tabs stay in open order.
 */
import { Component, For, createEffect, createSignal, onCleanup, onMount, type JSX } from 'solid-js';
import Icon from './Icon';
import { t } from '../../core/i18n';

export interface PageTab {
  key: string;
  label: string;
  title?: string;
  icon?: JSX.Element;
  active: boolean;
}

export interface PageTabStripProps {
  tabs: PageTab[];
  onActivate: (key: string) => void;
  onClose: (key: string) => void;
}

interface TabIndicatorState {
  left: number;
  width: number;
  visible: boolean;
  ready: boolean;
}

const PageTabStrip: Component<PageTabStripProps> = (props) => {
  const [indicator, setIndicator] = createSignal<TabIndicatorState>({
    left: 0,
    width: 0,
    visible: false,
    ready: false,
  });
  const [indicatorInstant, setIndicatorInstant] = createSignal(false);
  let rootRef: HTMLDivElement | undefined;
  let scrollerRef: HTMLDivElement | undefined;
  let activeResize: ResizeObserver | undefined;
  let activeResizeFresh = false;
  let observedActive: HTMLElement | null = null;
  let indicatorRaf = 0;
  let instantRaf = 0;

  const scheduleIndicator = (instant = false) => {
    // Scroll/resize/width changes must track the tab immediately; only a tab
    // switch should animate left/width.
    if (instant) setIndicatorInstant(true);
    else setIndicatorInstant(false);
    cancelAnimationFrame(indicatorRaf);
    indicatorRaf = requestAnimationFrame(() => {
      updateIndicator();
      if (instant) {
        cancelAnimationFrame(instantRaf);
        instantRaf = requestAnimationFrame(() => setIndicatorInstant(false));
      }
    });
  };

  const observeActive = (el: HTMLElement | null) => {
    if (el === observedActive) return;
    activeResize?.disconnect();
    observedActive = el;
    // An active tab opened while scrolled out is brought into view once.
    const scroller = el?.closest('.tab-strip-scroll');
    if (el && scroller) {
      const strip = scroller.getBoundingClientRect();
      const tab = el.getBoundingClientRect();
      if (tab.left < strip.left - 0.5 || tab.right > strip.right + 0.5) {
        el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      }
    }
    activeResizeFresh = false;
    if (el && typeof ResizeObserver !== 'undefined') {
      activeResizeFresh = true;
      activeResize = new ResizeObserver(() => {
        // The initial observation belongs to the switch itself and must not cancel its slide.
        if (activeResizeFresh) {
          activeResizeFresh = false;
          return;
        }
        scheduleIndicator();
      });
      activeResize.observe(el);
    }
  };

  const updateIndicator = () => {
    const root = rootRef;
    if (!root) return;
    const active = root.querySelector<HTMLElement>('.chat-tab-active');
    if (!active) {
      setIndicator((prev) => ({ ...prev, visible: false }));
      observeActive(null);
      return;
    }
    observeActive(active);
    const rootRect = root.getBoundingClientRect();
    const tabRect = active.getBoundingClientRect();
    const scroller = active.closest('.tab-strip-scroll');
    let visible = true;
    if (scroller) {
      // A partially scrolled active tab must not paint the indicator over neighbours.
      const scrollerRect = scroller.getBoundingClientRect();
      visible =
        tabRect.left >= scrollerRect.left - 0.5 && tabRect.right <= scrollerRect.right + 0.5;
    }
    setIndicator((prev) => ({
      left: tabRect.left - rootRect.left,
      width: tabRect.width,
      visible,
      ready: prev.ready,
    }));
  };

  createEffect(() => {
    // Track every tab's key/label/active state so the indicator follows switches,
    // closes and title changes after Solid applies the new active class.
    for (const tab of props.tabs) {
      void tab.key;
      void tab.label;
      void tab.active;
    }
    scheduleIndicator();
  });

  onMount(() => {
    const onViewportChange = () => scheduleIndicator(true);
    window.addEventListener('resize', onViewportChange);
    const scroller = scrollerRef;
    scroller?.addEventListener('scroll', onViewportChange, { passive: true });
    const rootObserver =
      typeof ResizeObserver !== 'undefined' ? new ResizeObserver(() => scheduleIndicator()) : null;
    if (rootRef) rootObserver?.observe(rootRef);
    if (scroller) rootObserver?.observe(scroller);
    updateIndicator();
    requestAnimationFrame(() => {
      updateIndicator();
      setIndicator((prev) => ({ ...prev, ready: true }));
    });
    onCleanup(() => {
      window.removeEventListener('resize', onViewportChange);
      scroller?.removeEventListener('scroll', onViewportChange);
      rootObserver?.disconnect();
      activeResize?.disconnect();
      cancelAnimationFrame(indicatorRaf);
      cancelAnimationFrame(instantRaf);
    });
  });

  return (
    <div
      ref={rootRef}
      class="relative flex items-end gap-1 min-w-0 max-w-full [app-region:no-drag]"
    >
      <div
        class="chat-tab-indicator"
        classList={{
          'chat-tab-indicator-ready': indicator().ready,
          'chat-tab-indicator-instant': indicatorInstant(),
        }}
        style={{
          left: `${indicator().left}px`,
          width: `${indicator().width}px`,
          opacity: indicator().visible ? 1 : 0,
        }}
        aria-hidden="true"
      />
      <div
        ref={scrollerRef}
        class="tab-strip-scroll relative flex items-end gap-1 pl-4 pr-2 min-w-0 overflow-x-auto"
      >
        <For each={props.tabs}>
          {(tab) => (
            <div
              class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] pr-1.5 text-[0.78rem] cursor-pointer select-none min-w-[120px] max-w-[220px] pl-3 ${
                tab.active
                  ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
                  : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
              }`}
              title={tab.title ?? tab.label}
              data-tab-key={tab.key}
              onClick={() => props.onActivate(tab.key)}
            >
              {tab.icon}
              <span class="truncate flex-1">{tab.label}</span>
              <button
                type="button"
                class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
                  tab.active ? 'opacity-70 hover:opacity-100' : 'opacity-0 group-hover:opacity-100'
                }`}
                title={t('common.close')}
                aria-label={t('common.close')}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  props.onClose(tab.key);
                }}
              >
                <Icon name="x" size={11} />
              </button>
            </div>
          )}
        </For>
      </div>
    </div>
  );
};

export default PageTabStrip;
