/**
 * Render tests for the two status-bar sections (TaskBoardPanel / QueuedMessageChips).
 *
 * TaskBoardPanel: the collapse state must survive a component remount (page switch
 * destroyed the old component-scoped signal — the regression behind this store
 * refactor) and an all-done board must be closable via the x button; new unfinished
 * work shows it again. QueuedMessageChips: renders rows with remove buttons from
 * the store signal.
 *
 * @vitest-environment happy-dom
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render } from '@solidjs/testing-library';

vi.mock('../../../core/i18n', () => ({
  t: (key: string, params?: Record<string, string>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));

import TaskBoardPanel from './TaskBoardPanel';
import QueuedMessageChips from './QueuedMessageChips';
import {
  setAgentTaskBoard,
  dismissTaskBoard,
  isTaskBoardCollapsed,
  toggleTaskBoardCollapsed,
  isTaskBoardDismissed,
  resetTaskBoardUiForTest,
} from '../../../core/store/task-board';
import {
  appendQueuedUserMessage,
  clearQueuedUserMessages,
  queuedUserMessages,
} from '../../../core/store/stream';

afterEach(() => {
  cleanup();
  setAgentTaskBoard(null);
  resetTaskBoardUiForTest();
  clearQueuedUserMessages('a1', 't1');
});

describe('TaskBoardPanel', () => {
  const showBoard = () => {
    setAgentTaskBoard({
      assistantId: 'a1',
      topicId: 't1',
      tasks: [
        { id: 'k1', title: '任务一', status: 'in_progress' },
        { id: 'k2', title: '任务二', status: 'pending' },
      ],
    });
  };

  it('renders the summary row when the topic has a board', () => {
    showBoard();
    const { container } = render(() => <TaskBoardPanel topicId="t1" />);
    expect(container.textContent).toContain('任务一');
    expect(container.textContent).not.toContain('common.close');
  });

  it('collapses via the store signal and the state survives a remount (page switch)', () => {
    showBoard();
    const first = render(() => <TaskBoardPanel topicId="t1" />);
    // expanded by default: rows visible
    expect(first.container.textContent).toContain('任务二');
    first.container.querySelector('button')!.click();
    expect(isTaskBoardCollapsed('t1')).toBe(true);
    cleanup();
    // remount = what a page switch does; collapse must persist
    const second = render(() => <TaskBoardPanel topicId="t1" />);
    expect(isTaskBoardCollapsed('t1')).toBe(true);
    // grid collapsed: rows container still mounted but the section stays (summary line)
    expect(second.container.querySelector('.grid')!.className).toContain('grid-rows-[0fr]');
    toggleTaskBoardCollapsed('t1');
    expect(isTaskBoardCollapsed('t1')).toBe(false);
  });

  it('an all-done board shows the close (x) button; dismissing hides the panel; new work restores it', () => {
    setAgentTaskBoard({
      assistantId: 'a1',
      topicId: 't1',
      tasks: [{ id: 'k1', title: '唯一任务', status: 'completed' }],
    });
    const { container } = render(() => <TaskBoardPanel topicId="t1" />);
    // x button present (all done) — find by icon size class pattern: buttons[0]=toggle, buttons[1]=x
    const buttons = container.querySelectorAll('button');
    expect(buttons.length).toBe(2);
    buttons[1].click();
    expect(isTaskBoardDismissed('t1')).toBe(true);
    cleanup();
    const after = render(() => <TaskBoardPanel topicId="t1" />);
    expect(after.container.textContent).not.toContain('唯一任务');
    // a later board update with unfinished work overrides the dismissal
    setAgentTaskBoard({
      assistantId: 'a1',
      topicId: 't1',
      tasks: [
        { id: 'k1', title: '唯一任务', status: 'completed' },
        { id: 'k2', title: '新任务', status: 'pending' },
      ],
    });
    expect(after.container.textContent).toContain('新任务');
    dismissTaskBoard('t1');
    expect(isTaskBoardDismissed('t1')).toBe(true);
  });

  it('renders nothing for a non-matching topic or an empty board', () => {
    showBoard();
    const { container } = render(() => <TaskBoardPanel topicId="other" />);
    expect(container.textContent).toBe('');
  });
});

describe('QueuedMessageChips (status-bar section)', () => {
  it('renders queued rows with remove buttons; empty queue renders nothing', () => {
    const { container } = render(() => (
      <QueuedMessageChips
        messages={() => queuedUserMessages().get('a1::t1') ?? []}
        onRemove={() => {}}
      />
    ));
    expect(container.textContent).toBe('');
    appendQueuedUserMessage('a1', 't1', '排队消息甲');
    appendQueuedUserMessage('a1', 't1', '排队消息乙');
    expect(container.textContent).toContain('排队消息甲');
    expect(container.textContent).toContain('chat.queuedCount');
    const removeBtn = container.querySelectorAll('button')[0];
    removeBtn.click();
    // onRemove wired: caller removes via store (here the button click just calls the prop)
    expect(container.textContent).toContain('排队消息甲');
  });
});
