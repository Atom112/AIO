// Subagent standalone conversation view state (self-contained domain).
//
// The main agent timeline no longer embeds subagent work details; instead:
// - a pull-up menu at the right of the status bar lists all subagents of the current topic (data persisted with message agentSteps);
// - each opened subagent view is an independent peer tab in the chat tab strip (lives until the user closes it, exactly like a topic tab);
// - activeSubagentView indicates the subagent tab currently being viewed (null = the main conversation view of the current topic).

import { createSignal } from 'solid-js';
import { safeGet, safeSet } from '../utils/localStorage';
import type { AgentStep, Topic } from './types';

/** One open subagent tab: fully identified by (assistantId, topicId, subagentId). */
export interface SubagentViewTab {
  assistantId: string;
  /** Project context of the assistant (undefined for plain chat). */
  projectId?: string;
  topicId: string;
  subagentId: string;
}

const isSubagentTab = (value: unknown): value is SubagentViewTab => {
  if (!value || typeof value !== 'object') return false;
  const v = value as Record<string, unknown>;
  return (
    typeof v.assistantId === 'string' &&
    typeof v.topicId === 'string' &&
    typeof v.subagentId === 'string' &&
    (v.projectId === undefined || typeof v.projectId === 'string')
  );
};

const tabKey = (t: SubagentViewTab) => `${t.assistantId}/${t.topicId}/${t.subagentId}`;

/** Storage key of the persisted subagent tabs (labels re-derive live, ids persist). */
const STORAGE_KEY = 'aio-subagent-tabs';
const MAX_SUBAGENT_TABS = 12;

/** Restore persisted tabs; corrupted/legacy payloads fall back to an empty list. */
const loadTabs = (): SubagentViewTab[] => {
  try {
    const raw = safeGet(STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const tabs = parsed.filter(isSubagentTab);
    // Deduplicate by key, keep open order, cap the strip.
    const seen = new Set<string>();
    return tabs.filter((t) => {
      const k = tabKey(t);
      if (seen.has(k)) return false;
      seen.add(k);
      return true;
    });
  } catch {
    return [];
  }
};

/** Open subagent tabs, in open order. Independent of the current topic: a tab
 *  lives until closed by the user or its topic/subagent data disappears. */
export const [subagentViewTabs, setSubagentViewTabs] = createSignal<SubagentViewTab[]>(loadTabs());

/** The subagent tab being viewed, or null (main conversation view). */
export const [activeSubagentView, setActiveSubagentView] = createSignal<SubagentViewTab | null>(
  null,
);

// Write-through: every tab-list mutation persists immediately.
const persist = (tabs: SubagentViewTab[]) => {
  try {
    safeSet(STORAGE_KEY, JSON.stringify(tabs.slice(-MAX_SUBAGENT_TABS)));
  } catch {
    // Storage full/unavailable: the in-memory strip still works this session.
  }
};

/**
 * Collect all subagent steps in a topic (including finished past rounds).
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

/** Find a subagent step in a topic by subagentId (undefined if not found). */
export function findSubagentStep(
  topic: Topic | null | undefined,
  subagentId: string | null | undefined,
): AgentStep | undefined {
  if (!subagentId) return undefined;
  return collectSubagents(topic).find((s) => s.subagentId === subagentId);
}

/**
 * Open (or activate) a subagent tab. New tabs append at the end of the strip; an
 * already-open tab (same assistant/topic/subagent) is only activated. Does NOT
 * switch the topic context — the caller decides navigation (clicking the tab
 * does; opening from the active topic already is in context).
 */
export function openSubagentViewTab(
  tab: Omit<SubagentViewTab, 'subagentId'> & {
    subagentId: string;
  },
): void {
  setSubagentViewTabs((prev) => {
    if (prev.some((t) => tabKey(t) === tabKey(tab))) return prev;
    const next = [...prev, tab];
    persist(next);
    return next;
  });
  setActiveSubagentView(tab as SubagentViewTab);
}

/**
 * Close one subagent tab. When it was the active view, fall back to the main
 * conversation of the tab's own topic only if that topic is the current one;
 * otherwise the current context stays (the caller keeps rendering it).
 */
export function closeSubagentViewTab(tab: SubagentViewTab): void {
  setSubagentViewTabs((prev) => {
    const next = prev.filter((t) => tabKey(t) !== tabKey(tab));
    persist(next);
    return next;
  });
  if (activeSubagentView() && tabKey(activeSubagentView()!) === tabKey(tab)) {
    setActiveSubagentView(null);
  }
}

/** Drop tabs whose assistant/topic/subagent data disappeared (pruned by ChatTabs). */
export function pruneSubagentViewTabs(keep: (tab: SubagentViewTab) => boolean): void {
  setSubagentViewTabs((prev) => {
    const next = prev.filter(keep);
    if (next.length === prev.length) return prev;
    persist(next);
    return next;
  });
  // The active tab may have been pruned: fall back to the main view.
  const active = activeSubagentView();
  if (active && !subagentViewTabs().some((t) => isSameSubagentTab(t, active))) {
    setActiveSubagentView(null);
  }
}

/** True when the active view is a subagent tab of the given topic. */
export function isSubagentViewActiveFor(
  assistantId: string | null | undefined,
  topicId: string | null | undefined,
): boolean {
  const tab = activeSubagentView();
  return !!tab && tab.assistantId === assistantId && tab.topicId === topicId;
}

/** Key-based identity: two tab objects describe the same tab when all three ids match. */
export function isSameSubagentTab(a: SubagentViewTab, b: SubagentViewTab): boolean {
  return tabKey(a) === tabKey(b);
}

/**
 * Show the main conversation of the (about-to-be-selected) topic. Every topic
 * selection entry point (sidebar rows, project topic rows) calls this: it
 * leaves the tab strip untouched but makes the main view the visible page —
 * including when the clicked topic is the SAME topic (a bare setCurrentTopicId
 * would fire no signal and keep the subagent view stuck active).
 */
export function exitSubagentView(): void {
  if (activeSubagentView()) setActiveSubagentView(null);
}
