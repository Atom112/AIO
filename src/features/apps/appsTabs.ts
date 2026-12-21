/**
 * Micro-app page tabs (persisted): a fixed Store tab plus one tab per opened
 * installed app. `ui.mode: inline` apps never get a tab (they render as the
 * floating card), so pruning removes any stale inline app tabs.
 */
import { createEffect, createSignal } from 'solid-js';
import { safeGet, safeSet } from '../../core/utils/localStorage';
import type { InstalledApp } from '../../core/api/apps';

const STORAGE_KEY = 'aio-app-tabs';

export type AppsTab = { key: 'store' } | { key: `app:${string}`; appId: string };

interface PersistedAppsTabs {
  tabs: AppsTab[];
  activeKey: string | null;
}

function isAppsTab(value: unknown): value is AppsTab {
  if (!value || typeof value !== 'object') return false;
  const v = value as Record<string, unknown>;
  if (v.key === 'store') return v.appId === undefined;
  if (typeof v.key !== 'string' || typeof v.appId !== 'string') return false;
  return v.key === `app:${v.appId}`;
}

function resolveActive(tabs: AppsTab[], activeKey: string | null): string | null {
  if (tabs.length === 0) return null;
  if (activeKey && tabs.some((tab) => tab.key === activeKey)) return activeKey;
  return tabs[0].key;
}

function loadTabs(): PersistedAppsTabs {
  try {
    const raw = safeGet(STORAGE_KEY);
    if (!raw) return { tabs: [], activeKey: null };
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return { tabs: [], activeKey: null };
    const record = parsed as Record<string, unknown>;
    if (!Array.isArray(record.tabs)) return { tabs: [], activeKey: null };
    const seen = new Set<string>();
    const tabs: AppsTab[] = [];
    for (const item of record.tabs) {
      if (!isAppsTab(item) || seen.has(item.key)) continue;
      seen.add(item.key);
      tabs.push(item);
    }
    const activeKey = typeof record.activeKey === 'string' ? record.activeKey : null;
    return { tabs, activeKey: resolveActive(tabs, activeKey) };
  } catch {
    return { tabs: [], activeKey: null };
  }
}

const initial = loadTabs();
export const [appsTabs, setAppsTabs] = createSignal<AppsTab[]>(initial.tabs);
export const [activeAppsTabKey, setActiveAppsTabKey] = createSignal<string | null>(
  initial.activeKey,
);

// Write-through persistence: every mutation is saved immediately.
createEffect(() => {
  safeSet(STORAGE_KEY, JSON.stringify({ tabs: appsTabs(), activeKey: activeAppsTabKey() }));
});

/** Open (or activate) the fixed Store tab. */
export function openStoreTab(): void {
  const tabs = appsTabs();
  if (!tabs.some((tab) => tab.key === 'store')) {
    setAppsTabs([...tabs, { key: 'store' }]);
  }
  setActiveAppsTabKey('store');
}

/** Open an app tab, or activate it when already open (order unchanged). */
export function openAppTab(appId: string): void {
  const key: `app:${string}` = `app:${appId}`;
  const tabs = appsTabs();
  if (!tabs.some((tab) => tab.key === key)) {
    setAppsTabs([...tabs, { key, appId }]);
  }
  setActiveAppsTabKey(key);
}

/** Activate a tab key (invalid keys normalize to the first tab / null when empty). */
export function activateAppsTab(key: string | null): void {
  setActiveAppsTabKey(resolveActive(appsTabs(), key));
}

/** Close a tab; closing the active tab falls back to the right neighbour, then the left. */
export function closeAppsTab(key: string): void {
  const before = appsTabs();
  const index = before.findIndex((tab) => tab.key === key);
  if (index < 0) return;
  const next = before.filter((tab) => tab.key !== key);
  setAppsTabs(next);
  const current = activeAppsTabKey();
  if (current !== key) {
    setActiveAppsTabKey(resolveActive(next, current));
    return;
  }
  const neighbour = next[index] ?? next[index - 1] ?? null;
  setActiveAppsTabKey(neighbour ? neighbour.key : null);
}

/** Drop tabs for apps that are no longer installed (or are inline-only) and fix the active key. */
export function pruneAppsTabs(validApps: Map<string, InstalledApp>): void {
  const before = appsTabs();
  const next = before.filter(
    (tab) =>
      tab.key === 'store' ||
      (tab.appId !== undefined &&
        validApps.has(tab.appId) &&
        validApps.get(tab.appId)!.uiMode !== 'inline'),
  );
  const current = activeAppsTabKey();
  if (next.length === before.length) {
    const resolved = resolveActive(next, current);
    if (resolved !== current) setActiveAppsTabKey(resolved);
    return;
  }
  setAppsTabs(next);
  if (next.length === 0) {
    setActiveAppsTabKey(null);
    return;
  }
  if (current && next.some((tab) => tab.key === current)) {
    setActiveAppsTabKey(current);
    return;
  }
  const currentIndex = before.findIndex((tab) => tab.key === current);
  if (currentIndex >= 0) {
    const survive = new Set(next.map((tab) => tab.key));
    for (let i = currentIndex + 1; i < before.length; i++) {
      if (survive.has(before[i].key)) {
        setActiveAppsTabKey(before[i].key);
        return;
      }
    }
    for (let i = currentIndex - 1; i >= 0; i--) {
      if (survive.has(before[i].key)) {
        setActiveAppsTabKey(before[i].key);
        return;
      }
    }
  }
  setActiveAppsTabKey(next[0].key);
}

/** Test-only reset. */
export function resetAppsTabs(): void {
  setAppsTabs([]);
  setActiveAppsTabKey(null);
}
