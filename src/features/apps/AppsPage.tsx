/**
 * Micro-apps workbench page: shared workbench skeleton (collapsible sidebar +
 * tab pane). The sidebar opens the Store or installed apps as tabs; the Store
 * renders inside its tab, an opened app renders full-height in its tab, and
 * when no tab is active the tile launcher is shown as the empty state.
 * Inline apps keep their floating bottom-right card and never take a tab.
 */
import {
  Component,
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onMount,
  untrack,
} from 'solid-js';
import {
  appDisplayName,
  appsError,
  installedApps,
  refreshInstalledApps,
  removeMicroApp,
} from '../../core/store/apps';
import { locale as localeSignal, t } from '../../core/i18n';
import { btnDangerOutline, btnSecondarySm } from '../../shared/components/buttonStyles';
import Icon from '../../shared/components/Icon';
import WorkbenchTabPane from '../../shared/components/WorkbenchTabPane';
import type { PageTab } from '../../shared/components/PageTabStrip';
import {
  loadPanelCollapsed,
  loadPanelWidth,
  savePanelCollapsed,
  savePanelWidth,
} from '../../core/store/layout';
import { usePanelResize } from '../../shared/hooks/usePanelResize';
import type { InstalledApp } from '../../core/api/apps';
import AppHost from './AppHost';
import AppStore from './AppStore';
import AppsSidebar from './AppsSidebar';
import {
  activateAppsTab,
  activeAppsTabKey,
  appsTabs,
  closeAppsTab,
  openAppTab,
  openStoreTab,
  pruneAppsTabs,
} from './appsTabs';
import { tileInitials } from './appTile';

const AppsPage: Component = () => {
  // ===== Panel layout (same persistence/pattern as the chat and harness pages) =====
  const [leftPanelWidth, setLeftPanelWidth] = createSignal(loadPanelWidth('left'));
  const [isLeftCollapsed, setIsLeftCollapsed] = createSignal(loadPanelCollapsed('left'));
  let pageRef: HTMLDivElement | undefined;

  const setLeftCollapsed = (collapsed: boolean) => {
    setIsLeftCollapsed(collapsed);
    savePanelCollapsed('left', collapsed);
    if (!collapsed && leftPanelWidth() < 5) {
      setLeftPanelWidth(18);
      savePanelWidth('left', 18);
    }
  };

  const { isResizing, leftDragWidth, leftRevealMinPx, leftMinWidthPct, startLeftResize } =
    usePanelResize({
      chatPageRef: () => pageRef,
      isLeftCollapsed,
      setLeftCollapsed,
      leftPanelWidth,
      setLeftPanelWidth: (v: number) => {
        setLeftPanelWidth(v);
        savePanelWidth('left', v);
      },
    });

  // Clamp to the fixed 230px floor so window shrinking cannot squeeze the panel below it.
  const displayLeftWidth = () => leftDragWidth() ?? Math.max(leftPanelWidth(), leftMinWidthPct());
  const leftPanelCollapsed = () => isLeftCollapsed() && leftDragWidth() === null;

  /** Tile whose uninstall confirmation is showing (inline, never a native dialog). */
  const [confirmRemoveId, setConfirmRemoveId] = createSignal<string | null>(null);
  /**
   * `ui.mode: inline` apps render as a floating card (message-scale surface) instead of
   * taking a tab; the host frame, header and close affordance stay with AIO.
   */
  const [inlineApp, setInlineApp] = createSignal<InstalledApp | null>(null);
  /** First installed-apps load finished (avoids flashing the launcher over a restored tab). */
  const [loaded, setLoaded] = createSignal(false);
  /** The load succeeded — only then may tabs be pruned against an empty list. */
  const [synced, setSynced] = createSignal(false);

  onMount(async () => {
    const ok = await refreshInstalledApps();
    setSynced(ok);
    setLoaded(true);
  });

  // Prune tabs once the installed list is authoritative: uninstalled and inline
  // apps lose their tab, and a vanished inline card closes. A failed fetch keeps
  // persisted tabs intact (the error banner explains, nothing is deleted).
  createEffect(() => {
    if (!loaded() || !synced()) return;
    const valid = new Map(installedApps().map((app) => [app.id, app] as const));
    untrack(() => {
      pruneAppsTabs(valid);
      const inline = inlineApp();
      if (inline && !valid.has(inline.id)) setInlineApp(null);
    });
  });

  const activeKey = () => activeAppsTabKey();
  const activeApp = createMemo(() => {
    const key = activeKey();
    if (!key || !key.startsWith('app:')) return null;
    const app = installedApps().find((x) => `app:${x.id}` === key);
    return app && app.uiMode !== 'inline' ? app : null;
  });

  /** Single open entry point for launcher tiles, sidebar rows and the Store. */
  const openApp = (app: InstalledApp | undefined) => {
    if (!app || !app.enabled) return;
    if (app.uiMode === 'inline') {
      setInlineApp(app);
      return;
    }
    openAppTab(app.id);
  };

  const openAppById = (appId: string) => {
    openApp(installedApps().find((app) => app.id === appId));
  };

  const tabItems = (): PageTab[] =>
    appsTabs().map((tab) => {
      if (tab.key === 'store') {
        return {
          key: 'store',
          label: t('apps.store.entry'),
          title: t('apps.store.title'),
          icon: (
            <Icon name="plus" size={14} class="shrink-0 text-[rgba(var(--text-base-rgb),0.55)]" />
          ),
          active: activeKey() === 'store',
        };
      }
      const app = installedApps().find((x) => x.id === tab.appId);
      const name = app ? appDisplayName(app, localeSignal()) : tab.appId;
      return {
        key: tab.key,
        label: name,
        title: name,
        icon: app?.iconUrl ? (
          <img src={app.iconUrl} alt="" class="w-4 h-4 shrink-0 rounded object-contain" />
        ) : (
          <span class="w-4 h-4 shrink-0 rounded bg-pri-10 text-pri flex items-center justify-center text-[9px] font-semibold">
            {tileInitials(name)}
          </span>
        ),
        active: activeKey() === tab.key,
      };
    });

  /** Empty-state tile launcher: Store tile + installed app tiles with inline uninstall. */
  const Launcher: Component = () => (
    <div class="flex flex-col flex-1 min-h-0">
      <Show when={appsError()}>
        {(message) => (
          <div class="mb-2 rounded-lg border border-danger/40 bg-[rgba(var(--overlay-rgb),0.04)] px-3 py-2 text-xs text-danger">
            {`${t('apps.installFailed')}: ${message()}`}
          </div>
        )}
      </Show>
      <div
        class="flex-1 min-h-0 overflow-y-auto rounded-2xl p-4"
        style={{
          background: 'rgba(var(--surface-bg), 0.55)',
          border: '1px solid var(--border-dim)',
        }}
      >
        <div
          class="grid gap-4"
          style={{ 'grid-template-columns': 'repeat(auto-fill, minmax(132px, 1fr))' }}
        >
          {/* Store tile: always first, visually distinct (dashed) so it reads as an entry
              point rather than another app. */}
          <button
            type="button"
            class="group flex flex-col items-center justify-center gap-2 aspect-square rounded-2xl bg-[rgba(var(--overlay-rgb),0.03)] border border-dashed border-[var(--border-dim)] transition-all duration-200 hover:bg-[var(--hover-bg)] hover:-translate-y-0.5 active:scale-[0.98]"
            onClick={() => openStoreTab()}
          >
            <span class="w-14 h-14 rounded-2xl bg-pri-10 text-pri flex items-center justify-center">
              <Icon name="plus" size={26} />
            </span>
            <span class="text-xs text-[rgba(var(--text-base-rgb),0.75)]">
              {t('apps.store.entry')}
            </span>
          </button>

          <For each={installedApps()}>
            {(app) => (
              <div
                class="group relative flex flex-col items-center justify-center gap-2 aspect-square rounded-2xl bg-[rgba(var(--overlay-rgb),0.04)] border border-[rgba(var(--border-rgb),0.06)] transition-all duration-200 hover:-translate-y-0.5 active:scale-[0.98]"
                classList={{
                  'cursor-pointer hover:bg-[var(--hover-bg)]': app.enabled,
                  // A revoked app stays visible (so it can be uninstalled) but cannot run.
                  'opacity-50 cursor-default border-danger/30': !app.enabled,
                }}
                title={app.disabledReason ?? undefined}
                onClick={() => openApp(app)}
              >
                <Show
                  when={app.iconUrl}
                  fallback={
                    <span class="w-14 h-14 rounded-2xl bg-pri-10 text-pri flex items-center justify-center text-base font-semibold">
                      {tileInitials(appDisplayName(app, localeSignal()))}
                    </span>
                  }
                >
                  {(src) => <img src={src()} alt="" class="w-14 h-14 rounded-2xl object-contain" />}
                </Show>
                <span class="text-xs text-[rgba(var(--text-base-rgb),0.8)] px-2 text-center line-clamp-2">
                  {appDisplayName(app, localeSignal())}
                </span>
                <span
                  class="text-[10px]"
                  classList={{ 'text-danger': !app.enabled }}
                  style={{ color: app.enabled ? 'rgba(var(--text-base-rgb),0.5)' : undefined }}
                >
                  {app.enabled ? app.version : t('apps.disabled')}
                </span>
                <button
                  type="button"
                  class="absolute top-1.5 right-1.5 w-6 h-6 rounded-full bg-black/40 text-[color:var(--on-semantic)] opacity-0 group-hover:opacity-100 hover:text-danger transition-all duration-150 flex items-center justify-center"
                  title={t('apps.remove')}
                  onClick={(event) => {
                    event.stopPropagation();
                    setConfirmRemoveId(app.id);
                  }}
                >
                  <Icon name="x" size={12} />
                </button>

                {/* Inline uninstall confirmation: deleting an app also deletes its own
                    data, so one stray click must not do it. */}
                <Show when={confirmRemoveId() === app.id}>
                  <div
                    class="absolute inset-0 rounded-2xl bg-black/70 backdrop-blur-sm flex flex-col items-center justify-center gap-2 px-2"
                    onClick={(event) => event.stopPropagation()}
                  >
                    <span class="text-[11px] text-[color:var(--on-semantic)] text-center leading-snug">
                      {t('apps.uninstallHint', {
                        name: appDisplayName(app, localeSignal()),
                      })}
                    </span>
                    <div class="flex items-center gap-1.5">
                      <button
                        class={btnDangerOutline}
                        onClick={() => {
                          setConfirmRemoveId(null);
                          void removeMicroApp(app.id);
                        }}
                      >
                        {t('apps.remove')}
                      </button>
                      <button class={btnSecondarySm} onClick={() => setConfirmRemoveId(null)}>
                        {t('common.cancel')}
                      </button>
                    </div>
                  </div>
                </Show>
              </div>
            )}
          </For>
        </div>
      </div>
    </div>
  );

  return (
    <div
      class="h-full flex gap-[3px] px-[6px] pt-[1px] pb-[6px]"
      style={{ background: 'transparent' }}
      classList={{ 'is-resizing': isResizing() }}
      ref={pageRef}
    >
      <AppsSidebar
        width={displayLeftWidth()}
        isCollapsed={leftPanelCollapsed()}
        revealMinPx={leftRevealMinPx()}
        minWidthPct={leftMinWidthPct()}
        isResizing={isResizing()}
        onToggle={(e) => {
          e.stopPropagation();
          setLeftCollapsed(!isLeftCollapsed());
        }}
        onResize={(e) => startLeftResize(e)}
        onOpenApp={openApp}
      />

      <WorkbenchTabPane
        tabs={tabItems()}
        onActivate={(key) => activateAppsTab(key)}
        onClose={(key) => closeAppsTab(key)}
      >
        <div class="flex-1 min-h-0 flex flex-col p-[15px]">
          <Show
            when={activeKey() === 'store'}
            fallback={
              <Show
                when={activeApp()}
                fallback={
                  <Show
                    when={!!activeKey()?.startsWith('app:') && !loaded()}
                    fallback={<Launcher />}
                  >
                    <div class="p-4 text-sm text-[rgba(var(--text-base-rgb),0.5)]">
                      {t('common.loading')}
                    </div>
                  </Show>
                }
              >
                {(app) => <AppHost app={app()} />}
              </Show>
            }
          >
            <AppStore onOpenApp={openAppById} />
          </Show>
        </div>
      </WorkbenchTabPane>

      {/* Inline app card: message-scale surface anchored bottom-right, host-owned chrome. */}
      <Show when={inlineApp()}>
        {(app) => (
          <div
            class="fixed bottom-6 right-6 z-[1500] w-[420px] h-[560px] max-h-[calc(100vh-48px)] rounded-2xl flex flex-col overflow-hidden shadow-lg"
            style={{
              background: 'var(--dialog-bg)',
              'backdrop-filter': 'var(--popup-blur)',
              border: '1px solid var(--border-dim)',
            }}
          >
            <div class="flex items-center gap-2 px-3 py-2 shrink-0 border-b border-[var(--border-dim)]">
              <Show when={app().iconUrl}>
                {(src) => <img src={src()} alt="" class="w-4 h-4 rounded object-contain" />}
              </Show>
              <span class="text-xs text-[rgba(var(--text-base-rgb),0.75)] truncate">
                {appDisplayName(app(), localeSignal())}
              </span>
              <span class="text-[10px]" style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
                inline
              </span>
              <button class={btnSecondarySm + ' ml-auto'} onClick={() => setInlineApp(null)}>
                {t('common.close')}
              </button>
            </div>
            <div class="flex-grow min-h-0 p-2">
              <AppHost app={app()} />
            </div>
          </div>
        )}
      </Show>
    </div>
  );
};

export default AppsPage;
