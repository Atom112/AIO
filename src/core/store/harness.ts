/**
 * Harness workbench domain store: tool detection, workspaces, topics, the live
 * message list, in-flight assistant drafts (built from the harness event stream),
 * run states, pending approvals and the agent plan. Domain-module pattern
 * mirrors core/store/*: module-level signals, re-exported via store.ts barrel.
 */

import { createSignal } from 'solid-js';
import { safeGet, safeSet } from '../utils/localStorage';
import type { Message, AgentStep } from './types';
import type {
  HarnessApprovalRequest,
  HarnessCommandInfo,
  HarnessConfigOption,
  HarnessPlanEntry,
  HarnessToolStatus,
  HarnessTopic,
  HarnessUsage,
  HarnessWorkspace,
} from '../api/harnessPayloads';

export type {
  HarnessApprovalRequest,
  HarnessCommandInfo,
  HarnessConfigOption,
  HarnessPlanEntry,
  HarnessToolStatus,
  HarnessTopic,
  HarnessWorkspace,
};

/** A harness tool as detected (name/adapter/state/custom come from the backend). */
export type HarnessToolInfo = HarnessToolStatus;

/** Pending approval with session attribution merged from the event envelope. */
export interface PendingHarnessApproval extends HarnessApprovalRequest {
  sessionRowId: string;
  toolId: string;
}

/** Run state of one harness topic (keyed by session row id). */
export interface HarnessRunInfo {
  state: 'idle' | 'connecting' | 'running' | 'error';
  error?: string;
}

/** Terminal error of the last turn (keyed by session row id; cleared on next turn). */
export type HarnessTurnErrors = Record<string, string | undefined>;

/** In-flight assistant draft assembled by the harness event listeners. */
export interface HarnessDraft {
  content: string;
  reasoning: string;
  agentSteps: AgentStep[];
  usage: HarnessUsage;
  startedAt: number;
}

// ===== Signals =====

const [harnessTools, setHarnessTools] = createSignal<HarnessToolInfo[]>([]);
const [harnessWorkspaces, setHarnessWorkspaces] = createSignal<HarnessWorkspace[]>([]);
/**
 * All known topics, keyed by workspace id (several workspaces' lists live side
 * by side in the sidebar's project-workspace view; the currently active list
 * also stays mirrored in `harnessTopics` for the existing consumers).
 */
const [harnessTopicsByWorkspace, setHarnessTopicsByWorkspace] = createSignal<
  Record<string, HarnessTopic[]>
>({});
const [harnessTopics, setHarnessTopics] = createSignal<HarnessTopic[]>([]);
const [harnessMessages, setHarnessMessages] = createSignal<Message[]>([]);
const [harnessRunStates, setHarnessRunStates] = createSignal<Record<string, HarnessRunInfo>>({});
const [harnessTurnErrors, setHarnessTurnErrors] = createSignal<HarnessTurnErrors>({});
const [harnessDrafts, setHarnessDrafts] = createSignal<Record<string, HarnessDraft>>({});
const [harnessApprovals, setHarnessApprovals] = createSignal<PendingHarnessApproval[]>([]);
const [harnessPlan, setHarnessPlan] = createSignal<Record<string, HarnessPlanEntry[]>>({});
const [harnessConfig, setHarnessConfig] = createSignal<Record<string, HarnessConfigOption[]>>({});
/** Slash commands advertised by the agent, keyed by topic (session state). */
const [harnessCommands, setHarnessCommands] = createSignal<Record<string, HarnessCommandInfo[]>>(
  {},
);
/** Increments when a topic's history is replaced by a session/load replay —
 * an in-flight DB load that started before the replay must not overwrite it. */
const [harnessHistoryRevisions, setHarnessHistoryRevisions] = createSignal<Record<string, number>>(
  {},
);

// ===== Native-adapter preferences (model / thinking level per tool, persisted) =====

interface NativePrefs {
  model?: string;
  thinking?: string;
}

const NATIVE_PREFS_KEY = 'aio-harness-native-prefs-v1';

function loadNativePrefs(): Record<string, NativePrefs> {
  try {
    const raw = safeGet(NATIVE_PREFS_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* corrupted entry — fall through */
  }
  return {};
}

const [harnessNativePrefs, setHarnessNativePrefs] =
  createSignal<Record<string, NativePrefs>>(loadNativePrefs());

/** Set + persist one preference field for a tool. */
const saveHarnessNativePref = (toolId: string, key: 'model' | 'thinking', value: string) => {
  setHarnessNativePrefs((prev) => {
    const next = { ...prev, [toolId]: { ...prev[toolId], [key]: value } };
    safeSet(NATIVE_PREFS_KEY, JSON.stringify(next));
    return next;
  });
};

// ===== Per-tool config-option snapshot (last reported set, persisted) =====
// The live `harnessConfig` signal is keyed by topic and only populated after a
// driver has reported; this per-tool snapshot lets the config controls render
// immediately after an app restart (stale until the next live report refreshes).

const CONFIG_CACHE_KEY = 'aio-harness-config-cache-v1';

function loadConfigCache(): Record<string, HarnessConfigOption[]> {
  try {
    const raw = safeGet(CONFIG_CACHE_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* corrupted entry — fall through */
  }
  return {};
}

const [harnessConfigCache, setHarnessConfigCache] =
  createSignal<Record<string, HarnessConfigOption[]>>(loadConfigCache());
// ===== Per-tool spawn-option preferences (CLI-flag-backed options like omp's
// --approval-mode; keyed tool → optionId → valueId, persisted) =====

const SPAWN_PREFS_KEY = 'aio-harness-spawn-prefs-v1';

function loadSpawnPrefs(): Record<string, Record<string, string>> {
  try {
    const raw = safeGet(SPAWN_PREFS_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* corrupted entry — fall through */
  }
  return {};
}

const [harnessSpawnPrefs, setHarnessSpawnPrefs] =
  createSignal<Record<string, Record<string, string>>>(loadSpawnPrefs());

/** Set + persist one spawn-option preference for a tool. */
const saveHarnessSpawnPref = (toolId: string, optionId: string, value: string) => {
  setHarnessSpawnPrefs((prev) => {
    const next = { ...prev, [toolId]: { ...prev[toolId], [optionId]: value } };
    safeSet(SPAWN_PREFS_KEY, JSON.stringify(next));
    return next;
  });
};

/** Persist the latest config-option set reported for a tool. */
const saveHarnessConfigCacheEntry = (toolId: string, options: HarnessConfigOption[]) => {
  setHarnessConfigCache((prev) => {
    const next = { ...prev, [toolId]: options };
    safeSet(CONFIG_CACHE_KEY, JSON.stringify(next));
    return next;
  });
};

const [currentHarnessToolId, setCurrentHarnessToolId] = createSignal<string | null>(null);
const [currentHarnessWorkspaceId, setCurrentHarnessWorkspaceId] = createSignal<string | null>(null);
const [currentHarnessTopicId, setCurrentHarnessTopicId] = createSignal<string | null>(null);

// ===== Selection persistence (localStorage, ui-prefs pattern) =====

const SELECTION_KEY = 'aio-harness-selection-v1';

function persistSelection() {
  safeSet(
    SELECTION_KEY,
    JSON.stringify({
      toolId: currentHarnessToolId(),
      workspaceId: currentHarnessWorkspaceId(),
      topicId: currentHarnessTopicId(),
    }),
  );
}

function loadSelection(): {
  toolId: string | null;
  workspaceId: string | null;
  topicId: string | null;
} {
  try {
    const raw = safeGet(SELECTION_KEY);
    if (raw) return JSON.parse(raw);
  } catch {
    /* corrupted entry — fall through to defaults */
  }
  return { toolId: null, workspaceId: null, topicId: null };
}

// ===== Claude Code permission mode (global default; applied at spawn and
// switched live via harness_set_permission_mode when a session runs) =====

const MODE_KEY = 'aio-harness-claude-mode';
const loadClaudeMode = (): string => safeGet(MODE_KEY) || 'default';
const [harnessClaudeMode, setHarnessClaudeMode] = createSignal<string>(loadClaudeMode());

/** Set + persist the Claude permission-mode choice. */
const saveHarnessClaudeMode = (mode: string) => {
  setHarnessClaudeMode(mode);
  safeSet(MODE_KEY, mode);
};

// ===== Selectors =====

/** The selected workspace row. */
const currentHarnessWorkspace = () =>
  harnessWorkspaces().find((w) => w.id === currentHarnessWorkspaceId());

/** Run info of the current topic. */
const currentHarnessRun = (): HarnessRunInfo =>
  harnessRunStates()[currentHarnessTopicId() ?? ''] ?? { state: 'idle' };

/** Draft of the current topic (undefined when no turn is in flight). */
const currentHarnessDraft = () => harnessDrafts()[currentHarnessTopicId() ?? ''];

/** Terminal error of the current topic's last turn. */
const currentHarnessTurnError = () => harnessTurnErrors()[currentHarnessTopicId() ?? ''];

/** Approvals belonging to the current topic. */
const currentHarnessApprovals = () => {
  const topicId = currentHarnessTopicId();
  if (!topicId) return [];
  return harnessApprovals().filter((a) => a.sessionRowId === topicId);
};

/** Config options reported by the agent for the current topic. */
const currentHarnessConfigOptions = () => harnessConfig()[currentHarnessTopicId() ?? ''] ?? [];

/** Slash commands advertised by the agent for the current topic. */
const currentHarnessCommands = () => harnessCommands()[currentHarnessTopicId() ?? ''] ?? [];

/** Current history replacement epoch for a topic (guards in-flight DB loads). */
const harnessHistoryRevision = (sessionRowId: string) =>
  harnessHistoryRevisions()[sessionRowId] ?? 0;

/** Mark that a topic's history was replaced by a session/load replay. */
const bumpHarnessHistoryRevision = (sessionRowId: string) =>
  setHarnessHistoryRevisions((prev) => ({
    ...prev,
    [sessionRowId]: (prev[sessionRowId] ?? 0) + 1,
  }));

/** Persisted model preference for a tool. */
const harnessNativeModel = (toolId: string) => harnessNativePrefs()[toolId]?.model;

/** Persisted thinking-level preference for a tool. */
const harnessNativeThinking = (toolId: string) => harnessNativePrefs()[toolId]?.thinking;

// ===== Mutators (used by the event listeners + page actions) =====

/** Replace one workspace's topic list in the shared map (noop-safe). */
const setHarnessWorkspaceTopics = (workspaceId: string, topics: HarnessTopic[]) => {
  setHarnessTopicsByWorkspace((prev) => {
    if (prev[workspaceId] === topics) return prev;
    return { ...prev, [workspaceId]: topics };
  });
};

/**
 * Switch the active workspace. Setting null only clears the topic cursor (the
 * tool survives: the selector owns the tool choice now, several workspaces
 * share one tool). A non-null value also leaves the previous workspace's topic
 * list mounted in the shared map for the sidebar.
 */
const selectHarnessWorkspace = (id: string | null) => {
  const keepTopics = id === null ? harnessTopics() : (harnessTopicsByWorkspace()[id] ?? []);
  setCurrentHarnessWorkspaceId(id);
  if (id === null) {
    setCurrentHarnessTopicId(null);
    persistSelection();
    return;
  }
  if (!currentHarnessTopicId() || !keepTopics.some((t) => t.id === currentHarnessTopicId())) {
    setCurrentHarnessTopicId(keepTopics[0]?.id ?? null);
  }
  persistSelection();
};

/** Prune a deleted workspace's topic list from the shared map. */
const dropHarnessWorkspaceTopics = (workspaceId: string) => {
  setHarnessTopicsByWorkspace((prev) => {
    if (!(workspaceId in prev)) return prev;
    const next = { ...prev };
    delete next[workspaceId];
    return next;
  });
};

/**
 * Switch the active CLI tool. Kept generic (a future selector may scope
 * per-workspace): for now every workspace sharing the tool pane means the
 * workspace/topic cursors survive and re-resolve against the tool's rows.
 */
const selectHarnessTool = (id: string | null) => {
  setCurrentHarnessToolId(id);
  persistSelection();
};

const selectHarnessTopic = (id: string | null) => {
  setCurrentHarnessTopicId(id);
  persistSelection();
};

/** Restore the persisted selection on mount (after data loads). */
const restoreHarnessSelection = () => loadSelection();

export {
  harnessTools,
  setHarnessTools,
  harnessWorkspaces,
  setHarnessWorkspaces,
  harnessTopicsByWorkspace,
  setHarnessWorkspaceTopics,
  dropHarnessWorkspaceTopics,
  harnessTopics,
  setHarnessTopics,
  harnessMessages,
  setHarnessMessages,
  harnessRunStates,
  setHarnessRunStates,
  harnessTurnErrors,
  setHarnessTurnErrors,
  harnessDrafts,
  setHarnessDrafts,
  harnessApprovals,
  setHarnessApprovals,
  harnessPlan,
  setHarnessPlan,
  harnessConfig,
  setHarnessConfig,
  harnessCommands,
  setHarnessCommands,
  currentHarnessToolId,
  selectHarnessTool,
  currentHarnessWorkspaceId,
  selectHarnessWorkspace,
  currentHarnessTopicId,
  selectHarnessTopic,
  currentHarnessWorkspace,
  currentHarnessRun,
  currentHarnessDraft,
  currentHarnessTurnError,
  currentHarnessApprovals,
  currentHarnessConfigOptions,
  currentHarnessCommands,
  harnessHistoryRevision,
  bumpHarnessHistoryRevision,
  harnessNativePrefs,
  saveHarnessNativePref,
  harnessConfigCache,
  saveHarnessConfigCacheEntry,
  harnessSpawnPrefs,
  saveHarnessSpawnPref,
  harnessNativeModel,
  harnessNativeThinking,
  restoreHarnessSelection,
  harnessClaudeMode,
  saveHarnessClaudeMode,
};
