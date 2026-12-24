/**
 * @file SettingsPage.tsx
 * @description Settings view with a plain left navigation column and one page at a
 * time (the pre-long-scroll subpage layout). The navigation has no card background,
 * border or title; selecting an item swaps the content pane. Provider details open
 * as their own tab in the chat shell, and deep-link targets select the corresponding subpage.
 */
import { Component, For, JSX, createEffect, createSignal } from 'solid-js';
import Icon from '../../shared/components/Icon';
import { t, type TranslationKey } from '../../core/i18n';
import { settingsTarget, setSettingsTarget, openProviderSettingsTab } from '../../core/store/store';
import ProviderList from './components/ProviderList';
import McpServerList from './components/McpServerList';
import SkillList from './components/SkillList';
import UsageSettings from './components/UsageSettings';
import SubagentModelSettings from './components/SubagentModelSettings';
import EmbeddingModelSettings from './components/EmbeddingModelSettings';
import LocalModelMarket from './components/LocalModelMarket';
import HarnessToolsSettings from './components/HarnessToolsSettings';
import TeamSettingsPage from './TeamSettingsPage';
import AppSettings from './components/AppSettings';

interface SettingsSection {
  id: string;
  labelKey: TranslationKey;
  icon: () => JSX.Element;
  content: () => JSX.Element;
}

const Settings: Component = () => {
  const [activeSection, setActiveSection] = createSignal('providers');
  let contentRef: HTMLDivElement | undefined;

  /**
   * Fixed section order = the navigation order. Labels are stored as keys so a
   * locale switch re-renders only the text, not the section components.
   */
  const SECTIONS: SettingsSection[] = [
    {
      id: 'providers',
      labelKey: 'settings.providers',
      icon: () => <Icon src="/icons/app-logo/provider.svg" class="w-5 h-5" />,
      content: () => <ProviderList onOpenProvider={(id) => openProviderSettingsTab(id)} />,
    },
    {
      id: 'mcp',
      labelKey: 'settings.mcp',
      icon: () => <Icon src="/icons/app-logo/mcp.svg" class="w-5 h-5" />,
      content: () => <McpServerList />,
    },
    {
      id: 'skills',
      labelKey: 'settings.skills',
      icon: () => <Icon src="/icons/app-logo/prompt.svg" class="w-5 h-5" />,
      content: () => <SkillList />,
    },
    {
      id: 'cli-tools',
      labelKey: 'settings.cliTools',
      icon: () => <Icon name="terminal" class="w-5 h-5" />,
      content: () => <HarnessToolsSettings />,
    },
    {
      id: 'subagent-models',
      labelKey: 'settings.subagents',
      icon: () => <Icon name="sparkles" class="w-5 h-5" />,
      content: () => <SubagentModelSettings />,
    },
    {
      id: 'embedding-models',
      labelKey: 'settings.embeddingModels',
      icon: () => <Icon name="embedding" class="w-5 h-5" />,
      content: () => <EmbeddingModelSettings />,
    },
    {
      id: 'local-models',
      labelKey: 'settings.localModels',
      icon: () => <Icon name="download" class="w-5 h-5" />,
      content: () => <LocalModelMarket />,
    },
    {
      id: 'usage',
      labelKey: 'settings.usage',
      icon: () => <Icon src="/icons/app-logo/chart.svg" class="w-5 h-5" />,
      content: () => <UsageSettings />,
    },
    {
      id: 'team',
      labelKey: 'settings.team',
      icon: () => <Icon name="users" class="w-5 h-5" />,
      content: () => <TeamSettingsPage />,
    },
    {
      id: 'app',
      labelKey: 'settings.app',
      icon: () => <Icon src="/icons/app-logo/app-grid.svg" class="w-5 h-5" />,
      content: () => <AppSettings />,
    },
  ];

  const active = () => SECTIONS.find((section) => section.id === activeSection()) ?? SECTIONS[0];

  // One-shot target from the command palette / legacy deep link: select the subpage.
  createEffect(() => {
    const target = settingsTarget();
    if (!target) return;
    if (target.section && SECTIONS.some((section) => section.id === target.section)) {
      setActiveSection(target.section);
    }
    setSettingsTarget(null);
  });

  // Each subpage starts at the top of its own scroll container.
  createEffect(() => {
    activeSection();
    if (contentRef) contentRef.scrollTop = 0;
  });

  return (
    <div class="h-full flex py-4 pr-4 pl-2 gap-4" style={{ background: 'transparent' }}>
      {/* Plain navigation column: no card, only a divider against the content. */}
      <div
        class="w-[200px] flex flex-col shrink-0 overflow-y-auto pt-1 border-r"
        style={{ 'border-color': 'var(--border-dim)' }}
      >
        <div class="flex flex-col pr-2">
          <For each={SECTIONS}>
            {(item) => (
              <button
                type="button"
                class={`relative px-3 py-3.5 my-1 cursor-pointer flex items-center gap-3 rounded-lg transition-all duration-300 ease-[cubic-bezier(0.4,0,0.2,1)] group overflow-hidden text-left ${
                  activeSection() === item.id
                    ? 'bg-pri-10 text-[rgb(var(--text-base-rgb))]'
                    : 'bg-transparent text-[rgba(var(--text-base-rgb),0.65)] hover:bg-pri-10 hover:text-[rgb(var(--text-base-rgb))] hover:pl-4'
                }`}
                onClick={() => setActiveSection(item.id)}
              >
                <span
                  class={`flex items-center justify-center w-5 h-5 transition-colors duration-300 ${
                    activeSection() === item.id
                      ? 'text-pri'
                      : 'text-[rgba(var(--text-base-rgb),0.5)] group-hover:text-[rgb(var(--text-base-rgb))]'
                  }`}
                >
                  {item.icon()}
                </span>
                <span class="text-sm font-medium leading-none">{t(item.labelKey)}</span>
              </button>
            )}
          </For>
        </div>
      </div>

      {/* One subpage at a time */}
      <div ref={contentRef} class="flex-1 overflow-y-auto overflow-x-hidden min-w-0">
        {active().content()}
      </div>
    </div>
  );
};

export default Settings;
