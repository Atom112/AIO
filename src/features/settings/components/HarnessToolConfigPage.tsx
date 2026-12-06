/**
 * CLI-tool settings tab content: overview (install state, config-file slots,
 * DSH profile stack), credentials (auth detection + API key + docs), and the
 * validated raw editors for the tool's user-level config files (the CLI's own
 * files are the source of truth).
 */
import { Component, createSignal, For, onMount, Show, type JSX } from 'solid-js';
import Icon from '../../../shared/components/Icon';
import {
  harnessDetectTools,
  harnessToolConfigSlots,
  harnessToolDshProfiles,
  type DshProfileInfo,
  type HarnessToolConfigSlot,
} from '../../../core/api/harness';
import { harnessTools, setHarnessTools } from '../../../core/store/harness';
import { getHarnessLogo } from '../../harness/utils/harnessLogos';
import { t, type TranslationKey } from '../../../core/i18n';
import HarnessToolCredentials from './HarnessToolCredentials';
import HarnessConfigFileEditor from './HarnessConfigFileEditor';
import HarnessToolStructuredForm from './HarnessToolStructuredForm';
import HarnessMarkdownCollection from './HarnessMarkdownCollection';
import HarnessMcpSection, { MCP_TOOLS } from './HarnessMcpSection';

/** Markdown collections declared per tool id (kind, label i18n key). */
const MARKDOWN_COLLECTIONS: Record<string, [string, TranslationKey][]> = {
  claude: [['skills', 'harness.md.skills']],
  opencode: [['commands', 'harness.md.commands']],
  goose: [['prompts', 'harness.md.prompts']],
};

const stateLabel = (state: string) =>
  state === 'ready'
    ? t('harness.tool.ready')
    : state === 'installable'
      ? t('harness.tool.installable')
      : t('harness.tool.missing');

const stateDot = (state: string) =>
  state === 'ready'
    ? 'rgba(74,222,128,0.9)'
    : state === 'installable'
      ? 'rgba(250,204,21,0.85)'
      : 'rgba(var(--text-base-rgb),0.35)';

const Section: Component<{ title: string; children: JSX.Element }> = (props) => (
  <div class="mb-6">
    <div class="text-sm font-semibold text-[rgba(var(--text-base-rgb),0.85)] mb-2">
      {props.title}
    </div>
    {props.children}
  </div>
);

interface HarnessToolConfigPageProps {
  /** CLI tool to configure. */
  toolId: string;
}

const HarnessToolConfigPage: Component<HarnessToolConfigPageProps> = (props) => {
  const toolId = () => props.toolId;
  const [slots, setSlots] = createSignal<HarnessToolConfigSlot[]>([]);
  const [dshProfiles, setDshProfiles] = createSignal<DshProfileInfo[]>([]);
  const [notFound, setNotFound] = createSignal(false);
  const markdownCollections = () =>
    MARKDOWN_COLLECTIONS[toolId()]?.map(([kind, key]) => [kind, t(key)] as [string, string]) ?? [];

  const tool = () => harnessTools().find((x) => x.id === toolId());
  const logo = () => getHarnessLogo(toolId());

  onMount(async () => {
    if (harnessTools().length === 0) {
      try {
        setHarnessTools(await harnessDetectTools());
      } catch (e) {
        console.error('[cli-tools] detect failed:', e);
      }
    }
    if (!tool()) setNotFound(true);
    try {
      setSlots(await harnessToolConfigSlots(toolId()));
    } catch (e) {
      console.error('[cli-tools] slots failed:', e);
    }
    if (toolId() === 'dsh') {
      try {
        setDshProfiles(await harnessToolDshProfiles());
      } catch {
        /* DSH_HOME absent */
      }
    }
  });

  return (
    <Show
      when={!notFound()}
      fallback={
        <div class="p-6 text-xs text-[rgba(var(--text-base-rgb),0.5)]">
          {t('harness.conf.notFound')}
        </div>
      }
    >
      <div class="p-2 pb-8">
        {/* Tool identity + status */}
        <div class="flex items-center gap-3 mb-6">
          <Show
            when={logo()}
            fallback={
              <span class="flex items-center justify-center rounded-[6px] bg-[rgba(var(--overlay-rgb),0.08)] text-[rgba(var(--text-base-rgb),0.7)] font-semibold shrink-0 w-[30px] h-[30px] text-[13px]">
                {tool()?.name.slice(0, 2).toUpperCase()}
              </span>
            }
          >
            <img
              src={logo()!}
              alt={tool()?.name}
              class="w-[30px] h-[30px] object-contain shrink-0"
            />
          </Show>
          <div class="flex-1 min-w-0">
            <div class="text-lg text-[rgba(var(--text-base-rgb),0.75)] font-medium">
              {tool()?.name ?? toolId()}
            </div>
            <div class="flex items-center gap-1.5 text-xs text-[rgba(var(--text-base-rgb),0.55)]">
              <Show when={tool()}>
                <span
                  class="w-2 h-2 rounded-full"
                  style={{ background: stateDot(tool()!.state) }}
                />
                {stateLabel(tool()!.state)} · {tool()!.adapter}
              </Show>
            </div>
          </div>
        </div>

        {/* ===== Overview ===== */}
        <Section title={t('harness.conf.overview')}>
          <div
            class="rounded-xl p-4 text-xs"
            style={{
              background: 'rgba(var(--text-base-rgb),0.03)',
              border: '1px solid var(--border-dim)',
            }}
          >
            <div class="text-[rgba(var(--text-base-rgb),0.6)] mb-2">
              {t('harness.conf.configFiles')}
            </div>
            <For each={slots()}>
              {(slot) => (
                <div class="flex items-center gap-2 py-1">
                  <Icon
                    name={slot.exists ? 'check-circle' : 'x-circle'}
                    size={12}
                    class={slot.exists ? 'text-success' : 'text-[rgba(var(--text-base-rgb),0.35)]'}
                  />
                  <span class="text-[rgba(var(--text-base-rgb),0.7)]">{slot.label}</span>
                  <span class="text-[10px] font-mono text-[rgba(var(--text-base-rgb),0.4)] uppercase px-1 rounded border border-[rgba(var(--border-rgb),0.1)]">
                    {slot.format}
                  </span>
                  <span
                    class="flex-1 truncate text-[rgba(var(--text-base-rgb),0.4)] font-mono"
                    title={slot.path}
                  >
                    {slot.path}
                  </span>
                  <Show when={slot.hasBackup}>
                    <span class="flex items-center shrink-0" title={t('harness.conf.hasBackup')}>
                      <Icon
                        name="rotate-ccw"
                        size={11}
                        class="text-[rgba(var(--text-base-rgb),0.4)]"
                      />
                    </span>
                  </Show>
                </div>
              )}
            </For>
            <Show when={slots().length === 0}>
              <div class="text-[rgba(var(--text-base-rgb),0.4)] py-1">
                {t('harness.conf.noConfigFiles')}
              </div>
            </Show>

            {/* DSH profile stack (read-only overview) */}
            <Show when={toolId() === 'dsh'}>
              <div class="text-[rgba(var(--text-base-rgb),0.6)] mt-3 mb-1">
                {t('harness.conf.dshProfiles')}
              </div>
              <For each={dshProfiles()}>
                {(p) => (
                  <div class="flex items-center gap-2 py-0.5 text-[rgba(var(--text-base-rgb),0.6)]">
                    <Icon name="layers" size={11} class="text-[rgba(var(--text-base-rgb),0.4)]" />
                    <span>{p.name}</span>
                    <span
                      class="flex-1 truncate text-[rgba(var(--text-base-rgb),0.35)] font-mono"
                      title={p.path}
                    >
                      {p.path}
                    </span>
                  </div>
                )}
              </For>
              <Show when={dshProfiles().length === 0}>
                <div class="text-[rgba(var(--text-base-rgb),0.4)] py-0.5">
                  {t('harness.conf.dshNoProfiles')}
                </div>
              </Show>
            </Show>
          </div>
        </Section>

        {/* ===== Common config (structured form) ===== */}
        <Section title={t('harness.conf.common')}>
          <HarnessToolStructuredForm toolId={toolId()} />
        </Section>

        {/* ===== Credentials ===== */}
        <Section title={t('harness.conf.credentials')}>
          <div
            class="rounded-xl p-4"
            style={{
              background: 'rgba(var(--text-base-rgb),0.03)',
              border: '1px solid var(--border-dim)',
            }}
          >
            <HarnessToolCredentials toolId={toolId()} toolName={tool()?.name ?? toolId()} />
          </div>
        </Section>

        {/* ===== Advanced config (raw editors) ===== */}
        <Section title={t('harness.conf.advanced')}>
          <div class="flex flex-col gap-3">
            <For each={slots()}>
              {(slot) => <HarnessConfigFileEditor toolId={toolId()} slot={slot} />}
            </For>
          </div>
        </Section>

        {/* ===== Instructions & skills (markdown collections) ===== */}
        <Show when={markdownCollections().length > 0}>
          <Section title={t('harness.conf.instructions')}>
            <div class="flex flex-col gap-3">
              <For each={markdownCollections()}>
                {([kind, label]) => (
                  <HarnessMarkdownCollection toolId={toolId()} kind={kind} label={label} />
                )}
              </For>
            </div>
          </Section>
        </Show>

        {/* ===== MCP servers ===== */}
        <Show when={MCP_TOOLS.has(toolId())}>
          <Section title={t('harness.mcp.section')}>
            <HarnessMcpSection toolId={toolId()} />
          </Section>
        </Show>
      </div>
    </Show>
  );
};

export default HarnessToolConfigPage;
