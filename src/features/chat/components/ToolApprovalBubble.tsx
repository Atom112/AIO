/**
 * Tool-call approval bubble component
 *
 * When an agent in normal/plan mode needs user confirmation for a tool call,
 * this bubble is shown inline in the chat with approve/deny actions.
 */
import { Component, Show, createSignal } from 'solid-js';
import { respondToolApproval } from '../../../core/api/mcp';
import Icon, { type IconName } from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';
import { btnDangerOutline, btnSuccessOutline } from '../../../shared/components/buttonStyles';
import type { PendingApproval } from '../../../core/store/store';

// Type moved to core/store/stream.ts (CHAT-12: global stream state); re-exported
// here for existing importers of this module.
export type { PendingApproval };

interface ToolApprovalBubbleProps {
  approval: PendingApproval;
  onResolved: (approvalId: string) => void;
  /**
   * Collaboration guest view: the card documents the host's pending tool call but offers
   * no actions — only the host's app can answer it.
   */
  disabled?: boolean;
  /**
   * Reports the host's actual decision. A collaboration host forwards it to the guests as
   * an `approval.resolved` frame (the entry disappearing alone does not say which way it went).
   */
  onDecision?: (approvalId: string, approved: boolean) => void;
}

const ToolApprovalBubble: Component<ToolApprovalBubbleProps> = (props) => {
  // Delivery failure keeps the bubble alive (removing it would read as "the
  // backend got the decision" while the agent turn actually stalls waiting).
  const [sendError, setSendError] = createSignal<string | null>(null);

  const handleApprove = async () => {
    try {
      await respondToolApproval(props.approval.approvalId, true);
      props.onDecision?.(props.approval.approvalId, true);
      props.onResolved(props.approval.approvalId);
    } catch (e) {
      console.error('Failed to send approval result:', e);
      setSendError(t('agent.approval.sendFail'));
    }
  };

  // Always allow — project-bound calls persist the derived rule into .aio/permissions.json
  // (never asks again, survives restarts); project-less calls fall back to session scope.
  // Derived rule: execute_command → first command token; file writes → same file; MCP → same server + tool.
  const persistable = () => props.approval.projectBound === true;
  const handleAlwaysAllow = async () => {
    try {
      await respondToolApproval(
        props.approval.approvalId,
        true,
        persistable() ? 'always' : 'session',
      );
      props.onDecision?.(props.approval.approvalId, true);
      props.onResolved(props.approval.approvalId);
    } catch (e) {
      console.error('Failed to send always-allow result:', e);
      setSendError(t('agent.approval.sendFail'));
    }
  };

  const handleReject = async () => {
    try {
      await respondToolApproval(props.approval.approvalId, false);
      props.onDecision?.(props.approval.approvalId, false);
      props.onResolved(props.approval.approvalId);
    } catch (e) {
      console.error('Failed to send denial result:', e);
      setSendError(t('agent.approval.sendFail'));
    }
  };

  // MCP tool calls carry the originating server id; builtin file/command tools use the
  // reserved builtin ids (mirrors the filter in McpServerList) and get no chip.
  const BUILTIN_SERVER_IDS = new Set(['__builtin__', '__aio-filesystem__']);
  const serverLabel = () =>
    BUILTIN_SERVER_IDS.has(props.approval.serverId) ? null : props.approval.serverId;

  // Format arguments for display
  const formatArgs = () => {
    const args = props.approval.arguments;
    if (!args || Object.keys(args).length === 0) return t('agent.approval.noArguments');
    const parts: string[] = [];
    // Put the path argument first
    if (args.path) {
      parts.push(`path: "${args.path}"`);
    }
    for (const [key, val] of Object.entries(args)) {
      if (key === 'path') continue;
      if (key === 'content') {
        const str = String(val);
        parts.push(`content: "${str.slice(0, 80)}${str.length > 80 ? '...' : ''}"`);
      } else {
        parts.push(`${key}: ${JSON.stringify(val)}`);
      }
    }
    return parts.join(', ');
  };

  // Choose an icon based on the tool name
  const toolIcon = (): IconName => {
    const name = props.approval.toolName;
    if (name === 'write_file') return 'edit';
    if (name === 'delete_file') return 'trash';
    if (name === 'make_directory') return 'folder-plus';
    if (name === 'read_file') return 'file';
    if (name.startsWith('search')) return 'search';
    return 'wrench';
  };

  // Determine danger level from the tool name
  const isDangerous = () => {
    const name = props.approval.toolName;
    return name === 'delete_file';
  };

  return (
    <div
      class="rounded-[10px] px-3.5 py-3 my-1 w-full bg-[rgba(var(--surface-alt-bg),0.95)] border border-[rgba(var(--primary-rgb),0.15)] shadow-[0_4px_20px_rgba(0,0,0,0.3)]"
      classList={{ 'border-[rgba(255,77,77,0.25)]': isDangerous() }}
      style={{ animation: 'tool-approval-in 0.2s ease-out' }}
    >
      <div class="flex items-center gap-1.5 mb-1.5">
        <Icon name={toolIcon()} size={15} class="text-[var(--color-pri)]/60 shrink-0" />
        <span class="text-[13px] font-semibold text-[rgba(var(--text-base-rgb),0.85)] font-mono">
          {props.approval.toolName}
        </span>
        <Show when={serverLabel()}>
          {(sid) => (
            <span
              class="text-[10px] text-[rgba(var(--text-base-rgb),0.45)] font-mono rounded bg-[rgba(var(--overlay-rgb),0.05)] px-1 py-px truncate max-w-[160px]"
              title={sid()}
            >
              {sid()}
            </span>
          )}
        </Show>
        <Show when={isDangerous()}>
          <span class="text-[10px] font-semibold py-px px-1.5 rounded bg-[var(--color-danger)]/15 text-[var(--color-danger)]/80 uppercase tracking-[0.3px]">
            {t('agent.approval.dangerous')}
          </span>
        </Show>
      </div>
      <div class="text-[11px] text-[rgba(var(--text-base-rgb),0.65)] bg-[rgba(var(--overlay-rgb),0.06)] rounded-md px-2 py-1.5 mb-1.5 overflow-hidden text-ellipsis whitespace-nowrap">
        <code>{formatArgs()}</code>
      </div>
      {/* Backend reason carries the specifics (untrusted MCP server name, danger
          annotations, sandbox notices); the static title is only the fallback. */}
      <div class="text-[11px] text-[rgba(var(--text-base-rgb),0.55)] mb-2.5 leading-[1.4] whitespace-pre-wrap break-words max-h-32 overflow-y-auto">
        {props.approval.reason || t('agent.approval.title')}
      </div>
      <Show when={props.approval.previewDiff}>
        <div
          class="mb-2.5 rounded-md overflow-hidden border border-[rgba(var(--border-rgb),0.06)]"
          style={{ background: 'rgba(var(--overlay-rgb),0.06)' }}
        >
          <div
            class="text-[10px] text-[rgba(var(--text-base-rgb),0.45)] px-2 py-1 border-b border-[rgba(var(--border-rgb),0.04)]"
            style={{ 'font-family': 'monospace' }}
          >
            {props.approval.filePath || t('agent.approval.diffPreview')}
          </div>
          <pre
            class="text-[11px] leading-[1.5] p-2 m-0 overflow-x-auto text-[rgba(var(--text-base-rgb),0.6)]"
            style={{
              'font-family': "'JetBrains Mono', 'Fira Code', monospace",
              'max-height': '200px',
            }}
          >
            {props.approval.previewDiff}
          </pre>
        </div>
      </Show>
      <div class="flex gap-2 justify-end">
        <Show when={props.disabled}>
          <span class="text-[11px] text-[rgba(var(--text-base-rgb),0.55)] self-center">
            {t('chat.collab.hostDeciding')}
          </span>
        </Show>
        <Show when={!props.disabled}>
          <button type="button" class={btnDangerOutline} onClick={handleReject}>
            <Icon name="x" size={13} />
            <span>{t('agent.approval.deny')}</span>
          </button>
          <button
            type="button"
            class={btnSuccessOutline}
            onClick={handleAlwaysAllow}
            title={persistable() ? t('agent.approval.allowAlwaysPersistHint') : undefined}
          >
            <Icon name="check" size={13} />
            <span>
              {persistable()
                ? t('agent.approval.allowAlwaysPersist')
                : t('agent.approval.allowAlways')}
            </span>
          </button>
          <button type="button" class={btnSuccessOutline} onClick={handleApprove}>
            <Icon name="check" size={13} />
            <span>{t('agent.approval.approve')}</span>
          </button>
        </Show>
      </div>
      <Show when={sendError()}>
        <div class="text-[11px] text-danger text-right">{sendError()}</div>
      </Show>
    </div>
  );
};

export default ToolApprovalBubble;
