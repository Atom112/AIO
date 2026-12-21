/**
 * Open harness topic tabs (persisted, order = open order, max 8).
 *
 * The active tab is not stored here: `currentHarnessTopicId()` from the harness
 * store is the single source of truth for which topic is active. Open/close
 * helpers only maintain the list and return the neighbour that should become
 * active after a removal; the page applies the actual selection switch.
 */
import { createEffect, createSignal } from 'solid-js';
import { safeGet, safeSet } from '../../core/utils/localStorage';
import { currentHarnessTopicId, type HarnessTopic } from '../../core/store/harness';

const STORAGE_KEY = 'aio-harness-tabs';
const MAX_TABS = 8;

export interface HarnessOpenTab {
  topicId: string;
  title: string;
  toolId: string;
  workspaceId: string;
  workspacePath: string;
}

function isOpenTab(value: unknown): value is HarnessOpenTab {
  if (!value || typeof value !== 'object') return false;
  const v = value as Record<string, unknown>;
  return (
    typeof v.topicId === 'string' &&
    typeof v.title === 'string' &&
    typeof v.toolId === 'string' &&
    typeof v.workspaceId === 'string' &&
    typeof v.workspacePath === 'string'
  );
}

function loadTabs(): HarnessOpenTab[] {
  try {
    const raw = safeGet(STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(isOpenTab).slice(-MAX_TABS);
  } catch {
    return [];
  }
}

export const [harnessTabs, setHarnessTabs] = createSignal<HarnessOpenTab[]>(loadTabs());

// Write-through persistence: every mutation is saved immediately.
createEffect(() => {
  safeSet(STORAGE_KEY, JSON.stringify(harnessTabs()));
});

/**
 * Replace the tab list and return which topic should be active afterwards:
 * the current topic when it survived (or was never a tab), otherwise the
 * nearest remaining tab to the right, then to the left, finally null.
 */
function applyTabs(next: HarnessOpenTab[]): string | null {
  const before = harnessTabs();
  const current = currentHarnessTopicId();
  setHarnessTabs(next);
  if (!current) return null;
  if (next.some((tab) => tab.topicId === current)) return current;
  const currentIndex = before.findIndex((tab) => tab.topicId === current);
  if (currentIndex < 0) return current;
  const remaining = new Set(next.map((tab) => tab.topicId));
  for (let i = currentIndex + 1; i < before.length; i++) {
    if (remaining.has(before[i].topicId)) return before[i].topicId;
  }
  for (let i = currentIndex - 1; i >= 0; i--) {
    if (remaining.has(before[i].topicId)) return before[i].topicId;
  }
  return null;
}

/** Open (or refresh) a topic tab; existing tabs keep their position. */
export function openHarnessTab(topic: HarnessTopic, workspaceId: string): void {
  setHarnessTabs((prev) => {
    const exists = prev.some((tab) => tab.topicId === topic.id);
    if (exists) {
      return prev.map((tab) =>
        tab.topicId === topic.id
          ? {
              ...tab,
              title: topic.title,
              toolId: topic.toolId,
              workspaceId,
              workspacePath: topic.workspacePath,
            }
          : tab,
      );
    }
    const next: HarnessOpenTab[] = [
      ...prev,
      {
        topicId: topic.id,
        title: topic.title,
        toolId: topic.toolId,
        workspaceId,
        workspacePath: topic.workspacePath,
      },
    ];
    return next.length > MAX_TABS ? next.slice(-MAX_TABS) : next;
  });
}

/** Close one tab; returns the topic that should be active afterwards. */
export function closeHarnessTab(topicId: string): string | null {
  return applyTabs(harnessTabs().filter((tab) => tab.topicId !== topicId));
}

/** Close every tab matching the predicate; returns the replacement active topic. */
export function closeHarnessTabsWhere(predicate: (tab: HarnessOpenTab) => boolean): string | null {
  return applyTabs(harnessTabs().filter((tab) => !predicate(tab)));
}

/** Refresh titles of tabs that still exist in the freshly loaded topic list. */
export function syncHarnessTabTitles(topics: HarnessTopic[]): void {
  const titles = new Map(topics.map((topic) => [topic.id, topic.title] as const));
  let changed = false;
  const next = harnessTabs().map((tab) => {
    const title = titles.get(tab.topicId);
    if (title === undefined || title === tab.title) return tab;
    changed = true;
    return { ...tab, title };
  });
  if (changed) setHarnessTabs(next);
}

/** Drop tabs whose topic no longer exists; returns the replacement active topic. */
export function pruneHarnessTabs(keep: Set<string>): string | null {
  return applyTabs(harnessTabs().filter((tab) => keep.has(tab.topicId)));
}

/** Test-only reset. */
export function resetHarnessTabs(): void {
  setHarnessTabs([]);
}
