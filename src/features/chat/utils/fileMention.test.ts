/**
 * Tests for the @-mention trigger parsing and project-file ranking.
 *
 * Coverage: trigger boundaries (start of line / after whitespace, never inside
 * an email), ranking tiers (exact basename > basename prefix > basename
 * substring > path match > subsequence), empty-query shallow-first order, and
 * label helpers.
 */
import { describe, expect, it } from 'vitest';
import {
  extractMentionQuery,
  fuzzyMatch,
  mentionBasename,
  mentionDirname,
  rankProjectFiles,
} from './fileMention';

describe('extractMentionQuery', () => {
  it('matches a bare @ at the start', () => {
    expect(extractMentionQuery('@', 1)).toEqual({ query: '', start: 0 });
  });

  it('matches after whitespace and returns the trigger offset', () => {
    expect(extractMentionQuery('review @src/ma', 14)).toEqual({
      query: 'src/ma',
      start: 7,
    });
    expect(extractMentionQuery('line one\n@a', 11)).toEqual({ query: 'a', start: 9 });
  });

  it('ignores email addresses and plain text', () => {
    expect(extractMentionQuery('user@host', 9)).toBeNull();
    expect(extractMentionQuery('no mention here', 15)).toBeNull();
  });

  it('stops at whitespace typed after the token', () => {
    expect(extractMentionQuery('@src/main.ts ', 13)).toBeNull();
  });
});

describe('rankProjectFiles', () => {
  const files = [
    'src/main.ts',
    'src/utils/mainHelper.ts',
    'docs/maintenance.md',
    'src/components/Button.tsx',
    'README.md',
  ];

  it('prefers an exact basename over path matches', () => {
    expect(rankProjectFiles(files, 'main.ts')[0]).toBe('src/main.ts');
  });

  it('ranks basename prefixes above basename substrings and path matches', () => {
    const tiered = ['a/name.ts', 'b/prefixName.ts', 'c/containsName.ts', 'name-dir/other.ts'];
    expect(rankProjectFiles(tiered, 'name')).toEqual([
      'a/name.ts',
      'b/prefixName.ts',
      'c/containsName.ts',
      'name-dir/other.ts',
    ]);
  });

  it('matches case-insensitive path fragments and subsequences', () => {
    expect(rankProjectFiles(files, 'button')[0]).toBe('src/components/Button.tsx');
    expect(rankProjectFiles(files, 'rme')[0]).toBe('README.md');
  });

  it('orders an empty query by depth then path length', () => {
    expect(rankProjectFiles(files, '')[0]).toBe('README.md');
  });

  it('caps the result list', () => {
    expect(rankProjectFiles(files, '', 2)).toHaveLength(2);
  });

  it('fuzzyMatch is order-sensitive', () => {
    expect(fuzzyMatch('smt', 'src/main.ts')).toBe(true);
    expect(fuzzyMatch('tms', 'src/main.ts')).toBe(false);
  });
});

describe('labels', () => {
  it('splits basename and directory', () => {
    expect(mentionBasename('src/components/Button.tsx')).toBe('Button.tsx');
    expect(mentionDirname('src/components/Button.tsx')).toBe('src/components');
    expect(mentionBasename('README.md')).toBe('README.md');
    expect(mentionDirname('README.md')).toBe('');
  });
});
