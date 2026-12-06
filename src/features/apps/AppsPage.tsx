/**
 * Micro-apps home: a tablet-style launcher.
 *
 * Three views in one page:
 * - `launcher`: the home grid — installed apps as tiles plus a dedicated store tile.
 * - `store`: installable content (`AppStore`).
 * - `run`: the sandboxed app, with the host still owning the window, the back affordance
 *   and the theme (a micro-app never gets the whole window chrome).
 *
 * Tiles are plain tiles, not windows: a micro-app has no desktop of its own, so the host
 * keeps one consistent frame and the apps stay interchangeable.
 */
import { Component, For, Show, createEffect, createMemo, createSignal, onMount } from 'solid-js';
import {
  activeAppId,
  appDisplayName,
  appsError,
  installedApps,
  refreshInstalledApps,
  removeMicroApp,
  setActiveAppId,
} from '../../core/store/apps';
import { locale as localeSignal, t } from '../../core/i18n';
import { btnDangerOutline, btnSecondarySm } from '../../shared/components/buttonStyles';
import Icon from '../../shared/components/Icon';
import type { InstalledApp } from '../../core/api/apps';
import AppHost from './AppHost';
import AppStore from './AppStore';

type View = 'launcher' | 'store' | 'run';

/** Two-letter mark for apps without an icon: keeps the grid visually even. */
function tileInitials(name: string): string {
  const cleaned = name.trim();
  if (cleaned.length === 0) return '?';
  return Array.from(cleaned).slice(0, 2).join('').toUpperCase();
}

const AppsPage: Component = () => {
  const [view, setView] = createSignal<View>('launcher');
  const active = createMemo(() => installedApps().find((app) => app.id === activeAppId()) ?? null);
  /** Tile whose uninstall confirmation is showing (inline, never a native dialog). */
  const [confirmRemoveId, setConfirmRemoveId] = createSignal<string | null>(null);
  /**
   * `ui.mode: inline` apps render as a floating card (message-scale surface) instead of
   * taking the run view; the host frame, header and close affordance stay with AIO.
   */
  const [inlineApp, setInlineApp] = createSignal<InstalledApp | null>(null);

  onMount(() => {
    void refreshInstalledApps();
  });

  // Leaving the run view is not the only way an app disappears: it can be uninstalled (or
  // revoked into removal) while open. Without this the page would render neither the launcher
  // nor the run view and go blank.
  createEffect(() => {
    if (view() === 'run' && !active()) setView('launcher');
  });

  const openApp = (app: InstalledApp | undefined) => {
    if (!app) return;
    setActiveAppId(app.id);
    if (app.uiMode === 'inline') {
      setInlineApp(app);
      return;
    }
    setInlineApp(null);
    setView('run');
  };

  return (
    <div class="flex flex-col h-full min-h-0 p-[15px]">
      <Show when={view() !== 'store' && appsError()}>
        {(message) => (
          <div class="mb-2 rounded-lg border border-danger/40 bg-[rgba(var(--overlay-rgb),0.04)] px-3 py-2 text-xs text-danger">
            {`${t('apps.installFailed')}: ${message()}`}
          </div>
        )}
      </Show>

      <div class="flex-grow min-h-0">
        <Show when={view() === 'run' && active()}>
          {(app) => (
            <div class="flex flex-col h-full min-h-0">
              <div class="flex items-center gap-2 px-1 pb-2 shrink-0">
                <button
                  class={btnSecondarySm}
                  onClick={() => {
                    setActiveAppId(null);
                    setView('launcher');
                  }}
                >
                  <Icon name="arrow-left" size={13} />
                  <span class="ml-1">{t('apps.launcher.back')}</span>
                </button>
                <Show when={app().iconUrl}>
                  {(src) => <img src={src()} alt="" class="w-5 h-5 rounded object-contain" />}
                </Show>
                <span class="text-xs text-[rgba(var(--text-base-rgb),0.7)] truncate">
                  {appDisplayName(app(), localeSignal())}
                </span>
                <span
                  class="text-[11px] truncate"
                  style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                >
                  {`${app().uiMode} · ${app().id}`}
                </span>
              </div>
              <AppHost app={app()} />
            </div>
          )}
        </Show>

        <Show when={view() === 'store'}>
          <AppStore
            onClose={() => setView('launcher')}
            onOpenApp={(appId) => {
              setActiveAppId(appId);
              setView('run');
            }}
          />
        </Show>

        <Show when={view() === 'launcher'}>
          <div
            class="h-full overflow-y-auto rounded-2xl p-4"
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
                onClick={() => setView('store')}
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
                    onClick={() => {
                      if (app.enabled) openApp(app);
                    }}
                  >
                    <Show
                      when={app.iconUrl}
                      fallback={
                        <span class="w-14 h-14 rounded-2xl bg-pri-10 text-pri flex items-center justify-center text-base font-semibold">
                          {tileInitials(appDisplayName(app, localeSignal()))}
                        </span>
                      }
                    >
                      {(src) => (
                        <img src={src()} alt="" class="w-14 h-14 rounded-2xl object-contain" />
                      )}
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
        </Show>
      </div>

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
              <button
                class={btnSecondarySm + ' ml-auto'}
                onClick={() => {
                  setInlineApp(null);
                  setActiveAppId(null);
                }}
              >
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
