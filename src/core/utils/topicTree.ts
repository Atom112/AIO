/**
 * Topic-tree helpers: the parentTopicId chain used by the conversation breadcrumb.
 */
import type { Topic } from '../store/types';

/**
 * Build the root-first ancestor chain for a topic.
 *
 * Missing parents and cycles (corrupt data) terminate the walk instead of
 * looping; a draft topic that is not in `topics` still yields itself.
 */
export function buildTopicChain(topics: Topic[], topic: Topic): Topic[] {
  const byId = new Map(topics.map((tp) => [tp.id, tp]));
  const out: Topic[] = [];
  const seen = new Set<string>();
  let cur: Topic | undefined = byId.get(topic.id) ?? topic;
  while (cur && !seen.has(cur.id)) {
    out.unshift(cur);
    seen.add(cur.id);
    cur = cur.parentTopicId ? byId.get(cur.parentTopicId) : undefined;
  }
  return out;
}
