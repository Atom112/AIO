/**
 * ProblemsPanel - LSP diagnostics panel component
 *
 * Shows errors, warnings, info, and hints reported by language servers.
 * Rendered in the bottom panel or sidebar area of the chat page.
 */

import { Component, For, Show, createMemo } from 'solid-js';
import {
  getFilteredDiagnostics,
  totalErrors,
  totalWarnings,
  severityFilter,
  setSeverityFilter,
  problemsPanelVisible,
  setProblemsPanelVisible,
  hasDiagnostics,
  type DiagnosticSeverity,
} from '../../../core/store/diagnostics';
import { openProjectDirectory } from '../../../core/api/project';

import Icon, { type IconName } from '../../../shared/components/Icon';
import { formatNumber, t, type TranslationKey } from '../../../core/i18n';
import { btnTabXs, tabActive, tabInactive, btnIcon } from '../../../shared/components/buttonStyles';

/** Icon and color per diagnostic severity level */
const SEVERITY_CONFIG: Record<string, { icon: IconName; color: string; bgColor: string }> = {
  error: { icon: 'x-circle', color: 'text-red-500', bgColor: 'bg-red-500/10' },
  warning: { icon: 'alert-triangle', color: 'text-yellow-500', bgColor: 'bg-yellow-500/10' },
  info: { icon: 'info', color: 'text-blue-500', bgColor: 'bg-blue-500/10' },
  hint: { icon: 'lightbulb', color: 'text-gray-400', bgColor: 'bg-gray-500/10' },
};

/** Filter options */
const FILTER_OPTIONS: { value: DiagnosticSeverity | 'all'; labelKey: TranslationKey }[] = [
  { value: 'all', labelKey: 'chat.problemAll' },
  { value: 'error', labelKey: 'common.error' },
  { value: 'warning', labelKey: 'chat.problemWarning' },
  { value: 'info', labelKey: 'chat.problemInfo' },
  { value: 'hint', labelKey: 'chat.problemHint' },
];

/**
 * Try to open the given file with the system default application
 */
async function openFileInEditor(filePath: string) {
  try {
    await openProjectDirectory(filePath);
  } catch (e) {
    // No inline surface in this compact strip; the console line is the only
    // diagnostic for "the click did nothing".
    console.error('Failed to open file location:', filePath, e);
  }
}

const ProblemsPanel: Component = () => {
  const filteredFiles = createMemo(() => getFilteredDiagnostics());
  const activeFilter = createMemo(() => severityFilter());

  return (
    <Show when={problemsPanelVisible()}>
      <div class="border-t border-[var(--border-dim)] bg-[rgba(var(--surface-bg),0.82)] backdrop-blur-sm">
        {/* Header bar */}
        <div class="flex items-center justify-between px-4 py-2 border-b border-[var(--border-dim)]">
          <div class="flex items-center gap-3">
            <span class="text-sm font-medium text-[rgba(var(--text-base-rgb),0.85)] inline-flex items-center gap-1">
              <Icon name="clipboard" size={14} />
              {t('chat.problems')}
            </span>
            <Show when={totalErrors() > 0}>
              <span class="text-xs px-2 py-0.5 rounded-full bg-red-500/20 text-red-400 font-medium">
                {t('chat.errorsCount', { count: formatNumber(totalErrors()) })}
              </span>
            </Show>
            <Show when={totalWarnings() > 0}>
              <span class="text-xs px-2 py-0.5 rounded-full bg-yellow-500/20 text-yellow-400 font-medium">
                {t('chat.warningsCount', { count: formatNumber(totalWarnings()) })}
              </span>
            </Show>
          </div>

          <div class="flex items-center gap-2">
            {/* Filters */}
            <div class="flex rounded-md overflow-hidden border border-[var(--border-dim)]">
              <For each={FILTER_OPTIONS}>
                {(opt) => (
                  <button
                    class={`${btnTabXs} ${activeFilter() === opt.value ? tabActive : tabInactive}`}
                    onClick={() => setSeverityFilter(opt.value)}
                  >
                    {t(opt.labelKey)}
                  </button>
                )}
              </For>
            </div>

            {/* Close button */}
            <button
              class={
                'p-1 text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] ' +
                btnIcon
              }
              onClick={() => setProblemsPanelVisible(false)}
              title={t('chat.closePanel')}
            >
              <Icon name="x" size={12} />
            </button>
          </div>
        </div>

        {/* Diagnostics list */}
        <div class="max-h-64 overflow-y-auto">
          <Show
            when={filteredFiles().length > 0}
            fallback={
              <div class="flex items-center justify-center py-8 text-[rgba(var(--text-base-rgb),0.6)] text-sm">
                <Show when={hasDiagnostics()} fallback={`✓ ${t('chat.noProblems')}`}>
                  {t('chat.noMatchingDiagnostics')}
                </Show>
              </div>
            }
          >
            <For each={filteredFiles()}>
              {(file) => (
                <div class="border-b border-[var(--border-dim)] last:border-b-0">
                  {/* File name header */}
                  <button
                    class="w-full flex items-center gap-2 px-4 py-1.5 text-xs font-mono text-[rgba(var(--text-base-rgb),0.75)] hover:bg-[var(--hover-bg)] transition-colors cursor-pointer"
                    onClick={() => openFileInEditor(file.filePath)}
                    title={t('chat.openFile', { path: file.filePath })}
                  >
                    <Icon name="file" size={14} />
                    <span class="truncate">{file.filePath}</span>
                    <span class="text-[rgba(var(--text-base-rgb),0.6)] ml-auto">
                      {file.diagnostics.length}
                    </span>
                  </button>

                  {/* Diagnostic items */}
                  <div>
                    <For each={file.diagnostics}>
                      {(diag) => {
                        const sev = SEVERITY_CONFIG[diag.severity] || SEVERITY_CONFIG.error;
                        const lineNum = diag.range.start.line + 1; // LSP is 0-based; display 1-based
                        const colNum = diag.range.start.character + 1;

                        return (
                          <div
                            class={`flex items-start gap-2 px-4 py-1.5 pl-8 ${sev.bgColor} border-l-2 ${
                              diag.severity === 'error'
                                ? 'border-l-red-500'
                                : diag.severity === 'warning'
                                  ? 'border-l-yellow-500'
                                  : diag.severity === 'info'
                                    ? 'border-l-blue-500'
                                    : 'border-l-gray-500'
                            }`}
                          >
                            <Icon name={sev.icon} size={14} class="text-xs mt-0.5 shrink-0" />
                            <div class="flex-1 min-w-0">
                              <span class="text-xs text-[rgba(var(--text-base-rgb),0.75)] break-all">
                                {diag.message}
                              </span>
                              <div class="flex items-center gap-2 mt-0.5">
                                <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.6)] font-mono">
                                  Ln {lineNum}, Col {colNum}
                                </span>
                                <Show when={diag.source}>
                                  <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.5)]">
                                    {diag.source}
                                  </span>
                                </Show>
                                <Show when={diag.code}>
                                  <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.5)] font-mono">
                                    {diag.code}
                                  </span>
                                </Show>
                              </div>
                            </div>
                          </div>
                        );
                      }}
                    </For>
                  </div>
                </div>
              )}
            </For>
          </Show>
        </div>
      </div>
    </Show>
  );
};

export default ProblemsPanel;
