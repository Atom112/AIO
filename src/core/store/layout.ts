// Chat layout persistence — the domain API for chat-layout keys.
//
// Components (ChatPage / chatCommands / topic list) previously read and wrote
// localStorage directly, scattering persistence keys and formats across three
// places so any key rename had to be chased down individually. The core/store
// domain now owns persistence; components only consume this domain API, on the
// same level as ui-prefs' theme / reasoning / web-search settings.

import { safeGet, safeSet } from '../utils/localStorage';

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

/** Panel width percentage; invalid/absent falls back to the default 18%. */
export const loadPanelWidth = (side: PanelSide): number => {
  const v = Number(safeGet(WIDTH_KEY[side]));
  return Number.isFinite(v) && v > 0 ? v : 18;
};

export const savePanelWidth = (side: PanelSide, width: number): void => {
  safeSet(WIDTH_KEY[side], String(width));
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

const TOPIC_DRAWER_EXPANDED_KEY = 'chat-topic-drawer-expanded';
const TOPIC_DRAWER_HEIGHT_KEY = 'chat-topic-drawer-height';
/** Minimum height (px) of the collapsible topics drawer body. */
export const TOPIC_DRAWER_MIN_PX = 120;
const TOPIC_DRAWER_DEFAULT_PX = 224;

/** Topics drawer open flag; absent defaults to open. */
export const loadTopicDrawerExpanded = (): boolean =>
  safeGet(TOPIC_DRAWER_EXPANDED_KEY) !== 'false';

export const saveTopicDrawerExpanded = (expanded: boolean): void => {
  safeSet(TOPIC_DRAWER_EXPANDED_KEY, String(expanded));
};

/** Drawer body height (px); invalid or below-minimum values fall back to the default. */
export const loadTopicDrawerHeight = (): number => {
  const v = Number(safeGet(TOPIC_DRAWER_HEIGHT_KEY));
  return Number.isFinite(v) && v >= TOPIC_DRAWER_MIN_PX ? v : TOPIC_DRAWER_DEFAULT_PX;
};

export const saveTopicDrawerHeight = (height: number): void => {
  safeSet(TOPIC_DRAWER_HEIGHT_KEY, String(Math.round(height)));
};

const HARNESS_TOOL_FOLD_KEY = 'harness-tool-fold-state';

/**
 * Harness sidebar: which workspaces have their topic list folded (the storage
 * slot predates the unified workspace view, which reused the old tool-fold
 * state). Single global set keyed by workspace id; storage
 * unavailable/corrupted → session-only folds (empty set).
 */
export const loadHarnessWorkspaceFoldState = (): Set<string> => {
  try {
    const raw = safeGet(HARNESS_TOOL_FOLD_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw) as string[];
    return new Set(Array.isArray(parsed) ? parsed : []);
  } catch {
    return new Set();
  }
};

export const saveHarnessWorkspaceFoldState = (ids: Set<string>): void => {
  try {
    safeSet(HARNESS_TOOL_FOLD_KEY, JSON.stringify(Array.from(ids)));
  } catch {
    /* restricted storage: keep working session-only */
  }
};
