/**
 * SubagentStep[] -> AgentStep[] mapping: the standalone subagent view renders its
 * timeline through the main conversation's AgentProcessBlock (render parity), so
 * the subagent's internal step shape must be converted to the main timeline's
 * AgentStep shape. Pure functions (no component imports) for unit-testability.
 */
import type { AgentStep, SubagentStep } from '../../../core/store/store';

/**
 * Map the subagent's internal step timeline to main-conversation AgentSteps.
 *
 * Mapping (order preserved):
 * - thinking step   -> thinking AgentStep (thinkingText)
 * - tool step       -> tool_call AgentStep (toolCall display; result text only —
 *                      SubagentStep carries no structured ToolResultContent)
 * - narration steps -> content AgentStep (contentText)
 * - streaming steps are dropped (heartbeats: not part of the timeline)
 * Legacy data (a no-toolName, non-content/thinking row) is a narration summary.
 */
export function mapSubagentSteps(steps: SubagentStep[]): AgentStep[] {
  const out: AgentStep[] = [];
  for (const s of steps) {
    if (s.type === 'streaming') continue;
    // Whitespace-only thinking steps render an empty expandable card — drop
    // them here so the subagent timeline never shows a blank thought card.
    if (s.type === 'thinking' && !(s.summary ?? '').trim()) continue;
    const status = s.status === 'running' ? 'running' : s.status === 'error' ? 'error' : 'complete';
    const base = {
      id: s.id,
      timestamp: s.timestamp,
      duration: s.duration,
      status: status as AgentStep['status'],
    };
    if (s.type === 'thinking') {
      out.push({ ...base, type: 'thinking', thinkingText: s.summary || '' });
    } else if (s.type === 'content') {
      out.push({ ...base, type: 'content', contentText: s.summary || '' });
    } else if (s.toolName) {
      out.push({
        ...base,
        type: 'tool_call',
        toolCall: {
          id: s.id,
          type: 'function',
          function: { name: s.toolName, arguments: '' },
          state: status === 'error' ? 'error' : status === 'running' ? 'calling' : 'success',
          content: s.summary || '',
        },
      });
    } else {
      // No toolName and not content/thinking: legacy narration summary
      out.push({
        ...base,
        id: `${s.id}-narration`,
        type: 'content',
        contentText: s.summary || '',
      });
    }
  }
  return out;
}
