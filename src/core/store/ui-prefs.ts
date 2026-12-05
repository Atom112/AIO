// UI preferences and local persistence (dark mode / reasoning level / search toggle / auto-start confirmation).

import { createSignal } from 'solid-js';

/** Dark mode signal, read from localStorage. */
export const [isDarkMode, setIsDarkMode] = createSignal(
  localStorage.getItem('dark-mode') === 'true',
);

/** Reasoning effort (off / low / medium / high). */
export type ReasoningLevel = 'off' | 'low' | 'medium' | 'high';
const REASONING_KEY = 'chat-reasoning-level';
export const [reasoningLevel, setReasoningLevel] = createSignal<ReasoningLevel>(
  (localStorage.getItem(REASONING_KEY) as ReasoningLevel) || 'off',
);
export const persistReasoningLevel = (lvl: ReasoningLevel) => {
  setReasoningLevel(lvl);
  localStorage.setItem(REASONING_KEY, lvl);
};
/** Web search toggle. */
const WEB_SEARCH_KEY = 'chat-web-search';
export const [webSearchEnabled, setWebSearchEnabled] = createSignal<boolean>(
  localStorage.getItem(WEB_SEARCH_KEY) === 'true',
);
export const persistWebSearch = (enabled: boolean) => {
  setWebSearchEnabled(enabled);
  localStorage.setItem(WEB_SEARCH_KEY, String(enabled));
};

/** App font family (empty = the default system stack). */
const APP_FONT_KEY = 'aio-app-font';
/**
 * Coerce a stored/selected font family.
 * @param value raw localStorage value or dropdown selection
 * @returns trimmed family name without control characters (empty when unset)
 */
export const normalizeAppFont = (value: string | null | undefined): string => {
  if (typeof value !== 'string') return '';
  return [...value]
    .filter((ch) => ch.charCodeAt(0) >= 0x20 && ch.charCodeAt(0) !== 0x7f)
    .join('')
    .trim()
    .slice(0, 120);
};
export const [appFont, setAppFont] = createSignal(
  normalizeAppFont(localStorage.getItem(APP_FONT_KEY)),
);
/** Persist the app font family; empty removes the override. */
export const persistAppFont = (font: string): void => {
  const normalized = normalizeAppFont(font);
  setAppFont(normalized);
  try {
    if (normalized) localStorage.setItem(APP_FONT_KEY, normalized);
    else localStorage.removeItem(APP_FONT_KEY);
  } catch {
    /* restricted storage: the session keeps the selection */
  }
};
/**
 * CSS `font-family` value for a stored family name (quoted + system fallbacks).
 * @param font family name; empty yields an empty string (no override)
 */
export const appFontStack = (font: string): string => {
  const normalized = normalizeAppFont(font);
  if (!normalized) return '';
  return `${JSON.stringify(normalized)}, ui-sans-serif, system-ui, sans-serif`;
};

/** App font-size stops. `standard` is the current/default size (scale 1). */
export type AppFontSize = 'small' | 'standard' | 'large' | 'xlarge';

const APP_FONT_SIZE_KEY = 'aio-app-font-size';

const APP_FONT_SIZE_SCALES: Record<AppFontSize, number> = {
  small: 0.875,
  standard: 1,
  large: 1.125,
  xlarge: 1.25,
};

/** Coerce a stored/selected font size to a known stop (invalid → standard). */
export const normalizeAppFontSize = (value: string | null | undefined): AppFontSize => {
  return value === 'small' || value === 'large' || value === 'xlarge' || value === 'standard'
    ? value
    : 'standard';
};

export const [appFontSize, setAppFontSize] = createSignal<AppFontSize>(
  normalizeAppFontSize(localStorage.getItem(APP_FONT_SIZE_KEY)),
);

/** Persist the app font-size stop. */
export const persistAppFontSize = (size: AppFontSize): void => {
  const normalized = normalizeAppFontSize(size);
  setAppFontSize(normalized);
  try {
    localStorage.setItem(APP_FONT_SIZE_KEY, normalized);
  } catch {
    /* restricted storage: the session keeps the selection */
  }
};

/** Multiplier applied to the app's text-size tokens (spacing stays unchanged). */
export const appFontScale = (size: AppFontSize): number => APP_FONT_SIZE_SCALES[size] ?? 1;

/** Whether the user has confirmed allowing auto-start of the local inference engine (first start requires confirmation). */
const AUTO_START_KEY = 'aio-local-auto-start-confirmed';
export const isLocalAutoStartConfirmed = (): boolean => {
  try {
    return localStorage.getItem(AUTO_START_KEY) === '1';
  } catch {
    return false;
  }
};
export const setLocalAutoStartConfirmed = (): void => {
  try {
    localStorage.setItem(AUTO_START_KEY, '1');
  } catch {
    /* ignore */
  }
};

/** Local model market download source preference — components go through this domain API instead of raw localStorage. */
type DownloadSourcePref = 'auto' | 'modelscope' | 'huggingface';
const DOWNLOAD_SOURCE_KEY = 'aio-local-model-source';
export const loadDownloadSourcePref = (): DownloadSourcePref => {
  try {
    const v = localStorage.getItem(DOWNLOAD_SOURCE_KEY);
    if (v === 'auto' || v === 'modelscope' || v === 'huggingface') return v;
  } catch {
    /* ignore */
  }
  return 'auto';
};
export const saveDownloadSourcePref = (s: DownloadSourcePref): void => {
  try {
    localStorage.setItem(DOWNLOAD_SOURCE_KEY, s);
  } catch {
    /* ignore */
  }
};

/** Whether the provider list shows the full catalog instead of the curated featured set. */
const PROVIDER_SHOW_ALL_KEY = 'aio-provider-show-all';
const loadProviderShowAll = (): boolean => {
  try {
    return localStorage.getItem(PROVIDER_SHOW_ALL_KEY) === 'true';
  } catch {
    return false;
  }
};
export const [providerShowAll, setProviderShowAll] = createSignal(loadProviderShowAll());
export const persistProviderShowAll = (showAll: boolean): void => {
  setProviderShowAll(showAll);
  try {
    localStorage.setItem(PROVIDER_SHOW_ALL_KEY, String(showAll));
  } catch {
    /* ignore */
  }
};
