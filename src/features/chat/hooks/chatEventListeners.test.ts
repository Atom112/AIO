/**
 * Stream-event batching reducer tests (CHAT-7 / CHAT-9 / H-1), the safety net
 * for the extraction from chatEventListeners.ts into streamBatching.ts.
 *
 * Real solid-js stores (createStore + the same produce the app uses) — the
 * batching semantics are pinned against observable store state, with
 * vi.useFakeTimers driving the 80ms flush windows deterministically.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createStore, type SetStoreFunction, type Store } from 'solid-js/store';
import { FLUSH_MS, StreamBatchState, applyToolResult, streamKey } from './streamBatching';
import type { AgentStep, DatasState, Message, Topic } from '../../../core/store/store';

let fakeNow = 0;
let flushCount = 0;
let datas: Store<DatasState>;
let setDatas: SetStoreFunction<DatasState>;
let batching: StreamBatchState;

function wireBatching(): void {
  const countingSet = ((...args: unknown[]) => {
    flushCount++;
    (setDatas as unknown as (...a: unknown[]) => void)(...args);
  }) as SetStoreFunction<DatasState>;
  batching = new StreamBatchState({
    getDatas: () => datas,
    setDatas: countingSet,
    now: () => fakeNow,
    // vi.useFakeTimers installs a setTimeout returning an opaque handle; the
    // BatchingDeps contract is a numeric handle, and the fake never reaches a
    // real clock, so a Number() cast is safe here.
    setTimeout: (fn, ms) => Number(setTimeout(fn, ms)),
    clearTimeout: (h) => clearTimeout(h),
  });
}

function seedStore(topics: { id: string; history: Message[] }[], assistantId = 'a1'): void {
  const [d, s] = createStore<DatasState>({
    assistants: [
      {
        id: assistantId,
        name: 'A',
        prompt: '',
        topics: topics.map((tp) => ({ id: tp.id, name: tp.id, history: [...tp.history] }) as Topic),
      },
    ],
  } as unknown as DatasState);
  // Single assignment outside tracked scopes; the batching core reads it via
  // getDatas() at event time (the solid/reactivity rule flags assignments it
  // cannot prove tracked — a test harness is the sanctioned exception).
  // eslint-disable-next-line solid/reactivity
  datas = d;
  setDatas = s;
  wireBatching();
}

const assistantMessage = (id: string, content = ''): Message =>
  ({
    id,
    role: 'assistant',
    content,
    reasoning: '',
    agentSteps: [],
  }) as unknown as Message;

beforeEach(() => {
  vi.useFakeTimers();
  fakeNow = 1000;
  flushCount = 0;
});

afterEach(() => {
  vi.useRealTimers();
});

describe('stream batching reducer (CHAT-7/CHAT-9)', () => {
  it('R1: interleaved streams keep separate batches — each flush appends only its own message', () => {
    // Two topics with one assistant message each (the streaming targets).
    seedStore([
      { id: 't1', history: [assistantMessage('m1')] },
      { id: 't2', history: [assistantMessage('m2')] },
    ]);

    // Chunks alternate between the two streams (t1, t2, t1, t2 …).
    batching.pushToBatch('a1', 't1', 'content', 'A1');
    batching.pushToBatch('a1', 't2', 'content', 'B1');
    batching.pushToBatch('a1', 't1', 'content', 'A2');
    batching.pushToBatch('a1', 't2', 'content', 'B2');

    vi.advanceTimersByTime(FLUSH_MS);

    const topic1 = datas.assistants[0].topics.find((t) => t.id === 't1');
    const topic2 = datas.assistants[0].topics.find((t) => t.id === 't2');
    expect(topic1?.history[0].content).toBe('A1A2');
    expect(topic2?.history[0].content).toBe('B1B2');
  });

  it('R2: flush re-resolves the message by id after the history is trimmed', () => {
    seedStore([
      {
        id: 't1',
        history: [assistantMessage('m-old', 'user turn'), assistantMessage('m-stream', 'partial')],
      },
    ]);

    // A chunk arrives targeting the last message (m-stream).
    batching.pushToBatch('a1', 't1', 'content', 'hello');
    // Mid-window compaction trims the leading message (the classic redirect hazard:
    // a snapshot array index would now point at m-stream-1).
    setDatas(
      'assistants',
      (a) => a.id === 'a1',
      'topics',
      (t) => t.id === 't1',
      'history',
      (h: Message[]) => h.filter((m) => m.id !== 'm-old'),
    );
    vi.advanceTimersByTime(FLUSH_MS);

    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    // The batch still found its message BY ID (not the old array index).
    const target = topic?.history.find((m) => m.id === 'm-stream');
    expect(target?.content).toBe('partialhello');
  });

  it('R2b: flush drops safely when the target message vanished entirely', () => {
    seedStore([{ id: 't1', history: [assistantMessage('m-gone', 'doomed')] }]);
    batching.pushToBatch('a1', 't1', 'content', 'hello');
    // The whole history is replaced mid-window (message gone).
    setDatas(
      'assistants',
      (a) => a.id === 'a1',
      'topics',
      (t) => t.id === 't1',
      'history',
      [],
    );
    expect(() => vi.advanceTimersByTime(FLUSH_MS)).not.toThrow();
    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    expect(topic?.history).toHaveLength(0);
  });

  it('R3: reasoning + content accumulate into ONE flush (one setDatas call)', () => {
    seedStore([{ id: 't1', history: [assistantMessage('m1')] }]);
    batching.pushToBatch('a1', 't1', 'reasoning', 'think-1 ');
    batching.pushToBatch('a1', 't1', 'content', 'answer-1 ');
    batching.pushToBatch('a1', 't1', 'reasoning', 'think-2');
    batching.pushToBatch('a1', 't1', 'content', 'answer-2');

    flushCount = 0;
    vi.advanceTimersByTime(FLUSH_MS);

    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    const msg = topic?.history[0];
    expect(msg?.content).toBe('answer-1 answer-2');
    expect(msg?.reasoning).toBe('think-1 think-2');
    // CHAT-9: ONE flush window -> ONE setDatas call for content + reasoning + steps.
    expect(flushCount).toBe(1);
    // Both land in the agentSteps timeline: a thinking step and a content step.
    const stepTypes = (msg?.agentSteps || []).map((s) => s.type);
    expect(stepTypes).toEqual(['thinking', 'content']);
  });

  it('R3b: consecutive same-kind chunks keep one running step (timeline absorb)', () => {
    seedStore([{ id: 't1', history: [assistantMessage('m1')] }]);
    batching.pushToBatch('a1', 't1', 'reasoning', 'first ');
    batching.pushToBatch('a1', 't1', 'reasoning', 'second');
    vi.advanceTimersByTime(FLUSH_MS);

    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    const steps = topic?.history[0].agentSteps || [];
    expect(steps).toHaveLength(1);
    expect(steps[0].type).toBe('thinking');
    expect(steps[0].status).toBe('running');
    expect(steps[0].thinkingText).toBe('first second');
  });

  it('R4: llm-tool-result mutates ONLY the message holding the tool_call_id', () => {
    // Two assistant messages; the tool call lives in the FIRST one (backward search).
    const mEarly = assistantMessage('m-early');
    mEarly.toolCalls = [
      {
        id: 'call-1',
        type: 'function',
        function: { name: 'read_file', arguments: '{}' },
        state: 'calling',
      },
    ];
    mEarly.agentSteps = [
      {
        id: 'step-1',
        type: 'tool_call',
        timestamp: fakeNow,
        status: 'running',
        toolCall: mEarly.toolCalls[0],
      } as AgentStep,
    ];
    const mLate = assistantMessage('m-late', 'later text');
    mLate.toolCalls = [
      {
        id: 'call-2',
        type: 'function',
        function: { name: 'write_file', arguments: '{}' },
        state: 'calling',
      },
    ];
    seedStore([{ id: 't1', history: [mEarly, mLate] }]);

    const hit = applyToolResult(
      { setDatas },
      {
        assistant_id: 'a1',
        topic_id: 't1',
        tool_call_id: 'call-1',
        content: 'file contents here',
        result: { ok: true },
        is_error: false,
        full_content: 'file contents here (full)',
      },
    );

    // Exactly the hit message's id is returned for message-scoped persistence.
    expect(hit).toBe('m-early');
    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    const early = topic?.history.find((m) => m.id === 'm-early');
    const late = topic?.history.find((m) => m.id === 'm-late');
    // The hit toolCall flipped to success with the result attached…
    const tc = early?.toolCalls?.[0];
    expect(tc?.state).toBe('success');
    expect(tc?.content).toBe('file contents here');
    expect(tc?.fullContent).toBe('file contents here (full)');
    // …and the tool_call step completed.
    const step = early?.agentSteps?.[0];
    expect(step?.status).toBe('complete');
    expect(step?.toolCall?.state).toBe('success');
    // The LATER message (not hit) is untouched.
    expect(late?.toolCalls?.[0].state).toBe('calling');
  });

  it('R4b: a tool result for an unknown tool_call_id mutates nothing and returns undefined', () => {
    const m = assistantMessage('m1');
    m.toolCalls = [{ id: 'other', type: 'function', function: { name: 'x', arguments: '{}' } }];
    seedStore([{ id: 't1', history: [m] }]);
    const hit = applyToolResult(
      { setDatas },
      {
        assistant_id: 'a1',
        topic_id: 't1',
        tool_call_id: 'nope',
        content: 'x',
        result: null,
        is_error: false,
      },
    );
    expect(hit).toBeUndefined();
    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    expect(topic?.history[0].toolCalls?.[0].state).toBeUndefined();
  });

  it('R5: subagent done flushes the pending delta batches first (H-1)', () => {
    // An assistant message carrying a subagent step (as subagent-start creates).
    const m = assistantMessage('m1');
    m.agentSteps = [
      {
        id: 'subagent-sub-1',
        type: 'subagent',
        timestamp: fakeNow,
        status: 'running',
        subagentId: 'sub-1',
        subagentSteps: [],
        subagentResult: '',
      } as AgentStep,
    ];
    seedStore([{ id: 't1', history: [m] }]);

    // Delta batches pending for the subagent (content + thinking kinds).
    batching.handleSubagentDelta('content', {
      parent_assistant_id: 'a1',
      parent_topic_id: 't1',
      subagent_id: 'sub-1',
      round: 1,
      content: 'sub text ',
    });
    batching.handleSubagentDelta('thinking', {
      parent_assistant_id: 'a1',
      parent_topic_id: 't1',
      subagent_id: 'sub-1',
      round: 1,
      content: 'sub think',
    });

    // subagent-done arrives BEFORE the 80ms window elapses — the listener
    // flushes the batches first, then flips the step (here: the flush half,
    // as the extraction splits the two so the composition stays testable).
    batching.flushSubagentBatchesFor('a1', 't1', 'sub-1');

    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    const subStep = topic?.history[0].agentSteps?.[0];
    const subSteps = subStep?.subagentSteps || [];
    // Both kinds landed synchronously (no timer advance needed).
    expect(subSteps.map((s) => s.type)).toEqual(['content', 'thinking']);
    expect(subSteps.find((s) => s.type === 'content')?.summary).toBe('sub text ');
    expect(subSteps.find((s) => s.type === 'thinking')?.summary).toBe('sub think');

    // The flush already applied; advancing the (cleared) timers must not duplicate.
    vi.advanceTimersByTime(FLUSH_MS);
    const after = topic?.history[0].agentSteps?.[0].subagentSteps || [];
    expect(after).toHaveLength(2);
  });

  it('R5b: a round change flushes the previous round batch before starting a new one', () => {
    const m = assistantMessage('m1');
    m.agentSteps = [
      {
        id: 'subagent-sub-1',
        type: 'subagent',
        timestamp: fakeNow,
        status: 'running',
        subagentId: 'sub-1',
        subagentSteps: [],
        subagentResult: '',
      } as AgentStep,
    ];
    seedStore([{ id: 't1', history: [m] }]);

    batching.handleSubagentDelta('content', {
      parent_assistant_id: 'a1',
      parent_topic_id: 't1',
      subagent_id: 'sub-1',
      round: 1,
      content: 'round-1 text',
    });
    // Round 2 starts: the round-1 batch flushes immediately, round-2 opens a new batch.
    batching.handleSubagentDelta('content', {
      parent_assistant_id: 'a1',
      parent_topic_id: 't1',
      subagent_id: 'sub-1',
      round: 2,
      content: 'round-2 text',
    });
    vi.advanceTimersByTime(FLUSH_MS);

    const topic = datas.assistants[0].topics.find((t) => t.id === 't1');
    const subSteps = topic?.history[0].agentSteps?.[0].subagentSteps || [];
    // Two separate running steps, one per round, each with its own text.
    expect(subSteps.map((s) => s.round)).toEqual([1, 2]);
    expect(subSteps[0].summary).toBe('round-1 text');
    expect(subSteps[1].summary).toBe('round-2 text');
  });
});

describe('streamKey (exported shape)', () => {
  it('composes the assistant::topic key the backend events pair with', () => {
    expect(streamKey('a', 't')).toBe('a::t');
    expect(FLUSH_MS).toBe(80);
  });
});
