/**
 * SubagentConversationView DOM parity tests (main-topic rendering):
 * the standalone subagent view must render through the same shapes the main
 * conversation uses — no avatar, a full-width content column,
 * right-aligned task bubble, one AgentProcessBlock timeline per round, and
 * the final report as bare markdown text.
 *
 * happy-dom + solid-js/web render (the repo's vitest stack runs node-only
 * elsewhere; this file opts into the DOM environment via the docblock below).
 *
 * @vitest-environment happy-dom
 */
import { beforeAll, describe, expect, it, vi } from 'vitest';
import { render } from 'solid-js/web';
import SubagentConversationView from './SubagentConversationView';
import { setActiveSubagentView, type Topic } from '../../../core/store/store';

beforeAll(() => {
  if (!('ResizeObserver' in globalThis)) {
    // happy-dom gap: the view installs a stream-following observer.
    (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

// Tauri IPC surface is unavailable in tests; mock the API module the view's
// import graph touches.
vi.mock('../../../core/api/chat', () => ({ stopSubagent: vi.fn() }));

/** Settle Solid effects + the step render queue (150ms/card). */
const settle = (ms = 600) =>
  new Promise<void>((resolve) => {
    setTimeout(resolve, ms);
  });

const baseSubStep = {
  id: 'sa',
  type: 'subagent',
  timestamp: Date.now() - 30000,
  duration: 30000,
  subagentId: 'sub-9',
  subagentProfile: 'explorer',
  subagentName: '代码探索者',
  subagentTask: '探针任务：读取 README.md 前 20 行，统计 markdown 表格行。',
  subagentResult: '## 工作总结\n\n任务类型：只读探针任务（未修改任何文件）。',
};

/** Round-1 steps: one complete round (thinking -> tool -> narration). */
const round1 = [
  {
    id: 'a',
    type: 'thinking',
    timestamp: 1,
    status: 'complete',
    round: 1,
    summary: 'Let me read it.',
  },
  {
    id: 'b',
    type: 'tool_call',
    timestamp: 2,
    status: 'complete',
    round: 1,
    toolName: 'read_file',
    summary: '1 | # Playground ...',
  },
  {
    id: 'c',
    type: 'content',
    timestamp: 3,
    status: 'complete',
    round: 1,
    summary: '统计与身份回复：14 行。',
  },
];

const topicWith = (subSteps: unknown[], status: string): Topic =>
  ({
    id: 't1',
    name: 'Agent工具调用测试结果',
    history: [
      {
        id: 'm1',
        role: 'assistant',
        content: '',
        agentSteps: [{ ...baseSubStep, status, subagentSteps: subSteps }],
      },
    ],
  }) as unknown as Topic;

let pendingDispose: (() => void) | undefined;

/** Mount the view on a topic and open the sub-9 conversation. */
const mountAndOpen = async (topic: Topic): Promise<HTMLElement> => {
  const host = document.createElement('div');
  document.body.appendChild(host);
  const disposers: (() => void)[] = [];
  disposers.push(render(() => SubagentConversationView({ topic }), host));
  setActiveSubagentView({ assistantId: 'asst-1', topicId: topic.id!, subagentId: 'sub-9' });
  await settle();
  pendingDispose = () => disposers.forEach((d) => d());
  return host;
};

const closeView = (host: HTMLElement) => {
  setActiveSubagentView(null);
  pendingDispose?.();
  pendingDispose = undefined;
  host.remove();
};

describe('SubagentConversationView main-topic parity', () => {
  it('RUNNING round is force-expanded: step cards render immediately', async () => {
    const host = await mountAndOpen(
      topicWith(
        [
          ...round1,
          {
            id: 'd',
            type: 'thinking',
            timestamp: 4,
            status: 'running',
            round: 2,
            summary: 'Round two thinking.',
          },
        ],
        'running',
      ),
    );
    // Force-expanded while running: the live round's narration + tool + thinking
    // step cards are all visible (main-topic AgentProcessBlock behavior).
    const text = host.textContent || '';
    expect(text).toContain('Working');
    expect(text).toContain('Round two thinking.');
    closeView(host);
  });

  it('COMPLETED rounds collapse like the main topic; expanding reveals the cards', async () => {
    const host = await mountAndOpen(topicWith(round1, 'complete'));
    // Collapsed (main-topic parity): header visible, card bodies not mounted
    expect(host.textContent).toContain('Worked');
    expect(host.textContent).not.toContain('read_file');
    // Click the outer header to expand — the timeline cards appear
    const header = [...host.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('Worked'),
    );
    header?.click();
    await settle(500);
    const text = host.textContent || '';
    expect(text).toContain('read_file');
    expect(text).toContain('Let me read it.');
    closeView(host);
  });

  it('has NO avatar and spans the full content column', async () => {
    const host = await mountAndOpen(topicWith(round1, 'complete'));
    // No avatar: the old 36px profile circles are gone
    const avatars = [...host.querySelectorAll('div')].filter((d) =>
      /(^|\s)w-9(\s|$)/.test(d.className),
    );
    expect(avatars.length).toBe(0);
    // Content rows are no longer capped to a centered 820px column: they share the full column width
    const rows = [...host.querySelectorAll('div')].filter(
      (d) =>
        /(^|\s)flex-col(\s|$)/.test(d.className) &&
        /(^|\s)w-full(\s|$)/.test(d.className) &&
        /(^|\s)mb-3(\s|$)/.test(d.className),
    );
    expect(rows.length).toBeGreaterThan(0);
    const capped = [...host.querySelectorAll('div')].filter((d) =>
      d.className.includes('max-w-[820px]'),
    );
    expect(capped.length).toBe(0);
    closeView(host);
  });

  it('renders the final report as markdown text (bare, no bubble)', async () => {
    const host = await mountAndOpen(topicWith(round1, 'complete'));
    // DOMPurify degrades to text-only under happy-dom (missing DOM APIs), so
    // assert on raw text across segments, not on <h2> tags. The task bubble
    // also renders a markdown-segment — scan all of them for the report.
    const all = [...host.querySelectorAll('.markdown-segment')].map((s) => s.textContent || '');
    expect(all.some((t) => t.includes('工作总结') && t.includes('只读探针任务'))).toBe(true);
    closeView(host);
  });

  it('shows the task as a right-aligned user bubble', async () => {
    const host = await mountAndOpen(topicWith(round1, 'complete'));
    const bubble = [...host.querySelectorAll('div')].find((d) =>
      d.className.includes('max-w-[75%]'),
    );
    expect(bubble?.textContent).toContain('探针任务');
    const row = bubble?.closest('.justify-end');
    expect(row).toBeTruthy();
    closeView(host);
  });
});
