// File-change diff tabs of the chat shell.
//
// File-change bubbles keep living in the conversation; clicking one opens its diff
// as a peer tab in the main tab strip (next to conversation and settings tabs)
// instead of expanding the diff inline in the message stream. Tabs are session-only:
// diffs can be large and belong to the conversation, so they are not persisted and
// are cleared when the user switches assistant/topic.

import { createSignal } from 'solid-js';
import type { FileChangeInfo } from './types';

/** One open file-diff tab in the main tab strip. */
export interface DiffTab {
  id: string;
  filePath: string;
  action: FileChangeInfo['action'];
  diff: string;
  summary: string;
  /** The whole round was reverted: the diff stays viewable but dimmed. */
  allReverted: boolean;
}

const [diffTabs, setDiffTabs] = createSignal<DiffTab[]>([]);
/** Active diff tab; null means no diff view is selected (chat/settings views show instead). */
export const [activeDiffTabId, setActiveDiffTabId] = createSignal<string | null>(null);

/** Open diff tabs, in the order they were created. */
export { diffTabs };

let nextTabSeq = 0;

/**
 * Open (or refresh) the diff tab of a file and activate it.
 * The same file opened from a later round reuses its tab and shows the newest diff.
 * @param change file-change entry of the chat bubble
 * @param allReverted whether the whole round was reverted
 */
export const openDiffTab = (change: FileChangeInfo, allReverted = false): void => {
  const prev = diffTabs();
  const existing = prev.find((tab) => tab.filePath === change.filePath);
  if (existing) {
    setDiffTabs(
      prev.map((tab) =>
        tab.id === existing.id
          ? {
              ...tab,
              action: change.action,
              diff: change.diff,
              summary: change.summary,
              allReverted,
            }
          : tab,
      ),
    );
    setActiveDiffTabId(existing.id);
    return;
  }
  nextTabSeq += 1;
  const id = `diff-${nextTabSeq}`;
  setDiffTabs([
    ...prev,
    {
      id,
      filePath: change.filePath,
      action: change.action,
      diff: change.diff,
      summary: change.summary,
      allReverted,
    },
  ]);
  setActiveDiffTabId(id);
};

/**
 * Close a diff tab. Closing the active tab activates its right-hand neighbour,
 * then its left-hand one, and finally returns to the chat view.
 * @param id tab id to close
 */
export const closeDiffTab = (id: string): void => {
  const prev = diffTabs();
  const index = prev.findIndex((tab) => tab.id === id);
  if (index < 0) return;
  setDiffTabs(prev.filter((tab) => tab.id !== id));
  if (activeDiffTabId() === id) {
    const fallback = prev[index + 1] ?? prev[index - 1];
    setActiveDiffTabId(fallback && fallback.id !== id ? fallback.id : null);
  }
};

/**
 * Mark a diff tab as reverted after a successful per-file revert: the diff stays
 * viewable but dimmed and the revert action disappears.
 * @param id tab id to mark
 */
export const markDiffTabReverted = (id: string): void => {
  setDiffTabs((prev) =>
    prev.map((tab) => (tab.id === id && !tab.allReverted ? { ...tab, allReverted: true } : tab)),
  );
};

/** Drop every diff tab (topic/assistant switch); the main view falls back to chat. */
export const resetDiffTabs = (): void => {
  setDiffTabs([]);
  setActiveDiffTabId(null);
};
