/**
 * Micro-apps workbench sidebar: shared brand header, Store entry + installed
 * app list, and the shared settings row. The collapsed rail offers the Store,
 * each installed app's icon and page navigation. Uninstall stays on launcher
 * tiles and in the Store (one confirmation surface).
 */
import { Component, For, Show } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import Icon from '../../shared/components/Icon';
import WorkbenchSidebarPanel from '../../shared/components/WorkbenchSidebarPanel';
import { SidebarBrandHeader, SidebarSettingsRow } from '../../shared/components/SidebarChrome';
import { sidebarRow } from '../../shared/components/buttonStyles';
import { openSettingsTab } from '../../core/store/store';
import { appDisplayName, installedApps } from '../../core/store/apps';
import type { InstalledApp } from '../../core/api/apps';
import { locale as localeSignal, t } from '../../core/i18n';
import { activeAppsTabKey, openStoreTab } from './appsTabs';
import { tileInitials } from './appTile';

interface AppsSidebarProps {
  width: number;
  isCollapsed: boolean;
  revealMinPx?: number;
  isResizing: boolean;
  onToggle: (e: MouseEvent) => void;
  onResize: (e: MouseEvent) => void;
  onOpenApp: (app: InstalledApp) => void;
}

/** Larger section heading matching ProjectSidebar's topics / projects panes. */
const sidebarSectionTitle =
  'flex items-center h-7 px-2.5 text-[0.9rem] font-medium text-[rgba(var(--text-base-rgb),0.6)] select-none';

/** Muted one-line placeholder for the empty installed list. */
const sidebarEmptyHint =
  'px-2.5 py-2 text-[0.75rem] select-none leading-relaxed text-[rgba(var(--text-base-rgb),0.4)]';

/** Icon rail button (matches ProjectSidebar's collapsed rail). */
const railButton =
  'flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]';

const AppsSidebar: Component<AppsSidebarProps> = (props) => {
  const navigate = useNavigate();
  const isAppActive = (app: InstalledApp) => activeAppsTabKey() === `app:${app.id}`;

  const openApp = (app: InstalledApp) => {
    if (!app.enabled) return;
    props.onOpenApp(app);
  };

  return (
    <WorkbenchSidebarPanel
      width={props.width}
      isCollapsed={props.isCollapsed}
      revealMinPx={props.revealMinPx}
      isResizing={props.isResizing}
      onToggle={props.onToggle}
      onResize={props.onResize}
      expandTitle={t('apps.sidebar.expand')}
      collapseTitle={t('apps.sidebar.collapse')}
      expanded={
        <>
          <SidebarBrandHeader section="apps" />

          <div class="flex-1 min-h-0 overflow-y-auto">
            <div
              class={sidebarRow}
              classList={{
                'active-glow text-[rgb(var(--text-base-rgb))]': activeAppsTabKey() === 'store',
              }}
              onClick={() => openStoreTab()}
            >
              <Icon name="plus" size={15} class="shrink-0" />
              <span class="flex-1 min-w-0 truncate">{t('apps.store.entry')}</span>
            </div>

            <div class={sidebarSectionTitle + ' mt-2'}>{t('apps.sidebar.installed')}</div>

            <Show
              when={installedApps().length > 0}
              fallback={<div class={sidebarEmptyHint}>{t('apps.sidebar.empty')}</div>}
            >
              <For each={installedApps()}>
                {(app) => {
                  const name = () => appDisplayName(app, localeSignal());
                  return (
                    <div
                      class={sidebarRow + ' my-0.5'}
                      classList={{
                        'active-glow text-[rgb(var(--text-base-rgb))]': isAppActive(app),
                        'opacity-50 pointer-events-none': !app.enabled,
                      }}
                      title={app.disabledReason ?? undefined}
                      onClick={() => openApp(app)}
                    >
                      <Show
                        when={app.iconUrl}
                        fallback={
                          <span class="w-5 h-5 rounded-md bg-pri-10 text-pri flex items-center justify-center text-[10px] font-semibold shrink-0">
                            {tileInitials(name())}
                          </span>
                        }
                      >
                        {(src) => (
                          <img
                            src={src()}
                            alt=""
                            class="w-5 h-5 rounded-md object-contain shrink-0"
                          />
                        )}
                      </Show>
                      <span class="flex-1 min-w-0 truncate">{name()}</span>
                      <span
                        class="text-[10px] shrink-0"
                        classList={{ 'text-danger': !app.enabled }}
                        style={{
                          color: app.enabled ? 'rgba(var(--text-base-rgb),0.5)' : undefined,
                        }}
                      >
                        {app.enabled ? app.version : t('apps.disabled')}
                      </span>
                    </div>
                  );
                }}
              </For>
            </Show>
          </div>

          <SidebarSettingsRow
            onOpen={() => {
              navigate('/chat');
              openSettingsTab();
            }}
          />
        </>
      }
      rail={
        <div class="flex flex-col items-center gap-3 py-2 h-full">
          <div class="h-10 shrink-0 w-full flex items-center justify-center">
            <img src="/icons/app-logo/logo.svg" alt="AIO" class="w-9 h-9 object-contain block" />
          </div>
          <div class="flex flex-col items-center gap-1 flex-1 w-full overflow-y-auto">
            <button
              class={railButton}
              classList={{
                'active-glow text-[rgb(var(--text-base-rgb))]': activeAppsTabKey() === 'store',
              }}
              onClick={() => openStoreTab()}
              title={t('apps.store.entry') as string}
            >
              <Icon name="plus" size={16} />
            </button>
            <For each={installedApps()}>
              {(app) => (
                <div
                  class={railButton + ' cursor-pointer select-none'}
                  classList={{
                    'active-glow text-[rgb(var(--text-base-rgb))]': isAppActive(app),
                    'opacity-50 pointer-events-none': !app.enabled,
                  }}
                  onClick={() => openApp(app)}
                  title={appDisplayName(app, localeSignal())}
                >
                  <Show
                    when={app.iconUrl}
                    fallback={
                      <span class="w-6 h-6 rounded-md bg-pri-10 text-pri flex items-center justify-center text-[10px] font-semibold">
                        {tileInitials(appDisplayName(app, localeSignal()))}
                      </span>
                    }
                  >
                    {(src) => <img src={src()} alt="" class="w-5 h-5 rounded object-contain" />}
                  </Show>
                </div>
              )}
            </For>
          </div>
          <button
            class={railButton}
            onClick={() => navigate('/chat')}
            title={t('nav.chat') as string}
          >
            <Icon name="chat" size={16} />
          </button>
          <button
            class={railButton}
            onClick={() => navigate('/harness')}
            title={t('nav.harness') as string}
          >
            <Icon src="/icons/app-logo/terminal.svg" class="w-5 h-5" />
          </button>
          <button
            class={railButton}
            onClick={() => {
              navigate('/chat');
              openSettingsTab();
            }}
            title={t('nav.settings') as string}
          >
            <Icon src="/icons/app-logo/settings-gear.svg" class="w-5 h-5" />
          </button>
        </div>
      }
    />
  );
};

export default AppsSidebar;
