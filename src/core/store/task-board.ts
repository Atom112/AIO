// Agent task-board state (main-agent task list; self-contained domain).
//
// The board is mirrored from the backend's create_tasks / update_task tools via the
// agent-tasks-changed event (see chatEventListeners); the TaskBoardPanel renders it
// inside the agent status bar.

import { createSignal } from 'solid-js';

/** One tracked task on the agent task board (snake_case payload from the backend). */
export interface AgentTaskState {
  id: string;
  title: string;
  status: 'pending' | 'in_progress' | 'completed';
}

/** Task board snapshot for one (assistant, topic); mirrored via agent-tasks-changed. */
export interface AgentTaskBoardState {
  assistantId: string;
  topicId: string;
  tasks: AgentTaskState[];
}

/** Latest task board snapshot; null means no board yet. */
export const [agentTaskBoard, setAgentTaskBoard] = createSignal<AgentTaskBoardState | null>(null);

// ===== Task-board panel UI state =====
// Module-level (not component state): ChatInterface unmounts on page switches, which
// reset a component-scoped collapse signal — the user's collapsed list sprang open
// again on return. Survives page switches for the whole app session; the board itself
// is session-scoped (null after reload), so nothing needs to persist beyond it.

/** Per-topic panel UI state: collapse preference + all-done dismissal. */
export interface TaskBoardUiState {
  /** topicId → user collapsed the board to the summary line. */
  collapsed: Record<string, boolean>;
  /** topicId → user closed the all-done board (x button). */
  dismissed: Record<string, boolean>;
}

export const [taskBoardUi, setTaskBoardUi] = createSignal<TaskBoardUiState>({
  collapsed: {},
  dismissed: {},
});

export function isTaskBoardCollapsed(topicId: string): boolean {
  return taskBoardUi().collapsed[topicId] === true;
}

export function toggleTaskBoardCollapsed(topicId: string): void {
  setTaskBoardUi((prev) => ({
    ...prev,
    collapsed: { ...prev.collapsed, [topicId]: !prev.collapsed[topicId] },
  }));
}

export function isTaskBoardDismissed(topicId: string): boolean {
  return taskBoardUi().dismissed[topicId] === true;
}

/** Close the all-done board for this topic. The dismissal only applies while every
 *  task stays completed — a later update with unfinished work shows the board
 *  again (the panel checks dismissal against the all-done state). */
export function dismissTaskBoard(topicId: string): void {
  setTaskBoardUi((prev) => ({ ...prev, dismissed: { ...prev.dismissed, [topicId]: true } }));
}

/** Test seam: reset panel UI state between tests. */
export function resetTaskBoardUiForTest(): void {
  setTaskBoardUi({ collapsed: {}, dismissed: {} });
}
