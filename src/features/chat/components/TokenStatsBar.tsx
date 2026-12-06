/**
 * TokenStatsBar - compact single-line token/context stats bar
 *
 * Sits between the chat input and the agent mode selector, showing one row:
 *   context progress bar | input/output tokens | message count | tool calls
 *
 * The whole row is a button: clicking opens an upward detail panel (context window
 * occupancy, session token totals, cache hit rate, tool calls, TTFT, cost). The old
 * hover tooltip was replaced by that panel so the numbers are reachable on touch.
 */

import { Component, Show, createMemo, createSignal, onCleanup, onMount } from 'solid-js';
import {
  datas,
  currentAssistantId,
  currentTopicId,
  selectedModel,
} from '../../../core/store/store';
import { getCachedCatalog } from '../../../core/utils/models';
import type { Topic } from '../../../core/store/store';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

function fmt(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

/** Milliseconds for a latency readout: "820ms" below one second, "1.2s" above. */
function fmtMs(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

function fmtPrice(n: number): string {
  if (n <= 0) return '$0';
  if (n < 0.0001) return '<$0.0001';
  if (n < 0.01) return `$${n.toFixed(4)}`;
  if (n < 1) return `$${n.toFixed(3)}`;
  return `$${n.toFixed(2)}`;
}

function usageColor(pct: number): string {
  if (pct > 0.95) return 'var(--color-danger)';
  if (pct > 0.85) return 'var(--color-warn)';
  if (pct > 0.7) return 'var(--color-warn)';
  return 'rgba(var(--text-base-rgb),0.45)';
}

const StatsRow: Component<{ label: string; value: string; color?: string }> = (props) => (
  <div class="flex items-center justify-between gap-3 px-1.5 py-1 rounded-md text-[11px]">
    <span style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>{props.label}</span>
    <span
      class="font-mono whitespace-nowrap"
      style={{ color: props.color ?? 'rgba(var(--text-base-rgb),0.75)' }}
    >
      {props.value}
    </span>
  </div>
);

const TokenStatsBar: Component = () => {
  const [open, setOpen] = createSignal(false);
  let containerRef: HTMLDivElement | undefined;

  // M-4: model-catalog meta lookup extracted into its own memo. It used to run
  // inside the stats memo below, so EVERY stats-affecting event (each tool
  // result / usage ping — 3-6 per tool call) re-scanned the whole models array;
  // now it only recomputes when the selected model or catalog changes.
  const modelMeta = createMemo(() => {
    const cat = getCachedCatalog();
    const mdl = selectedModel();
    if (!cat || !mdl) return null;
    return cat.models?.find((m) => m.id === mdl.model_id) ?? null;
  });

  const stats = createMemo(() => {
    const asst = datas.assistants.find((a) => a.id === currentAssistantId());
    const topic = asst?.topics.find((t: Topic) => t.id === currentTopicId());
    if (!topic)
      return {
        input: 0,
        output: 0,
        cached: 0,
        messages: 0,
        tools: 0,
        maxContext: 128_000,
        contextInput: 0,
        price: 0,
        ttft: 0,
      };
    let input = 0,
      output = 0,
      cached = 0,
      tools = 0;
    let contextInput = 0;
    const history = topic.history || [];
    for (const msg of history) {
      if (msg.role === 'assistant') {
        input += msg.inputTokens || 0;
        output += msg.outputTokens || 0;
        cached += msg.cachedInputTokens || 0;
        tools += msg.toolCalls?.length || 0;
      }
    }
    // Context-window occupancy = the most recent KNOWN peak context (contextTokens of
    // the last assistant message that carries one, scanned backwards). Mainstream agent
    // harnesses (Claude Code / Codex) keep showing the last measured prompt size while
    // the next turn streams, and never reset to 0 mid-session. Deliberately NO
    // inputTokens fallback: for agent turns inputTokens is the SUM over all rounds
    // (cost unit), which wildly overstates the real context (the "500k after a short
    // chat" report). Legacy topics without a persisted contextTokens show 0 (unknown).
    for (let i = history.length - 1; i >= 0; i--) {
      const msg = history[i];
      if (msg.role === 'assistant' && (msg.contextTokens || 0) > 0) {
        contextInput = msg.contextTokens!;
        break;
      }
    }
    let maxCtx = 128_000;
    let price = 0;
    // Time-to-first-token of the most recent turn that reported one (scan backwards).
    // Distinct from the other stats, which are cumulative: TTFT is a per-request latency,
    // so only the latest measurement is meaningful.
    let ttft = 0;
    for (let i = history.length - 1; i >= 0; i--) {
      const msg = history[i];
      if (msg.role === 'assistant' && (msg.ttftMs || 0) > 0) {
        ttft = msg.ttftMs!;
        break;
      }
    }
    const meta = modelMeta();
    if (meta) {
      if (meta.contextWindow && meta.contextWindow > 0) maxCtx = meta.contextWindow;
      const pricing = meta.pricing;
      if (pricing && pricing.input != null && pricing.output != null) {
        price = (input * pricing.input + output * pricing.output) / 1_000_000;
      }
    }
    return {
      input,
      output,
      cached,
      messages: topic.history?.length || 0,
      tools,
      maxContext: maxCtx,
      contextInput,
      price,
      ttft,
    };
  });

  // Cache hit rate = cached input / prompt total (cumulative for this topic).
  // The backend normalizes every provider to OpenAI semantics (PROV-15): input_tokens
  // IS the full prompt total and cached_tokens is a SUBSET of it — so the denominator
  // is plain input. The previous (cached + input) denominator double-counted the
  // cached portion and understated the rate (a true 80% hit displayed as ~44%).
  const cacheDenom = () => stats().input;
  const cachePct = () => (cacheDenom() > 0 ? Math.round((stats().cached / cacheDenom()) * 100) : 0);
  /** Whether any cache hit data was ever received: always false for models whose backend does not report cached usage */
  const hasCacheStats = () => stats().cached > 0;
  /** Any input usage is enough to show the rate; with no cache hit data show "—" (distinguishes "no cache" from "not reported") */
  const showCacheRate = () => cacheDenom() > 0;

  const total = () => stats().contextInput;
  const pct = () => Math.min(total() / stats().maxContext, 1);
  const color = () => usageColor(pct());

  /** Human-readable occupancy, keeping sub-1% visible instead of rounding it to 0%. */
  const pctLabel = () => {
    const raw = stats().maxContext > 0 ? (total() / stats().maxContext) * 100 : 0;
    if (raw <= 0) return '0%';
    if (raw < 1) return '<1%';
    return `${Math.round(raw)}%`;
  };

  const contextValue = () => `${fmt(total())} / ${fmt(stats().maxContext)} (${pctLabel()})`;
  const cacheValue = () =>
    hasCacheStats()
      ? `${cachePct()}% (${fmt(stats().cached)} / ${fmt(cacheDenom())})`
      : t('chat.statsNotReported');

  // Close on outside click; the trigger itself toggles, so only clicks beyond the
  // container dismiss the panel (same pattern as ReasoningButton / SubagentMenu).
  const onDocClick = (e: MouseEvent) => {
    if (!containerRef) return;
    if (!containerRef.contains(e.target as Node)) setOpen(false);
  };
  onMount(() => document.addEventListener('mousedown', onDocClick));
  onCleanup(() => document.removeEventListener('mousedown', onDocClick));

  return (
    <Show when={stats().messages > 0}>
      <div ref={containerRef} class="relative">
        <button
          type="button"
          class="flex items-center gap-1.5 px-1 py-0.5 rounded-md text-[10px] select-none cursor-pointer border-none bg-transparent transition-colors hover:bg-[var(--hover-bg)]"
          classList={{ 'bg-[var(--hover-bg)]': open() }}
          aria-haspopup="menu"
          aria-expanded={open()}
          aria-label={t('chat.statsOpen')}
          onClick={(e) => {
            e.stopPropagation();
            setOpen(!open());
          }}
        >
          {/* Mini progress bar */}
          <div
            class="w-8 h-1 rounded-full overflow-hidden shrink-0"
            style={{ background: 'rgba(var(--text-base-rgb),0.08)' }}
          >
            <div
              class="h-full rounded-full transition-all duration-500"
              style={{ width: `${Math.max(pct() * 100, 2)}%`, background: color() }}
            />
          </div>

          {/* Usage numbers */}
          <span class="font-mono whitespace-nowrap" style={{ color: color() }}>
            {fmt(total())}
          </span>

          <Show when={stats().input > 0 || stats().output > 0}>
            <Show when={stats().input > 0}>
              <span
                class="font-mono whitespace-nowrap"
                style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
              >
                ↗{fmt(stats().input)}
              </span>
            </Show>
            <Show when={stats().output > 0}>
              <span
                class="font-mono whitespace-nowrap"
                style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
              >
                ↘{fmt(stats().output)}
              </span>
            </Show>
          </Show>

          <span style={{ color: 'rgba(var(--text-base-rgb),0.25)' }}>·</span>
          <span class="whitespace-nowrap" style={{ color: 'rgba(var(--text-base-rgb),0.38)' }}>
            {t('chat.messageCount', { count: stats().messages })}
          </span>

          {/* Time-to-first-token: per-request latency of the last turn (backend-measured,
              request start -> first streamed token). Hidden until a measurement exists. */}
          <Show when={stats().ttft > 0}>
            <span style={{ color: 'rgba(var(--text-base-rgb),0.25)' }}>·</span>
            <span
              class="inline-flex items-center gap-1 whitespace-nowrap"
              style={{ color: 'rgba(var(--text-base-rgb),0.38)' }}
            >
              <Icon name="clock" size={12} />
              <span class="font-mono">{fmtMs(stats().ttft)}</span>
            </span>
          </Show>

          <Show when={stats().tools > 0}>
            <span
              class="inline-flex items-center gap-1 whitespace-nowrap"
              style={{ color: 'rgba(var(--text-base-rgb),0.38)' }}
            >
              <Icon name="wrench" size={14} />
              {stats().tools}
            </span>
          </Show>

          <Show when={stats().price > 0}>
            <span style={{ color: 'rgba(var(--text-base-rgb),0.25)' }}>·</span>
            <span
              class="font-mono whitespace-nowrap"
              style={{ color: 'rgba(var(--text-base-rgb),0.38)' }}
            >
              {fmtPrice(stats().price)}
            </span>
          </Show>

          {/* Cache hit rate (OpenAI cached_tokens / DeepSeek prompt_cache_hit_tokens / Anthropic cache_read_input_tokens) */}
          <Show when={showCacheRate()}>
            <span style={{ color: 'rgba(var(--text-base-rgb),0.25)' }}>·</span>
            <span
              class="inline-flex items-center gap-1 whitespace-nowrap"
              style={{
                color: hasCacheStats() ? 'var(--color-success)' : 'rgba(var(--text-base-rgb),0.38)',
              }}
            >
              <Icon name="bolt" size={12} />
              <span class="font-mono">{hasCacheStats() ? `${cachePct()}%` : '—'}</span>
            </span>
          </Show>

          <Icon
            name="chevron-up"
            size={10}
            class="shrink-0 transition-transform duration-200"
            style={{
              color: 'rgba(var(--text-base-rgb),0.3)',
              transform: open() ? 'rotate(180deg)' : undefined,
            }}
          />
        </button>

        {/* Kept mounted so closing plays the same 200ms scale/opacity exit as opening;
            `invisible` applies visibility at the transition end, so the panel stays
            visible while fading out. */}
        <div
          class="menu-surface absolute bottom-full right-0 mb-2 z-[1500] w-[252px] rounded-xl p-1.5 transition-all duration-200 ease-out origin-bottom"
          classList={{
            'invisible opacity-0 scale-95 pointer-events-none': !open(),
            'visible opacity-100 scale-100 pointer-events-auto': open(),
          }}
          aria-hidden={!open()}
          style={{
            background: 'var(--popup-bg)',
            border: '1px solid var(--border-dim)',
            'backdrop-filter': 'var(--popup-blur)',
            'box-shadow': '0 -8px 30px rgba(0,0,0,0.4)',
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <div
            class="flex items-center gap-1.5 px-1.5 pt-1 pb-1.5 text-[12px] font-semibold"
            style={{ color: 'rgba(var(--text-base-rgb),0.8)' }}
          >
            <Icon name="chart-bar" size={13} />
            <span>{t('chat.statsPanelTitle')}</span>
          </div>

          {/* Context window occupancy: numbers + the same progress bar as the trigger */}
          <div
            class="mx-1.5 mb-1 rounded-md px-1.5 py-1.5"
            style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
          >
            <div class="flex items-center justify-between gap-3 text-[11px]">
              <span style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
                {t('chat.statsContextWindow')}
              </span>
              <span class="font-mono whitespace-nowrap" style={{ color: color() }}>
                {contextValue()}
              </span>
            </div>
            <div
              class="mt-1.5 h-1 rounded-full overflow-hidden"
              style={{ background: 'rgba(var(--text-base-rgb),0.08)' }}
            >
              <div
                class="h-full rounded-full transition-all duration-500"
                style={{ width: `${Math.max(pct() * 100, 2)}%`, background: color() }}
              />
            </div>
          </div>

          <StatsRow label={t('chat.statsInputTokens')} value={fmt(stats().input)} />
          <StatsRow label={t('chat.statsOutputTokens')} value={fmt(stats().output)} />
          <StatsRow
            label={t('chat.statsCacheHitRate')}
            value={cacheValue()}
            color={hasCacheStats() ? 'var(--color-success)' : undefined}
          />
          <StatsRow label={t('chat.statsMessages')} value={String(stats().messages)} />
          <StatsRow label={t('chat.statsToolCalls')} value={String(stats().tools)} />
          <StatsRow
            label={t('chat.statsTtft')}
            value={stats().ttft > 0 ? fmtMs(stats().ttft) : '—'}
          />
          <StatsRow label={t('chat.statsCost')} value={fmtPrice(stats().price)} />
        </div>
      </div>
    </Show>
  );
};

export default TokenStatsBar;
