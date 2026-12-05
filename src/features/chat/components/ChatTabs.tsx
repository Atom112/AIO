/**
 * @file ChatTabs.tsx
 * @description VSCode-style conversation tabs at the top-left of the chat main area:
 * recently opened topics (closeable, drag-and-drop reorderable) plus the settings
 * tab. Clicking a tab never reorders the strip; the active tab shares the page
 * background and merges into the content through concave fillets (index.css).
 */
import { Component, For, Show, createEffect, createSignal, onCleanup, onMount } from 'solid-js';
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
  moveRecentTopicTab,
  settingsTabOpen,
  settingsTabActive,
  setSettingsTabOpen,
  setSettingsTabActive,
  setRecentTopicTabs,
  activeSubagentView,
  closeSubagentViewTab,
  collectSubagents,
  openSubagentViews,
  openSubagentViewTab,
  setActiveSubagentView,
  type RecentTopicTab,
} from '../../../core/store/store';

const ChatTabs: Component = () => {
  const location = useLocation();
  const navigate = useNavigate();

  // ---- drag & drop reorder (HTML5 DnD; only conversation tabs) ----
  const [dragIndex, setDragIndex] = createSignal<number | null>(null);
  const [dropIndex, setDropIndex] = createSignal<number | null>(null);
  const [dropBefore, setDropBefore] = createSignal(true);

  const resetDrag = () => {
    setDragIndex(null);
    setDropIndex(null);
    setDropBefore(true);
  };

  /** Live title/project of a stored tab (ids resolve against the store, so renames apply). */
  const tabInfo = (tab: RecentTopicTab) => {
    const asst = datas.assistants.find((a) => a.id === tab.assistantId);
    const topic = asst?.topics.find((tp) => tp.id === tab.topicId);
    if (!asst || !topic) return null;
    const project = asst.projectId ? projects().find((p) => p.id === asst.projectId) : undefined;
    return { title: topic.name, project: project?.name };
  };

  // ---- Subagent tabs (peer tabs of the current topic's subagent views) ----
  // Labels derive live from the current topic: "topic name + subagent n" where
  // n is the subagent's position in the topic's chronological subagent list.
  const subagentTabInfo = (subagentId: string) => {
    const asst = datas.assistants.find((a) => a.id === currentAssistantId());
    const topic = asst?.topics.find((tp) => tp.id === currentTopicId());
    if (!topic) return null;
    const subs = collectSubagents(topic);
    const idx = subs.findIndex((s) => s.subagentId === subagentId);
    if (idx < 0) return null;
    return { label: t('chat.subagentTabTitle', { topic: topic.name, n: idx + 1 }) };
  };
  const isSubagentTabActive = (subagentId: string) =>
    !settingsTabActive() &&
    !projectSettingsTabActive() &&
    !toolSettingsTabActive() &&
    !activeProviderSettingsTabId() &&
    location.pathname === '/chat' &&
    activeSubagentView() === subagentId;

  // Record every conversation opened on /chat (switch, new topic, deep link).
  // Existing tabs keep their position (no VSCode-style "move to end").
  createEffect(() => {
    if (location.pathname !== '/chat') return;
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

  const isTopicActive = (tab: RecentTopicTab) =>
    !settingsTabActive() &&
    !projectSettingsTabActive() &&
    !toolSettingsTabActive() &&
    !activeProviderSettingsTabId() &&
    // A subagent view is the visible page: its own tab is active, not the topic's.
    !activeSubagentView() &&
    location.pathname === '/chat' &&
    currentAssistantId() === tab.assistantId &&
    currentTopicId() === tab.topicId;
  const isSettingsActive = () => settingsTabActive();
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
    // subagent tabs stay in the strip and can be re-activated at any time.
    setActiveSubagentView(null);
    await switchToTopic(tab.assistantId, tab.projectId ?? null, tab.topicId);
  };

  const closeSettingsTab = (e: MouseEvent) => {
    e.stopPropagation();
    const wasActive = isSettingsActive();
    setSettingsTabOpen(false);
    setSettingsTabActive(false);
    if (!wasActive) return;
    const remaining = recentTopicTabs();
    const last = remaining[remaining.length - 1];
    if (last) void openTopicTab(last);
    else navigate('/chat');
  };

  const closeTopicTab = (e: MouseEvent, tab: RecentTopicTab, index: number) => {
    e.stopPropagation();
    const wasActive = isTopicActive(tab);
    removeRecentTopicTab(tab.assistantId, tab.topicId);
    if (!wasActive) return;
    const remaining = recentTopicTabs();
    const next = remaining[index] ?? remaining[index - 1];
    if (next) void openTopicTab(next);
    else navigate('/chat');
  };

  const onTabDragStart = (e: DragEvent, index: number) => {
    setDragIndex(index);
    if (e.dataTransfer) {
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', String(index));
    }
  };

  const onTabDragOver = (e: DragEvent, index: number) => {
    if (dragIndex() === null) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    setDropIndex(index);
    setDropBefore(e.clientX < rect.left + rect.width / 2);
  };

  const onTabDrop = (e: DragEvent, index: number) => {
    e.preventDefault();
    const from = dragIndex();
    if (from === null) return;
    let to = index + (dropBefore() ? 0 : 1);
    if (from < to) to -= 1;
    moveRecentTopicTab(from, to);
    resetDrag();
  };

  const showDropBefore = (index: number) =>
    dragIndex() !== null && dropIndex() === index && dropBefore();
  const showDropAfter = (index: number) =>
    dragIndex() !== null && dropIndex() === index && !dropBefore();

  const closeProjectSettingsTabTab = (e: MouseEvent) => {
    e.stopPropagation();
    const wasActive = isProjectSettingsActive();
    closeProjectSettingsTab();
    if (!wasActive) return;
    const last = recentTopicTabs()[recentTopicTabs().length - 1];
    if (last) void openTopicTab(last);
    else navigate('/chat');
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
    const last = recentTopicTabs()[recentTopicTabs().length - 1];
    if (last) void openTopicTab(last);
    else navigate('/chat');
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
    const last = recentTopicTabs()[recentTopicTabs().length - 1];
    if (last) void openTopicTab(last);
    else navigate('/chat');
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
    // has applied the new active class.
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
    void location.pathname;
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
      {/* pl-4 + the shell's pl-0.5 (18px total) makes the first tab's 8px
          fillet meet the page's 10px top-left corner. */}
      <div
        ref={scrollerRef}
        class="tab-strip-scroll flex items-end gap-1 pl-4 pr-2 min-w-0 overflow-x-auto"
      >
        <For each={recentTopicTabs()}>
          {(tab, index) => (
            <Show when={tabInfo(tab)}>
              {(info) => (
                <div
                  class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] min-w-[120px] max-w-[220px] pl-3 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
                    isTopicActive(tab)
                      ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
                      : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
                  } ${dragIndex() === index() ? 'opacity-60' : ''}`}
                  title={info().project ? `${info().project} · ${info().title}` : info().title}
                  draggable={true}
                  onClick={() => {
                    if (dragIndex() !== null) return;
                    void openTopicTab(tab);
                  }}
                  onDragStart={(e) => onTabDragStart(e, index())}
                  onDragOver={(e) => onTabDragOver(e, index())}
                  onDrop={(e) => onTabDrop(e, index())}
                  onDragEnd={resetDrag}
                >
                  <Show when={showDropBefore(index())}>
                    <span class="absolute left-0 top-1 bottom-1 w-[2px] rounded bg-pri" />
                  </Show>
                  <Show when={showDropAfter(index())}>
                    <span class="absolute right-0 top-1 bottom-1 w-[2px] rounded bg-pri" />
                  </Show>
                  <span class="truncate flex-1">{info().title}</span>
                  {/* Always keep one conversation tab: closing the only one would
                      leave the page content without a tab to represent it. */}
                  <Show when={recentTopicTabs().length > 1}>
                    <button
                      type="button"
                      class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
                        isTopicActive(tab)
                          ? 'opacity-70 hover:opacity-100'
                          : 'opacity-0 group-hover:opacity-100'
                      }`}
                      title={t('common.close')}
                      aria-label={t('common.close')}
                      onMouseDown={(e) => e.stopPropagation()}
                      onClick={(e) => closeTopicTab(e, tab, index())}
                    >
                      <Icon name="x" size={11} />
                    </button>
                  </Show>
                </div>
              )}
            </Show>
          )}
        </For>
      </div>

      {/* Subagent tabs: one peer tab per opened subagent view of the current
          topic. Topic-scoped: switching topics clears them (ChatPage effect).
          Labels re-derive live, so a running subagent's name stays correct. */}
      <For each={openSubagentViews()}>
        {(subagentId) => (
          <Show when={subagentTabInfo(subagentId)}>
            {(info) => (
              <div
                class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] min-w-[120px] max-w-[220px] pl-3 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
                  isSubagentTabActive(subagentId)
                    ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
                    : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
                }`}
                title={info().label}
                onClick={() => openSubagentViewTab(subagentId)}
              >
                <span class="truncate flex-1">{info().label}</span>
                <button
                  type="button"
                  class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
                    isSubagentTabActive(subagentId)
                      ? 'opacity-70 hover:opacity-100'
                      : 'opacity-0 group-hover:opacity-100'
                  }`}
                  title={t('common.close')}
                  aria-label={t('common.close')}
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation();
                    closeSubagentViewTab(subagentId);
                  }}
                >
                  <Icon name="x" size={11} />
                </button>
              </div>
            )}
          </Show>
        )}
      </For>

      {/* Settings tab: opened from the sidebar; closable like a conversation tab. */}
      <Show when={settingsTabOpen()}>
        <div
          class={`chat-tab [app-region:no-drag] group relative flex items-center gap-1.5 shrink-0 h-[34px] pl-3.5 pr-1.5 text-[0.78rem] cursor-pointer select-none ${
            recentTopicTabs().length > 0 ? '-ml-2' : ''
          } ${
            isSettingsActive()
              ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
              : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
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
            class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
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
            recentTopicTabs().length > 0 && !settingsTabOpen() ? '-ml-2' : ''
          } ${
            isProjectSettingsActive()
              ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
              : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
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
            class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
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
            recentTopicTabs().length > 0 && !settingsTabOpen() && !projectSettingsTab()
              ? '-ml-2'
              : ''
          } ${
            isToolSettingsActive()
              ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
              : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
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
            class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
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
              recentTopicTabs().length > 0 &&
              !settingsTabOpen() &&
              !projectSettingsTab() &&
              !toolSettingsTab()
                ? '-ml-2'
                : ''
            } ${
              activeProviderSettingsTabId() === tab.providerId
                ? 'chat-tab-active text-[rgb(var(--text-base-rgb))]'
                : 'chat-tab-hover text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)]'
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
              class={`flex items-center justify-center w-5 h-5 shrink-0 rounded text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors ${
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
