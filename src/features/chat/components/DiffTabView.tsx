/**
 * @file DiffTabView.tsx
 * @description Content of one file-diff tab in the main tab strip: the file path,
 * action chip, line summary and the full unified diff. The bubble in the
 * transcript keeps only the compact file row; detail lives here.
 */
import { For, Show } from 'solid-js';
import { revertFileChange } from '../../../core/api/project';
import { currentProject, markDiffTabReverted, type DiffTab } from '../../../core/store/store';
import { t } from '../../../core/i18n';
import DiffLines, {
  ACTION_COLORS,
  actionLabel,
  parseSummary,
} from '../../../shared/components/DiffLines';

const DiffTabView = (props: { tab: DiffTab }) => {
  const handleRevert = async () => {
    const projectPath = currentProject()?.path;
    if (!projectPath) return;
    try {
      await revertFileChange(projectPath, props.tab.filePath);
      markDiffTabReverted(props.tab.id);
    } catch (err) {
      console.error('Revert failed:', err);
    }
  };

  return (
    <div class="flex flex-col h-full min-h-0 p-4">
      <div class="flex items-center gap-2 pb-3 shrink-0 min-w-0">
        <span class="truncate font-mono text-[13px] text-[rgba(var(--text-base-rgb),0.75)] flex-1 min-w-0">
          {props.tab.filePath}
        </span>
        <span
          class="px-1.5 py-px rounded text-[12px] font-medium shrink-0"
          style={{
            color: ACTION_COLORS[props.tab.action],
            background: 'rgba(var(--text-base-rgb),0.04)',
            border: `1px solid ${ACTION_COLORS[props.tab.action]}33`,
          }}
        >
          {actionLabel(props.tab.action)}
        </span>
        <span class="font-mono text-[12px] shrink-0">
          <For each={parseSummary(props.tab.summary)}>
            {(seg) => (
              <span
                style={
                  seg.color ? { color: seg.color } : { color: 'rgba(var(--text-base-rgb),0.45)' }
                }
              >
                {seg.text}
              </span>
            )}
          </For>
        </span>
        <Show when={props.tab.allReverted}>
          <span
            class="px-1.5 py-px rounded text-[12px] font-medium shrink-0"
            style={{ color: 'var(--color-success)' }}
          >
            {t('agent.diff.reverted')}
          </span>
        </Show>
        <Show when={!props.tab.allReverted}>
          <button
            type="button"
            class="flex items-center justify-center w-5 h-5 rounded shrink-0 bg-transparent border-none cursor-pointer text-[rgba(var(--text-base-rgb),0.35)] hover:text-red-400 hover:bg-[var(--hover-bg)] transition-colors"
            title={t('diff.revert')}
            aria-label={t('diff.revert')}
            onClick={handleRevert}
          >
            <svg
              xmlns="http://www.w3.org/2000/svg"
              fill="none"
              viewBox="0 0 24 24"
              stroke-width="2"
              stroke="currentColor"
              class="w-3.5 h-3.5"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                d="M9 15L3 9m0 0l6-6M3 9h12a6 6 0 010 12h-3"
              />
            </svg>
          </button>
        </Show>
      </div>
      <div
        class="flex-1 min-h-0 overflow-auto rounded-md border border-[rgba(var(--border-rgb),0.06)] bg-[rgba(var(--overlay-rgb),0.01)]"
        classList={{ 'opacity-40': props.tab.allReverted }}
        style={{
          'font-family': "'Cascadia Code', 'Fira Code', 'JetBrains Mono', Consolas, monospace",
          'font-size': '12px',
          'line-height': '1.5',
        }}
      >
        <DiffLines diff={props.tab.diff} />
      </div>
    </div>
  );
};

export default DiffTabView;
