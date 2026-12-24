/**
 * Standalone conversation view for a subagent.
 *
 * Entered from the pull-up menu at the right of the status bar (or the compact card in the main agent timeline); replaces the whole conversation column.
 * The message stream mirrors the MAIN conversation page's rendering exactly (harness
 * round 12 feedback: the previous bespoke bubbles diverged visually):
 * - Task issued by the main agent -> right user bubble (primary background, same as main topic user messages)
 * - Each subagent round (thinking + narration + tool executions) -> one AgentProcessBlock
 *   timeline card stack, the SAME component the main topic renders (STEP_CONFIG rails,
 *   expand/collapse, ToolCallBubble bodies, streaming pulse) — zero bespoke styles.
 * - Final report after completion -> main-topic-style assistant text (no bubble) rendered as Markdown
 * - Header: back button top-left + subagent identity and status + stop button
 *
 * Data source: type='subagent' steps in agentSteps of the parent topic's assistant messages
 * (subagentSteps / subagentResult persist with the message and remain viewable after restart).
 */
import {
  Component,
  createSignal,
  createMemo,
  createEffect,
  Show,
  Index,
  onCleanup,
  onMount,
  type JSX,
} from 'solid-js';
import Icon from '../../../shared/components/Icon';
import Markdown from '../../../shared/components/Markdown';
import { t } from '../../../core/i18n';
import {
  activeSubagentView,
  setActiveSubagentView,
  findSubagentStep,
  type AgentStep,
  type Topic,
} from '../../../core/store/store';
import { stopSubagent } from '../../../core/api/chat';
import { btnIcon } from '../../../shared/components/buttonStyles';
import TopicBreadcrumb from './TopicBreadcrumb';
import AgentProcessBlock from './AgentProcessBlock';
import { mapSubagentSteps } from '../utils/subagentSteps';
import {
  getSubagentProfileStyle,
  subagentProfileLabel,
} from '../../../core/utils/subagentProfileStyle';

// ---- Profile configuration (shared by the compact card and the pull-up menu) ----
// The style registry itself lives in core/utils/subagentProfileStyle.ts (shared with
// the settings page rows); this module keeps the duration formatter.

/** milliseconds -> duration text */
export function formatSubagentDuration(ms: number): string {
  if (ms < 50) return '0.1s';
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)}s`;
  const mins = Math.floor(seconds / 60);
  const secs = Math.floor(seconds % 60);
  return t('agent.step.duration', { mins, secs });
}

/** One subagent round: the mapped AgentStep timeline slice of that round. */
interface SubagentTurn {
  /** Owning LLM round (undefined for legacy persisted data without the round field) */
  round?: number;
  steps: AgentStep[];
}

interface SubagentConversationViewProps {
  /** The main agent's current topic (subagent steps live in agentSteps of its assistant messages) */
  topic: Topic | null;
}

const SubagentConversationView: Component<SubagentConversationViewProps> = (props) => {
  const step = createMemo(() => findSubagentStep(props.topic, activeSubagentView()?.subagentId));

  // Fallback: auto-return to the main conversation when the message is deleted or topic data disappears
  createEffect(() => {
    if (activeSubagentView() && !step()) setActiveSubagentView(null);
  });

  const profileStyle = () => getSubagentProfileStyle(step()?.subagentProfile);
  const taskText = () => step()?.subagentTask || '';
  const resultText = () => step()?.subagentResult || '';
  const isRunning = () => step()?.status === 'running';
  const isError = () => step()?.status === 'error';
  const isComplete = () => step()?.status === 'complete';

  // Live timer (ticks while running; freezes to duration when complete)
  const [elapsedMs, setElapsedMs] = createSignal(0);
  createEffect(() => {
    const s = step();
    if (s && s.status === 'running' && s.timestamp) {
      const intervalId = setInterval(() => {
        if (step()?.status !== 'running') {
          clearInterval(intervalId);
          return;
        }
        setElapsedMs(Date.now() - s.timestamp);
      }, 100);
      onCleanup(() => clearInterval(intervalId));
    } else if (s && s.timestamp) {
      setElapsedMs((s.duration ?? 0) || Date.now() - s.timestamp);
    }
  });

  // Round grouping (harness round 11 shape): each round = one AgentProcessBlock with
  // its thinking + narration + tool steps. LEGACY data (no round field) falls into a
  // single pseudo-round so the timeline still renders.
  const turns = createMemo<SubagentTurn[]>(() => {
    const steps = step()?.subagentSteps || [];
    const mapped = mapSubagentSteps(steps);
    if (mapped.length === 0) return [];
    const legacy = steps.every((s) => s.round === undefined);
    if (legacy) return [{ round: undefined, steps: mapped }];
    const byRound = new Map<number, AgentStep[]>();
    for (let i = 0; i < steps.length; i++) {
      const s = steps[i];
      const m = mapped[i];
      if (!m || s.type === 'streaming') continue;
      const r = s.round ?? 0;
      const bucket = byRound.get(r);
      if (bucket) bucket.push(m);
      else byRound.set(r, [m]);
    }
    return [...byRound.entries()].map(([round, roundSteps]) => ({ round, steps: roundSteps }));
  });

  /** Whether the timeline slice of a turn is the subagent's live edge (running). */
  const turnIsActive = (turn: SubagentTurn) => {
    if (!isRunning()) return false;
    const steps = turn.steps;
    return steps.length > 0 && steps[steps.length - 1].status === 'running';
  };

  // Stop a background subagent individually (only fire-and-forget ones are findable in the registry;
  // awaited subagents stop together with the whole turn, so clicking here is an idempotent no-op)
  const [stopping, setStopping] = createSignal(false);
  const handleStop = async () => {
    const id = step()?.subagentId;
    if (!id || stopping()) return;
    setStopping(true);
    try {
      await stopSubagent(id);
    } finally {
      setStopping(false);
    }
  };

  // ---- Auto-scroll (reuses the main conversation pattern) ----
  let bodyRef: HTMLDivElement | undefined;
  // Content wrapper layer: the element the stream-following ResizeObserver observes (bodyRef is a flex-1 fixed-height
  // scroll box; observing it fires no RO on content growth, while the wrapper's height truly grows with the bubble content).
  let contentRef: HTMLDivElement | undefined;
  const [autoScroll, setAutoScroll] = createSignal(true);
  let userScrolledUp = false;
  let suppressScroll = false;

  // Scrollbar lane width (scrollbar-gutter:stable) — the header offsets by it
  // so its right edge aligns with the message column below (ChatInterface
  // does the same for its top action bar). 0 when no scrollbar is showing.
  const [scrollGutterPx, setScrollGutterPx] = createSignal(0);

  const isAtBottom = () => {
    if (!bodyRef) return true;
    const el = bodyRef;
    return el.scrollHeight - el.scrollTop - el.clientHeight < 50;
  };

  const snapToBottom = () => {
    if (!bodyRef) return;
    const el = bodyRef;
    const target = Math.max(0, el.scrollHeight - el.clientHeight);
    // Only suppress the echoed scroll event when the position actually changes: when already at the bottom (the common
    // stream-following case) no event fires, and leaving suppressScroll set would swallow the user's next scroll event
    if (el.scrollTop < target) {
      suppressScroll = true;
      el.scrollTop = target;
    }
  };

  const handleWheel = (e: WheelEvent) => {
    if (e.deltaY < 0) {
      userScrolledUp = true;
      suppressScroll = false;
      setAutoScroll(false);
    }
  };

  const handleScroll = () => {
    if (suppressScroll) {
      suppressScroll = false;
      return;
    }
    const atBottom = isAtBottom();
    setAutoScroll(atBottom);
    if (atBottom) userScrolledUp = false;
  };

  createEffect(() => {
    if (contentRef) {
      const observer = new ResizeObserver(() => {
        if (!userScrolledUp && autoScroll()) snapToBottom();
      });
      observer.observe(contentRef);
      if (bodyRef) observer.observe(bodyRef);
      onCleanup(() => observer.disconnect());
    }
  });

  // Measure the scrollbar lane once the scroll box exists and on window
  // resize (the header's margin-right tracks it). The observer above cannot
  // host this: scrollbar appearance does not resize bodyRef's border box.
  onMount(() => {
    const measure = () => {
      const el = bodyRef;
      if (el) setScrollGutterPx(Math.max(el.offsetWidth - el.clientWidth, 0));
    };
    measure();
    window.addEventListener('resize', measure);
    onCleanup(() => window.removeEventListener('resize', measure));
  });

  // Snap to bottom when entering the view
  createEffect(() => {
    if (step() && bodyRef) {
      queueMicrotask(() => {
        if (!userScrolledUp) snapToBottom();
      });
    }
  });

  // ---- Main-topic assistant row shape (MessageBubble parity) ----
  // No avatar, no bubble: a centered max-w-[820px] column (the same constraint
  // the main topic puts on assistant text), content bare on the page.
  const agentRow = (children: JSX.Element) => (
    <div class="flex flex-col items-center w-full mb-3">
      <div class="w-full max-w-[820px] px-1">{children}</div>
    </div>
  );

  return (
    <div class="flex flex-col flex-grow items-stretch rounded-[12px] box-border overflow-hidden p-[15px] pb-5 relative h-full">
      {/* Header — identical row styling to the main topic's top action bar
          (h-8, max-w-[820px] self-center + scroll-gutter margin, px-1, pb-1.5,
          no card surface); the subagent identity chips sit where the main
          topic's share/collab controls are. */}
      <div
        class="flex h-8 w-full max-w-[820px] self-center items-center justify-between gap-3 px-1 pb-1.5 shrink-0"
        style={{ 'margin-right': `${scrollGutterPx()}px` }}
      >
        <TopicBreadcrumb topic={props.topic} class="flex-1" />

        <div class="flex items-center gap-2 shrink-0">
          <span
            class="flex items-center justify-center w-5 h-5 rounded shrink-0"
            classList={{ 'agent-step-icon-running': isRunning() }}
            style={{
              background: profileStyle().bgColor,
              border: `1px solid ${profileStyle().borderColor}`,
              color: profileStyle().color,
              '--step-icon-color': profileStyle().color,
            }}
          >
            <Icon name={profileStyle().icon} size={12} />
          </span>
          <span
            class="text-[10px] px-1.5 py-0.5 rounded font-medium shrink-0"
            style={{
              color: profileStyle().color,
              background: 'rgba(var(--text-base-rgb),0.05)',
              border: `1px solid ${profileStyle().borderColor}`,
            }}
          >
            {subagentProfileLabel(step()?.subagentProfile)}
          </span>
          <Show when={step()}>
            <span class="font-mono text-[10px] text-[rgba(var(--text-base-rgb),0.35)] shrink-0">
              {formatSubagentDuration(elapsedMs())}
            </span>
          </Show>
          <Show when={isRunning()}>
            <span
              class="w-1.5 h-1.5 rounded-full animate-pulse shrink-0"
              style={{ background: profileStyle().color }}
            />
          </Show>
          <Show when={isError()}>
            <Icon name="x" size={11} class="text-red-400/70 shrink-0" />
          </Show>

          <Show when={isRunning() && step()?.subagentId}>
            <button
              type="button"
              class={
                btnIcon +
                ' w-6 h-6 shrink-0 text-[rgba(var(--text-base-rgb),0.5)] hover:text-red-400/80'
              }
              title={t('agent.subagent.stop')}
              aria-label={t('agent.subagent.stop')}
              onClick={() => void handleStop()}
            >
              <Icon name="stop" size={10} classList={{ 'animate-pulse': stopping() }} />
            </button>
          </Show>
        </div>
      </div>

      {/* Message stream: same layout as the main topic (right user bubbles + main-topic
          assistant rows). scrollbar-gutter:stable reserves the 6px scrollbar lane from
          the first paint — without it the scrollbar's late appearance (content growing
          past the fold) narrows the box and reflows every line. */}
      <div
        ref={bodyRef}
        class="flex-1 overflow-y-auto min-h-0 [scrollbar-gutter:stable]"
        onScroll={handleScroll}
        onWheel={handleWheel}
      >
        <div ref={contentRef} class="pt-3 pb-[15px]">
          <Show when={step()}>
            {/* Task issued by the main agent: right user bubble */}
            <Show when={taskText()}>
              <div class="flex items-start gap-2 mb-3 justify-end pr-[10px]">
                <div class="flex flex-col items-end max-w-[75%]">
                  <div
                    class="rounded-[10px] rounded-tr-[2px] leading-relaxed max-w-full px-[14px] py-[10px] break-words text-[rgb(var(--text-base-rgb))]"
                    style={{
                      background: 'rgba(var(--primary-rgb),0.08)',
                      border: '1px solid rgba(var(--primary-rgb),0.16)',
                      'backdrop-filter': 'blur(6px)',
                    }}
                  >
                    <div class="mt-1">
                      <Markdown content={taskText()} />
                    </div>
                  </div>
                </div>
              </div>
            </Show>

            {/* Subagent rounds: one AgentProcessBlock per round — the exact timeline
                component the main topic renders (STEP_CONFIG rails, expand/collapse,
                ToolCallBubble bodies). <Index> keeps rows alive across streamed
                deltas; the turns memo rebuilds turn objects on every delta. */}
            <Index each={turns()}>
              {(turn) =>
                agentRow(
                  <AgentProcessBlock
                    agentSteps={turn().steps}
                    isActive={turnIsActive(turn())}
                    startTime={turn().steps[0]?.timestamp}
                    keepContentStep
                  />,
                )
              }
            </Index>

            {/* Working: trailing row (executing tools / waiting for the next round) */}
            <Show when={isRunning() && turns().length === 0}>
              {agentRow(
                <div class="flex items-center gap-2 py-1 text-[rgba(var(--text-base-rgb),0.6)] italic text-[14px] select-none">
                  <Icon name="spinner" size={14} class="animate-spin opacity-50" />
                  <span class="animate-pulse">{t('agent.sub.working')}</span>
                </div>,
              )}
            </Show>

            {/* Error: red-text assistant row (main-topic style: bare text, no bubble) */}
            <Show when={isError()}>
              {agentRow(
                <div
                  class="text-[13px] leading-relaxed break-words"
                  style={{ color: 'rgba(224,85,85,0.75)' }}
                >
                  {resultText() || t('agent.sub.error')}
                </div>,
              )}
            </Show>

            {/* Final report after completion: main-topic assistant text (bare, full-width Markdown) */}
            <Show when={isComplete() && resultText()}>
              {agentRow(
                <div class="text-[rgb(var(--text-base-rgb))]">
                  <Markdown content={resultText()} />
                </div>,
              )}
            </Show>
          </Show>
        </div>
      </div>
    </div>
  );
};

export default SubagentConversationView;
