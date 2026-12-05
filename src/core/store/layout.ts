// Chat layout persistence — the single entry point for all localStorage access.
//
// Components (ChatPage / chatCommands / topic list) previously read and wrote
// localStorage directly, scattering persistence keys and formats across three
// places so any key rename had to be chased down individually. The core/store
// domain now owns persistence; components only consume this domain API, on the
// same level as ui-prefs' theme / reasoning / web-search settings.

type PanelSide = 'left' | 'right';

const WIDTH_KEY: Record<PanelSide, string> = {
  left: 'chat-left-panel-width',
  right: 'chat-right-panel-width',
};
const COLLAPSED_KEY: Record<PanelSide, string> = {
  left: 'left-collapsed',
  right: 'right-collapsed',
};
const FOLD_KEY = 'topic-fold-state';

/** localStorage may be disabled by policy or throw quota errors — degrade reads to null, swallow write errors (same policy as ui-prefs). */
const safeGet = (key: string): string | null => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};
const safeSet = (key: string, value: string): void => {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* restricted storage: session-only behavior */
  }
};

/** Panel width percentage; invalid/absent falls back to the default 18%. */
export const loadPanelWidth = (side: PanelSide): number => {
  const v = Number(safeGet(WIDTH_KEY[side]));
  return Number.isFinite(v) && v > 0 ? v : 18;
};

export const savePanelWidth = (side: PanelSide, width: number): void => {
  safeSet(WIDTH_KEY[side], String(width));
};

const DIFF_PANEL_WIDTH_KEY = 'chat-right-panel-diff-width';
/** Wider ceiling for the file-diff tab (the topic list stays clamped to 30%). */
const DIFF_PANEL_MIN = 15;
const DIFF_PANEL_MAX = 55;

/**
 * Width percentage of the right-hand panel while a file-diff tab is active.
 * Defaults to 42% (wider than the topic sidebar's 18% default / 30% ceiling) and is
 * clamped to 15-55%; switching back to the topic tab restores the regular width.
 */
export const loadDiffPanelWidth = (): number => {
  const v = Number(safeGet(DIFF_PANEL_WIDTH_KEY));
  if (!Number.isFinite(v) || v <= 0) return 42;
  return Math.min(Math.max(v, DIFF_PANEL_MIN), DIFF_PANEL_MAX);
};

export const saveDiffPanelWidth = (width: number): void => {
  safeSet(DIFF_PANEL_WIDTH_KEY, String(Math.min(Math.max(width, DIFF_PANEL_MIN), DIFF_PANEL_MAX)));
};

/** Panel collapsed flag ('true' string format, matching the historic values). */
export const loadPanelCollapsed = (side: PanelSide): boolean =>
  safeGet(COLLAPSED_KEY[side]) === 'true';

export const savePanelCollapsed = (side: PanelSide, collapsed: boolean): void => {
  safeSet(COLLAPSED_KEY[side], String(collapsed));
};

/**
 * Topic fold state per assistant: { [assistantId]: string[] }.
 * Storage unavailable or corrupted → session-only folds (empty set).
 */
export const loadTopicFoldState = (assistantId: string): Set<string> => {
  try {
    const raw = safeGet(FOLD_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw) as Record<string, string[]>;
    const ids = parsed[assistantId];
    return new Set(Array.isArray(ids) ? ids : []);
  } catch {
    return new Set();
  }
};

export const saveTopicFoldState = (assistantId: string, ids: Set<string>): void => {
  try {
    const raw = safeGet(FOLD_KEY);
    const parsed = raw ? (JSON.parse(raw) as Record<string, string[]>) : {};
    parsed[assistantId] = Array.from(ids);
    safeSet(FOLD_KEY, JSON.stringify(parsed));
  } catch {
    /* restricted storage: keep working session-only */
  }
};

const HARNESS_TOOL_FOLD_KEY = 'harness-tool-fold-state';

/**
 * Harness sidebar: which CLI tools have their workspace list folded.
 * Single global set keyed by tool id; storage unavailable/corrupted →
 * session-only folds (empty set).
 */
export const loadHarnessToolFoldState = (): Set<string> => {
  try {
    const raw = safeGet(HARNESS_TOOL_FOLD_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw) as string[];
    return new Set(Array.isArray(parsed) ? parsed : []);
  } catch {
    return new Set();
  }
};

export const saveHarnessToolFoldState = (ids: Set<string>): void => {
  try {
    safeSet(HARNESS_TOOL_FOLD_KEY, JSON.stringify(Array.from(ids)));
  } catch {
    /* restricted storage: keep working session-only */
  }
};
