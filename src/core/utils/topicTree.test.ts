import { describe, expect, it } from 'vitest';
import type { Topic } from '../store/types';
import { buildTopicChain } from './topicTree';

const topic = (id: string, parentTopicId?: string): Topic => ({
  id,
  name: id,
  history: [],
  summary: '',
  parentTopicId,
});

describe('buildTopicChain', () => {
  it('returns project-root topics as a single-element chain', () => {
    const a = topic('a');
    expect(buildTopicChain([a], a).map((t) => t.id)).toEqual(['a']);
  });

  it('walks nested branch topics root-first', () => {
    const a = topic('a');
    const b = topic('b', 'a');
    const c = topic('c', 'b');
    expect(buildTopicChain([a, b, c], c).map((t) => t.id)).toEqual(['a', 'b', 'c']);
  });

  it('keeps a draft topic that is not in the assistant list', () => {
    const draft = topic('draft', 'missing');
    expect(buildTopicChain([], draft).map((t) => t.id)).toEqual(['draft']);
  });

  it('terminates on parent cycles', () => {
    const a = topic('a', 'b');
    const b = topic('b', 'a');
    expect(buildTopicChain([a, b], a).map((t) => t.id)).toEqual(['b', 'a']);
  });
});
