import {
  Component,
  createSignal,
  onMount,
  onCleanup,
  createEffect,
  on,
  Show,
  Suspense,
  lazy,
} from 'solid-js';
import {
  appendMessage,
  callLlmStream,
  generateImage,
  llmCreds,
  loadAssistants,
  queueUserMessage,
  hasActiveStream,
} from '../../core/api/chat';
import { registerChatUiListeners } from './hooks/chatEventListeners';
import {
  activeTitleGenTopicId,
  cancelActiveTitleGen,
  checkAndRename,
  checkAndSummarize,
} from './hooks/chatTurnEffects';
import { registerChatCommands } from './hooks/chatCommands';
import { usePanelResize } from '../../shared/hooks/usePanelResize';
import { useBtwQuestion } from './hooks/useBtwQuestion';
import { useAttachments } from './hooks/useAttachments';
import { useChatSend } from './hooks/useChatSend';
import {
  DEFAULT_ASST_ID,
  createTopic,
  handleStopGeneration,
  switchToChat,
  switchToProject,
  branchFromMessage,
} from './utils/topicActions';
import { useMessageSelection } from './hooks/useMessageSelection';
import { useCheckpointResume } from './hooks/useCheckpointResume';
import { useCollabHost } from './hooks/useCollabHost';
import { sanitizeLoadedAssistants } from './utils/interruptedCleanup';
import { buildOutgoingMessages, resolveOutgoingContent } from './utils/sendMessagePrep';
import { resolveProfileOverrides as resolveProfileOverridesShared } from './utils/profileOverrides';
import { handleSlashActionMessage, handleSlashPromptMessage } from './utils/slashHandlers';
import { cleanupFailedPlaceholder } from './utils/failedTurnCleanup';
import { autoDetectLsp, startLspServer } from '../../core/api/lsp';
import { useNavigate } from '@solidjs/router';
import {
  datas,
  setDatas,
  currentAssistantId,
  setCurrentAssistantId,
  currentTopicId,
  setCurrentTopicId,
  setCurrentProjectId,
  saveSingleAssistantToBackend,
  saveTopicCoreToBackend,
  Assistant,
  Topic,
  Message,
  PendingAttachment,
  selectedModel,
  setSelectedModel,
  resolveAssistantModel,
  modelKey,
  reasoningLevel,
  webSearchEnabled,
  pendingRenameRequest,
  setPendingRenameRequest,
  resolveAssistantSkills,
  currentProjectId,
  currentProject,
  customSubagentProfiles,
  isChatMode,
  projects,
  setShowProjectCreateModal,
  getLastAgentProjectId,
  initMcpServers,
  activeSubagentView,
  setActiveSubagentView,
  // CHAT-12: stream signals now live in core/store/stream.ts (module-level singletons)
  isThinking,
  setIsThinking,
  typingIndex,
  setTypingIndex,
  pendingApprovals,
  setPendingApprovals,
  pendingQuestions,
  setPendingQuestions,
  queuedUserMessages,
  appendQueuedUserMessage,
  removeQueuedUserMessage,
  activeDiffTabId,
  diffTabs,
  resetDiffTabs,
  settingsTabActive,
  setSettingsTabActive,
  projectSettingsTab,
  projectSettingsTabActive,
  setProjectSettingsTabActive,
  openProjectSettingsTab,
  toolSettingsTab,
  toolSettingsTabActive,
  setToolSettingsTabActive,
  activeProviderSettingsTabId,
  setActiveProviderSettingsTabId,
  persistenceError,
  setPersistenceError,
} from '../../core/store/store';
import { ToastBubble, useToast } from '../../shared/components/Toast';
// Panel layout persistence goes through the core/store/layout domain API, not raw localStorage.
import {
  loadPanelCollapsed,
  loadPanelWidth,
  savePanelCollapsed,
  savePanelWidth,
} from '../../core/store/layout';
import { unregisterCommand, resolveSlashCommand } from '../../core/shortcuts';
import { t } from '../../core/i18n';
import { isImageGenModel, modelSupportsReasoningEffort } from '../../core/utils/models';
import ProjectSidebar, { PROJECT_SIDEBAR_REVEAL_INSET_PX } from './components/ProjectSidebar';
import ProjectSettingsPanel from './components/ProjectSettingsPanel';
import HarnessToolConfigPage from '../settings/components/HarnessToolConfigPage';
import ProjectMcpTrustModal from './components/ProjectMcpTrustModal';
import ChatInterface from './components/ChatInterface';
import WelcomeScreen from './components/WelcomeScreen';
import ChatTabs from './components/ChatTabs';
import SubagentConversationView from './components/SubagentConversationView';
import DiffTabView from './components/DiffTabView';
import { Portal } from 'solid-js/web';
// ShareModal pulls jspdf + html-to-image (hundreds of KB) for a rarely-used modal;
// lazy keeps them off the chat route's critical bundle.
const ShareModal = lazy(() => import('./components/ShareModal'));
import ProblemsPanel from './components/ProblemsPanel';

// getModelContextWindow (and the turn-finalization effects checkAndRename /
// checkAndSummarize) moved to hooks/chatTurnEffects.ts — CHAT-12: the global stream
// listeners (registered from Layout) call them after `done`, so they must be
// module-level singletons instead of page-scope closures.

import { clearAllDiagnostics } from '../../core/store/diagnostics';
import {
  collabGuestTurn,
  collabRoom,
  refreshCollabRoom,
  resetCollabState,
  sendCollabPrompt,
} from '../../core/store/collab';
import { collabRoleFor } from '../../core/store/collabPolicy';
import { cloudSession } from '../../core/store/cloud';

let isFirstAppLaunch = true;

/**
 * Helper: create a new assistant object.
 * @param name - optional assistant name
 * @param id - optional explicit ID (reuses the existing ID when restoring from the database)
 * @returns Assistant with ID, name, system prompt, and no pre-created topic
 */
const createAssistant = (name?: string, id?: string): Assistant => ({
  id: id ?? Date.now().toString(), // generate a fresh timestamp ID when none is provided
  name: name || t('chat.newAssistant'), // default assistant name
  prompt: t('chat.defaultAssistantPrompt'), // default system prompt
  modelId: selectedModel() ? modelKey(selectedModel()!) : undefined, // inherit the active model (composite key) as the default model
  // with a project context, auto-enable the built-in filesystem MCP so agents work out of the box
  mcpServerIds: currentProjectId() ? ['__aio-filesystem__'] : [],
  skillIds: [],
  projectId: currentProjectId() ?? undefined, // linked project
  assistantType: id === DEFAULT_ASST_ID ? 'chat' : 'project',
  topics: [], // topics are created lazily on the first send
});

/**
 * Chat page root component.
 * Owns the three-column layout, all business logic, and state transitions.
 * @component
 */
// Settings is a tab of the chat shell; load it lazily so chat startup stays light.
const SettingsPageLazy = lazy(() => import('../settings/SettingsPage'));
// Provider details open as their own tab; keep the provider form out of the chat chunk.
const ProviderDetailLazy = lazy(() => import('../settings/ProviderDetailPage'));

const ChatPage: Component = () => {
  const settingsActive = () => settingsTabActive();
  const [leftPanelWidth, setLeftPanelWidth] = createSignal(loadPanelWidth('left')); // left Panel width percentage (topics + projects), default 18%, range 15%-30%
  const [isLeftCollapsed, setIsLeftCollapsed] = createSignal(loadPanelCollapsed('left')); // left panel collapsed state
  const [inputMessage, setInputMessage] = createSignal(''); // message text currently in the input box
  const [pendingFiles, setPendingFiles] = createSignal<PendingAttachment[]>([]); // files staged for sending (copied into the app attachment dir, not yet linked to a message)
  // CHAT-12: isThinking / typingIndex / pendingApprovals / pendingQuestions now live in
  // core/store/stream.ts — the global stream listeners drive them app-wide.
  const [isProcessing, setIsProcessing] = createSignal(false); // whether a file is being processed (drives the file-parsing loading state)
  const [isDragging, setIsDragging] = createSignal(false); // whether files are being dragged over the window (drives drag-state styling)
  /** Context-free welcome view shown after the last tab closes: no project, topic, input or starter cards. */
  const [homeView, setHomeView] = createSignal(false);
  // Any concrete selection (topic/project/new draft) leaves the context-free home view.
  createEffect(() => {
    if (currentAssistantId() || currentTopicId()) setHomeView(false);
  });
  const [editingTopicId, setEditingTopicId] = createSignal<string | null>(null); // ID of the topic whose name is being edited; null when not editing
  // New-topic view is a local draft: it is not in datas (and therefore not in the
  // sidebar) until the first message is sent.
  const [draftTopic, setDraftTopic] = createSignal<Topic | null>(null);
  let draftAssistantId: string | null = null;
  // tool calls awaiting user approval
  /** Page root element ref, used to compute relative positions while resizing panels */
  let chatPageRef: HTMLDivElement | undefined;
  /**
   * Compute the left panel display width.
   * @returns {number} live tracking width while dragging, otherwise the remembered width (collapsed state is rendered as rail width by the child component)
   */
  const displayLeftWidth = () => leftDragWidth() ?? leftPanelWidth();
  /**
   * Whether the left panel currently renders as the collapsed rail.
   * During tracking (leftDragWidth non-null) it always renders expanded, so dragging
   * out from the rail is truly cursor-driven instead of popping open via CSS on release.
   */
  const leftPanelCollapsed = () => isLeftCollapsed() && leftDragWidth() === null;

  // Legacy: old drag code could persist intermediate widths < 15% to localStorage; restore the default when expanded
  createEffect(() => {
    if (!isLeftCollapsed() && leftPanelWidth() < 15) setLeftPanelWidth(18);
  });

  // Selecting another assistant/topic is a navigation away from the project /
  // tool / provider settings tabs; the tabs remain in the strip, but their panel
  // stops overlaying the chat. `on` keeps this effect from subscribing to the
  // active flags themselves (which would immediately deactivate a panel the user
  // just opened).
  createEffect(
    on(
      [currentAssistantId, currentTopicId],
      () => {
        setProjectSettingsTabActive(false);
        setToolSettingsTabActive(false);
        setActiveProviderSettingsTabId(null);
      },
      { defer: true },
    ),
  );

  // Curtain-reveal target width: content-box width of the 15% minimal panel (padding sum plus a 2px
  // safety margin so content never overflows at 15%); ProjectSidebar inverts the same inset.
  // See usePanelResize's leftRevealInsetPx.

  /**
   * Set the left panel collapsed state and persist it (single entry point for collapse/expand, with width fallback).
   * @param collapsed - target collapsed state
   */
  const setLeftCollapsed = (collapsed: boolean) => {
    setIsLeftCollapsed(collapsed);
    savePanelCollapsed('left', collapsed);
    if (!collapsed && leftPanelWidth() < 5) {
      setLeftPanelWidth(18);
    }
  };

  const { isResizing, leftDragWidth, leftRevealMinPx, startLeftResize } = usePanelResize({
    chatPageRef: () => chatPageRef,
    isLeftCollapsed,
    setLeftCollapsed,
    leftPanelWidth,
    setLeftPanelWidth,
    leftRevealInsetPx: PROJECT_SIDEBAR_REVEAL_INSET_PX,
  });

  /** Active diff tab in the main tab surface; undefined means the chat/settings view shows instead. */
  const activeDiffTab = () => {
    const id = activeDiffTabId();
    return id ? diffTabs().find((tab) => tab.id === id) : undefined;
  };

  /**
   * Toggle the left panel collapsed state.
   * @param {MouseEvent} e - mouse event
   */
  const toggleLeft = (e: MouseEvent) => {
    e.stopPropagation(); // prevent triggering the drag
    setLeftCollapsed(!isLeftCollapsed());
  };

  /**
   * Currently selected assistant object.
   * @returns Assistant | undefined
   */
  const currentAssistant = () => datas.assistants.find((a) => a.id === currentAssistantId());

  /**
   * Currently active topic object.
   * @returns Topic | null
   */
  const activeTopic = () => {
    const draft = draftTopic();
    if (draft && draft.id === currentTopicId()) return draft;
    const asst = currentAssistant();
    if (!asst) return null;
    return asst.topics.find((t: Topic) => t.id === currentTopicId()) || asst.topics[0] || null;
  };

  /**
   * Topic of the active subagent tab, resolved from the store (independent of
   * the current topic context). Clicking a subagent tab switches the context,
   * but this keeps the view correct even while that switch is in flight.
   * @returns Topic | null
   */
  const activeSubagentTopic = () => {
    const tab = activeSubagentView();
    if (!tab) return null;
    const asst = datas.assistants.find((a) => a.id === tab.assistantId);
    return asst?.topics.find((t: Topic) => t.id === tab.topicId) ?? null;
  };

  /**
   * Enter the context-free welcome view (all tabs closed): no project/topic
   * selection, no composer and no starter cards. Any later selection leaves it.
   */
  const enterHome = () => {
    setDraftTopic(null);
    draftAssistantId = null;
    setInputMessage('');
    setPendingFiles([]);
    setActiveSubagentView(null);
    setCurrentProjectId(null);
    setCurrentAssistantId(null);
    setCurrentTopicId(null);
    setHomeView(true);
  };

  /** Enter the welcome/new-topic view without persisting an empty topic. */
  const startNewTopicDraft = () => {
    let asstId = currentAssistantId();
    // From the context-free home view, a new topic explicitly starts a plain-chat topic.
    if (!asstId) {
      asstId = DEFAULT_ASST_ID;
      setCurrentProjectId(null);
      setCurrentAssistantId(asstId);
    }
    const draft = createTopic();
    draftAssistantId = asstId;
    setDraftTopic(draft);
    setCurrentTopicId(draft.id);
  };

  /** Turn the draft into a real topic row once the user actually sends content. */
  const materializeDraftTopic = async (provisionalName?: string): Promise<Topic | null> => {
    const current = draftTopic();
    const asstId = currentAssistantId();
    if (!current || !asstId || current.id !== currentTopicId()) return null;
    const draft: Topic = provisionalName
      ? { ...current, name: provisionalName.trim().replace(/\s+/g, ' ').slice(0, 24) }
      : current;
    const asst = datas.assistants.find((a) => a.id === asstId);
    if (!asst) return null;
    if (!asst.topics.some((topic) => topic.id === draft.id)) {
      setDatas(
        'assistants',
        (a) => a.id === asstId,
        'topics',
        (prev) => [...prev, draft],
      );
    }
    setDraftTopic(null);
    await saveTopicCoreToBackend(asstId, draft.id);
    // A topic switch during the write aborts the send; remove the empty row again.
    if (currentAssistantId() !== asstId || currentTopicId() !== draft.id) {
      setDatas(
        'assistants',
        (a) => a.id === asstId,
        'topics',
        (prev) => prev.filter((topic) => topic.id !== draft.id),
      );
      return null;
    }
    return draft;
  };

  // Drop a draft as soon as the user selects any real topic or switches assistant.
  createEffect(
    on(currentTopicId, (id) => {
      const draft = draftTopic();
      if (draft && draft.id !== id) setDraftTopic(null);
    }),
  );
  createEffect(
    on(currentAssistantId, (id) => {
      if (draftTopic() && draftAssistantId !== id) setDraftTopic(null);
    }),
  );

  const { btwOverlays, openBtwQuestion, dismissBtwOverlay } = useBtwQuestion({
    selectedModel,
    currentAssistant,
    activeTopic,
    projectInfo: () => {
      const project = currentProject();
      return project ? { path: project.path, name: project.name } : null;
    },
    projectId: currentProjectId,
    webSearchEnabled,
    isChatMode,
  });

  const { handleFileUpload } = useAttachments({
    setPendingFiles,
    setIsProcessing,
  });
  const { startAgentTurn } = useChatSend({
    selectedModel,
    currentAssistantId,
    currentTopicId,
    currentProjectId,
    webSearchEnabled,
    reasoningLevel,
    setIsThinking,
    setTypingIndex,
  });

  /** Topic shown in the share modal: prefer the ID set from the topic context menu, otherwise the active topic */
  const slashDeps = {
    currentAssistant,
    activeTopic,
    startAgentTurn,
  };

  const {
    isSelectingMessages,
    selectedMessageIds,
    showShareModal,
    shareTopic,
    enterSelectionMode,
    handleToggleMessage,
    handleSelectAll,
    handleCancelSelection,
    handleConfirmSelection,
    closeShareModal,
  } = useMessageSelection({ currentAssistant, activeTopic });
  const { activeCheckpoint, handleResumeTurn } = useCheckpointResume({ startAgentTurn });

  // Per-profile model overrides live in the shared util (utils/profileOverrides.ts):
  // the collaboration host path and the turn-done follow-up listener resolve them
  // through the same function.
  const resolveProfileOverrides = resolveProfileOverridesShared;

  /** Collaboration host orchestration: runs a guest prompt under the forced-approval policy. */
  const { approveGuestPrompt, rejectGuestPrompt, publishApprovalDecision } = useCollabHost({
    activeTopic,
    currentAssistant,
    agentMode: () => currentAssistant()?.agentMode || 'off',
    skills: () => {
      const asst = currentAssistant();
      return asst ? resolveAssistantSkills(asst) : [];
    },
    profileModelOverrides: resolveProfileOverrides,
    customSubagentProfiles,
    startAgentTurn,
    reasoningLevel,
    webSearchEnabled,
    isChatMode,
    projectInfo: () => {
      const project = currentProject();
      return project ? { path: project.path, name: project.name } : null;
    },
  });

  // Follow the room of the visible conversation: the host's strip and a guest's banner both
  // read this, and switching topics must never keep a previous room's state on screen.
  createEffect(
    on(
      () => currentTopicId(),
      (topicId) => {
        if (topicId) void refreshCollabRoom(topicId);
        else resetCollabState();
      },
    ),
  );

  /**
   * Send-message flow.
   * Covers file handling, API calls, and state updates
   */
  const handleSendMessage = async () => {
    const currentMdl = selectedModel();
    const asstObj = currentAssistant();

    // precondition check: model and assistant must exist; a topic can be created on send.
    if (!currentMdl || !asstObj) return;

    const userInput = inputMessage().trim();
    const files = pendingFiles();

    // A turn is running for THIS stream: queue the message (omp steering) instead of
    // dropping it — the backend loop injects it before the next LLM call. Only plain
    // text queues; slash commands keep their priority (interception below /btw first),
    // and attachments mid-turn stay unsupported (v1 boundary: the queue is text-only).
    if (isThinking()) {
      if (!userInput.startsWith('/btw')) {
        const asstIdQ = currentAssistantId();
        const topicIdQ = currentTopicId();
        if (
          userInput &&
          !userInput.startsWith('/') &&
          files.length === 0 &&
          asstIdQ &&
          topicIdQ &&
          hasActiveStream(asstIdQ, topicIdQ)
        ) {
          // Persist as a normal user row FIRST (frontend owns transcript writes),
          // then enqueue on the backend for round-boundary injection.
          const queuedMsg: Message = {
            id: crypto.randomUUID(),
            role: 'user',
            content: userInput,
            displayText: userInput,
          };
          try {
            await appendMessage(topicIdQ, queuedMsg);
          } catch (err) {
            alert(`${t('error.save')}\n${err}`);
            return;
          }
          setDatas(
            'assistants',
            (a: Assistant) => a.id === asstIdQ,
            'topics',
            (tp: Topic) => tp.id === topicIdQ,
            'history',
            (h: Message[]) => [...h, queuedMsg],
          );
          await queueUserMessage(asstIdQ, topicIdQ, userInput);
          appendQueuedUserMessage(asstIdQ, topicIdQ, userInput);
          setInputMessage('');
        }
        // Plain return for: / commands, attachments, no active stream for this topic
        // (isThinking left over from another topic's stream), or empty input — the
        // composer keeps the text, exactly the pre-queue behavior.
        return;
      }
      // /btw falls through: handled by the slash interception below.
    }

    // require text input or file attachments
    if (!userInput && files.length === 0) return;

    // A mode with no topics still accepts the first message: start a draft, then
    // promote it. Empty input above never reaches this point.
    if (!activeTopic() && !draftTopic()) startNewTopicDraft();
    if (draftTopic()?.id === currentTopicId()) {
      const provisionalName = userInput.startsWith('/') ? undefined : userInput;
      const materialized = await materializeDraftTopic(provisionalName);
      if (!materialized) return;
    }

    // ---- collaboration guest branch ----
    // An approved `control` guest never runs a model call locally: the prompt is queued for
    // the host, whose app executes it with forced tool approvals. Slash commands, attachments
    // and local placeholders are deliberately out of scope for a room prompt.
    if (collabRoleFor(activeTopic(), cloudSession(), collabRoom()) === 'controller') {
      if (!userInput) return;
      if (files.length > 0) {
        alert(t('chat.collab.textOnly'));
        return;
      }
      if (collabGuestTurn() === 'pending' || collabGuestTurn() === 'running') return;
      setInputMessage('');
      await sendCollabPrompt(userInput);
      return;
    }

    // ---- slash command interception ----
    if (userInput.startsWith('/')) {
      const resolved = resolveSlashCommand(userInput);
      if (resolved) {
        // /btw handled separately: answer immediately from the current context without interrupting the main agent
        if (resolved.command.id === 'slash-btw') {
          const question = resolved.args || '';
          openBtwQuestion(question);
          setInputMessage('');
          setPendingFiles([]);
          return;
        }
        if (resolved.resolvedBody) {
          handleSlashPromptMessage(slashDeps, resolved);
        } else {
          handleSlashActionMessage(resolved);
        }
        setInputMessage('');
        setPendingFiles([]);
        return;
      }
      // unrecognized slash command — show feedback and do not send to the LLM
      const unknownAsstId = currentAssistantId();
      const unknownTopicId = currentTopicId();
      if (unknownAsstId && unknownTopicId) {
        setDatas(
          'assistants',
          (a: any) => a.id === unknownAsstId,
          'topics',
          (t: any) => t.id === unknownTopicId,
          'history',
          (h: any[]) => [
            ...h,
            {
              id: crypto.randomUUID(),
              role: 'user' as const,
              content: userInput,
              displayText: userInput,
            },
            {
              id: crypto.randomUUID(),
              role: 'assistant' as const,
              content: t('slash.feedback.unknown', { command: userInput }),
            },
          ],
        );
      }
      setInputMessage('');
      setPendingFiles([]);
      return;
    }

    const asstId = currentAssistantId();
    const topicId = currentTopicId();
    if (!asstId || !topicId) return;

    // ---- auto vision analysis + outgoing-message assembly ----
    // (extracted to utils/sendMessagePrep: resolveOutgoingContent + buildOutgoingMessages)
    const { outgoingText, outgoingFiles } = await resolveOutgoingContent(
      currentMdl,
      files,
      userInput,
      setIsThinking,
    );

    // Re-read after the vision await: the user may have switched topic/assistant meanwhile
    const currentAsst = currentAssistant();
    const currentTopic = activeTopic();
    if (!currentAsst || !currentTopic) return;
    // The user switched topic/assistant during the vision await: sending now would
    // persist the reply into the old topic while assembling from the new history.
    // Bail — the composer still holds the input (it is cleared only after the send
    // commits), so nothing is lost.
    if (currentAsst.id !== asstId || currentTopic.id !== topicId) return;

    const pid = currentProjectId();
    const { newUserMsg, messagesForAI } = buildOutgoingMessages({
      currentAsst,
      currentTopic,
      outgoingText,
      outgoingFiles,
      userInput,
      reasoningLevel: reasoningLevel(),
      // reasoning-capable model + level != off: the API parameter controls thinking
      // depth this turn, so the prompt-level nudge is suppressed
      reasoningParamApplies:
        reasoningLevel() !== 'off' && modelSupportsReasoningEffort(currentMdl.model_id),
      webSearchEnabled: webSearchEnabled(),
      isChatMode: isChatMode(),
      projectInfo:
        pid && currentProject()
          ? { path: currentProject()!.path, name: currentProject()!.name }
          : null,
    });

    const lastMsg = messagesForAI[messagesForAI.length - 1];
    if (lastMsg.role !== 'user') {
      console.error(
        'Assertion failed: the last message sent to the API is not a User message!',
        lastMsg,
      );
      return;
    }

    // persist the user message and attachment links first so exiting during streaming or duplicate uploads does not orphan attachments.
    try {
      await appendMessage(topicId, newUserMsg);
    } catch (err) {
      console.error('save_message_with_attachments failed:', err);
      // Surface the backend cause too: the generic line alone made a real
      // failure (locks / constraints) indistinguishable from a transient one.
      alert(`${t('error.save')}\n${err}`);
      return;
    }

    // update the local Store: append the user message; in chat mode also create an empty assistant placeholder
    // (in project/Agent mode the placeholder is created by the llm-round-start event)
    if (isChatMode()) {
      setDatas(
        'assistants',
        (a) => a.id === asstId,
        'topics',
        (t) => t.id === topicId,
        'history',
        (h) => [
          ...h,
          newUserMsg,
          {
            id: crypto.randomUUID(),
            role: 'assistant' as const,
            content: '',
            modelId: currentMdl?.model_id,
            reasoning: '',
            agentStartTime: Date.now(),
            agentSteps: [],
          },
        ],
      );
    } else {
      setDatas(
        'assistants',
        (a) => a.id === asstId,
        'topics',
        (t) => t.id === topicId,
        'history',
        (h) => [...h, newUserMsg],
      );
    }

    // clear input state and file list, mark as generating
    setInputMessage('');
    setPendingFiles([]);
    setIsThinking(true);

    // set the typewriter index (position of the assistant placeholder just created in chat mode)
    if (isChatMode()) {
      const asst = datas.assistants.find((a) => a.id === asstId);
      const topic = asst?.topics.find((t: Topic) => t.id === topicId);
      if (topic) setTypingIndex(topic.history.length - 1);
    }

    try {
      // chat mode: plain conversation, calls call_llm_stream directly (no agent loop, no tools)
      // project/Agent mode: calls run_agent_turn (with tool calls, subagents, etc.)
      const agentMode = currentAsst?.agentMode || 'off';
      if (isChatMode() && isImageGenModel(currentMdl.model_id, currentMdl.api_url)) {
        // dedicated endpoints (dall-e-2/3 etc.): non-streaming generation, the result comes back via llm-chunk(done)
        await generateImage(llmCreds(currentMdl), asstId, topicId, userInput);
      } else if (isChatMode()) {
        const level = reasoningLevel();
        await callLlmStream(
          llmCreds(currentMdl),
          asstId,
          topicId,
          messagesForAI,
          level !== 'off' && modelSupportsReasoningEffort(currentMdl.model_id) ? level : null,
        );
      } else {
        // resolve per-profile model overrides (only needed in agent mode)
        const resolvedOverrides = resolveProfileOverrides();

        await startAgentTurn({
          messages: messagesForAI,
          agentMode,
          skills: isChatMode() ? [] : resolveAssistantSkills(currentAsst),
          profileModelOverrides: resolvedOverrides,
          customSubagentProfiles: customSubagentProfiles(),
          onInvokeError: () => {
            setDatas(
              'assistants',
              (a) => a.id === asstId,
              'topics',
              (t) => t.id === topicId,
              'history',
              (h: Message[]) => cleanupFailedPlaceholder(h),
            );
          },
        });
        return; // the primitive owns the failure teardown; skip the shared catch below
      }
    } catch (err) {
      alert(err);
      setIsThinking(false);
      setTypingIndex(null);
      // CHAT-10 (chat-mode callLlmStream/generateImage paths): same cleanup
      setDatas(
        'assistants',
        (a) => a.id === asstId,
        'topics',
        (t) => t.id === topicId,
        'history',
        (h: Message[]) => cleanupFailedPlaceholder(h),
      );
    }
  };

  /**
   * Stop the current AI generation.
   */
  onMount(() => {
    const navigate = useNavigate();

    // register all keyboard/slash commands (18 registerCommand calls, extracted to hooks/chatCommands.ts).
    const commandIds = registerChatCommands({
      isLeftCollapsed,
      setLeftCollapsed,
      addTopic: async () => {
        setSettingsTabActive(false);
        startNewTopicDraft();
      },
      setShowProjectCreateModal,
      switchToChat: () => {
        setSettingsTabActive(false);
        switchToChat();
      },
      switchToProject: async (id: string) => {
        setSettingsTabActive(false);
        await switchToProject(id);
      },
      isThinking,
      handleStopGeneration,
      reasoningLevel,
      webSearchEnabled,
      datas,
      setDatas,
      projects,
      currentAssistant,
      currentAssistantId,
      currentTopicId,
      setCurrentTopicId: (id: string | null) => {
        setSettingsTabActive(false);
        setCurrentTopicId(id);
      },
      saveSingleAssistantToBackend,
      checkAndSummarize,
      navigate,
    });

    // ---- pre-existing initialization logic ----
    // first entry only: load all assistant data from SQLite. Re-loading on every mount
    // REPLACED the store with DB state — an in-flight streaming message (persisted only
    // at the turn's done epilogue) was wiped when the user left the chat page and came
    // back, making the streaming bubble vanish mid-generation. The 18 stream listeners
    // are global (CHAT-12, registered from the root Layout) and keep the store current
    // while away, so after cold start the store IS the live truth; skip the reload.
    if (isFirstAppLaunch) {
      loadAssistants()
        .then(async (loaded) => {
          // Close crash-leftover interrupted states (calling toolCalls / running steps
          // can never resolve after a restart) and drop dead round-start placeholders.
          const sanitized = sanitizeLoadedAssistants(loaded);
          let finalAssistants = [...sanitized.assistants];

          // 1. ensure the default assistant exists
          let defaultAsst = finalAssistants.find((a) => a.id === DEFAULT_ASST_ID);
          if (!defaultAsst) {
            defaultAsst = createAssistant(t('chat.defaultAssistant'), DEFAULT_ASST_ID);
            finalAssistants = [defaultAsst, ...finalAssistants];
            setDatas('assistants', finalAssistants);
            await saveSingleAssistantToBackend(DEFAULT_ASST_ID);
          } else {
            setDatas('assistants', finalAssistants);
          }
          // Persist the sanitization so the cleanup is one-time (not every cold start).
          for (const id of sanitized.changedAssistantIds) {
            await saveSingleAssistantToBackend(id);
          }

          // 2. apply the default selection on app startup (cold start only)
          if (isFirstAppLaunch) {
            // try to restore the last project selection; otherwise default to the chat assistant
            const lastProjectId = getLastAgentProjectId();
            const lastProjectValid =
              lastProjectId && projects().find((p) => p.id === lastProjectId);
            if (lastProjectValid) {
              void switchToProject(lastProjectId!);
            } else {
              setCurrentAssistantId(DEFAULT_ASST_ID);

              const asst = datas.assistants.find((a) => a.id === DEFAULT_ASST_ID);
              setCurrentTopicId(asst && asst.topics.length > 0 ? asst.topics[0].id : null);
            }

            isFirstAppLaunch = false;
          }
          console.log('Data loaded successfully');
        })
        .catch((err) => {
          // backend errors are logged here
          console.error('Failed to load assistant list:', err);
          console.error('load_all_assistants failed:', err);
          alert(t('error.load'));
        });
    }

    // register the page-scoped UI listeners (drag-and-drop only; CHAT-12: the 18
    // stream listeners now register once from the root Layout via
    // registerChatStreamListeners and live for the whole app lifetime — leaving the
    // chat page mid-generation no longer drops chunks or the final save).
    const unlistens = registerChatUiListeners({
      setIsDragging,
      handleFileUpload,
    });

    // clean up all event listeners and command registrations on unmount
    onCleanup(() => {
      unlistens.forEach((u) => u.then((fn) => fn()));
      // unregister all registered commands (IDs are returned by registerChatCommands)
      commandIds.forEach(unregisterCommand);
    });
  });

  // watch for manually triggered "regenerate title" requests (from the topic context menu);
  // the signal is cleared right after consumption to avoid accidental re-triggering
  createEffect(() => {
    const req = pendingRenameRequest();
    if (req) {
      setPendingRenameRequest(null);
      void checkAndRename(req.asstId, req.topicId);
    }
  });

  // F4: surface swallowed chat-persistence failures (store save helpers never
  // throw; this signal is their only visible seam). Toast the last error and
  // clear it — the store keeps only the most recent failure.
  const { toast: persistenceToast, showToast: showPersistenceToast } = useToast(5000);
  createEffect(() => {
    const err = persistenceError();
    if (err) {
      showPersistenceToast(t('chat.persistFailed'), false);
      setPersistenceError(null);
    }
  });

  // Subagent tabs are independent peer tabs: they persist across topic and
  // assistant switches (pruned only when their own data disappears, in
  // ChatTabs). No topic-switch clearing here.

  // watch currentTopicId changes: if the user switches to a topic other than the one whose title
  // is being generated, abort that task's result handling
  let prevTitleGenTopicId: string | null = null;
  createEffect(() => {
    const tId = currentTopicId();
    const inFlightTopic = activeTitleGenTopicId();
    // skip processing on first run (record only)
    if (prevTitleGenTopicId === null && inFlightTopic === null) {
      prevTitleGenTopicId = tId;
      return;
    }
    if (inFlightTopic && inFlightTopic !== tId) {
      cancelActiveTitleGen();
    }
    prevTitleGenTopicId = tId;
  });
  createEffect(() => {
    savePanelWidth('left', leftPanelWidth());
  });

  // Diff tabs belong to the conversation: switching assistant/topic clears them and
  // returns the main tab surface to the chat view.
  let prevPanelScope = '';
  createEffect(() => {
    const scope = `${currentAssistantId()}|${currentTopicId()}`;
    if (prevPanelScope === '' || prevPanelScope === scope) {
      prevPanelScope = scope;
      return;
    }
    prevPanelScope = scope;
    resetDiffTabs();
  });

  // auto-detect and start language servers when the project switches
  createEffect(() => {
    const pid = currentProjectId();
    if (!pid) {
      // no project open; clear diagnostics
      clearAllDiagnostics();
      return;
    }
    const project = currentProject();
    if (!project) return;

    void (async () => {
      try {
        // auto-detect languages
        const result = await autoDetectLsp(project.path);
        const languages: Array<{ languageId: string }> = result?.languages || [];

        // start a language server for each detected language
        for (const lang of languages) {
          try {
            await startLspServer(project.path, lang.languageId);
          } catch (e) {
            // fail silently (the language server may not be installed)
            console.debug(`[LSP] 无法启动 ${lang.languageId} 服务器:`, e);
          }
        }
      } catch (e) {
        console.debug('[LSP] 自动检测失败:', e);
      }
    })();
  });

  // initialize MCP servers when the project switches (incl. auto-connect of the built-in
  // filesystem MCP); must wait for projects to load or currentProject is null and the MCP config is unreadable
  createEffect(() => {
    const pid = currentProjectId();
    const loaded = projects().length > 0 || !pid;
    if (pid && loaded) {
      void initMcpServers(pid);
    }
  });

  /**
   * Model follows the current assistant:
   * on assistant switch, assistant model binding change, or available model list change,
   * sync the global selectedModel to the assistant's resolved model.
   * When the assistant has no bound modelId, resolveAssistantModel falls back to the current
   * selectedModel, so no override happens. A null resolved value (no available models yet)
   * is skipped to avoid clearing it early at startup.
   */
  createEffect(() => {
    const id = currentAssistantId();
    const asst = datas.assistants.find((a: any) => a.id === id) as Assistant | undefined;
    // trigger deps: assistant modelId and the available model list (providerConfigs / activatedModels drive it in the store)
    void asst?.modelId;
    const resolved = resolveAssistantModel(asst ?? null);
    if (resolved && resolved.model_id !== selectedModel()?.model_id) {
      setSelectedModel(resolved);
    }
  });

  return (
    <div
      class="h-full flex gap-[3px] px-[6px] pt-[1px] pb-[6px]"
      style={{ background: 'transparent' }}
      classList={{ 'is-resizing': isResizing() }}
      ref={chatPageRef}
    >
      <ProjectSidebar
        width={displayLeftWidth()}
        isCollapsed={leftPanelCollapsed()}
        revealMinPx={leftRevealMinPx()}
        onToggle={toggleLeft}
        onResize={(e) => startLeftResize(e as MouseEvent)}
        isResizing={isResizing()}
        onOpenSettings={(id) => {
          const asst = datas.assistants.find((a) => a.id === id);
          const projectId = asst?.projectId;
          if (projectId) openProjectSettingsTab(id, projectId);
        }}
        editingTopicId={editingTopicId()}
        setEditingTopicId={setEditingTopicId}
        onAddTopic={() => {
          setSettingsTabActive(false);
          setActiveProviderSettingsTabId(null);
          startNewTopicDraft();
        }}
        onExportTopic={(topicId) => {
          setSettingsTabActive(false);
          setActiveProviderSettingsTabId(null);
          enterSelectionMode(topicId);
        }}
      />

      {/* Right main: VSCode-style tab strip + one integrated page surface */}
      <div
        class="flex-1 flex flex-col min-w-0 min-h-0 rounded-[10px] overflow-hidden"
        style={{ background: 'var(--tabs-bar-bg)' }}
      >
        {/* Tab strip: left-aligned, draggable empty space, room for the window controls */}
        <div class="flex items-end h-10 shrink-0 pl-0.5 pr-[108px] pt-1.5 [app-region:drag] select-none">
          <ChatTabs
            onAllTabsClosed={() => {
              setSettingsTabActive(false);
              setActiveProviderSettingsTabId(null);
              enterHome();
            }}
          />
          <div class="flex-1 h-full min-w-[24px] [app-region:drag]" />
        </div>

        <div
          class="chat-tab-page flex-1 flex flex-col min-w-0 min-h-0 rounded-[10px]"
          style={{ background: 'var(--tabs-page-bg)' }}
        >
          <Show
            when={activeProviderSettingsTabId()}
            fallback={
              <Show
                when={toolSettingsTabActive() && toolSettingsTab()}
                fallback={
                  <Show
                    when={projectSettingsTabActive() && projectSettingsTab()}
                    fallback={
                      <Show
                        when={!settingsActive()}
                        fallback={
                          <Suspense
                            fallback={
                              <div class="p-4 text-sm text-[rgba(var(--text-base-rgb),0.5)]">
                                {t('common.loading')}
                              </div>
                            }
                          >
                            <SettingsPageLazy />
                          </Suspense>
                        }
                      >
                        <Show
                          when={activeDiffTab()}
                          fallback={
                            <Show
                              when={homeView()}
                              fallback={
                                <>
                                  {/* Subagent standalone conversation view: replaces the whole chat column (incl. status bar and input); the back button top-left returns to the main conversation. Rendered only while the active tab's topic is the current topic (sidebar navigation elsewhere falls back to the main view; the tab itself stays open). */}
                                  <Show
                                    when={
                                      !activeSubagentView() ||
                                      activeSubagentView()!.topicId !== currentTopicId()
                                    }
                                    fallback={
                                      <SubagentConversationView topic={activeSubagentTopic()} />
                                    }
                                  >
                                    <ChatInterface
                                      activeTopic={activeTopic()}
                                      isDraft={draftTopic()?.id === currentTopicId()}
                                      isThinking={isThinking()}
                                      isProcessing={isProcessing()}
                                      isDragging={isDragging()}
                                      typingIndex={typingIndex()}
                                      inputMessage={inputMessage()}
                                      setInputMessage={setInputMessage}
                                      pendingFiles={pendingFiles()}
                                      setPendingFiles={setPendingFiles}
                                      handleSendMessage={handleSendMessage}
                                      handleStopGeneration={handleStopGeneration}
                                      handleFileUpload={handleFileUpload}
                                      pendingApprovals={pendingApprovals()}
                                      checkpointAvailable={!!activeCheckpoint()}
                                      onResumeCheckpoint={() => void handleResumeTurn()}
                                      onResolveApproval={(id) =>
                                        setPendingApprovals((prev) =>
                                          prev.filter((a) => a.approvalId !== id),
                                        )
                                      }
                                      pendingQuestions={pendingQuestions()}
                                      onResolveQuestion={(id) =>
                                        setPendingQuestions((prev) =>
                                          prev.filter((q) => q.requestId !== id),
                                        )
                                      }
                                      queuedUserMessages={
                                        queuedUserMessages().get(
                                          `${currentAssistantId()}::${currentTopicId()}`,
                                        ) ?? []
                                      }
                                      onRemoveQueuedMessage={(id) => {
                                        const a = currentAssistantId();
                                        const tp = currentTopicId();
                                        if (a && tp) removeQueuedUserMessage(a, tp, id);
                                      }}
                                      canShare={
                                        !!activeTopic() && draftTopic()?.id !== currentTopicId()
                                      }
                                      onOpenShare={() => enterSelectionMode(null)}
                                      isSelectingMessages={isSelectingMessages()}
                                      selectedMessageIds={selectedMessageIds()}
                                      onToggleMessage={handleToggleMessage}
                                      onSelectAll={handleSelectAll}
                                      onCancelSelection={handleCancelSelection}
                                      onConfirmSelection={handleConfirmSelection}
                                      onBranchFromMessage={branchFromMessage}
                                      btwOverlays={btwOverlays()}
                                      onDismissBtw={dismissBtwOverlay}
                                      onApproveCollabPrompt={(request) =>
                                        void approveGuestPrompt(request)
                                      }
                                      onDenyCollabPrompt={(request) =>
                                        void rejectGuestPrompt(request)
                                      }
                                      onCollabApprovalDecision={publishApprovalDecision}
                                    />
                                  </Show>
                                </>
                              }
                            >
                              <div class="flex-1 flex items-center justify-center">
                                <WelcomeScreen showSuggestions={false} />
                              </div>
                            </Show>
                          }
                        >
                          {(tab) => <DiffTabView tab={tab()} />}
                        </Show>
                      </Show>
                    }
                  >
                    {(tab) => (
                      <ProjectSettingsPanel
                        assistantId={tab().assistantId}
                        projectId={tab().projectId}
                      />
                    )}
                  </Show>
                }
              >
                {(tab) => (
                  <div class="h-full overflow-y-auto">
                    <HarnessToolConfigPage toolId={tab().toolId} />
                  </div>
                )}
              </Show>
            }
          >
            {(providerId) => (
              <Suspense
                fallback={
                  <div class="p-4 text-sm text-[rgba(var(--text-base-rgb),0.5)]">
                    {t('common.loading')}
                  </div>
                }
              >
                <ProviderDetailLazy providerId={providerId()} />
              </Suspense>
            )}
          </Show>
        </div>
      </div>

      <Portal>
        <Suspense>
          <ShareModal
            open={showShareModal()}
            onClose={closeShareModal}
            topic={shareTopic()}
            selectedMessageIds={selectedMessageIds().size > 0 ? selectedMessageIds() : undefined}
          />
        </Suspense>
      </Portal>
      <Portal>
        <ProjectMcpTrustModal />
      </Portal>

      <ProblemsPanel />

      {/* F4: chat-persistence failure toast (last swallowed save error) */}
      <ToastBubble toast={persistenceToast()} />
    </div>
  );
};

export default ChatPage;
