/**
 * Harness workbench page — the CLI-agent GUI compatibility layer.
 *
 * Workbench layout mirroring the chat page: collapsible left sidebar (topics
 * above, CLI tools below) and a right tab pane (topic tabs + conversation /
 * empty state). Data flows through core/store/harness; the global listeners
 * (registered in Layout) keep feeding it while the user is on any page.
 */
import { Component, batch, createEffect, createMemo, createSignal, onMount, Show } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import { Portal } from 'solid-js/web';
import {
  loadPanelCollapsed,
  loadPanelWidth,
  savePanelCollapsed,
  savePanelWidth,
} from '../../core/store/layout';
import { usePanelResize } from '../../shared/hooks/usePanelResize';
import { openToolSettingsTab } from '../../core/store/store';
import {
  harnessAddWorkspace,
  harnessDeleteCustomAgent,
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
  harnessTopics,
  harnessTools,
  harnessTurnErrors,
  harnessWorkspaces,
  harnessNativeModel,
  harnessNativeThinking,
  harnessSpawnPrefs,
  restoreHarnessSelection,
  selectHarnessTool,
  selectHarnessTopic,
  selectHarnessWorkspace,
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
import HarnessCustomAgentModal from './components/HarnessCustomAgentModal';
import HarnessImportSessionModal from './components/HarnessImportSessionModal';
import HarnessInstructionModal from './components/HarnessInstructionModal';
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
  const navigate = useNavigate();
  // ===== Panel layout (same persistence/pattern as the chat page) =====
  const [leftPanelWidth, setLeftPanelWidth] = createSignal(loadPanelWidth('left'));
  const [isLeftCollapsed, setIsLeftCollapsed] = createSignal(loadPanelCollapsed('left'));
  const [inputMessage, setInputMessage] = createSignal('');
  const [sending, setSending] = createSignal(false);
  const [showAddWorkspace, setShowAddWorkspace] = createSignal(false);
  const [showCustomAgent, setShowCustomAgent] = createSignal(false);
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

  // Clamp to the fixed 290px floor so window shrinking cannot squeeze the panel below it.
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

  /** Reload the tool availability list (built-ins + custom agents). */
  const reloadTools = async () => {
    try {
      const statuses = await harnessDetectTools();
      setHarnessTools(statuses);
    } catch (e) {
      console.error('[harness] reload tools failed:', e);
    }
  };

  /** Reload tools and workspaces together (after custom-tool removal). */
  const reloadToolsAndWorkspaces = async () => {
    try {
      const [statuses, workspaces] = await Promise.all([
        harnessDetectTools(),
        harnessListWorkspaces(),
      ]);
      setHarnessTools(statuses);
      setHarnessWorkspaces(workspaces);
    } catch (e) {
      console.error('[harness] reload tools/workspaces failed:', e);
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
      selectHarnessTool(tab.toolId);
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
          syncHarnessTabTitles(topics);
          for (const topic of topics) keep.add(topic.id);
        } catch (e) {
          console.error('[harness] restore tab sessions failed:', e);
        }
      }),
    );
    pruneHarnessTabs(keep);

    // Restore last selection (tool → workspace → topic)
    const sel = restoreHarnessSelection();
    let activated = false;
    if (sel.toolId && harnessWorkspaces().some((w) => w.toolId === sel.toolId)) {
      selectHarnessTool(sel.toolId);
      const ws = harnessWorkspaces().find((w) => w.id === sel.workspaceId);
      if (ws) {
        selectHarnessWorkspace(sel.workspaceId!);
        try {
          const topics = await harnessListSessions(ws.toolId, ws.path);
          setHarnessTopics(topics);
          syncHarnessTabTitles(topics);
          const selected = sel.topicId && topics.find((topic) => topic.id === sel.topicId);
          if (selected) {
            openHarnessTab(selected, ws.id);
            selectHarnessTopic(selected.id);
            activated = true;
          } else if (topics.length > 0) {
            openHarnessTab(topics[0], ws.id);
            selectHarnessTopic(topics[0].id);
            activated = true;
          }
        } catch (e) {
          console.error('[harness] restore topics failed:', e);
        }
      }
    }
    // Selection had no usable topic: fall back to the first restored tab.
    if (!activated) {
      const first = harnessTabs()[0];
      if (first) activateTab(first);
    }
  });

  // ===== Topic list refresh on (tool, workspace) selection change =====
  createEffect(() => {
    const toolId = currentHarnessToolId();
    const wsId = currentHarnessWorkspaceId();
    if (!toolId || !wsId) return;
    const ws = harnessWorkspaces().find((w) => w.id === wsId && w.toolId === toolId);
    if (!ws) return;
    void (async () => {
      try {
        const topics = await harnessListSessions(ws.toolId, ws.path);
        setHarnessTopics(topics);
        syncHarnessTabTitles(topics);
        if (!currentHarnessTopicId() && topics.length > 0) {
          openHarnessTab(topics[0], ws.id);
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
    const topic = harnessTopics().find((t) => t.id === topicId);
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
        const updated = harnessTopics().map((t) => (t.id === topicId ? { ...t, title } : t));
        setHarnessTopics(updated);
        syncHarnessTabTitles(updated);
        void harnessRenameSession(topicId, title).catch(() => undefined);
      }
    } catch (e) {
      setInputMessage(text); // restore the draft on failure
      setHarnessTurnErrors({ ...harnessTurnErrors(), [topicId]: String(e) });
    } finally {
      setSending(false);
    }
  };

  const handleStop = () => {
    const topicId = currentHarnessTopicId();
    if (topicId) void harnessStopSession(topicId).catch(console.error);
  };

  const handleImportedTopic = (topic: HarnessTopic) => {
    if (!harnessTopics().some((t) => t.id === topic.id)) {
      setHarnessTopics([topic, ...harnessTopics()]);
    }
    const ws = currentHarnessWorkspace();
    if (ws) openHarnessTab(topic, ws.id);
    selectHarnessTopic(topic.id);
    setShowImportSession(false);
  };

  const handleAddTopic = async () => {
    const toolId = currentHarnessToolId();
    const ws = currentHarnessWorkspace();
    if (!toolId || !ws) return;
    try {
      const topic = await harnessNewSession(toolId, ws.path, t('harness.topic.untitled'));
      setHarnessTopics([topic, ...harnessTopics()]);
      openHarnessTab(topic, ws.id);
      selectHarnessTopic(topic.id);
    } catch (e) {
      console.error('[harness] new topic failed:', e);
    }
  };

  const handleRenameTopic = async (topicId: string, title: string) => {
    const updated = harnessTopics().map((t) => (t.id === topicId ? { ...t, title } : t));
    setHarnessTopics(updated);
    syncHarnessTabTitles(updated);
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
    const remaining = harnessTopics().filter((t) => t.id !== topicId);
    setHarnessTopics(remaining);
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
    const next = closeHarnessTabsWhere((tab) => tab.workspaceId === workspaceId);
    followTabRemoval(next);
    if (!next && wasCurrentWorkspace) {
      selectHarnessWorkspace(remaining[0]?.id ?? null);
    }
  };

  const handleDeleteCustomAgent = (id: string, name: string) => {
    if (!confirm(t('harness.sidebar.deleteCustomConfirm', { name }))) return;
    void harnessDeleteCustomAgent(id)
      .then(async () => {
        await reloadToolsAndWorkspaces();
        const toolIds = new Set(harnessTools().map((x) => x.id));
        const wsIds = new Set(
          harnessWorkspaces()
            .filter((w) => toolIds.has(w.toolId))
            .map((w) => w.id),
        );
        const validTabIds = new Set(
          harnessTabs()
            .filter((tab) => toolIds.has(tab.toolId) && wsIds.has(tab.workspaceId))
            .map((tab) => tab.topicId),
        );
        followTabRemoval(pruneHarnessTabs(validTabIds));
      })
      .catch(console.error);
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
    const ws = currentHarnessWorkspace();
    if (!ws) return;
    openHarnessTab(topic, ws.id);
    const tab = harnessTabs().find((x) => x.topicId === topic.id);
    if (tab) activateTab(tab);
  };

  const handleActivateTabKey = (key: string) => {
    const tab = harnessTabs().find((x) => x.topicId === key);
    if (tab) activateTab(tab);
  };

  const handleCloseTabKey = (key: string) => {
    followTabRemoval(closeHarnessTab(key));
  };

  /** Tab strip items: one tab per open harness topic. */
  const tabItems = (): PageTab[] =>
    harnessTabs().map((tab) => {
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
        active: currentHarnessTopicId() === tab.topicId,
      };
    });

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
        onAddTopic={() => void handleAddTopic()}
        onImportSession={() => {
          const toolId = currentHarnessToolId();
          const ws = currentHarnessWorkspace();
          if (toolId && ws) setShowImportSession(true);
        }}
        onRenameTopic={(id, title) => void handleRenameTopic(id, title)}
        onDeleteTopic={(id) => void handleDeleteTopic(id)}
        onAddWorkspace={() => setShowAddWorkspace(true)}
        onRemoveWorkspace={(id) => void handleRemoveWorkspace(id)}
        onAddCustomAgent={() => setShowCustomAgent(true)}
        onDeleteCustomAgent={handleDeleteCustomAgent}
        onToolSettings={(toolId) => {
          navigate('/chat');
          openToolSettingsTab(toolId);
        }}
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

      <Show when={showCustomAgent()}>
        <Portal>
          <HarnessCustomAgentModal
            onClose={() => setShowCustomAgent(false)}
            onSaved={(agent) => {
              setShowCustomAgent(false);
              void reloadTools().then(() => selectHarnessTool(agent.id));
            }}
          />
        </Portal>
      </Show>
    </div>
  );
};

export default HarnessPage;
