import { beforeEach, describe, expect, it, vi } from 'vitest';
import { selectHarnessTopic, type HarnessTopic } from '../../core/store/harness';
import {
  closeHarnessTab,
  closeHarnessTabsWhere,
  harnessTabs,
  openHarnessTab,
  pruneHarnessTabs,
  resetHarnessTabs,
  syncHarnessTabTitles,
} from './harnessTabs';

const topic = (
  id: string,
  title = id,
  toolId = 'claude',
  workspacePath = '/work',
): HarnessTopic => ({
  id,
  toolId,
  workspacePath,
  title,
  createdAt: '2024-01-01T00:00:00Z',
  updatedAt: '2024-01-01T00:00:00Z',
});

beforeEach(() => {
  resetHarnessTabs();
  selectHarnessTopic(null);
});

describe('harnessTabs', () => {
  it('重复打开 topic 保持位置并更新标题', () => {
    openHarnessTab(topic('a', 'A'), 'ws1');
    openHarnessTab(topic('b', 'B'), 'ws1');
    openHarnessTab(topic('a', 'A2'), 'ws1');
    expect(harnessTabs().map((tab) => tab.topicId)).toEqual(['a', 'b']);
    expect(harnessTabs().map((tab) => tab.title)).toEqual(['A2', 'B']);
  });

  it('标题同步只更新匹配的 topicId', () => {
    openHarnessTab(topic('a', 'old'), 'ws1');
    openHarnessTab(topic('b', 'keep'), 'ws1');
    syncHarnessTabTitles([topic('a', 'new'), topic('b', 'keep')]);
    expect(harnessTabs().map((tab) => tab.title)).toEqual(['new', 'keep']);
  });

  it('超过 8 个标签时从头部淘汰最旧', () => {
    for (let i = 0; i < 10; i++) openHarnessTab(topic(`t${i}`), 'ws1');
    expect(harnessTabs().map((tab) => tab.topicId)).toEqual([
      't2',
      't3',
      't4',
      't5',
      't6',
      't7',
      't8',
      't9',
    ]);
  });

  it('关闭 active 标签优先右邻，其次左邻，最后返回 null', () => {
    openHarnessTab(topic('a'), 'ws1');
    openHarnessTab(topic('b'), 'ws1');
    openHarnessTab(topic('c'), 'ws1');

    selectHarnessTopic('b');
    expect(closeHarnessTab('b')).toBe('c');

    selectHarnessTopic('c');
    expect(closeHarnessTab('c')).toBe('a');

    selectHarnessTopic('a');
    expect(closeHarnessTab('a')).toBeNull();
    expect(harnessTabs()).toEqual([]);
  });

  it('关闭非 active 标签保持当前 topic', () => {
    openHarnessTab(topic('a'), 'ws1');
    openHarnessTab(topic('b'), 'ws1');
    selectHarnessTopic('b');
    expect(closeHarnessTab('a')).toBe('b');
  });

  it('批量清除 workspace 返回正确邻居', () => {
    openHarnessTab(topic('a'), 'ws1');
    openHarnessTab(topic('b'), 'ws2');
    openHarnessTab(topic('c'), 'ws2');
    openHarnessTab(topic('d'), 'ws1');
    selectHarnessTopic('b');
    expect(closeHarnessTabsWhere((tab) => tab.workspaceId === 'ws2')).toBe('d');
    expect(harnessTabs().map((tab) => tab.topicId)).toEqual(['a', 'd']);
  });

  it('prune 保留集合并返回替换邻居', () => {
    openHarnessTab(topic('a'), 'ws1');
    openHarnessTab(topic('b'), 'ws1');
    openHarnessTab(topic('c'), 'ws1');
    selectHarnessTopic('b');
    expect(pruneHarnessTabs(new Set(['a', 'c']))).toBe('c');
    expect(harnessTabs().map((tab) => tab.topicId)).toEqual(['a', 'c']);
  });

  it('重置后状态为空', () => {
    openHarnessTab(topic('a'), 'ws1');
    resetHarnessTabs();
    expect(harnessTabs()).toEqual([]);
  });

  it('持久化恢复时坏数据回退空', async () => {
    const store = new Map<string, string>([['aio-harness-tabs', '[{"topicId":1}]']]);
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
      removeItem: (key: string) => void store.delete(key),
    });
    vi.resetModules();
    // Re-import exercises the module's load-time persistence parsing with the stub in place.
    const reloaded = await import('./harnessTabs');
    expect(reloaded.harnessTabs()).toEqual([]);
    vi.unstubAllGlobals();
  });
});
