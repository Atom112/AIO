/**
 * Harness workbench page — the CLI-agent GUI compatibility layer.
 *
 * Workbench layout mirroring the chat page: collapsible left sidebar in the
 * project-workspace shape (every workspace of the selected CLI tool expands
 * into its topic submenu — no separate tool pane and no tool-less topic view)
 * and a right tab pane (topic tabs + the settings tab + conversation / empty
 * state). Which CLI tool runs the workbench is chosen with the sidebar's tool
 * dropdown above the workspace list. Tool configuration and custom-ACP
 * registration live in the embedded settings tab (a strip tab rendering the
 * same CLI-tools subpage as the settings page — no route change). Data flows
 * through core/store/harness; the global listeners (registered in Layout)
 * keep feeding it on any page.
 */
import { Component, batch, createEffect, createMemo, createSignal, onMount, Show } from 'solid-js';
import { Portal } from 'solid-js/web';
import {
  loadPanelCollapsed,
  loadPanelWidth,
  savePanelCollapsed,
  savePanelWidth,
} from '../../core/store/layout';
import { usePanelResize } from '../../shared/hooks/usePanelResize';
import {
  harnessAddWorkspace,
  harnessDeleteSession,
  harnessDetectTools,
  harnessListSessions,
  harnessConnectTopic,
  harnessListRunning,
  harnessListWorkspaces,
  harnessLoadMessages,
  harnessRemoveWorkspace,
  harnessRenameSession,
  harnessSendMessage,
  harnessStopSession,
} from '../../core/api/harness';
import {
  currentHarnessRun,
  currentHarnessTopicId,
  currentHarnessToolId,
  currentHarnessWorkspace,
  currentHarnessWorkspaceId,
  harnessClaudeMode,
  harnessHistoryRevision,
  harnessMessages,
  harnessRunStates,
  harnessSpawnPrefs,
  harnessNativeModel,
  harnessNativeThinking,
  harnessTools,
  harnessTurnErrors,
  harnessWorkspaces,
  harnessTopicsByWorkspace,
  restoreHarnessSelection,
  selectHarnessTopic,
  selectHarnessWorkspace,
  setHarnessWorkspaceTopics,
  dropHarnessWorkspaceTopics,
  setHarnessMessages,
  setHarnessRunStates,
  setHarnessTopics,
  setHarnessTools,
  setHarnessTurnErrors,
  setHarnessWorkspaces,
  type HarnessRunInfo,
  type HarnessTopic,
} from '../../core/store/harness';
import { t } from '../../core/i18n';
import { harnessNewSession } from '../../core/api/harness';
import Icon from '../../shared/components/Icon';
import { btnSecondarySm } from '../../shared/components/buttonStyles';
import WorkbenchTabPane from '../../shared/components/WorkbenchTabPane';
import type { PageTab } from '../../shared/components/PageTabStrip';
import HarnessSidebar from './components/HarnessSidebar';
import HarnessChatInterface from './components/HarnessChatInterface';
import HarnessAddWorkspaceModal from './components/HarnessAddWorkspaceModal';
import HarnessImportSessionModal from './components/HarnessImportSessionModal';
import HarnessInstructionModal from './components/HarnessInstructionModal';
import HarnessToolsSettings from '../settings/components/HarnessToolsSettings';
import {
  closeHarnessTab,
  closeHarnessTabsWhere,
  harnessTabs,
  openHarnessTab,
  pruneHarnessTabs,
  syncHarnessTabTitles,
  type HarnessOpenTab,
} from './harnessTabs';
import { getHarnessLogo } from './utils/harnessLogos';

const HarnessPage: Component = () => {
  // Tab key of the embedded settings tab (a topic id namespace never collides
  // with this fixed key: topic ids are numeric row ids).
  const SETTINGS_TAB_KEY = 'settings';
  /** The settings tab exists in the strip (chat-page model: it stays until closed). */
  const [settingsTabOpen, setSettingsTabOpen] = createSignal(false);
  /** The settings tab is the visible view (a topic tab can be selected without closing it). */
  const [settingsTabActive, setSettingsTabActive] = createSignal(false);
  // ===== Panel layout (same persistence/pattern as the chat page) =====
  const [leftPanelWidth, setLeftPanelWidth] = createSignal(loadPanelWidth('left'));
  const [isLeftCollapsed, setIsLeftCollapsed] = createSignal(loadPanelCollapsed('left'));
  const [inputMessage, setInputMessage] = createSignal('');
  const [sending, setSending] = createSignal(false);
  const [showAddWorkspace, setShowAddWorkspace] = createSignal(false);
  const [showImportSession, setShowImportSession] = createSignal(false);

  const [instructionTarget, setInstructionTarget] = createSignal<{
    toolId: string;
    toolName: string;
    workspacePath: string;
    workspaceName: string;
  } | null>(null);
  let pageRef: HTMLDivElement | undefined;

  const { isResizing, leftDragWidth, leftRevealMinPx, leftMinWidthPct, startLeftResize } =
    usePanelResize({
      chatPageRef: () => pageRef,
      isLeftCollapsed,
      setLeftCollapsed: (collapsed: boolean) => {
        setIsLeftCollapsed(collapsed);
        savePanelCollapsed('left', collapsed);
        if (!collapsed && leftPanelWidth() < 5) setLeftPanelWidth(18);
      },
      leftPanelWidth,
      setLeftPanelWidth: (v: number) => {
        setLeftPanelWidth(v);
        savePanelWidth('left', v);
      },
    });

  // Clamp to the fixed 230px floor so window shrinking cannot squeeze the panel below it.
  const displayLeftWidth = () => leftDragWidth() ?? Math.max(leftPanelWidth(), leftMinWidthPct());
  const leftPanelCollapsed = () => isLeftCollapsed() && leftDragWidth() === null;

  /** Currently selected tool row (undefined when the id points at a deleted tool). */
  const currentTool = createMemo(() => harnessTools().find((x) => x.id === currentHarnessToolId()));

  // ===== Initial load + selection restore + running reconciliation =====
  const loadMessages = async (topicId: string) => {
    const revision = harnessHistoryRevision(topicId);
    try {
      const messages = await harnessLoadMessages(topicId);
      // A session/load replay may have replaced the history while this read was
      // in flight; the replay is authoritative and the topic may also have changed.
      if (harnessHistoryRevision(topicId) !== revision) return;
      if (currentHarnessTopicId() !== topicId) return;
      setHarnessMessages(messages);
    } catch (e) {
      console.error('[harness] load messages failed:', e);
    }
  };

  // Activate a tab; when its tool/workspace vanished, drop it and follow the neighbour.
  function activateTab(tab: HarnessOpenTab) {
    const tool = harnessTools().find((x) => x.id === tab.toolId);
    const ws = harnessWorkspaces().find((w) => w.id === tab.workspaceId);
    if (!tool || !ws) {
      followTabRemoval(closeHarnessTabsWhere((x) => x.topicId === tab.topicId));
      return;
    }
    batch(() => {
      selectHarnessWorkspace(tab.workspaceId);
      selectHarnessTopic(tab.topicId);
    });
  }

  /**
   * Apply the neighbour returned by a tab-removal helper: switch context when a
   * different topic should become active, clear the current topic on null, and
   * leave the current selection alone when it survived.
   */
  function followTabRemoval(next: string | null) {
    const current = currentHarnessTopicId();
    if (next && next !== current) {
      const neighbor = harnessTabs().find((tab) => tab.topicId === next);
      if (neighbor) activateTab(neighbor);
      return;
    }
    if (!next) selectHarnessTopic(null);
  }

  onMount(async () => {
    try {
      const [statuses, workspaces] = await Promise.all([
        harnessDetectTools(),
        harnessListWorkspaces(),
      ]);
      setHarnessTools(statuses);
      setHarnessWorkspaces(workspaces);
    } catch (e) {
      console.error('[harness] initial load failed:', e);
    }
    // Running-runtime reconciliation (agents survive page navigation)
    try {
      const running = await harnessListRunning();
      if (running.length > 0) {
        const next: Record<string, HarnessRunInfo> = { ...harnessRunStates() };
        for (const id of running) next[id] = { state: 'running' };
        setHarnessRunStates(next);
      }
    } catch {
      /* backend cold start — nothing running */
    }

    // Restore persisted tabs: validate their tool/workspace and backend sessions.
    const toolIds = new Set(harnessTools().map((x) => x.id));
    const wsList = harnessWorkspaces();
    const groups = new Map<string, { toolId: string; workspacePath: string }>();
    for (const tab of harnessTabs()) {
      const ws = wsList.find((w) => w.id === tab.workspaceId && w.toolId === tab.toolId);
      if (!ws || !toolIds.has(tab.toolId)) continue;
      groups.set(`${tab.toolId}\u0000${tab.workspacePath}`, {
        toolId: tab.toolId,
        workspacePath: tab.workspacePath,
      });
    }
    const keep = new Set<string>();
    await Promise.all(
      [...groups.values()].map(async (group) => {
        try {
          const topics = await harnessListSessions(group.toolId, group.workspacePath);
          const ws = wsList.find(
            (w) => w.toolId === group.toolId && w.path === group.workspacePath,
          );
          if (ws) setHarnessWorkspaceTopics(ws.id, topics);
          syncHarnessTabTitles(topics);
          for (const topic of topics) keep.add(topic.id);
        } catch (e) {
          console.error('[harness] restore tab sessions failed:', e);
        }
      }),
    );
    pruneHarnessTabs(keep);

    // Restore last selection (workspace → topic; the tool choice rides along)
    const sel = restoreHarnessSelection();
    let activated = false;
    const ws = harnessWorkspaces().find((w) => w.id === sel.workspaceId);
    if (ws && harnessTools().some((x) => x.id === ws.toolId)) {
      try {
        const topics = await harnessListSessions(ws.toolId, ws.path);
        setHarnessWorkspaceTopics(ws.id, topics);
        syncHarnessTabTitles(topics);
        const selected = sel.topicId && topics.find((topic) => topic.id === sel.topicId);
        if (selected) {
          openHarnessTab(selected, ws.id);
          selectHarnessWorkspace(ws.id);
          selectHarnessTopic(selected.id);
          activated = true;
        } else if (topics.length > 0) {
          openHarnessTab(topics[0], ws.id);
          selectHarnessWorkspace(ws.id);
          selectHarnessTopic(topics[0].id);
          activated = true;
        }
      } catch (e) {
        console.error('[harness] restore topics failed:', e);
      }
    }
    // Selection had no usable topic: fall back to the first restored tab.
    if (!activated) {
      const first = harnessTabs()[0];
      if (first) activateTab(first);
    }
  });

  // ===== Topic list refresh on (tool, workspace) selection change =====
  // One shared effect loads the active workspace's topic list into both the
  // per-workspace map (sidebar submenus) and the legacy single-list mirror.
  createEffect(() => {
    const toolId = currentHarnessToolId();
    const wsId = currentHarnessWorkspaceId();
    if (!toolId || !wsId) return;
    const ws = harnessWorkspaces().find((w) => w.id === wsId && w.toolId === toolId);
    if (!ws) return;
    void (async () => {
      try {
        const topics = await harnessListSessions(ws.toolId, ws.path);
        if (currentHarnessWorkspaceId() !== wsId) return;
        setHarnessWorkspaceTopics(wsId, topics);
        setHarnessTopics(topics);
        syncHarnessTabTitles(topics);
        if (!currentHarnessTopicId() && topics.length > 0) {
          openHarnessTab(topics[0], wsId);
          selectHarnessTopic(topics[0].id);
        }
      } catch (e) {
        console.error('[harness] load topics failed:', e);
      }
    })();
  });

  // ===== Message load + eager connect on topic switch =====
  // Selecting a topic connects its agent immediately (spawn + handshake, no
  // prompt) so the live state and config controls appear at once instead of
  // on first send. 300ms debounce: skimming the topic list doesn't spawn
  // runtimes for topics merely passed through.
  let connectTimer: ReturnType<typeof setTimeout> | undefined;
  const connectTopic = async (topicId: string) => {
    const toolId = currentHarnessToolId();
    const tool = harnessTools().find((x) => x.id === toolId);
    if (!tool || tool.state === 'missing' || !toolId) return;
    const adapter = tool.adapter;
    const native = adapter === 'claude-native' || adapter === 'codex-native';
    try {
      await harnessConnectTopic(topicId, {
        permissionMode: adapter === 'claude-native' ? harnessClaudeMode() : undefined,
        model: native ? harnessNativeModel(toolId) : undefined,
        thinkingLevel: native ? harnessNativeThinking(toolId) : undefined,
        spawnOptionValues: harnessSpawnPrefs()[toolId],
      });
    } catch (e) {
      setHarnessTurnErrors({ ...harnessTurnErrors(), [topicId]: String(e) });
    }
  };
  createEffect(() => {
    const id = currentHarnessTopicId();
    if (!id) {
      setHarnessMessages([]);
      return;
    }
    void loadMessages(id);
    if (connectTimer) clearTimeout(connectTimer);
    connectTimer = setTimeout(() => void connectTopic(id), 300);
  });

  // ===== Actions =====
  const isBusy = () => {
    const run = currentHarnessRun();
    return sending() || run.state === 'running' || run.state === 'connecting';
  };

  const handleSend = async () => {
    const text = inputMessage().trim();
    const topicId = currentHarnessTopicId();
    if (!text || !topicId || isBusy()) return;
    const topic = harnessTopicsByWorkspace()[currentHarnessWorkspaceId() ?? '']?.find(
      (t) => t.id === topicId,
    );
    const firstTurn = !topic?.harnessSessionId;
    // Native adapters (claude-native / codex-native): apply the stored model +
    // thinking-level preferences at spawn time (ACP agents own their state).
    const toolId = currentHarnessToolId();
    const adapter = harnessTools().find((x) => x.id === toolId)?.adapter;
    const native = adapter === 'claude-native' || adapter === 'codex-native';
    // Claude Code native: apply the stored permission mode at spawn time.
    const mode =
      harnessTools().find((x) => x.id === 'claude')?.adapter === 'claude-native'
        ? harnessClaudeMode()
        : undefined;
    const prefs = {
      permissionMode: mode,
      model: native && toolId ? harnessNativeModel(toolId) : undefined,
      thinkingLevel: native && toolId ? harnessNativeThinking(toolId) : undefined,
      spawnOptionValues: toolId ? harnessSpawnPrefs()[toolId] : undefined,
    };
    setSending(true);
    setInputMessage('');
    try {
      const stored = await harnessSendMessage(topicId, text, prefs);
      setHarnessMessages([...harnessMessages(), stored]);
      if (firstTurn) {
        const title = text.slice(0, 24);
        patchWorkspaceTopics(topicId, { title });
        void harnessRenameSession(topicId, title).catch(() => undefined);
      }
    } catch (e) {
      setInputMessage(text); // restore the draft on failure
      setHarnessTurnErrors({ ...harnessTurnErrors(), [topicId]: String(e) });
    } finally {
      setSending(false);
    }
  };

  /** Update one topic in every list that holds it (mirror + per-workspace map). */
  const patchWorkspaceTopics = (topicId: string, patch: Partial<HarnessTopic>) => {
    const wsId = currentHarnessWorkspaceId();
    if (!wsId) return;
    const byWs = harnessTopicsByWorkspace()[wsId] ?? [];
    const updated = byWs.map((t) => (t.id === topicId ? { ...t, ...patch } : t));
    setHarnessWorkspaceTopics(wsId, updated);
    setHarnessTopics(updated);
    syncHarnessTabTitles(updated);
  };

  const handleStop = () => {
    const topicId = currentHarnessTopicId();
    if (topicId) void harnessStopSession(topicId).catch(console.error);
  };

  const handleImportedTopic = (topic: HarnessTopic) => {
    const wsId = currentHarnessWorkspaceId();
    if (wsId) {
      const list = harnessTopicsByWorkspace()[wsId] ?? [];
      if (!list.some((t) => t.id === topic.id)) setHarnessWorkspaceTopics(wsId, [topic, ...list]);
    }
    if (wsId) openHarnessTab(topic, wsId);
    selectHarnessTopic(topic.id);
    setShowImportSession(false);
  };

  const handleAddTopic = async (workspaceId?: string) => {
    const wsId = workspaceId ?? currentHarnessWorkspaceId();
    const ws = harnessWorkspaces().find((w) => w.id === wsId);
    if (!ws) return;
    try {
      const topic = await harnessNewSession(ws.toolId, ws.path, t('harness.topic.untitled'));
      const list = harnessTopicsByWorkspace()[ws.id] ?? [];
      setHarnessWorkspaceTopics(ws.id, [topic, ...list]);
      openHarnessTab(topic, ws.id);
      selectHarnessWorkspace(ws.id);
      selectHarnessTopic(topic.id);
    } catch (e) {
      console.error('[harness] new topic failed:', e);
    }
  };

  const handleRenameTopic = async (topicId: string, title: string) => {
    patchWorkspaceTopics(topicId, { title });
    try {
      await harnessRenameSession(topicId, title);
    } catch (e) {
      console.error('[harness] rename topic failed:', e);
    }
  };

  const handleDeleteTopic = async (topicId: string) => {
    try {
      await harnessDeleteSession(topicId);
    } catch (e) {
      console.error('[harness] delete topic failed:', e);
      return;
    }
    const wsId = currentHarnessWorkspaceId();
    if (wsId) {
      const remaining = (harnessTopicsByWorkspace()[wsId] ?? []).filter((t) => t.id !== topicId);
      setHarnessWorkspaceTopics(wsId, remaining);
      setHarnessTopics(remaining);
    }
    followTabRemoval(closeHarnessTab(topicId));
  };

  const handleRemoveWorkspace = async (workspaceId: string) => {
    try {
      await harnessRemoveWorkspace(workspaceId);
    } catch (e) {
      console.error('[harness] remove workspace failed:', e);
      return;
    }
    const wasCurrentWorkspace = currentHarnessWorkspaceId() === workspaceId;
    const remaining = harnessWorkspaces().filter((w) => w.id !== workspaceId);
    setHarnessWorkspaces(remaining);
    dropHarnessWorkspaceTopics(workspaceId);
    const next = closeHarnessTabsWhere((tab) => tab.workspaceId === workspaceId);
    followTabRemoval(next);
    if (!next && wasCurrentWorkspace) {
      selectHarnessWorkspace(remaining[0]?.id ?? null);
    }
  };

  const handleAddWorkspace = async (path: string, name?: string) => {
    const toolId = currentHarnessToolId();
    if (!toolId) return;
    const ws = await harnessAddWorkspace(toolId, path, name);
    if (!harnessWorkspaces().some((w) => w.id === ws.id)) {
      setHarnessWorkspaces([...harnessWorkspaces(), ws]);
    }
    selectHarnessWorkspace(ws.id);
  };

  const handleSelectTopic = (topic: HarnessTopic) => {
    const tab = harnessTabs().find((x) => x.topicId === topic.id);
    if (tab) activateTab(tab);
    else {
      const ws = currentHarnessWorkspace();
      if (ws) openHarnessTab(topic, ws.id);
      selectHarnessTopic(topic.id);
    }
  };

  const handleActivateTabKey = (key: string) => {
    if (key === SETTINGS_TAB_KEY) {
      setSettingsTabActive(true);
      return;
    }
    setSettingsTabActive(false);
    const tab = harnessTabs().find((x) => x.topicId === key);
    if (tab) activateTab(tab);
  };

  const handleCloseTabKey = (key: string) => {
    if (key === SETTINGS_TAB_KEY) {
      setSettingsTabOpen(false);
      setSettingsTabActive(false);
      return;
    }
    followTabRemoval(closeHarnessTab(key));
  };

  /**
   * Open the embedded settings tab: it renders in place of the conversation
   * (stays in the strip after switching to a topic tab — closing it is
   * explicit, chat-page model).
   */
  const openSettingsInTab = () => {
    setSettingsTabOpen(true);
    setSettingsTabActive(true);
  };

  /** Tab strip items: one tab per open harness topic + the settings tab. */
  const tabItems = (): PageTab[] => {
    const items: PageTab[] = harnessTabs().map((tab) => {
      const tool = harnessTools().find((x) => x.id === tab.toolId);
      const ws = harnessWorkspaces().find((w) => w.id === tab.workspaceId);
      const logo = getHarnessLogo(tab.toolId);
      return {
        key: tab.topicId,
        label: tab.title,
        title: `${tool?.name ?? tab.toolId} / ${ws?.name ?? tab.workspacePath} / ${tab.title}`,
        icon: logo ? (
          <img src={logo} alt="" class="w-4 h-4 shrink-0 object-contain" />
        ) : (
          <Icon name="terminal" size={14} class="shrink-0 text-[rgba(var(--text-base-rgb),0.5)]" />
        ),
        active: !settingsTabActive() && currentHarnessTopicId() === tab.topicId,
      };
    });
    if (settingsTabOpen()) {
      items.push({
        key: SETTINGS_TAB_KEY,
        label: t('settings.cliTools'),
        title: t('settings.cliTools'),
        icon: <Icon src="/icons/app-logo/settings-gear.svg" class="w-3.5 h-3.5 shrink-0" />,
        active: settingsTabActive(),
      });
    }
    return items;
  };

  const hasTool = () => !!currentTool();
  const hasWorkspace = () => !!currentHarnessWorkspace();

  return (
    <div
      class="h-full flex gap-[3px] px-[6px] pt-[1px] pb-[6px]"
      style={{ background: 'transparent' }}
      classList={{ 'is-resizing': isResizing() }}
      ref={pageRef}
    >
      <HarnessSidebar
        width={displayLeftWidth()}
        isCollapsed={leftPanelCollapsed()}
        revealMinPx={leftRevealMinPx()}
        minWidthPct={leftMinWidthPct()}
        onToggle={(e) => {
          e.stopPropagation();
          const next = !isLeftCollapsed();
          setIsLeftCollapsed(next);
          savePanelCollapsed('left', next);
          // Chat-page parity: expanding a panel whose remembered width collapsed
          // below the valid range restores the default instead of a sliver.
          if (!next && leftPanelWidth() < 5) {
            setLeftPanelWidth(18);
            savePanelWidth('left', 18);
          }
        }}
        onResize={(e) => startLeftResize(e)}
        isResizing={isResizing()}
        onSelectTopic={handleSelectTopic}
        onAddTopic={(workspaceId) => void handleAddTopic(workspaceId)}
        onImportSession={() => {
          const toolId = currentHarnessToolId();
          const ws = currentHarnessWorkspace();
          if (toolId && ws) setShowImportSession(true);
        }}
        onRenameTopic={(id, title) => void handleRenameTopic(id, title)}
        onDeleteTopic={(id) => void handleDeleteTopic(id)}
        onAddWorkspace={() => setShowAddWorkspace(true)}
        onRemoveWorkspace={(id) => void handleRemoveWorkspace(id)}
        onToolSettings={() => openSettingsInTab()}
        onOpenSettings={() => openSettingsInTab()}
        onEditInstruction={(workspaceId) => {
          const ws = harnessWorkspaces().find((w) => w.id === workspaceId);
          const tool = harnessTools().find((x) => x.id === ws?.toolId);
          if (ws && tool) {
            setInstructionTarget({
              toolId: tool.id,
              toolName: tool.name,
              workspacePath: ws.path,
              workspaceName: ws.name,
            });
          }
        }}
      />

      <WorkbenchTabPane
        tabs={tabItems()}
        onActivate={handleActivateTabKey}
        onClose={handleCloseTabKey}
      >
        <Show
          when={!settingsTabActive()}
          fallback={
            <div class="flex-1 min-h-0 overflow-y-auto">
              <HarnessToolsSettings />
            </div>
          }
        >
          <Show
            when={currentHarnessTopicId()}
            fallback={
              <div class="flex-1 flex flex-col items-center justify-center gap-3 px-6 text-center">
                <div class="text-sm text-[rgba(var(--text-base-rgb),0.55)]">
                  {hasTool() ? t('harness.chat.noTopic') : t('harness.chat.selectTool')}
                </div>
                <div class="flex items-center gap-3">
                  <Show when={!hasTool() || !hasWorkspace()}>
                    <button
                      class="text-xs text-pri hover:underline bg-transparent border-none cursor-pointer p-0"
                      onClick={() => setShowAddWorkspace(true)}
                    >
                      {t('harness.chat.addWorkspaceHint')}
                    </button>
                  </Show>
                  <Show when={hasTool() && hasWorkspace()}>
                    <button class={btnSecondarySm} onClick={() => void handleAddTopic()}>
                      <Icon name="plus" size={13} />
                      <span>{t('harness.topic.newTopic')}</span>
                    </button>
                  </Show>
                </div>
              </div>
            }
          >
            <HarnessChatInterface
              inputMessage={inputMessage()}
              setInputMessage={setInputMessage}
              isBusy={isBusy()}
              onSend={() => void handleSend()}
              onStop={handleStop}
              onOpenAddWorkspace={() => setShowAddWorkspace(true)}
            />
          </Show>
        </Show>
      </WorkbenchTabPane>

      <Show when={showAddWorkspace()}>
        <Portal>
          <HarnessAddWorkspaceModal
            onClose={() => setShowAddWorkspace(false)}
            onAdd={(path, name) =>
              void handleAddWorkspace(path, name).then(() => setShowAddWorkspace(false))
            }
          />
        </Portal>
      </Show>

      <Show when={instructionTarget()}>
        <Portal>
          <HarnessInstructionModal
            toolId={instructionTarget()!.toolId}
            toolName={instructionTarget()!.toolName}
            workspacePath={instructionTarget()!.workspacePath}
            workspaceName={instructionTarget()!.workspaceName}
            onClose={() => setInstructionTarget(null)}
          />
        </Portal>
      </Show>

      <Show when={showImportSession()}>
        <Portal>
          <HarnessImportSessionModal
            toolId={currentHarnessToolId()!}
            workspacePath={currentHarnessWorkspace()!.path}
            onClose={() => setShowImportSession(false)}
            onImported={handleImportedTopic}
          />
        </Portal>
      </Show>
    </div>
  );
};

export default HarnessPage;
