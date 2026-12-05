/**
 * Topic & agent-mode lifecycle actions, extracted from ChatPage to shrink it.
 *
 * Verbatim extraction of the five action handlers from ChatPage: stop generation,
 * switch to chat mode, switch to project, add topic, branch from message. Every
 * reactive dependency is a module-level store singleton or API wrapper, so these
 * are plain functions — no component deps. The DEFAULT_ASSISTANT id and the
 * topic factory moved along (shared by onMount's default-assistant bootstrap).
 */
import { stopActiveLlmStream, branchTopic } from '../../../core/api/chat';
import { t, locale } from '../../../core/i18n';
import {
  currentAssistantId,
  currentTopicId,
  datas,
  closeAllSubagentViewTabs,
  ensureProjectAssistant,
  initMcpServers,
  saveSingleAssistantToBackend,
  setActiveProviderSettingsTabId,
  setCurrentAssistantId,
  setCurrentProjectId,
  setCurrentTopicId,
  setDatas,
  setPendingApprovals,
  setPendingQuestions,
  setProjectSettingsTabActive,
  setSettingsTabActive,
  setToolSettingsTabActive,
  type Topic,
} from '../../../core/store/store';

/** Stable id of the default (chat-mode) assistant. */
export const DEFAULT_ASST_ID = 'default-assistant-id';

/**
 * Helper: create a new topic object.
 * @param name - optional topic name; defaults to a timestamped name
 * @returns Topic with a unique ID, name, empty history, and empty summary
 */
export const createTopic = (name?: string): Topic => ({
  id: Date.now().toString(), // current timestamp used as the unique identifier
  name: name || t('chat.untitledTopic', { time: new Date().toLocaleTimeString(locale()) }), // default name includes the creation time
  history: [], // message history array
  summary: '', // long-term memory summary (SQLite storage), used to compress history context
});

/** Stop the current AI generation (CHAT-4: stops by stream ownership key, not view ids). */
export const handleStopGeneration = async () => {
  try {
    // CHAT-4: stop by stream ownership key — after a topic switch the current
    // view's IDs cannot reach the stream (backend silently no-ops by key), so the
    // user would be forced back to the original topic to stop it. Prefer the
    // current view's stream, else the most recently recorded active stream (after
    // startup reconciliation the key set matches the backend).
    await stopActiveLlmStream(currentAssistantId() ?? undefined, currentTopicId() ?? undefined);
  } catch (err) {
    console.error('stop_llm_stream failed:', err);
  }
  setPendingApprovals([]);
  // A stopped run never resolves its ask_user bubbles — clear them or the dead
  // head hides every later question (the backend also emits agent-question-expired).
  setPendingQuestions([]);
};

/** Switch to chat mode */
export const switchToChat = () => {
  setCurrentAssistantId(DEFAULT_ASST_ID);
  const asst = datas.assistants.find((a) => a.id === DEFAULT_ASST_ID);
  setCurrentTopicId(asst?.topics?.length ? asst.topics[0].id : null);
};

/** Switch to the given project */
export const switchToProject = async (projectId: string) => {
  try {
    // CHAT-3: currentProjectId must be kept in sync — agent tools resolve the
    // project root from it (runAgentTurn's projectId argument derives from it);
    // if it desyncs, cold-start recovery (the two localStorage keys disagree) makes
    // the agent operate on files in the wrong workspace. Keep the five steps
    // identical to ProjectSidebar's same-named implementation.
    setCurrentProjectId(projectId);
    const asstId = await ensureProjectAssistant(projectId);
    setCurrentAssistantId(asstId);
    initMcpServers(projectId);
    const asst = datas.assistants.find((a) => a.id === asstId);
    setCurrentTopicId(asst?.topics?.length ? asst.topics[0].id : null);
  } catch (e) {
    console.error('Failed to switch project:', e);
  }
};

/**
 * Switch to a specific topic (optionally inside a project) without closing tabs.
 * `projectId` null means the plain-chat assistant context.
 */
export const switchToTopic = async (
  assistantId: string,
  projectId: string | null,
  topicId: string,
): Promise<void> => {
  setSettingsTabActive(false);
  setProjectSettingsTabActive(false);
  setToolSettingsTabActive(false);
  setActiveProviderSettingsTabId(null);
  // Subagent tabs are topic-scoped: collapse them only when the topic really
  // changes; navigating back into the same topic (e.g. clicking its tab while a
  // subagent view is open) must keep the subagent tabs alive.
  const topicChanged = topicId !== currentTopicId();
  if (topicChanged) closeAllSubagentViewTabs();
  try {
    if (projectId) {
      setCurrentProjectId(projectId);
      const asstId = await ensureProjectAssistant(projectId);
      setCurrentAssistantId(asstId);
      initMcpServers(projectId);
    } else {
      setCurrentProjectId(null);
      setCurrentAssistantId(assistantId);
    }
    setCurrentTopicId(topicId);
  } catch (e) {
    console.error('Failed to switch topic:', e);
  }
};

/**
 * Branch a new topic from the given message (conversation branching).
 * Copies that message and everything before it into a new topic, then navigates to it.
 * @param sourceMessageId - message ID at the branch point
 */
export const branchFromMessage = async (sourceMessageId: string) => {
  const asstId = currentAssistantId();
  const topicId = currentTopicId();
  if (!asstId || !topicId) return;
  try {
    const newTopic: Topic = await branchTopic(topicId, sourceMessageId);
    setDatas(
      'assistants',
      (a) => a.id === asstId,
      'topics',
      (prev: Topic[]) => [...prev, newTopic],
    );
    setCurrentTopicId(newTopic.id);
    await saveSingleAssistantToBackend(asstId);
  } catch (e) {
    console.error('Failed to create branch:', e);
  }
};
