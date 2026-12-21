/**
 * Global tooltip host: replaces the browser's native `title` tooltip with a
 * shadcn-style popup that follows the active theme palette.
 *
 * Why a global host instead of per-button wrappers: `title` is used on ~150
 * triggers across the app (icon buttons, tab labels, capability badges, markdown
 * links rendered as HTML strings). Intercepting the attribute keeps every call
 * site untouched, avoids layout wrappers, and also covers dynamically injected
 * markup. The native tooltip is suppressed by detaching `title` on hover and
 * restoring it on leave, so the attribute stays available for accessibility
 * while the element is not being previewed. The trigger's titled ancestors are
 * detached too (native tooltips fall back to them), and a MutationObserver
 * strips reactive re-applications while the hover is active.
 *
 * Colors come from `--primary-rgb` / `--on-primary`, which the palette store
 * rewrites per scheme, so the tooltip always matches the selected color theme.
 */
import { Component, Show, createEffect, createSignal, onCleanup, onMount } from 'solid-js';
import { Portal } from 'solid-js/web';

/** Hover dwell before the tooltip appears (Radix default is 700ms; 350 feels snappier). */
const HOVER_DELAY_MS = 350;
/** Distance between the trigger and the popup. */
const GAP_PX = 8;
/** Minimum distance from the viewport edge. */
const EDGE_PX = 4;

const TooltipHost: Component = () => {
  const [content, setContent] = createSignal<string | null>(null);

  let trigger: HTMLElement | null = null;
  /** Titles detached while previewing: the trigger plus every titled ancestor. */
  let suppressed: { el: HTMLElement; title: string }[] = [];
  /** Watches reactive re-renders that would restore a `title` mid-hover. */
  let titleObserver: MutationObserver | null = null;
  let showTimer = 0;
  let tipEl: HTMLDivElement | undefined;

  /** Put the detached `title`s back once the elements are no longer previewed. */
  const restoreTitles = () => {
    titleObserver?.disconnect();
    titleObserver = null;
    for (const { el, title } of suppressed) {
      if (!el.hasAttribute('title')) el.setAttribute('title', title);
    }
    suppressed = [];
    trigger = null;
  };

  const hide = () => {
    window.clearTimeout(showTimer);
    showTimer = 0;
    restoreTitles();
    setContent(null);
  };

  const begin = (el: HTMLElement, delay: number) => {
    if (el === trigger) return;
    hide();
    // iframe/webview titles are structural accessibility labels, not hover hints.
    if (el.tagName === 'IFRAME' || el.tagName === 'WEBVIEW') return;
    const text = el.getAttribute('title');
    if (!text || !text.trim()) return;
    trigger = el;
    // Native tooltips resolve from the nearest ancestor that still has a title:
    // detaching only the trigger's title exposes the parent tab's title and the
    // browser paints that native bubble underneath ours. Detach every titled
    // ancestor for the duration of the hover.
    for (let node: HTMLElement | null = el; node; node = node.parentElement) {
      const title = node.getAttribute('title');
      if (title !== null) {
        suppressed.push({ el: node, title });
        node.removeAttribute('title');
      }
    }
    // Solid re-applies reactive title attributes (tab labels stream/rename while
    // hovered), which would hand the browser a title again; keep the previewed
    // subtree title-free and remember the latest text for restoration.
    titleObserver = new MutationObserver((records) => {
      for (const record of records) {
        if (record.attributeName !== 'title') continue;
        const node = record.target as HTMLElement;
        const entry = suppressed.find((item) => item.el === node);
        if (!entry) continue;
        const title = node.getAttribute('title');
        if (title !== null) {
          entry.title = title;
          node.removeAttribute('title');
        }
      }
    });
    for (const { el: node } of suppressed) {
      titleObserver.observe(node, { attributes: true, attributeFilter: ['title'] });
    }
    showTimer = window.setTimeout(() => {
      showTimer = 0;
      if (trigger === el) setContent(text);
    }, delay);
  };

  const onPointerOver = (event: PointerEvent) => {
    const el = (event.target as Element | null)?.closest?.('[title]');
    if (!(el instanceof HTMLElement)) return;
    begin(el, HOVER_DELAY_MS);
  };

  const onPointerOut = (event: PointerEvent) => {
    if (!trigger) return;
    // A pointerout from an unrelated element (synthetic events, DOM churn) must
    // not hide the tooltip of the trigger the pointer is still inside.
    const target = event.target as Node | null;
    if (!target || !trigger.contains(target)) return;
    const related = event.relatedTarget as Node | null;
    if (related && trigger.contains(related)) return;
    hide();
  };

  const onFocusIn = (event: FocusEvent) => {
    const el = (event.target as Element | null)?.closest?.('[title]');
    // Only keyboard focus: a mouse click also focuses the button, and popping a
    // tooltip right after every click is noise (Radix behaves the same way).
    if (el instanceof HTMLElement && el.matches(':focus-visible')) begin(el, 0);
  };

  const onFocusOut = (event: FocusEvent) => {
    if (!trigger) return;
    const target = event.target as Node | null;
    if (!target || !trigger.contains(target)) return;
    const related = event.relatedTarget as Node | null;
    if (related && trigger.contains(related)) return;
    hide();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Escape') hide();
  };

  onMount(() => {
    document.addEventListener('pointerover', onPointerOver);
    document.addEventListener('pointerout', onPointerOut);
    document.addEventListener('focusin', onFocusIn);
    document.addEventListener('focusout', onFocusOut);
    document.addEventListener('pointerdown', hide);
    document.addEventListener('keydown', onKeyDown);
    document.addEventListener('scroll', hide, true);
    window.addEventListener('blur', hide);
  });

  onCleanup(() => {
    document.removeEventListener('pointerover', onPointerOver);
    document.removeEventListener('pointerout', onPointerOut);
    document.removeEventListener('focusin', onFocusIn);
    document.removeEventListener('focusout', onFocusOut);
    document.removeEventListener('pointerdown', hide);
    document.removeEventListener('keydown', onKeyDown);
    document.removeEventListener('scroll', hide, true);
    window.removeEventListener('blur', hide);
    hide();
  });

  // Measure after the popup mounts, then place it above the trigger (below when
  // there is no room), clamped to the viewport. The initial off-screen position
  // in CSS prevents a top-left flash between mount and measurement.
  createEffect(() => {
    if (!content()) return;
    requestAnimationFrame(() => {
      const el = tipEl;
      const anchor = trigger;
      if (!el || !anchor || !anchor.isConnected) return;
      // Short titles must stay on one line: the shrink-to-fit box can land
      // exactly on the text width, and sub-pixel glyph rounding then pushes the
      // last character onto a second line ("最大化" -> "最大\n化"). Measure the
      // unwrapped width once; only titles that would exceed the max width wrap.
      const maxWidth = parseFloat(getComputedStyle(el).maxWidth) || 340;
      el.style.whiteSpace = 'nowrap';
      el.style.maxWidth = 'none';
      const unwrappedWidth = el.offsetWidth;
      el.style.maxWidth = '';
      if (unwrappedWidth > maxWidth || content()!.includes('\n')) el.style.whiteSpace = '';
      const rect = anchor.getBoundingClientRect();
      const width = el.offsetWidth;
      const height = el.offsetHeight;
      const above = rect.top - height - GAP_PX >= EDGE_PX;
      const top = above ? rect.top - height - GAP_PX : rect.bottom + GAP_PX;
      const half = width / 2;
      const left = Math.max(
        EDGE_PX + half,
        Math.min(rect.left + rect.width / 2, window.innerWidth - EDGE_PX - half),
      );
      el.style.left = `${left}px`;
      el.style.top = `${top}px`;
    });
  });

  return (
    <Show when={content()}>
      <Portal>
        <div
          class="app-tooltip"
          role="tooltip"
          ref={(el) => {
            tipEl = el;
            return () => {
              tipEl = undefined;
            };
          }}
        >
          {content()}
        </div>
      </Portal>
    </Show>
  );
};

export default TooltipHost;
