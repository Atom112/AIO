import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { InstalledApp } from '../../core/api/apps';
import {
  activateAppsTab,
  activeAppsTabKey,
  appsTabs,
  closeAppsTab,
  openAppTab,
  openStoreTab,
  pruneAppsTabs,
  resetAppsTabs,
} from './appsTabs';

const makeApp = (id: string, uiMode: InstalledApp['uiMode'] = 'panel'): InstalledApp => ({
  id,
  version: '1.0.0',
  name: { 'en-US': id },
  capabilities: [],
  uiMode,
  enabled: true,
  disabledReason: null,
  source: 'local',
  digest: 'digest',
  installedAt: 0,
  url: `app://${id}`,
  iconUrl: null,
  description: {},
  author: null,
  homepage: null,
  license: null,
  tags: [],
  screenshots: [],
});

beforeEach(() => {
  resetAppsTabs();
});

describe('appsTabs', () => {
  it('Store 标签只打开一次', () => {
    openStoreTab();
    openStoreTab();
    expect(appsTabs()).toEqual([{ key: 'store' }]);
    expect(activeAppsTabKey()).toBe('store');
  });

  it('重复打开应用不移动位置并激活已有标签', () => {
    openAppTab('a');
    openAppTab('b');
    openAppTab('a');
    expect(appsTabs().map((tab) => tab.key)).toEqual(['app:a', 'app:b']);
    expect(activeAppsTabKey()).toBe('app:a');
  });

  it('关闭 active 依次选右邻、左邻，全关后回到启动器', () => {
    openAppTab('a');
    openAppTab('b');
    openAppTab('c');
    activateAppsTab('app:b');
    closeAppsTab('app:b');
    expect(activeAppsTabKey()).toBe('app:c');
    closeAppsTab('app:c');
    expect(activeAppsTabKey()).toBe('app:a');
    closeAppsTab('app:a');
    expect(appsTabs()).toEqual([]);
    expect(activeAppsTabKey()).toBeNull();
  });

  it('关闭非 active 标签不改变当前选择', () => {
    openAppTab('a');
    openAppTab('b');
    activateAppsTab('app:b');
    closeAppsTab('app:a');
    expect(activeAppsTabKey()).toBe('app:b');
    expect(appsTabs().map((tab) => tab.key)).toEqual(['app:b']);
  });

  it('prune 删除未安装与 inline 应用并修正 active', () => {
    openStoreTab();
    openAppTab('panel');
    openAppTab('inline');
    openAppTab('gone');
    const valid = new Map<string, InstalledApp>([
      ['panel', makeApp('panel', 'panel')],
      ['inline', makeApp('inline', 'inline')],
    ]);
    pruneAppsTabs(valid);
    expect(appsTabs().map((tab) => tab.key)).toEqual(['store', 'app:panel']);
    expect(activeAppsTabKey()).toBe('app:panel');
  });

  it('持久化恢复时坏数据回退空', async () => {
    const store = new Map<string, string>([['aio-app-tabs', '{not json']]);
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
      removeItem: (key: string) => void store.delete(key),
    });
    vi.resetModules();
    // Re-import exercises the module's load-time persistence parsing with the stub in place.
    const reloaded = await import('./appsTabs');
    expect(reloaded.appsTabs()).toEqual([]);
    expect(reloaded.activeAppsTabKey()).toBeNull();
    vi.unstubAllGlobals();
  });
});
