/**
 * @-mention helpers for the chat composer's project-file picker.
 *
 * Pure functions only: the menu component owns rendering/positioning, while the
 * trigger detection and fuzzy ranking live here so they stay unit-testable.
 */

/** The @-mention token under the caret: the query text and its `@` start offset. */
export interface MentionQuery {
  /** Text typed after `@` (may be empty right after typing the trigger). */
  query: string;
  /** Index of the `@` in the input value. */
  start: number;
}

/**
 * Extract the mention currently being typed at `cursorPos`.
 *
 * Requires the `@` to sit at the start of the input or after whitespace, so
 * email addresses (`user@host`) never open the menu. The token ends at the caret
 * and may not contain whitespace.
 */
export function extractMentionQuery(text: string, cursorPos: number): MentionQuery | null {
  const before = text.slice(0, cursorPos);
  const match = before.match(/(?:^|[\s\n])@([^\s\n]*)$/);
  if (!match) return null;
  return { query: match[1], start: cursorPos - match[1].length - 1 };
}

/** Subsequence match: every query character appears in order within the target. */
export function fuzzyMatch(query: string, target: string): boolean {
  const q = query.toLowerCase();
  const t = target.toLowerCase();
  let qi = 0;
  for (let ti = 0; ti < t.length && qi < q.length; ti++) {
    if (t[ti] === q[qi]) qi++;
  }
  return qi === q.length;
}

/** Path depth (number of `/` separators); shallower files rank first. */
function pathDepth(path: string): number {
  let depth = 0;
  for (const ch of path) if (ch === '/') depth++;
  return depth;
}

/**
 * Score a file path against the lowercase query. Higher is better:
 * exact basename → basename prefix → basename substring → path prefix →
 * path substring → subsequence. `null` means no match.
 */
function scorePath(path: string, query: string): number | null {
  const lower = path.toLowerCase();
  const slash = lower.lastIndexOf('/');
  const name = lower.slice(slash + 1);
  if (name === query) return 100;
  if (name.startsWith(query)) return 80;
  if (name.includes(query)) return 60;
  if (slash >= 0 && lower.startsWith(query)) return 50;
  if (lower.includes(query)) return 40;
  return fuzzyMatch(query, lower) ? 10 : null;
}

/**
 * Rank project files for a mention query.
 *
 * An empty query lists shallow, short paths first (the files most likely to be
 * referenced); a query ranks basename hits above path hits and finishes with a
 * deterministic tiebreak so the menu order is stable across renders.
 */
export function rankProjectFiles(files: string[], query: string, limit = 50): string[] {
  const q = query.trim().toLowerCase();
  if (!q) {
    return [...files]
      .sort((a, b) => pathDepth(a) - pathDepth(b) || a.length - b.length || a.localeCompare(b))
      .slice(0, limit);
  }

  const scored: Array<{ path: string; score: number }> = [];
  for (const path of files) {
    const score = scorePath(path, q);
    if (score !== null) scored.push({ path, score });
  }
  scored.sort(
    (a, b) =>
      b.score - a.score ||
      pathDepth(a.path) - pathDepth(b.path) ||
      a.path.length - b.path.length ||
      a.path.localeCompare(b.path),
  );
  return scored.slice(0, limit).map((entry) => entry.path);
}

/** File name (last path segment) for menu labels. */
export function mentionBasename(path: string): string {
  const slash = path.lastIndexOf('/');
  return slash >= 0 ? path.slice(slash + 1) : path;
}

/** Parent directory for menu labels (empty for root-level files). */
export function mentionDirname(path: string): string {
  const slash = path.lastIndexOf('/');
  return slash >= 0 ? path.slice(0, slash) : '';
}
