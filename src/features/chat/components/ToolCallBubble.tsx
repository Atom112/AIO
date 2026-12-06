import { Component, Show, For } from 'solid-js';
import type { ToolCall, ToolResultContent } from '../../../core/types/mcp';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';

interface Props {
  toolCall: ToolCall;
  /** Current state: 'calling' = tool call in flight; 'success' = result returned; 'error' = failed */
  state: 'calling' | 'success' | 'error';
  /** Tool execution result (when success) */
  result?: ToolResultContent[];
  /** Error message (when error) */
  error?: string;
  /** Tool name (for display) */
  serverName?: string;
  /**
   * Render details directly in the parent step's first-level expanded body.
   * The parent header already names the tool, so the local header is omitted.
   */
  inline?: boolean;
}

const ToolCallBubble: Component<Props> = (props) => {
  const tc = () => props.toolCall;
  const argsObj = () => {
    try {
      return JSON.parse(tc().function.arguments || '{}');
    } catch {
      return tc().function.arguments;
    }
  };

  return (
    <div class="text-xs animate-expand-width" classList={{ 'mb-1.5': !props.inline }}>
      {/* Local header is only needed by the legacy flat fallback; step cards already
          render the tool name/status in their first-level header. */}
      <Show when={!props.inline}>
        <div class="flex items-center gap-1.5 px-2 py-1 select-none">
          <span
            class="flex items-center justify-center w-4 h-4 rounded-full flex-shrink-0"
            style={
              props.state === 'calling'
                ? 'background: rgba(224,192,96,0.15);'
                : props.state === 'error'
                  ? 'background: rgba(255,107,107,0.15);'
                  : 'background: rgba(124,217,160,0.15);'
            }
          >
            <Show
              when={props.state === 'calling'}
              fallback={
                <Show
                  when={props.state === 'error'}
                  fallback={
                    <Icon
                      name="check"
                      class="w-2.5 h-2.5"
                      style={{ color: 'var(--color-success)' }}
                    />
                  }
                >
                  <Icon
                    src="/icons/app-logo/close-x.svg"
                    class="w-2.5 h-2.5"
                    style={{ color: 'var(--color-danger)' }}
                  />
                </Show>
              }
            >
              <Icon
                src="/icons/app-logo/loading.svg"
                class="w-2.5 h-2.5 animate-spin"
                style={{ color: 'var(--color-warn)' }}
              />
            </Show>
          </span>
          <span
            class="font-medium truncate min-w-0"
            style={{ color: 'rgba(var(--text-base-rgb),0.65)', 'font-size': '11px' }}
          >
            {tc().function.name}
          </span>
          <Show when={props.serverName}>
            <span
              class="text-[10px] px-1 py-[1px] rounded flex-shrink-0"
              style={{
                background: 'rgba(var(--primary-rgb),0.1)',
                color: 'rgba(var(--primary-rgb),0.7)',
              }}
            >
              {props.serverName}
            </span>
          </Show>
          <span
            class="ml-auto flex-shrink-0"
            style={{
              color: 'rgba(var(--text-base-rgb),0.35)',
              'font-size': '9px',
              'letter-spacing': '0.5px',
            }}
          >
            {props.state === 'calling' ? '…' : props.state === 'error' ? '✗' : '✓'}
          </span>
        </div>
      </Show>

      <Show
        when={
          (!!tc().function.arguments && tc().function.arguments !== '{}') ||
          (props.state === 'success' && !!props.result && props.result.length > 0) ||
          (props.state === 'error' && !!props.error)
        }
      >
        <div
          class="flex flex-col gap-1.5 text-[11px]"
          classList={{ 'px-2 py-1.5': !props.inline, 'pl-5 py-1': props.inline }}
        >
          <Show when={!!tc().function.arguments && tc().function.arguments !== '{}'}>
            <div>
              <div class="mb-0.5" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
                {t('chat.tool.params')}
              </div>
              <pre
                class="px-2 py-1.5 rounded-md bg-[rgba(var(--overlay-rgb),0.04)] overflow-x-auto whitespace-pre-wrap break-all"
                style={{
                  color: 'rgba(var(--text-base-rgb),0.65)',
                  'font-size': '10px',
                  'line-height': '1.4',
                }}
              >
                {JSON.stringify(argsObj(), null, 2)}
              </pre>
            </div>
          </Show>
          <Show when={props.state === 'success' && props.result && props.result.length > 0}>
            <div>
              <div class="mb-0.5" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
                {t('chat.tool.result')}
              </div>
              <div class="flex flex-col gap-0.5">
                <For each={props.result}>
                  {(c) => (
                    <Show when={c.type === 'text'}>
                      <pre
                        class="px-2 py-1.5 rounded-md bg-[rgba(var(--overlay-rgb),0.04)] overflow-x-auto whitespace-pre-wrap break-all"
                        style={{
                          color: 'rgba(var(--text-base-rgb),0.65)',
                          'font-size': '10px',
                          'line-height': '1.4',
                          'max-height': '120px',
                          'overflow-y': 'auto',
                        }}
                      >
                        {typeof c.text === 'string' ? c.text : JSON.stringify(c, null, 2)}
                      </pre>
                    </Show>
                  )}
                </For>
                <For each={props.result}>
                  {(c) => (
                    <Show when={c.type === 'image'}>
                      <span
                        style={{ color: 'rgba(var(--text-base-rgb),0.5)', 'font-size': '10px' }}
                      >
                        {t('chat.tool.image')}
                      </span>
                    </Show>
                  )}
                </For>
                <For each={props.result}>
                  {(c) => (
                    <Show when={c.type === 'resource'}>
                      <span
                        style={{ color: 'rgba(var(--text-base-rgb),0.5)', 'font-size': '10px' }}
                      >
                        {t('chat.tool.resource')}
                      </span>
                    </Show>
                  )}
                </For>
              </div>
            </div>
          </Show>
          <Show when={props.state === 'error'}>
            <div>
              <div class="mb-0.5" style={{ color: 'rgba(255,107,107,0.7)' }}>
                {t('chat.tool.error')}
              </div>
              <pre
                class="px-2 py-1.5 rounded-md bg-[rgba(var(--overlay-rgb),0.04)] overflow-x-auto whitespace-pre-wrap break-all"
                style={{
                  color: 'rgba(255,138,138,0.7)',
                  'font-size': '10px',
                }}
              >
                {props.error}
              </pre>
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
};

export default ToolCallBubble;
