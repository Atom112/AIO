// Tab strip state of the chat shell: recently opened topics (persisted) plus the
// fixed settings tab. Clicking a topic tab restores its project context and
// conversation; tabs never reorder on click (only via drag and drop).
//
// Only ids are persisted: titles are resolved live from `datas`, so renames and
// deletions are reflected without rewriting storage.

import { createEffect, createSignal } from 'solid-js';
import { safeGet, safeSet } from '../utils/localStorage';

/** Storage key of the persisted recent-topic tabs. */
const STORAGE_KEY = 'aio-recent-topic-tabs';
/** Upper bound of recent topic tabs; the oldest is evicted first. */
const MAX_RECENT_TABS = 8;

/** One recently opened conversation tab (ids resolve against the live store). */
export interface RecentTopicTab {
  assistantId: string;
  /** Project context of the assistant (undefined for plain chat). */
  projectId?: string;
  topicId: string;
}

const isTab = (value: unknown): value is RecentTopicTab => {
  if (!value || typeof value !== 'object') return false;
  const v = value as Record<string, unknown>;
  return (
    typeof v.assistantId === 'string' &&
    typeof v.topicId === 'string' &&
    (v.projectId === undefined || typeof v.projectId === 'string')
  );
};

/** Restore persisted tabs; corrupted/legacy payloads fall back to an empty strip. */
const loadTabs = (): RecentTopicTab[] => {
  try {
    const raw = safeGet(STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter(isTab).slice(-MAX_RECENT_TABS) : [];
  } catch {
    return [];
  }
};

export const [recentTopicTabs, setRecentTopicTabs] = createSignal<RecentTopicTab[]>(loadTabs());

/**
 * Display order of the whole tab strip as stable tab keys (topics, subagent
 * views, diffs, settings pages — see ChatTabs' key helpers). Tab state stays in
 * its own domain signals; this list only decides positions, so any tab can be
 * dragged past any other kind. Closed-tab keys are pruned on reconcile; a key
 * missing from here is appended in canonical order by the strip.
 */
const TAB_ORDER_STORAGE_KEY = 'aio-tab-strip-order';

const loadTabOrder = (): string[] => {
  try {
    const raw = safeGet(TAB_ORDER_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((key): key is string => typeof key === 'string')
      : [];
  } catch {
    return [];
  }
};

export const [tabStripOrder, setTabStripOrder] = createSignal<string[]>(loadTabOrder());

/** The settings tab exists in the strip (it is not a route: it overlays the chat content). */
export const [settingsTabOpen, setSettingsTabOpen] = createSignal(false);
/** The settings tab is the visible view (a conversation tab can be selected without closing it). */
export const [settingsTabActive, setSettingsTabActive] = createSignal(false);

/** One open project-settings tab (single tab; opening another project replaces it). */
export interface ProjectSettingsTab {
  assistantId: string;
  projectId: string;
}
export const [projectSettingsTab, setProjectSettingsTab] = createSignal<ProjectSettingsTab | null>(
  null,
);
export const [projectSettingsTabActive, setProjectSettingsTabActive] = createSignal(false);

/** Open project settings as a tab and make it the visible view. */
export const openProjectSettingsTab = (assistantId: string, projectId: string): void => {
  setProjectSettingsTab({ assistantId, projectId });
  setProjectSettingsTabActive(true);
  setSettingsTabActive(false);
  setToolSettingsTabActive(false);
  setActiveProviderSettingsTabId(null);
};

/** Close the project-settings tab. */
export const closeProjectSettingsTab = (): void => {
  setProjectSettingsTab(null);
  setProjectSettingsTabActive(false);
};

/** One open CLI-tool settings tab (single tab; opening another tool replaces it). */
export interface ToolSettingsTab {
  toolId: string;
}
export const [toolSettingsTab, setToolSettingsTab] = createSignal<ToolSettingsTab | null>(null);
export const [toolSettingsTabActive, setToolSettingsTabActive] = createSignal(false);

/** Open a CLI tool's settings as a tab and make it the visible view. */
export const openToolSettingsTab = (toolId: string): void => {
  setToolSettingsTab({ toolId });
  setToolSettingsTabActive(true);
  setSettingsTabActive(false);
  setProjectSettingsTabActive(false);
  setActiveProviderSettingsTabId(null);
};

/** Close the CLI-tool settings tab. */
export const closeToolSettingsTab = (): void => {
  setToolSettingsTab(null);
  setToolSettingsTabActive(false);
};

/** Open provider-settings tabs, in the order they were first opened. */
export interface ProviderSettingsTab {
  providerId: string;
}
export const [providerSettingsTabs, setProviderSettingsTabs] = createSignal<ProviderSettingsTab[]>(
  [],
);
/** Provider id whose tab is the visible view (null = no provider tab active). */
export const [activeProviderSettingsTabId, setActiveProviderSettingsTabId] = createSignal<
  string | null
>(null);

/**
 * Open a provider's settings as a tab and make it the visible view. Re-opening
 * the provider that is already open just activates its tab (no duplicate). The
 * settings tab stays open underneath so closing the provider tab returns to the
 * provider list.
 */
export const openProviderSettingsTab = (providerId: string): void => {
  setProviderSettingsTabs((prev) =>
    prev.some((tab) => tab.providerId === providerId) ? prev : [...prev, { providerId }],
  );
  setActiveProviderSettingsTabId(providerId);
  setSettingsTabOpen(true);
  setSettingsTabActive(false);
  setProjectSettingsTabActive(false);
  setToolSettingsTabActive(false);
};

/** Close one provider-settings tab; clearing the active view is the caller's job. */
export const closeProviderSettingsTab = (providerId: string): void => {
  setProviderSettingsTabs((prev) => prev.filter((tab) => tab.providerId !== providerId));
  if (activeProviderSettingsTabId() === providerId) setActiveProviderSettingsTabId(null);
};

/** One-shot jump target consumed by the mounted settings view (section anchor). */
export const [settingsTarget, setSettingsTarget] = createSignal<{
  section?: string;
} | null>(null);

/** Open the settings tab, optionally jumping to a section. */
export const openSettingsTab = (target?: { section?: string }): void => {
  setSettingsTarget(target ?? null);
  setSettingsTabOpen(true);
  setSettingsTabActive(true);
  setProjectSettingsTabActive(false);
  setToolSettingsTabActive(false);
  setActiveProviderSettingsTabId(null);
};

// Write-through: every tab mutation (record/evict/prune) persists immediately.
createEffect(() => {
  try {
    safeSet(STORAGE_KEY, JSON.stringify(recentTopicTabs()));
  } catch {
    /* restricted storage: keep working session-only */
  }
});

// Drag positions survive restarts for tabs that themselves survive (topics,
// subagent views); keys of session-only tabs are pruned on the next reconcile.
createEffect(() => {
  try {
    safeSet(TAB_ORDER_STORAGE_KEY, JSON.stringify(tabStripOrder()));
  } catch {
    /* restricted storage: keep working session-only */
  }
});

/**
 * Record a conversation in the tab strip. Existing tabs keep their position —
 * clicking a tab must never reorder the strip (VSCode behavior). New tabs are
 * appended; the oldest is evicted beyond the cap.
 */
export const recordRecentTopic = (tab: RecentTopicTab): void => {
  setRecentTopicTabs((prev) => {
    if (prev.some((item) => item.assistantId === tab.assistantId && item.topicId === tab.topicId)) {
      return prev;
    }
    return [...prev, tab].slice(-MAX_RECENT_TABS);
  });
};

/** Drop one conversation from the strip (topic/assistant deleted). */
export const removeRecentTopicTab = (assistantId: string, topicId: string): void => {
  setRecentTopicTabs((prev) =>
    prev.filter((item) => !(item.assistantId === assistantId && item.topicId === topicId)),
  );
};
