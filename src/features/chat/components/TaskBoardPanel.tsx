/**
 * TaskBoardPanel - agent task list section inside the agent status bar.
 *
 * Round-11 redesign (user feedback): the board used to be a standalone gray-themed
 * panel above the message area, visually detached from the app theme. It now renders
 * as a section of the status bar strip (above the status row, inside the strip's
 * border): created tasks expand the strip to show the detailed rows; the collapse
 * button reduces it to a single summary line ("Tasks: N, done M, pending K").
 * Colors are CSS-variable based and follow the active theme.
 *
 * UI state lives in the task-board store (module-level), not in a component signal:
 * ChatInterface unmounts on page switches, which reset a local collapse signal and
 * the user's collapsed list sprang open again on return. When every task is
 * completed, an x button lets the user close the board manually (it reappears if a
 * later board update carries unfinished work again).
 */
import { Component, For, Show } from 'solid-js';
import {
  agentTaskBoard,
  dismissTaskBoard,
  isTaskBoardCollapsed,
  isTaskBoardDismissed,
  toggleTaskBoardCollapsed,
} from '../../../core/store/store';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

interface TaskBoardPanelProps {
  /** Current topic id; the panel only renders for the matching board. */
  topicId: string;
}

const TaskBoardPanel: Component<TaskBoardPanelProps> = (props) => {
  const board = () => {
    const b = agentTaskBoard();
    return b && b.topicId === props.topicId && b.tasks.length > 0 ? b : null;
  };

  const doneCount = () => board()!.tasks.filter((tk) => tk.status === 'completed').length;
  const pendingCount = () => board()!.tasks.filter((tk) => tk.status === 'pending').length;
  const allDone = () => board()!.tasks.every((tk) => tk.status === 'completed');

  // Hidden = the user dismissed an all-complete board and it has stayed complete.
  // Any new unfinished work (agent reopens a task / creates a new board) shows it again.
  const hidden = () => allDone() && isTaskBoardDismissed(props.topicId);

  return (
    <Show when={board() && !hidden()}>
      <div class="border-b" style={{ 'border-color': 'rgba(var(--border-rgb), 0.15)' }}>
        {/* Summary / toggle row: collapsed state shows only this line.
            rounded-t matches the strip's rounded-2xl so the hover background
            follows the frame corner (the strip does not clip children). */}
        <button
          type="button"
          class="flex items-center gap-2 w-full px-3 py-1.5 text-left cursor-pointer rounded-t-2xl bg-transparent border-none hover:bg-[rgba(var(--text-base-rgb),0.04)] transition-colors"
          onClick={() => toggleTaskBoardCollapsed(props.topicId)}
          title={
            isTaskBoardCollapsed(props.topicId)
              ? t('agent.tasks.expand')
              : t('agent.tasks.collapse')
          }
        >
          <Icon
            name="clipboard"
            size={12}
            class="shrink-0"
            style={{ color: 'rgba(var(--primary-rgb),0.7)' }}
          />
          <span class="font-medium truncate" style={{ color: 'rgba(var(--text-base-rgb),0.7)' }}>
            {t('agent.tasks.statusLine', {
              total: board()!.tasks.length,
              done: doneCount(),
              pending: pendingCount(),
            })}
          </span>
          {/* All done: manual close (x). Not shown while work is unfinished — the
              board is the live progress mirror then, and closing it hides state. */}
          <Show when={allDone()}>
            <button
              type="button"
              class="flex items-center bg-none border-none text-[rgba(var(--text-base-rgb),0.5)] cursor-pointer leading-none ml-1 p-1 transition-colors duration-200 hover:text-[var(--color-danger)]"
              onClick={(e) => {
                e.stopPropagation();
                dismissTaskBoard(props.topicId);
              }}
              title={t('common.close')}
            >
              <Icon name="x" size={12} />
            </button>
          </Show>
          <Icon
            name="triangle-down"
            size={11}
            class="shrink-0 ml-auto transition-transform duration-200"
            classList={{ '-rotate-90': isTaskBoardCollapsed(props.topicId) }}
            style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
          />
        </button>

        {/* Detailed task rows: grid-template-rows animation (0fr <-> 1fr) — pure-CSS
            height transition without measuring the content; rows stay mounted. */}
        <div
          class="grid transition-[grid-template-rows] duration-200 ease-out"
          classList={{
            'grid-rows-[0fr]': isTaskBoardCollapsed(props.topicId),
            'grid-rows-[1fr]': !isTaskBoardCollapsed(props.topicId),
          }}
        >
          <div class="overflow-hidden min-h-0">
            <div
              class="px-2 pb-2 space-y-1 max-h-[200px] overflow-y-auto scrollbar-thin transition-opacity duration-200"
              classList={{
                'opacity-0': isTaskBoardCollapsed(props.topicId),
                'opacity-100': !isTaskBoardCollapsed(props.topicId),
              }}
            >
              <For each={board()!.tasks}>
                {(task) => (
                  <div
                    class="flex items-center gap-2 rounded-md px-2 py-1 text-[11px] select-none"
                    style={{
                      background: 'rgba(var(--text-base-rgb),0.03)',
                      'border-left': `2px solid ${
                        task.status === 'in_progress'
                          ? 'rgba(var(--primary-rgb),0.55)'
                          : 'transparent'
                      }`,
                    }}
                    classList={{ 'opacity-55': task.status === 'pending' }}
                  >
                    {/* Status mark */}
                    <Show
                      when={task.status === 'completed'}
                      fallback={
                        <span
                          class="w-2 h-2 rounded-full shrink-0"
                          classList={{
                            'animate-pulse': task.status === 'in_progress',
                          }}
                          style={{
                            background:
                              task.status === 'in_progress'
                                ? 'rgba(var(--primary-rgb),0.8)'
                                : 'transparent',
                            border:
                              task.status === 'pending'
                                ? '1px solid rgba(var(--text-base-rgb),0.45)'
                                : 'none',
                          }}
                        />
                      }
                    >
                      <Icon
                        name="check"
                        size={12}
                        class="shrink-0"
                        style={{ color: 'var(--color-success)' }}
                      />
                    </Show>
                    <span
                      class="truncate"
                      classList={{ 'line-through': task.status === 'completed' }}
                      style={{
                        color:
                          task.status === 'completed'
                            ? 'rgba(var(--text-base-rgb),0.45)'
                            : 'rgba(var(--text-base-rgb),0.75)',
                      }}
                    >
                      {task.title}
                    </span>
                  </div>
                )}
              </For>
            </div>
          </div>
        </div>
      </div>
    </Show>
  );
};

export default TaskBoardPanel;
