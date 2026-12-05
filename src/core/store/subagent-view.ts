// Subagent standalone conversation view state (self-contained domain).
//
// The main agent timeline no longer embeds subagent work details; instead:
// - a pull-up menu at the right of the status bar lists all subagents of the current topic (data persisted with message agentSteps);
// - open subagent views appear as peer tabs in the chat tab strip (one per subagent of the current topic);
// - activeSubagentView indicates the subagent tab currently being viewed (null = main agent conversation view).

import { createSignal } from 'solid-js';
import type { AgentStep, Topic } from './types';

/** Subagent ID currently being viewed (matches AgentStep.subagentId); null means the main conversation view. */
export const [activeSubagentView, setActiveSubagentView] = createSignal<string | null>(null);

/**
 * Open subagent view tabs for the current topic, in open order (not collection
 * order). Entries are lightweight: the label is derived live, and topic switches
 * clear the list (subagent ids are only meaningful inside their topic).
 */
const [openSubagentViews, setOpenSubagentViews] = createSignal<string[]>([]);
export { openSubagentViews, setOpenSubagentViews };

/**
 * Collect all subagent steps in the current topic (including finished past rounds).
 * Walks the agentSteps of assistant messages and returns type='subagent' steps in time order.
 */
export function collectSubagents(topic: Topic | null | undefined): AgentStep[] {
  if (!topic || !Array.isArray(topic.history)) return [];
  const out: AgentStep[] = [];
  for (const msg of topic.history) {
    if (!msg || msg.role !== 'assistant' || !Array.isArray(msg.agentSteps)) continue;
    for (const s of msg.agentSteps) {
      if (s && s.type === 'subagent' && s.subagentId) out.push(s);
    }
  }
  return out;
}

/** Find a subagent step in the current topic by subagentId (undefined if not found). */
export function findSubagentStep(
  topic: Topic | null | undefined,
  subagentId: string | null | undefined,
): AgentStep | undefined {
  if (!subagentId) return undefined;
  return collectSubagents(topic).find((s) => s.subagentId === subagentId);
}

/**
 * Open (or activate) a subagent view tab. Appends new ids at the end of the
 * strip; an already-open tab is only activated.
 */
export function openSubagentViewTab(subagentId: string): void {
  setOpenSubagentViews((prev) => (prev.includes(subagentId) ? prev : [...prev, subagentId]));
  setActiveSubagentView(subagentId);
}

/**
 * Close one subagent tab. Clearing the active view falls back to the main
 * conversation (the caller renders based on activeSubagentView alone).
 */
export function closeSubagentViewTab(subagentId: string): void {
  setOpenSubagentViews((prev) => {
    const next = prev.filter((id) => id !== subagentId);
    if (activeSubagentView() === subagentId) {
      setActiveSubagentView(next.length > 0 ? next[next.length - 1] : null);
    }
    return next;
  });
}

/** Close every subagent tab (topic/assistant switch: ids are topic-scoped). */
export function closeAllSubagentViewTabs(): void {
  setOpenSubagentViews([]);
  setActiveSubagentView(null);
}
