import { beforeEach, describe, expect, it } from 'vitest';

// File-diff tabs of the chat tab strip: opening dedupes by file, closing the
// active tab falls back to a neighbouring file and finally to the chat view —
// the rules that decide which diff (or the chat) the main tab surface shows.
import {
  activeDiffTabId,
  closeDiffTab,
  diffTabs,
  markDiffTabReverted,
  openDiffTab,
  resetDiffTabs,
} from './diff-tabs';

const change = (filePath: string, diff = '@@ -1 +1 @@') => ({
  filePath,
  action: 'modify' as const,
  diff,
  summary: '+1 -0',
});

beforeEach(() => {
  resetDiffTabs();
});

describe('diff tabs', () => {
  it('打开文件创建标签并激活最新一个', () => {
    openDiffTab(change('a.ts'));
    openDiffTab(change('b.ts'));
    expect(diffTabs().map((tab) => tab.filePath)).toEqual(['a.ts', 'b.ts']);
    expect(activeDiffTabId()).toBe(diffTabs()[1].id);
  });

  it('同一文件再次打开复用标签并刷新内容', () => {
    openDiffTab(change('a.ts', 'old'));
    const id = diffTabs()[0].id;
    openDiffTab(change('a.ts', 'new'), true);
    expect(diffTabs()).toHaveLength(1);
    expect(diffTabs()[0].id).toBe(id);
    expect(diffTabs()[0].diff).toBe('new');
    expect(diffTabs()[0].allReverted).toBe(true);
    expect(activeDiffTabId()).toBe(id);
  });

  it('关闭激活标签后先切到右侧邻居，再回退到左侧', () => {
    openDiffTab(change('a.ts'));
    openDiffTab(change('b.ts'));
    openDiffTab(change('c.ts'));
    const [a, b, c] = diffTabs();
    openDiffTab(change('a.ts'));
    closeDiffTab(a.id);
    expect(activeDiffTabId()).toBe(b.id);
    closeDiffTab(b.id);
    expect(activeDiffTabId()).toBe(c.id);
    closeDiffTab(c.id);
    expect(activeDiffTabId()).toBeNull();
    expect(diffTabs()).toEqual([]);
  });

  it('撤销成功后标记标签为已撤销，内容仍保留', () => {
    openDiffTab(change('a.ts'));
    openDiffTab(change('b.ts'));
    const [a, b] = diffTabs();
    markDiffTabReverted(a.id);
    expect(diffTabs()[0].allReverted).toBe(true);
    expect(diffTabs()[0].diff).toBe(a.diff);
    expect(diffTabs()[1].allReverted).toBe(false);
    expect(activeDiffTabId()).toBe(b.id);
  });

  it('关闭非激活标签不改变当前选择', () => {
    openDiffTab(change('a.ts'));
    openDiffTab(change('b.ts'));
    const [a, b] = diffTabs();
    closeDiffTab(a.id);
    expect(activeDiffTabId()).toBe(b.id);
    expect(diffTabs().map((tab) => tab.filePath)).toEqual(['b.ts']);
  });
});
