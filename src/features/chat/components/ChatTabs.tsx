/**
 * @file ChatTabs.tsx
 * @description VSCode-style tabs at the top-left of the chat main area: recently
 * opened topics, subagent views and file diffs share one scrollable strip and
 * reorder freely by drag & drop; the settings tabs stay pinned after the strip.
 * Clicking a tab never reorders the strip; the active tab
 * shares the page background and merges into the content through concave fillets
 * (index.css).
 */
import {
  Component,
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  onMount,
  type JSX,
} from 'solid-js';
import { useLocation, useNavigate } from '@solidjs/router';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';
import { getLocalEngineProvider } from '../../../core/utils/models';
import { switchToTopic } from '../utils/topicActions';
import {
  currentAssistantId,
  currentTopicId,
  datas,
  projects,
  recentTopicTabs,
  recordRecentTopic,
  projectSettingsTab,
  projectSettingsTabActive,
  setProjectSettingsTabActive,
  closeProjectSettingsTab,
  toolSettingsTab,
  toolSettingsTabActive,
  setToolSettingsTabActive,
  closeToolSettingsTab,
  providerSettingsTabs,
  activeProviderSettingsTabId,
  setActiveProviderSettingsTabId,
  closeProviderSettingsTab,
  openProviderSettingsTab,
  harnessTools,
  modelsCatalog,
  providerConfigs,
  removeRecentTopicTab,
  settingsTabOpen,
  settingsTabActive,
  setSettingsTabOpen,
  setSettingsTabActive,
  setRecentTopicTabs,
  tabStripOrder,
  setTabStripOrder,
  activeSubagentView,
  closeSubagentViewTab,
  collectSubagents,
  isSameSubagentTab,
  isSubagentViewActiveFor,
  pruneSubagentViewTabs,
  setActiveSubagentView,
  subagentViewTabs,
  activeDiffTabId,
  setActiveDiffTabId,
  closeDiffTab,
  diffTabs,
  type DiffTab,
  type RecentTopicTab,
  type SubagentViewTab,
} from '../../../core/store/store';

// Topic-recording suppression: while > 0, the record-recent-topic effect below
// skips. openSubagentTab wraps its context switch in it so that showing a
// subagent tab never records (and thus never opens) its topic as a topic tab.
let topicRecordSuppressDepth = 0;

interface ChatTabsProps {
  /** Enter the context-free welcome view when the last tab (conversation or settings) closes. */
  onAllTabsClosed: () => void;
}

const ChatTabs: Component<ChatTabsProps> = (props) => {
  const location = useLocation();
  const navigate = useNavigate();

  // ---- Tab keys: one stable key per scrollable strip tab ----
  const topicKey = (tab: RecentTopicTab) => `topic:${tab.assistantId}/${tab.topicId}`;

  /** Open scroller tabs in canonical order (topics, subagent views, diffs). */
  const openTabKeys = (): string[] => {
    const keys: string[] = [];
    for (const tab of recentTopicTabs()) keys.push(topicKey(tab));
    for (const tab of subagentViewTabs())
      keys.push(`subagent:${tab.assistantId}/${tab.topicId}/${tab.subagentId}`);
    for (const tab of diffTabs()) keys.push(`diff:${tab.id}`);
    return keys;
  };

  /**
   * Display order: persisted keys that are still open, then any newly opened tab
   * appended in canonical order. The order is kind-agnostic, so a diff or
   * subagent tab can be dragged between conversation tabs. The pinned settings
   * tabs live outside this scroller and keep their fixed trailing position.
   */
  const orderedKeys = createMemo(() => {
    const open = openTabKeys();
    const openSet = new Set(open);
    const seen = new Set<string>();
    const merged: string[] = [];
    for (const key of tabStripOrder()) {
      if (openSet.has(key) && !seen.has(key)) {
        seen.add(key);
        merged.push(key);
      }
    }
    for (const key of open) {
      if (!seen.has(key)) {
        seen.add(key);
        merged.push(key);
      }
    }
    return merged;
  });

  // Write the reconciled order back so closed tabs are pruned and new tabs keep
  // their slot across remounts (the store persists the list for restarts).
  createEffect(() => {
    const merged = orderedKeys();
    const current = tabStripOrder();
    if (merged.length !== current.length || merged.some((key, i) => key !== current[i])) {
      setTabStripOrder(merged);
    }
  });

  // ---- Pointer-based reorder ----
  // Native HTML5 DnD cannot be used here: Tauri registers its own window drop
  // target for OS file drops, so in-page drags show the forbidden cursor and
  // never drop. Pointer events bypass that layer entirely.
  const [dragKey, setDragKey] = createSignal<string | null>(null);
  /** Single insertion slot (VSCode rule): boundary index over the non-dragged tabs, plus its indicator x. */
  const [dropSlot, setDropSlot] = createSignal<{ boundary: number; left: number } | null>(null);

  /** Left-button press that may still become a drag; below the threshold it stays a click. */
  let pressed: { key: string; x: number; y: number; moved: boolean } | null = null;
  const DRAG_THRESHOLD_PX = 4;

  /** Semi-transparent copy of the tab that follows the pointer while dragging. */
  let dragGhost: HTMLElement | null = null;

  const removeDragGhost = () => {
    dragGhost?.remove();
    dragGhost = null;
  };

  const placeDragGhost = (x: number, y: number) => {
    if (!dragGhost) return;
    dragGhost.style.transform = `translate3d(${x - dragGhost.offsetWidth / 2}px, ${y + 12}px, 0)`;
  };

  /** Clone the pressed tab into a floating copy (VSCode-style drag affordance). */
  const createDragGhost = (key: string) => {
    const source = scrollerRef
      ? [...scrollerRef.querySelectorAll<HTMLElement>('.chat-tab')].find(
          (tab) => tab.dataset.tabKey === key,
        )
      : undefined;
    if (!source) return;
    const rect = source.getBoundingClientRect();
    const ghost = source.cloneNode(true) as HTMLElement;
    ghost.removeAttribute('data-tab-key');
    ghost.classList.remove('chat-tab-active', 'chat-tab-hover', 'opacity-60');
    ghost.classList.add('chat-tab-drag-ghost');
    ghost.style.width = `${rect.width}px`;
    ghost.style.height = `${rect.height}px`;
    document.body.appendChild(ghost);
    dragGhost = ghost;
  };

  const resetDrag = () => {
    setDragKey(null);
    setDropSlot(null);
    removeDragGhost();
    document.body.style.cursor = '';
  };

  /**
   * Insert the dragged tab at a boundary computed over the other tabs: exactly
   * one slot per gap, so the same gap is never selectable from both neighbours.
   */
  const insertTabAt = (fromKey: string, boundary: number) => {
    const current = orderedKeys();
    const keys = current.filter((key) => key !== fromKey);
    keys.splice(Math.max(0, Math.min(boundary, keys.length)), 0, fromKey);
    if (keys.every((key, i) => key === current[i])) return;
    setTabStripOrder(keys);
  };

  /** Live title/project of a stored tab (ids resolve against the store, so renames apply). */
  const tabInfo = (tab: RecentTopicTab) => {
    const asst = datas.assistants.find((a) => a.id === tab.assistantId);
    const topic = asst?.topics.find((tp) => tp.id === tab.topicId);
    if (!asst || !topic) return null;
    const project = asst.projectId ? projects().find((p) => p.id === asst.projectId) : undefined;
    return { title: topic.name, project: project?.name };
  };

  // ---- Subagent tabs (independent peer tabs, not topic-scoped) ----
  // A tab lives until the user closes it or its topic/subagent data disappears.
  // Labels derive live from each tab's own topic: "topic name-Subagent n".
  const subagentTabInfo = (tab: SubagentViewTab) => {
    const asst = datas.assistants.find((a) => a.id === tab.assistantId);
    const topic = asst?.topics.find((tp) => tp.id === tab.topicId);
    if (!asst || !topic) return null;
    const subs = collectSubagents(topic);
    const idx = subs.findIndex((s) => s.subagentId === tab.subagentId);
    if (idx < 0) return null;
    return {
      label: t('chat.subagentTabTitle', { topic: topic.name, n: idx + 1 }),
      project: asst.projectId ? projects().find((p) => p.id === asst.projectId)?.name : undefined,
    };
  };
  // Prune tabs whose assistant/topic/subagent no longer exists (deleted data).
  // Skips while the assistant list is still loading from the backend — an empty
  // store at boot would prune every restored tab before the data arrives.
  // (The active-view fallback lives in the store's prune.)
  createEffect(() => {
    const assistants = datas.assistants;
    if (assistants.length === 0) return;
    pruneSubagentViewTabs((tab) => {
      const asst = assistants.find((a) => a.id === tab.assistantId);
      const topic = asst?.topics.find((tp) => tp.id === tab.topicId);
      return (
        !!asst && !!topic && collectSubagents(topic).some((s) => s.subagentId === tab.subagentId)
      );
    });
  });
  const isSubagentTabActive = (tab: SubagentViewTab) => {
    if (
      settingsTabActive() ||
      projectSettingsTabActive() ||
      toolSettingsTabActive() ||
      activeProviderSettingsTabId() ||
      activeDiffTabId()
    ) {
      return false;
    }
    if (location.pathname !== '/chat') return false;
    const active = activeSubagentView();
    if (!active) return false;
    return isSameSubagentTab(active, tab);
  };
  /** Activate a subagent tab: switch the topic context to the tab's own topic, then show it. */
  const openSubagentTab = async (tab: SubagentViewTab) => {
    if (location.pathname !== '/chat') navigate('/chat');
    // The chat page renders settings tabs with priority over the chat column;
    // activating a subagent tab must clear them (switchToTopic does this too,
    // but the same-topic case skips it, e.g. returning from a settings tab).
    setSettingsTabActive(false);
    setProjectSettingsTabActive(false);
    setToolSettingsTabActive(false);
    setActiveProviderSettingsTabId(null);
    setActiveDiffTabId(null);
    // switchToTopic resets the active view to the main conversation, so the
    // subagent view must be re-asserted after the switch — and the switch must
    // not record the topic as a topic tab (subagent tabs are independent peers
    // and never open or close other tabs).
    topicRecordSuppressDepth++;
    try {
      if (currentAssistantId() !== tab.assistantId || currentTopicId() !== tab.topicId) {
        await switchToTopic(tab.assistantId, tab.projectId ?? null, tab.topicId);
      }
      setActiveSubagentView(tab);
    } finally {
      topicRecordSuppressDepth--;
    }
  };

  // Record every conversation opened on /chat (switch, new topic, deep link).
  // Existing tabs keep their position (no VSCode-style "move to end").
  // Skipped while a subagent view is active or during a subagent tab's own
  // context switch: subagent tabs never open or close other tabs.
  createEffect(() => {
    if (location.pathname !== '/chat') return;
    if (topicRecordSuppressDepth > 0 || activeSubagentView()) return;
    const assistantId = currentAssistantId();
    const topicId = currentTopicId();
    if (!assistantId || !topicId) return;
    const asst = datas.assistants.find((a) => a.id === assistantId);
    if (!asst?.topics.some((tp) => tp.id === topicId)) return;
    recordRecentTopic({ assistantId, projectId: asst.projectId, topicId });
  });

  // Prune tabs whose topic/assistant no longer exists (deleted conversations).
  createEffect(() => {
    const assistants = datas.assistants;
    if (assistants.length === 0) return;
    setRecentTopicTabs((prev) => {
      const next = prev.filter((tab) =>
        assistants.some(
          (a) => a.id === tab.assistantId && a.topics.some((tp) => tp.id === tab.topicId),
        ),
      );
      return next.length === prev.length ? prev : next;
    });
  });

  // Topics, subagents and diff tabs share the scroller and can all precede the
  // settings tabs in the strip; the seam merge below must count every kind.
  const hasConversationTabs = () =>
    recentTopicTabs().length > 0 || subagentViewTabs().length > 0 || diffTabs().length > 0;
  const isTopicActive = (tab: RecentTopicTab) =>
    !settingsTabActive() &&
    !projectSettingsTabActive() &&
    !toolSettingsTabActive() &&
    !activeProviderSettingsTabId() &&
    !activeDiffTabId() &&
    // A subagent view of THIS topic is the visible page: its tab is active, not the topic's.
    !isSubagentViewActiveFor(tab.assistantId, tab.topicId) &&
    location.pathname === '/chat' &&
    currentAssistantId() === tab.assistantId &&
    currentTopicId() === tab.topicId;
  const isSettingsActive = () => settingsTabActive();
  const isDiffTabActive = (tab: DiffTab) =>
    !settingsTabActive() &&
    !projectSettingsTabActive() &&
    !toolSettingsTabActive() &&
    !activeProviderSettingsTabId() &&
    location.pathname === '/chat' &&
    activeDiffTabId() === tab.id;

  /** Show a diff tab in the main tab surface, clearing the other tab views. */
  const openDiffTabView = (tab: DiffTab) => {
    if (location.pathname !== '/chat') navigate('/chat');
    setSettingsTabActive(false);
    setProjectSettingsTabActive(false);
    setToolSettingsTabActive(false);
    setActiveProviderSettingsTabId(null);
    setActiveSubagentView(null);
    setActiveDiffTabId(tab.id);
  };
  const isProjectSettingsActive = () => projectSettingsTabActive();
  const isToolSettingsActive = () => toolSettingsTabActive();

  /** Live project name for the project-settings tab label. */
  const projectSettingsInfo = () => {
    const tab = projectSettingsTab();
    if (!tab) return null;
    const project = projects().find((p) => p.id === tab.projectId);
    const asst = datas.assistants.find((a) => a.id === tab.assistantId);
    return { name: project?.name ?? asst?.name ?? t('project.settings') };
  };

  /** Restore a conversation: switch project/assistant context, then activate the topic. */
  const openTopicTab = async (tab: RecentTopicTab) => {
    if (location.pathname !== '/chat') navigate('/chat');
    // Clicking a topic tab makes the main conversation the visible view; open
    // subagent and diff tabs stay in the strip and can be re-activated at any time.
    setActiveSubagentView(null);
    setActiveDiffTabId(null);
    await switchToTopic(tab.assistantId, tab.projectId ?? null, tab.topicId);
  };

  /** Rightmost topic tab in the visual strip (fallback after closing a singleton tab). */
  const lastTopicTab = (): RecentTopicTab | undefined => {
    const keys = orderedKeys();
    for (let i = keys.length - 1; i >= 0; i--) {
      if (keys[i].startsWith('topic:')) {
        return recentTopicTabs().find((tab) => topicKey(tab) === keys[i]);
      }
    }
    return undefined;
  };

  const closeSettingsTab = (e: MouseEvent) => {
    e.stopPropagation();
    const wasActive = isSettingsActive();
    setSettingsTabOpen(false);
    setSettingsTabActive(false);
    if (!wasActive) return;
    const last = lastTopicTab();
    if (last) void openTopicTab(last);
    else props.onAllTabsClosed();
  };

  const closeTopicTab = (e: MouseEvent, tab: RecentTopicTab) => {
    e.stopPropagation();
    const wasActive = isTopicActive(tab);
    const key = topicKey(tab);
    const keys = orderedKeys();
    const index = keys.indexOf(key);
    removeRecentTopicTab(tab.assistantId, tab.topicId);
    const remaining = recentTopicTabs();
    // The last conversation tab is gone even if another tab (diff/settings) is
    // currently visible: drop the topic/project context now, so closing that
    // other tab lands on the context-free welcome view instead of resurrecting
    // an untabbed conversation.
    if (remaining.length === 0) props.onAllTabsClosed();
    if (!wasActive) return;
    // Neighbour in visual order (right first, then left), not in the persisted
    // recent-tab order: the dragged strip order is what the user sees.
    const nextKey =
      keys.slice(index + 1).find((k) => k.startsWith('topic:')) ??
      keys
        .slice(0, index)
        .reverse()
        .find((k) => k.startsWith('topic:'));
    const next = nextKey ? remaining.find((item) => topicKey(item) === nextKey) : undefined;
    if (next) void openTopicTab(next);
  };

  const onTabPointerDown = (e: PointerEvent, key: string) => {
    if (e.button !== 0) return;
    // The close button owns its own click; never start a tab drag from it.
    if ((e.target as HTMLElement).closest('button')) return;
    pressed = { key, x: e.clientX, y: e.clientY, moved: false };
  };

  /**
   * VSCode rule: the insertion point is the first non-dragged tab whose centre
   * is right of the pointer, so every gap has exactly one slot and one line.
   * Hovering either neighbour of a gap lands on the same boundary.
   */
  const updateDropTarget = (x: number, y: number) => {
    const active = dragKey();
    const scroller = scrollerRef;
    if (!active || !scroller) {
      setDropSlot(null);
      return;
    }
    const strip = scroller.getBoundingClientRect();
    if (y < strip.top - 8 || y > strip.bottom + 8) {
      setDropSlot(null);
      return;
    }
    const others = [...scroller.querySelectorAll<HTMLElement>('.chat-tab[data-tab-key]')].filter(
      (tab) => tab.dataset.tabKey !== active,
    );
    if (others.length === 0) {
      setDropSlot(null);
      return;
    }
    let boundary = others.length;
    for (let i = 0; i < others.length; i++) {
      const rect = others[i].getBoundingClientRect();
      if (x < rect.left + rect.width / 2) {
        boundary = i;
        break;
      }
    }
    // Dropping back into its own slot changes nothing: show no target line.
    if (orderedKeys().indexOf(active) === boundary) {
      setDropSlot(null);
      return;
    }
    const left =
      boundary === 0
        ? others[0].offsetLeft - 3
        : boundary >= others.length
          ? others[others.length - 1].offsetLeft + others[others.length - 1].offsetWidth + 1
          : (others[boundary - 1].offsetLeft +
              others[boundary - 1].offsetWidth +
              others[boundary].offsetLeft) /
              2 -
            1;
    setDropSlot({ boundary, left });
  };

  const onWindowPointerMove = (e: PointerEvent) => {
    const press = pressed;
    if (!press) return;
    if ((e.buttons & 1) === 0) {
      pressed = null;
      resetDrag();
      return;
    }
    if (!press.moved) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < DRAG_THRESHOLD_PX) return;
      press.moved = true;
      setDragKey(press.key);
      createDragGhost(press.key);
      document.body.style.cursor = 'grabbing';
    }
    e.preventDefault();
    placeDragGhost(e.clientX, e.clientY);
    updateDropTarget(e.clientX, e.clientY);
  };

  const onWindowPointerUp = () => {
    const press = pressed;
    if (!press) return;
    pressed = null;
    if (!press.moved) {
      resetDrag();
      return;
    }
    const from = dragKey();
    const slot = dropSlot();
    resetDrag();
    if (from && slot) insertTabAt(from, slot.boundary);
    // The click that follows pointerup belongs to the drag, not to the tab:
    // swallow it in the capture phase before it can activate or close anything.
    const swallow = (event: MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      window.removeEventListener('click', swallow, true);
    };
    window.addEventListener('click', swallow, true);
    window.setTimeout(() => window.removeEventListener('click', swallow, true), 0);
  };

  const onWindowPointerCancel = () => {
    pressed = null;
    resetDrag();
  };

  const closeProjectSettingsTabTab = (e: MouseEvent) => {
    e.stopPropagation();
    const wasActive = isProjectSettingsActive();
    closeProjectSettingsTab();
    if (!wasActive) return;
    const last = lastTopicTab();
    if (last) void openTopicTab(last);
    else props.onAllTabsClosed();
  };

  /** Live tool name for the CLI-tool settings tab label. */
  const toolSettingsInfo = () => {
    const tab = toolSettingsTab();
    if (!tab) return null;
    return { name: harnessTools().find((tool) => tool.id === tab.toolId)?.name ?? tab.toolId };
  };

  const closeToolSettingsTabTab = (e: MouseEvent) => {
    e.stopPropagation();
    const wasActive = isToolSettingsActive();
    closeToolSettingsTab();
    if (!wasActive) return;
    const last = lastTopicTab();
    if (last) void openTopicTab(last);
    else props.onAllTabsClosed();
  };

  /** Live provider name for a provider-settings tab label. */
  const providerSettingsLabel = (providerId: string) =>
    providerConfigs()[providerId]?.displayName ??
    modelsCatalog()?.providers.find((provider) => provider.id === providerId)?.name ??
    getLocalEngineProvider(providerId)?.name ??
    providerId;

  const closeProviderTab = (e: MouseEvent, providerId: string, index: number) => {
    e.stopPropagation();
    const wasActive = activeProviderSettingsTabId() === providerId;
    const openTabs = providerSettingsTabs();
    closeProviderSettingsTab(providerId);
    if (!wasActive) return;
    // Closing the active tab selects the neighbouring provider tab; with none
    // left, return to the provider list (settings tab) or the last topic.
    const neighbour = openTabs[index + 1] ?? openTabs[index - 1];
    if (neighbour) {
      openProviderSettingsTab(neighbour.providerId);
      return;
    }
    if (settingsTabOpen()) {
      setSettingsTabActive(true);
      return;
    }
    const last = lastTopicTab();
    if (last) void openTopicTab(last);
    else props.onAllTabsClosed();
  };

  /** Common render data of one strip tab, resolved live from its key. */
  interface TabRenderInfo {
    active: boolean;
    title: string;
    label: string;
    icon?: JSX.Element;
    /** Sizing classes shared by the scroller tabs (topics, subagent views, diffs). */
    widthClass: string;
    truncate: boolean;
    activate: () => void;
    close: (e: MouseEvent) => void;
  }

  /**
   * Resolve one ordered key to everything its tab needs. Topics, subagent views
   * and diff tabs feed the same wrapper, which is what lets drag & drop reorder
   * across those kinds. Settings tabs stay pinned after the scroller.
   */
  const tabRenderInfo = (key: string): TabRenderInfo | null => {
    if (key.startsWith('topic:')) {
      const tab = recentTopicTabs().find((item) => topicKey(item) === key);
      if (!tab) return null;
      const info = tabInfo(tab);
      if (!info) return null;
      return {
        active: isTopicActive(tab),
        title: info.project ? `${info.project} · ${info.title}` : info.title,
        label: info.title,
        widthClass: 'min-w-[120px] max-w-[220px] pl-3',
        truncate: true,
        activate: () => void openTopicTab(tab),
        close: (e) => closeTopicTab(e, tab),
      };
    }
    if (key.startsWith('subagent:')) {
      const tab = subagentViewTabs().find(
        (item) => `subagent:${item.assistantId}/${item.topicId}/${item.subagentId}` === key,
      );
      if (!tab) return null;
      const info = subagentTabInfo(tab);
      if (!info) return null;
      return {
        active: isSubagentTabActive(tab),
        title: info.project ? `${info.project} · ${info.label}` : info.label,
        label: info.label,
        widthClass: 'min-w-[120px] max-w-[220px] pl-3',
        truncate: true,
        activate: () => void openSubagentTab(tab),
        close: (e) => {
          e.stopPropagation();
          closeSubagentViewTab(tab);
        },
      };
    }
    if (key.startsWith('diff:')) {
      const tab = diffTabs().find((item) => `diff:${item.id}` === key);
      if (!tab) return null;
      const label = tab.filePath.split(/[\\/]/).pop() || tab.filePath;
      return {
        active: isDiffTabActive(tab),
        title: tab.filePath,
        label,
        icon: <Icon name="file" size={12} class="shrink-0 text-[rgba(var(--text-base-rgb),0.5)]" />,
        widthClass: 'min-w-[120px] max-w-[220px] pl-3',
        truncate: true,
        activate: () => openDiffTabView(tab),
        close: (e) => {
          e.stopPropagation();
          closeDiffTab(tab.id);
        },
      };
    }
    return null;
  };

  // ---- Sliding active-tab indicator ----
  // The border/surface lives in one absolutely positioned element instead of on
  // each tab, so switching tabs can animate left/width from the old tab to the
  // new one. The tab content is raised above it (index.css); hover surfaces stay
  // below it.
  interface TabIndicatorState {
    left: number;
    width: number;
    visible: boolean;
    ready: boolean;
  }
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
    if (instant) {
      // Scroll/resize/width changes must track the tab immediately; only a tab
      // switch should animate left/width. Keep the no-transition class until
      // after the reposition has painted.
      setIndicatorInstant(true);
    } else {
      setIndicatorInstant(false);
    }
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
    activeResizeFresh = false;
    if (el && typeof ResizeObserver !== 'undefined') {
      activeResizeFresh = true;
      activeResize = new ResizeObserver(() => {
        // Deliveries start with an initial observation; that one belongs to the
        // switch itself and must not cancel its slide.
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
      // A partially scrolled active tab must not paint the indicator over the
      // settings tabs; hide it until the tab is fully inside its scrollport.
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
    // Depend on every signal that selects the active tab; measure after Solid
    // has applied the new active class. activeSubagentView + subagentViewTabs
    // cover the subagent tabs (a subagent tab switch changes nothing else).
    void currentAssistantId();
    void currentTopicId();
    void settingsTabActive();
    void projectSettingsTabActive();
    void toolSettingsTabActive();
    void providerSettingsTabs();
    void activeProviderSettingsTabId();
    void recentTopicTabs();
    void settingsTabOpen();
    void projectSettingsTab();
    void toolSettingsTab();
    void activeSubagentView();
    void subagentViewTabs();
    void diffTabs();
    void activeDiffTabId();
    // Reordering moves the active tab's DOM node; the indicator must follow.
    void tabStripOrder();
    void location.pathname;
    scheduleIndicator();
  });

  // Drag tracking lives on the window: the pointer leaves the pressed tab as
  // soon as the drag starts, and a release outside any tab must still end clean.
  onMount(() => {
    window.addEventListener('pointermove', onWindowPointerMove, { passive: false });
    window.addEventListener('pointerup', onWindowPointerUp);
    window.addEventListener('pointercancel', onWindowPointerCancel);
    onCleanup(() => {
      window.removeEventListener('pointermove', onWindowPointerMove);
      window.removeEventListener('pointerup', onWindowPointerUp);
      window.removeEventListener('pointercancel', onWindowPointerCancel);
      removeDragGhost();
      document.body.style.cursor = '';
    });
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
      {/* pl-4 + the shell's pl-0.5 (18px total) makes the first tab's 8px
          fillet meet the page's 10px top-left corner. */}
      <div
        ref={scrollerRef}
        class="tab-strip-scroll relative flex items-end gap-1 pl-4 pr-2 min-w-0 overflow-x-auto"
      >
        <For each={orderedKeys()}>
          {(key) => (
            <Show when={tabRenderInfo(key)}>
              {(info) => (
                <div
                  class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] pr-1.5 text-[0.78rem] cursor-pointer select-none ${info().widthClass} ${
                    info().active
                      ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
                      : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
                  } ${dragKey() === key ? 'opacity-60' : ''}`}
                  title={info().title}
                  data-tab-key={key}
                  onPointerDown={(e) => onTabPointerDown(e, key)}
                  onClick={() => info().activate()}
                >
                  {info().icon}
                  <span class={info().truncate ? 'truncate flex-1' : undefined}>
                    {info().label}
                  </span>
                  <button
                    type="button"
                    class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
                      info().active
                        ? 'opacity-70 hover:opacity-100'
                        : 'opacity-0 group-hover:opacity-100'
                    }`}
                    title={t('common.close')}
                    aria-label={t('common.close')}
                    onMouseDown={(e) => e.stopPropagation()}
                    onClick={(e) => {
                      e.stopPropagation();
                      info().close(e);
                    }}
                  >
                    <Icon name="x" size={11} />
                  </button>
                </div>
              )}
            </Show>
          )}
        </For>
        {/* One indicator for the one insertion boundary; never two edges of a gap. */}
        <Show when={dropSlot()}>
          {(slot) => (
            <span
              class="pointer-events-none absolute top-1 bottom-1 z-10 w-[2px] rounded bg-pri"
              style={{ left: `${slot().left}px` }}
            />
          )}
        </Show>
      </div>

      {/* Settings tab: opened from the sidebar; closable like a conversation tab. */}
      <Show when={settingsTabOpen()}>
        <div
          class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] pl-3.5 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
            hasConversationTabs() ? '-ml-2' : ''
          } ${
            isSettingsActive()
              ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
              : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
          }`}
          title={t('nav.settings')}
          onClick={() => {
            setSettingsTabOpen(true);
            setSettingsTabActive(true);
            setProjectSettingsTabActive(false);
            setToolSettingsTabActive(false);
            setActiveProviderSettingsTabId(null);
          }}
        >
          <Icon src="/icons/app-logo/settings-gear.svg" class="w-3.5 h-3.5 shrink-0" />
          <span>{t('nav.settings')}</span>
          <button
            type="button"
            class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
              isSettingsActive()
                ? 'opacity-70 hover:opacity-100'
                : 'opacity-0 group-hover:opacity-100'
            }`}
            title={t('common.close')}
            aria-label={t('common.close')}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={closeSettingsTab}
          >
            <Icon name="x" size={11} />
          </button>
        </div>
      </Show>

      {/* Project settings tab: one tab at a time, opened from a project's menu. */}
      <Show when={projectSettingsTab()}>
        <div
          class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] max-w-[260px] pl-3.5 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
            hasConversationTabs() && !settingsTabOpen() ? '-ml-2' : ''
          } ${
            isProjectSettingsActive()
              ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
              : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
          }`}
          title={
            projectSettingsInfo()
              ? `${projectSettingsInfo()!.name}-${t('project.settings')}`
              : t('project.settings')
          }
          onClick={() => {
            setSettingsTabActive(false);
            setProjectSettingsTabActive(true);
            setToolSettingsTabActive(false);
            setActiveProviderSettingsTabId(null);
          }}
        >
          <Icon src="/icons/app-logo/settings-gear.svg" class="w-3.5 h-3.5 shrink-0" />
          <span class="truncate">
            {projectSettingsInfo()
              ? `${projectSettingsInfo()!.name}-${t('project.settings')}`
              : t('project.settings')}
          </span>
          <button
            type="button"
            class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
              isProjectSettingsActive()
                ? 'opacity-70 hover:opacity-100'
                : 'opacity-0 group-hover:opacity-100'
            }`}
            title={t('common.close')}
            aria-label={t('common.close')}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={closeProjectSettingsTabTab}
          >
            <Icon name="x" size={11} />
          </button>
        </div>
      </Show>

      {/* CLI-tool settings tab: one tool at a time, opened from the Harness sidebar. */}
      <Show when={toolSettingsTab()}>
        <div
          class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] max-w-[260px] pl-3.5 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
            hasConversationTabs() && !settingsTabOpen() && !projectSettingsTab() ? '-ml-2' : ''
          } ${
            isToolSettingsActive()
              ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
              : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
          }`}
          title={
            toolSettingsInfo()
              ? `${toolSettingsInfo()!.name}-${t('nav.settings')}`
              : t('nav.settings')
          }
          onClick={() => {
            setSettingsTabActive(false);
            setProjectSettingsTabActive(false);
            setToolSettingsTabActive(true);
            setActiveProviderSettingsTabId(null);
          }}
        >
          <Icon src="/icons/app-logo/settings-gear.svg" class="w-3.5 h-3.5 shrink-0" />
          <span class="truncate">
            {toolSettingsInfo()
              ? `${toolSettingsInfo()!.name}-${t('nav.settings')}`
              : t('nav.settings')}
          </span>
          <button
            type="button"
            class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
              isToolSettingsActive()
                ? 'opacity-70 hover:opacity-100'
                : 'opacity-0 group-hover:opacity-100'
            }`}
            title={t('common.close')}
            aria-label={t('common.close')}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={closeToolSettingsTabTab}
          >
            <Icon name="x" size={11} />
          </button>
        </div>
      </Show>

      {/* Provider settings tabs: one per provider, opened from the provider list. */}
      <For each={providerSettingsTabs()}>
        {(tab, index) => (
          <div
            class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] max-w-[260px] pl-3.5 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
              index() === 0 &&
              hasConversationTabs() &&
              !settingsTabOpen() &&
              !projectSettingsTab() &&
              !toolSettingsTab()
                ? '-ml-2'
                : ''
            } ${
              activeProviderSettingsTabId() === tab.providerId
                ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
                : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
            }`}
            title={`${providerSettingsLabel(tab.providerId)}-${t('nav.settings')}`}
            onClick={() => {
              setSettingsTabActive(false);
              setProjectSettingsTabActive(false);
              setToolSettingsTabActive(false);
              openProviderSettingsTab(tab.providerId);
            }}
          >
            <Icon src="/icons/app-logo/settings-gear.svg" class="w-3.5 h-3.5 shrink-0" />
            <span class="truncate">
              {providerSettingsLabel(tab.providerId)}-{t('nav.settings')}
            </span>
            <button
              type="button"
              class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
                activeProviderSettingsTabId() === tab.providerId
                  ? 'opacity-70 hover:opacity-100'
                  : 'opacity-0 group-hover:opacity-100'
              }`}
              title={t('common.close')}
              aria-label={t('common.close')}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => closeProviderTab(e, tab.providerId, index())}
            >
              <Icon name="x" size={11} />
            </button>
          </div>
        )}
      </For>
    </div>
  );
};

export default ChatTabs;
