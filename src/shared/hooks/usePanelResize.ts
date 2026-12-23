/**
 * Panel drag-resize logic for the chat three-column layout.
 *
 * Left panel ("curtain" layout):
 * - Drag tracks the cursor 1:1 in BOTH directions, snapping only on release;
 * - "Curtain" reveal width: while narrowing, content is progressively clipped by
 *   the panel's left edge instead of reflowing (no empty transition frame);
 * - Release snap: pinned at minimum / inside the deadzone → collapse via the CSS
 *   transition; otherwise easeOutCubic-animate to >= 15% and remember (rAF).
 *
 * Right panel: plain percentage drag while expanded.
 */
import { createSignal, onCleanup, onMount, type Accessor } from 'solid-js';

/** Deps the hosting page component provides (persisted widths/collapse state stay in the component). */
export interface PanelResizeDeps {
  /** Layout root ref (clientWidth = percent basis; offsetWidth for the right panel). */
  chatPageRef: Accessor<HTMLDivElement | undefined>;
  isLeftCollapsed: Accessor<boolean>;
  /** Single entry point that sets + persists the left collapse flag (with width fallback). */
  setLeftCollapsed: (collapsed: boolean) => void;
  leftPanelWidth: Accessor<number>;
  setLeftPanelWidth: (v: number) => void;
  /** Fallback commit target for the right panel when the caller passes no onCommit. */
  setRightPanelWidth?: (v: number) => void;
  /** Horizontal padding sum of the left panel plus the 2px reveal safety margin; defaults to the legacy 38. */
  leftRevealInsetPx?: number;
}

/** Collapsed rail width of the left panel (kept in sync with ProjectSidebar). */
const LEFT_RAIL_WIDTH_PX = 54;
/** Narrowest expanded width of the left panel: a fixed pixel floor independent of window size. */
export const LEFT_MIN_WIDTH_PX = 290;
const LEFT_MAX_WIDTH_PCT = 30;
/** Release deadzone (px): dragging out less than this counts as not really opened → collapse on release. */
const LEFT_RELEASE_DEADZONE_PX = 12;

/**
 * Percentage basis for the left panel's CSS width: the page root's content box
 * (clientWidth minus horizontal padding), matching how CSS `width: %` resolves.
 */
const measureWidthBasisPx = (root: HTMLDivElement | undefined): number => {
  if (!root) return window.innerWidth;
  const style = getComputedStyle(root);
  const contentPx =
    root.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  return Math.max(contentPx, 1);
};

export function usePanelResize(deps: PanelResizeDeps) {
  const { chatPageRef, isLeftCollapsed, setLeftCollapsed, leftPanelWidth, setLeftPanelWidth } =
    deps;

  const [isResizing, setIsResizing] = createSignal(false);
  /** Live width preview (%) while dragging: rendered during tracking, cleared on release to fall back to the remembered leftPanelWidth */
  const [leftDragWidth, setLeftDragWidth] = createSignal<number | null>(null);
  /**
   * (Review fix H-3) Right-panel drag preview signal: same "preview signal +
   * commit on release" pattern as the left panel. Previously every mousemove
   * during a drag wrote rightPanelWidth directly, and its createEffect then
   * persisted with one localStorage.setItem per pixel (60-240 synchronous writes
   * per second). While dragging, only this preview updates; release commits
   * once into the persistent signal.
   */
  const [rightDragWidth, setRightDragWidth] = createSignal<number | null>(null);
  /**
   * "Curtain" layout width of the expanded content (px, = content-box width of the minimal 290px panel).
   * While narrowing, content neither reflows nor fades — it is progressively clipped by the panel's left
   * edge (curtain reveal), avoiding an empty transition frame with both content sets invisible.
   */
  const [leftRevealMinPx, setLeftRevealMinPx] = createSignal(0);
  /** Live page width basis (content box px); drives the fixed-pixel minimum expressed as a percentage. */
  const [leftBasePx, setLeftBasePx] = createSignal(window.innerWidth);
  /** Narrowest settled expanded width in percentage of the current page width (fixed 290px floor). */
  const leftMinWidthPct = () => (LEFT_MIN_WIDTH_PX / Math.max(leftBasePx(), 1)) * 100;
  /** rAF id of the release snap animation: cancelled when a new drag starts so it never fights the user's gesture */
  let leftSnapRaf: number | undefined;

  // Curtain-reveal target width: content-box width of the minimal expanded panel (horizontal padding sum
  // plus a 2px safety margin so content never overflows at 290px); the sidebar's reveal mask inverts the
  // same inset with the live minimum percentage to recover the container width.
  const leftRevealInsetPx = deps.leftRevealInsetPx ?? 38;
  onMount(() => {
    const updateMetrics = () => {
      setLeftBasePx(measureWidthBasisPx(chatPageRef()));
      setLeftRevealMinPx(Math.max(LEFT_MIN_WIDTH_PX - leftRevealInsetPx, 120));
    };
    updateMetrics();
    window.addEventListener('resize', updateMetrics);
    onCleanup(() => window.removeEventListener('resize', updateMetrics));
    onCleanup(() => {
      if (leftSnapRaf !== undefined) cancelAnimationFrame(leftSnapRaf);
    });
  });

  /**
   * Drag-resize the left panel: strict 1:1 cursor tracking in both expand and collapse directions; snap only on release.
   *
   * - Tracking origin: map the panel's "currently occupied pixel width" onto the cursor axis — the rail
   *   width when collapsed, the DOM-measured rendered width when expanded (the handle sits at the
   *   panel's right edge, so measuring guarantees zero first-frame displacement and no jump).
   *   Width delta = cursor delta, strictly 1:1;
   * - Percentage conversion uses the page content box, matching how CSS `width:%` resolves;
   * - Minimum width: tracking width never drops below the collapsed rail width, so the handle cannot
   *   be dragged to the far left and content never overflows;
   * - Release snap: pinned at the minimum or still inside the deadzone -> collapse; otherwise land at >= 290px and remember.
   */
  const startLeftResize = (e: MouseEvent) => {
    // user re-grabbed the handle: cancel the in-flight snap animation, the gesture takes over
    if (leftSnapRaf !== undefined) {
      cancelAnimationFrame(leftSnapRaf);
      leftSnapRaf = undefined;
    }
    const cssBase = measureWidthBasisPx(chatPageRef());
    const wasCollapsed = isLeftCollapsed();
    const doCollapse = (LEFT_RAIL_WIDTH_PX / cssBase) * 100; // narrowest tracking width (%)
    const minPct = (LEFT_MIN_WIDTH_PX / cssBase) * 100; // narrowest settled expanded width (%)
    const maxPct = Math.max(LEFT_MAX_WIDTH_PCT, minPct);
    // panel's current occupied pixel width: rail width when collapsed; measured when expanded (falls back to the remembered width if unmeasurable)
    const handleEl = e.currentTarget instanceof Element ? e.currentTarget : null;
    const measuredPx = handleEl?.parentElement?.getBoundingClientRect().width ?? 0;
    const basePx = wasCollapsed
      ? LEFT_RAIL_WIDTH_PX
      : measuredPx > 0
        ? measuredPx
        : (leftPanelWidth() / 100) * cssBase;
    // cursor axis zero point: cursor X minus this equals the width the panel should occupy
    const anchorX = e.clientX - basePx;
    setIsResizing(true);
    e.preventDefault();

    const handleMove = (moveEvent: MouseEvent) => {
      const pct = ((moveEvent.clientX - anchorX) / cssBase) * 100;
      setLeftDragWidth(Math.min(Math.max(pct, doCollapse), maxPct));
    };

    const stopResize = () => {
      document.removeEventListener('mousemove', handleMove);
      document.removeEventListener('mouseup', stopResize);
      const dragged = leftDragWidth();
      if (dragged === null) {
        setIsResizing(false);
        return; // pressed without dragging: keep as-is
      }
      const draggedPx = (dragged / 100) * cssBase;
      if (draggedPx <= LEFT_RAIL_WIDTH_PX + LEFT_RELEASE_DEADZONE_PX) {
        // pinned at the minimum / never really opened: snap back to the collapsed rail (via the CSS collapse transition)
        setLeftDragWidth(null);
        setIsResizing(false);
        setLeftCollapsed(true);
        return;
      }
      // Opened: ease the preview width to the snap target (>= 290px) with rAF.
      // Mask/padding/opacity follow each frame's width, so the ending has no hard clip or jump;
      // isResizing stays true (CSS transitions disabled) during it to avoid double smoothing.
      const target = Math.min(Math.max(dragged, minPct), maxPct);
      const durationMs = 250;
      const start = performance.now();
      const step = (now: number) => {
        const t = Math.min((now - start) / durationMs, 1);
        const eased = 1 - Math.pow(1 - t, 3); // easeOutCubic
        setLeftDragWidth(dragged + (target - dragged) * eased);
        if (t < 1) {
          leftSnapRaf = requestAnimationFrame(step);
          return;
        }
        leftSnapRaf = undefined;
        setLeftPanelWidth(target);
        setLeftCollapsed(false);
        setLeftDragWidth(null);
        setIsResizing(false);
      };
      leftSnapRaf = requestAnimationFrame(step);
    };

    document.addEventListener('mousemove', handleMove);
    // listen for mouseup immediately: a press-and-release on the handle without any mousemove still completes the snap
    document.addEventListener('mouseup', stopResize);
  };

  /** Drag-resize the right panel (preview while dragging; commit to the persisted width on release). */
  const startResizeRight = (e: MouseEvent, maxPct = 30, onCommit?: (width: number) => void) => {
    e.preventDefault();
    setIsResizing(true);
    const totalW = chatPageRef()?.offsetWidth ?? window.innerWidth;

    const handleMove = (moveEvent: MouseEvent) => {
      const pct = (moveEvent.clientX / totalW) * 100;
      // Preview only: no persistence writes until mouseup (H-3).
      setRightDragWidth(Math.min(Math.max(100 - pct, 15), maxPct));
    };

    const stopResize = () => {
      document.removeEventListener('mousemove', handleMove);
      document.removeEventListener('mouseup', stopResize);
      setIsResizing(false);
      const dragged = rightDragWidth();
      if (dragged !== null) {
        (onCommit ?? deps.setRightPanelWidth)?.(dragged);
        setRightDragWidth(null);
      }
    };

    document.addEventListener('mousemove', handleMove);
    document.addEventListener('mouseup', stopResize);
  };

  return {
    isResizing,
    leftDragWidth,
    leftRevealMinPx,
    leftMinWidthPct,
    rightDragWidth,
    startLeftResize,
    startResizeRight,
  };
}
