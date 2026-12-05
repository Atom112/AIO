/**
 * SubagentStep[] -> AgentStep[] mapping tests: SubagentConversationView renders
 * through the main conversation's AgentProcessBlock (render parity), so the
 * mapping in utils/subagentSteps.ts is the only conversion seam.
 */
import { describe, expect, it } from 'vitest';
import { mapSubagentSteps } from './subagentSteps';
import type { SubagentStep } from '../../../core/store/store';

const step = (over: Partial<SubagentStep>): SubagentStep =>
  ({
    id: 's1',
    type: 'content',
    timestamp: 1000,
    status: 'complete',
    ...over,
  }) as SubagentStep;

describe('mapSubagentSteps', () => {
  it('maps thinking/content/tool steps to their AgentStep counterparts', () => {
    const out = mapSubagentSteps([
      step({ id: 'a', type: 'thinking', summary: 'let me think' }),
      step({ id: 'b', type: 'content', summary: 'narration text' }),
      step({ id: 'c', type: 'tool_call', toolName: 'read_file', summary: 'file body' }),
    ]);
    expect(out.map((s) => s.type)).toEqual(['thinking', 'content', 'tool_call']);
    expect(out[0].thinkingText).toBe('let me think');
    expect(out[1].contentText).toBe('narration text');
    expect(out[2].toolCall?.function.name).toBe('read_file');
    expect(out[2].toolCall?.content).toBe('file body');
  });

  it('carries the tool state through: running -> calling, error -> error, complete -> success', () => {
    const out = mapSubagentSteps([
      step({ id: 'a', type: 'tool_call', toolName: 't1', status: 'running' }),
      step({ id: 'b', type: 'tool_call', toolName: 't2', status: 'error' }),
      step({ id: 'c', type: 'tool_call', toolName: 't3', status: 'complete' }),
    ]);
    expect(out.map((s) => s.toolCall?.state)).toEqual(['calling', 'error', 'success']);
  });

  it('drops streaming heartbeat steps', () => {
    const out = mapSubagentSteps([
      step({ id: 'a', type: 'streaming', summary: '第 1 轮 LLM 调用中...' }),
      step({ id: 'b', type: 'thinking', summary: 'th' }),
      step({ id: 'c', type: 'streaming', summary: 'write_file: 12KB' }),
    ]);
    expect(out.map((s) => s.type)).toEqual(['thinking']);
  });

  it('maps legacy narration steps (no toolName, not content/thinking) to content steps', () => {
    const out = mapSubagentSteps([
      step({ id: 'a', toolName: undefined, type: 'tool_call', summary: 'round summary' }),
    ]);
    // legacy shape: a no-toolName tool_call row is a narration summary
    expect(out).toHaveLength(1);
    expect(out[0].type).toBe('content');
    expect(out[0].contentText).toBe('round summary');
    expect(out[0].id).toContain('narration');
  });

  it('drops whitespace-only thinking steps', () => {
    const out = mapSubagentSteps([
      step({ id: 'a', type: 'thinking', summary: '   \n\t ' }),
      step({ id: 'b', type: 'thinking', summary: '' }),
      step({ id: 'c', type: 'thinking', summary: 'real thought' }),
    ]);
    // Blank thought cards render an expandable header with an empty body — dropped
    expect(out.map((s) => s.type)).toEqual(['thinking']);
    expect(out[0].thinkingText).toBe('real thought');
  });

  it('preserves id/timestamp/duration for the timeline cards', () => {
    const out = mapSubagentSteps([
      step({ id: 'x', type: 'content', summary: 's', timestamp: 42, duration: 99 }),
    ]);
    expect(out[0].id).toBe('x');
    expect(out[0].timestamp).toBe(42);
    expect(out[0].duration).toBe(99);
  });
});
