/**
 * Thinking block (reasoning / chain-of-thought)
 *
 * Renders the model's <think>...</think> reasoning content.
 * - While streaming: auto-expanded, header shows "thinking" + animated dots
 * - Once complete: collapsed by default, header shows "thought for X.Xs"
 * - Acrylic theme: subtle translucent background + italic text + one left rail
 */
import { Component, createSignal, onCleanup, createEffect } from 'solid-js';
import Icon from './Icon';
import { t } from '../../core/i18n';

interface ThinkBlockProps {
  /** Plain-text reasoning content (without the <think> tags) */
  content: string;
  /** Whether the stream is still generating */
  isStreaming?: boolean;
}

const ThinkBlock: Component<ThinkBlockProps> = (props) => {
  const [userExpanded, setUserExpanded] = createSignal<boolean | null>(null);

  /** Force expanded while streaming; user-controlled after completion */
  const isExpanded = () => {
    if (props.isStreaming) return true;
    return userExpanded() ?? false;
  };

  // Round-11 feedback: the reasoning body is a capped scroll box (max-h-360px) but had
  // no follow logic — while streaming, new text grew below the fold and had to be
  // scrolled to manually. Follow the bottom while streaming; a wheel-up pauses the
  // follow, scrolling back to the bottom (50px threshold) resumes it.
  let bodyRef: HTMLDivElement | undefined;
  let bodyFollowPaused = false;
  const handleBodyWheel = (e: WheelEvent) => {
    if (e.deltaY < 0) bodyFollowPaused = true;
  };
  const handleBodyScroll = () => {
    const el = bodyRef;
    if (!el) return;
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 50) bodyFollowPaused = false;
  };
  createEffect(() => {
    const content = props.content; // track content growth
    void content;
    if (props.isStreaming && bodyRef && !bodyFollowPaused) {
      bodyRef.scrollTop = bodyRef.scrollHeight;
    }
  });

  const [elapsedMs, setElapsedMs] = createSignal(0);
  let startTs = 0;

  createEffect(() => {
    if (props.isStreaming) {
      startTs = performance.now();
      const intervalId = setInterval(() => {
        if (!props.isStreaming) {
          clearInterval(intervalId);
          return;
        }
        setElapsedMs(performance.now() - startTs);
      }, 100);
      onCleanup(() => clearInterval(intervalId));
    } else {
      if (startTs) setElapsedMs(performance.now() - startTs);
    }
  });

  const formatDuration = (ms: number) => {
    if (ms < 50) return '0.1s';
    return `${(ms / 1000).toFixed(1)}s`;
  };

  const toggle = () => {
    if (props.isStreaming) return;
    setUserExpanded((p) => !(p ?? false));
  };

  return (
    <div
      class="my-3 overflow-hidden border-l-2 animate-expand-width"
      style={{ 'border-left-color': 'rgba(var(--primary-rgb),0.55)' }}
      classList={{ 'is-open': isExpanded(), 'is-streaming': props.isStreaming }}
    >
      <button
        type="button"
        class="flex items-center w-full gap-2 px-3 py-2 cursor-pointer select-none bg-transparent border-none text-[rgba(var(--text-base-rgb),0.5)] text-xs transition-colors duration-200 hover:text-[rgba(var(--text-base-rgb),0.75)]"
        onClick={toggle}
        aria-expanded={isExpanded()}
      >
        <span class="flex items-center justify-center w-5 h-5 rounded bg-[rgba(var(--overlay-rgb),0.05)] relative">
          <Icon name={props.isStreaming ? 'sparkles' : 'brain'} size={13} class="w-3.5 h-3.5" />
        </span>
        <span class="font-medium flex-none">
          {props.isStreaming ? t('chat.thinkingActive') : t('chat.thought')}
        </span>
        <span class="font-mono text-[rgba(var(--text-base-rgb),0.3)] text-[11px] flex-none ml-0.5">
          {formatDuration(elapsedMs())}
        </span>
        <span
          class="flex items-center justify-center ml-auto text-[rgba(var(--text-base-rgb),0.3)] transition-[transform,color] duration-200"
          aria-hidden="true"
        >
          <Icon name="arrow-left" size={11} class="-rotate-90 transition-transform duration-200" />
        </span>
      </button>
      <div class="px-3 overflow-hidden">
        <div
          ref={bodyRef}
          onWheel={handleBodyWheel}
          onScroll={handleBodyScroll}
          class="text-[12.5px] leading-relaxed italic whitespace-pre-wrap break-words text-[rgba(var(--text-base-rgb),0.55)] px-2.5 py-2 max-h-[360px] overflow-y-auto"
        >
          {props.content}
        </div>
      </div>
    </div>
  );
};

export default ThinkBlock;
