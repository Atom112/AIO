/**
 * Store: installable micro-apps from two real sources.
 *
 * - `bundled`: examples shipped with AIO (works offline, no signature needed).
 * - `registry`: a signed remote (or local) catalog; install goes through
 *   prepare → consent → commit, so the granted capabilities are exactly what the user saw.
 *
 * The store never fabricates offers: when no registry is configured it says so, and when
 * the registry fails it shows the error instead of a stale list.
 */
import { Component, For, Show, createEffect, createMemo, createSignal, onMount } from 'solid-js';
import { open } from '@tauri-apps/plugin-dialog';
import { appsAudit, type AppAuditEntry } from '../../core/api/apps';
import {
  appsError,
  appsInstalling,
  cancelRegistryInstall,
  catalogApps,
  confirmRegistryInstall,
  installCatalogApp,
  installMicroApp,
  installedApps,
  prepareRegistryInstall,
  preparedApp,
  refreshCatalog,
  refreshInstalledApps,
  refreshRegistry,
  refreshRegistryCatalog,
  registryConfig,
  registryStatus,
  registryCatalog,
  reloadRegistry,
  removeMicroApp,
  saveRegistryConfig,
  setAppEnabled,
} from '../../core/store/apps';
import { locale as localeSignal, t } from '../../core/i18n';
import {
  btnDangerOutline,
  btnPrimaryOutlineSm,
  btnSecondarySm,
} from '../../shared/components/buttonStyles';
import { openSafeUrl } from '../../core/utils/safeUrl';
import Icon from '../../shared/components/Icon';
import AppConsentDialog from './AppConsentDialog';

/** Unified card/detail shape: the two sources differ only in how they install. */
interface StoreEntry {
  key: string;
  id: string;
  version: string;
  name: Record<string, string>;
  description: Record<string, string>;
  author: string | null;
  license: string | null;
  homepage: string | null;
  tags: string[];
  capabilities: string[];
  source: 'bundled' | 'registry';
  installedVersion: string | null;
  canUpdate: boolean;
  revoked: boolean;
  revokeReason: string | null;
  iconUrl: string | null;
  screenshots: string[];
}

/** Localized value with the same fallback chain used for names. */
function localized(map: Record<string, string>, locale: string): string {
  return map[locale] || map['en-US'] || map['zh-CN'] || '';
}

const AppStore: Component<{ onClose: () => void; onOpenApp: (appId: string) => void }> = (
  props,
) => {
  const installed = createMemo(() => new Map(installedApps().map((app) => [app.id, app] as const)));
  /** Entry whose uninstall confirmation is showing (inline, never a native dialog). */
  const [confirmRemoveId, setConfirmRemoveId] = createSignal<string | null>(null);
  /** Entry whose detail page is open. */
  const [detailKey, setDetailKey] = createSignal<string | null>(null);
  /** Registry settings panel visibility. */
  const [configOpen, setConfigOpen] = createSignal(false);
  const [draftUrl, setDraftUrl] = createSignal('');
  const [draftKey, setDraftKey] = createSignal('');

  const entries = createMemo<StoreEntry[]>(() => {
    const bundled: StoreEntry[] = catalogApps().map((entry) => ({
      key: `bundled:${entry.id}`,
      id: entry.id,
      version: entry.version,
      name: entry.name,
      description: entry.description,
      author: entry.author,
      license: entry.license,
      homepage: entry.homepage,
      tags: entry.tags,
      capabilities: entry.capabilities,
      source: 'bundled',
      installedVersion: installed().get(entry.id)?.version ?? null,
      canUpdate: false,
      revoked: false,
      revokeReason: null,
      iconUrl: entry.iconUrl,
      screenshots: entry.screenshots,
    }));
    const remote: StoreEntry[] = registryCatalog().map((entry) => ({
      key: `registry:${entry.id}`,
      id: entry.id,
      version: entry.version,
      name: entry.name,
      description: entry.description,
      author: entry.author,
      license: entry.license,
      // The registry index does not carry a homepage field yet; installed metadata does.
      homepage: installed().get(entry.id)?.homepage ?? null,
      tags: entry.tags,
      capabilities: entry.capabilities,
      source: 'registry',
      installedVersion: entry.installedVersion,
      canUpdate: entry.canUpdate,
      revoked: entry.revoked,
      revokeReason: entry.revokeReason,
      // Remote icons/screenshots would require image traffic to the registry; the store
      // shows them only after install, from the bundle.
      iconUrl: installed().get(entry.id)?.iconUrl ?? null,
      screenshots: installed().get(entry.id)?.screenshots ?? [],
    }));
    // One card per app: a registry entry supersedes the bundled example of the same id,
    // otherwise the store would show two install buttons for the same app.
    const remoteIds = new Set(remote.map((entry) => entry.id));
    return [...remote, ...bundled.filter((entry) => !remoteIds.has(entry.id))];
  });

  const detail = createMemo(() => entries().find((entry) => entry.key === detailKey()) ?? null);
  /** Recent bridge-call audit rows for the open entry (metadata only). */
  const [audit, setAudit] = createSignal<AppAuditEntry[]>([]);

  createEffect(() => {
    const appId = detail()?.id;
    if (!appId || !installed().has(appId)) {
      setAudit([]);
      return;
    }
    void appsAudit(appId, 20)
      .then(setAudit)
      .catch(() => setAudit([]));
  });

  onMount(() => {
    void refreshCatalog();
    void refreshInstalledApps();
    void refreshRegistry().then(() => {
      setDraftUrl(registryConfig().url ?? '');
      setDraftKey(registryConfig().publicKey ?? '');
    });
  });

  const pickBundle = async (): Promise<void> => {
    const picked = await open({ directory: true, multiple: false, title: t('apps.install') });
    if (typeof picked === 'string') await installMicroApp(picked);
  };

  /** Install/update entry point: registry installs go through consent, bundled ones do not. */
  const installEntry = (entry: StoreEntry): void => {
    if (entry.source === 'registry') {
      void prepareRegistryInstall(entry.id);
    } else {
      void installCatalogApp(entry.id);
    }
  };

  /** Install / update / open / uninstall controls shared by the card and the detail page. */
  const entryActions = (entry: StoreEntry) => {
    const installedApp = () => installed().get(entry.id);
    return (
      <Show
        when={installedApp()}
        fallback={
          <button
            class={btnPrimaryOutlineSm}
            disabled={appsInstalling()}
            onClick={(event) => {
              event.stopPropagation();
              installEntry(entry);
            }}
          >
            {t('apps.store.install')}
          </button>
        }
      >
        {(app) => (
          <div class="flex items-center gap-1.5" onClick={(event) => event.stopPropagation()}>
            <Show when={!app().enabled && app().disabledReason}>
              {(reason) => (
                <span class="text-[10px] text-danger truncate max-w-[160px]" title={reason()}>
                  {`${t('apps.disabled')}: ${reason()}`}
                </span>
              )}
            </Show>
            <Show when={!app().enabled}>
              <button class={btnSecondarySm} onClick={() => void setAppEnabled(entry.id, true)}>
                {t('apps.enable')}
              </button>
            </Show>
            <Show when={entry.canUpdate && app().enabled}>
              <button
                class={btnPrimaryOutlineSm}
                disabled={appsInstalling()}
                onClick={() => installEntry(entry)}
              >
                {t('apps.update')}
              </button>
            </Show>
            <Show when={confirmRemoveId() === entry.key}>
              <button
                class={btnDangerOutline}
                onClick={() => {
                  setConfirmRemoveId(null);
                  void removeMicroApp(entry.id);
                }}
              >
                {t('apps.remove')}
              </button>
              <button class={btnSecondarySm} onClick={() => setConfirmRemoveId(null)}>
                {t('common.cancel')}
              </button>
            </Show>
            <Show when={confirmRemoveId() !== entry.key}>
              <button class={btnDangerOutline} onClick={() => setConfirmRemoveId(entry.key)}>
                {t('apps.remove')}
              </button>
              <Show when={app().enabled}>
                <button class={btnSecondarySm} onClick={() => props.onOpenApp(entry.id)}>
                  {t('apps.store.open')}
                </button>
              </Show>
            </Show>
          </div>
        )}
      </Show>
    );
  };

  return (
    <div class="flex flex-col h-full min-h-0">
      <div class="flex items-center gap-2 px-1 pb-3 shrink-0">
        <button
          class={btnSecondarySm}
          onClick={() => (detail() ? setDetailKey(null) : props.onClose())}
        >
          <Icon name="arrow-left" size={13} />
          <span class="ml-1">{detail() ? t('apps.detail.back') : t('apps.launcher.back')}</span>
        </button>
        <span class="text-sm font-medium ml-1" style={{ color: 'rgba(var(--text-base-rgb),0.75)' }}>
          {t('apps.store.title')}
        </span>
        <Show when={!detail()}>
          <div class="ml-auto flex items-center gap-2">
            <button class={btnSecondarySm} onClick={() => setConfigOpen(!configOpen())}>
              <Icon name="gear" size={13} />
              <span class="ml-1">{t('registry.section')}</span>
            </button>
            <button
              class={btnPrimaryOutlineSm}
              disabled={appsInstalling()}
              onClick={() => void pickBundle()}
            >
              <Icon name="folder" size={13} />
              <span class="ml-1">{t('apps.install')}</span>
            </button>
          </div>
        </Show>
      </div>

      <Show when={!detail() && configOpen()}>
        <div class="mb-2 mx-1 rounded-lg border border-[var(--border-dim)] bg-[rgba(var(--overlay-rgb),0.03)] p-3 flex flex-col gap-2">
          <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}>
            {registryStatus().configured
              ? t('registry.updated', {
                  time: registryStatus().updatedAt || '—',
                  apps: String(registryStatus().apps),
                  revoked: String(registryStatus().revoked),
                })
              : t('registry.notConfigured')}
          </div>
          <input
            class="rounded-lg px-2 py-1.5 text-xs outline-none"
            style={{
              background: 'rgba(var(--text-base-rgb),0.04)',
              border: '1px solid var(--border-dim)',
              color: 'rgba(var(--text-base-rgb),0.85)',
            }}
            placeholder={t('registry.url')}
            value={draftUrl()}
            onInput={(event) => setDraftUrl(event.currentTarget.value)}
          />
          <input
            class="rounded-lg px-2 py-1.5 text-xs outline-none"
            style={{
              background: 'rgba(var(--text-base-rgb),0.04)',
              border: '1px solid var(--border-dim)',
              color: 'rgba(var(--text-base-rgb),0.85)',
            }}
            placeholder={t('registry.publicKey')}
            value={draftKey()}
            onInput={(event) => setDraftKey(event.currentTarget.value)}
          />
          <div class="flex items-center gap-2 justify-end">
            <button
              class={btnSecondarySm}
              onClick={() => void saveRegistryConfig(null, null).then(() => setConfigOpen(false))}
            >
              {t('registry.clear')}
            </button>
            <button
              class={btnSecondarySm}
              onClick={() => void reloadRegistry()}
              disabled={!registryStatus().configured}
            >
              {t('registry.refresh')}
            </button>
            <button
              class={btnPrimaryOutlineSm}
              onClick={() =>
                void saveRegistryConfig(draftUrl().trim() || null, draftKey().trim() || null).then(
                  () => void refreshRegistryCatalog(),
                )
              }
            >
              {t('registry.save')}
            </button>
          </div>
          <Show when={registryStatus().error}>
            {(error) => (
              <div class="text-[11px] text-danger">{`${t('registry.error')}: ${error()}`}</div>
            )}
          </Show>
        </div>
      </Show>

      <Show when={appsError()}>
        {(message) => (
          <div class="mb-2 mx-1 rounded-lg border border-danger/40 bg-[rgba(var(--overlay-rgb),0.04)] px-3 py-2 text-xs text-danger">
            {`${t('apps.installFailed')}: ${message()}`}
          </div>
        )}
      </Show>

      <div class="flex-grow min-h-0 overflow-y-auto px-1">
        <Show when={detail()}>
          {(entry) => (
            <div class="flex flex-col gap-4 pb-4 max-w-[820px]">
              <div class="flex items-start gap-3">
                <Show
                  when={entry().iconUrl}
                  fallback={
                    <span class="w-16 h-16 rounded-2xl bg-pri-10 text-pri flex items-center justify-center shrink-0">
                      <Icon name="layers" size={26} />
                    </span>
                  }
                >
                  {(src) => (
                    <img src={src()} alt="" class="w-16 h-16 rounded-2xl object-contain shrink-0" />
                  )}
                </Show>
                <div class="min-w-0 flex-1">
                  <div class="text-base font-semibold text-[rgba(var(--text-base-rgb),0.85)] truncate">
                    {localized(entry().name, localeSignal()) || entry().id}
                  </div>
                  <div
                    class="text-[11px] mt-0.5"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {`${entry().id} · ${t('apps.version', { version: entry().version })} · ${entry().source}`}
                  </div>
                  <div class="flex flex-wrap items-center gap-x-3 gap-y-1 mt-1.5 text-[11px] text-[rgba(var(--text-base-rgb),0.65)]">
                    <Show when={entry().author}>
                      {(author) => <span>{`${t('apps.detail.author')}: ${author()}`}</span>}
                    </Show>
                    <Show when={entry().license}>
                      {(license) => <span>{`${t('apps.detail.license')}: ${license()}`}</span>}
                    </Show>
                    <Show when={entry().revoked}>
                      <span class="text-danger">
                        {`${t('apps.disabled')}${entry().revokeReason ? `: ${entry().revokeReason}` : ''}`}
                      </span>
                    </Show>
                  </div>
                </div>
                <div class="shrink-0">{entryActions(entry())}</div>
              </div>

              <div>
                <div class="text-[11px] mb-1" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
                  {t('apps.detail.about')}
                </div>
                <Show
                  when={localized(entry().description, localeSignal())}
                  fallback={
                    <div class="text-xs" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
                      {t('apps.detail.noDescription')}
                    </div>
                  }
                >
                  {(text) => (
                    <div class="text-xs text-[rgba(var(--text-base-rgb),0.7)] whitespace-pre-wrap leading-relaxed">
                      {text()}
                    </div>
                  )}
                </Show>
              </div>

              <Show when={entry().tags.length > 0}>
                <div>
                  <div
                    class="text-[11px] mb-1"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {t('apps.detail.tags')}
                  </div>
                  <div class="flex flex-wrap gap-1">
                    <For each={entry().tags}>
                      {(tag) => (
                        <span class="text-[10px] rounded px-1.5 py-0.5 bg-[rgba(var(--overlay-rgb),0.06)] text-[rgba(var(--text-base-rgb),0.6)]">
                          {tag}
                        </span>
                      )}
                    </For>
                  </div>
                </div>
              </Show>

              <Show when={entry().screenshots.length > 0}>
                <div>
                  <div
                    class="text-[11px] mb-1"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {t('apps.detail.screenshots')}
                  </div>
                  <div
                    class="grid gap-2"
                    style={{ 'grid-template-columns': 'repeat(auto-fill, minmax(220px, 1fr))' }}
                  >
                    <For each={entry().screenshots}>
                      {(shot) => (
                        <img
                          src={shot}
                          alt=""
                          class="w-full rounded-lg border border-[var(--border-dim)] object-cover bg-[rgba(var(--overlay-rgb),0.06)]"
                        />
                      )}
                    </For>
                  </div>
                </div>
              </Show>

              <div>
                <div class="text-[11px] mb-1" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
                  {t('apps.detail.capabilities')}
                </div>
                <div class="flex flex-wrap gap-1">
                  <For each={entry().capabilities}>
                    {(capability) => (
                      <span class="text-[10px] rounded px-1.5 py-0.5 bg-[rgba(var(--overlay-rgb),0.06)] text-[rgba(var(--text-base-rgb),0.6)]">
                        {capability}
                      </span>
                    )}
                  </For>
                </div>
              </div>

              <Show when={audit().length > 0}>
                <div>
                  <div
                    class="text-[11px] mb-1"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {t('apps.audit.title')}
                  </div>
                  <div class="flex flex-col gap-0.5 max-h-[160px] overflow-y-auto">
                    <For each={audit()}>
                      {(row) => (
                        <div class="flex items-center gap-2 text-[10px] font-mono text-[rgba(var(--text-base-rgb),0.6)]">
                          <span class={row.ok ? 'text-success' : 'text-danger'}>
                            {row.ok ? 'ok' : 'fail'}
                          </span>
                          <span class="truncate">{row.method}</span>
                          <span class="ml-auto shrink-0">
                            {new Date(row.at * 1000).toLocaleTimeString()}
                          </span>
                        </div>
                      )}
                    </For>
                  </div>
                </div>
              </Show>

              <Show when={entry().homepage}>
                {(homepage) => (
                  <button
                    class="self-start text-[11px] text-pri hover:underline bg-transparent border-none cursor-pointer p-0"
                    onClick={() => void openSafeUrl(homepage())}
                  >
                    {t('apps.detail.homepage')}
                  </button>
                )}
              </Show>
            </div>
          )}
        </Show>

        <Show when={!detail()}>
          <div class="text-[11px] mb-3" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
            {registryStatus().configured
              ? t('registry.updated', {
                  time: registryStatus().updatedAt || '—',
                  apps: String(registryStatus().apps),
                  revoked: String(registryStatus().revoked),
                })
              : t('apps.store.localOnly')}
          </div>
          <Show
            when={entries().length > 0}
            fallback={
              <div class="text-xs px-1" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
                {t('apps.store.empty')}
              </div>
            }
          >
            <div
              class="grid gap-3"
              style={{ 'grid-template-columns': 'repeat(auto-fill, minmax(240px, 1fr))' }}
            >
              <For each={entries()}>
                {(entry) => (
                  <div
                    class="flex flex-col gap-2 rounded-xl border border-[var(--border-dim)] bg-[rgba(var(--overlay-rgb),0.03)] p-3 cursor-pointer transition-all duration-200 hover:bg-[var(--hover-bg)]"
                    classList={{ 'border-danger/40': entry.revoked }}
                    onClick={() => setDetailKey(entry.key)}
                  >
                    <div class="flex items-center gap-2 min-w-0">
                      <Show
                        when={entry.iconUrl}
                        fallback={
                          <span class="w-9 h-9 rounded-lg bg-pri-10 text-pri flex items-center justify-center shrink-0">
                            <Icon name="layers" size={16} />
                          </span>
                        }
                      >
                        {(src) => (
                          <img
                            src={src()}
                            alt=""
                            class="w-9 h-9 rounded-lg object-contain shrink-0"
                          />
                        )}
                      </Show>
                      <div class="min-w-0 flex-1">
                        <div class="text-[0.9rem] text-[rgba(var(--text-base-rgb),0.8)] truncate">
                          {localized(entry.name, localeSignal()) || entry.id}
                        </div>
                        <div
                          class="text-[11px] truncate"
                          style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                        >
                          {`${t('apps.version', { version: entry.version })} · ${entry.source}`}
                        </div>
                      </div>
                      <Show when={entry.revoked}>
                        <span class="text-[10px] rounded px-1 py-px bg-[rgba(var(--overlay-rgb),0.06)] text-danger shrink-0">
                          {t('apps.disabled')}
                        </span>
                      </Show>
                    </div>
                    <Show when={localized(entry.description, localeSignal())}>
                      {(text) => (
                        <div class="text-[11px] text-[rgba(var(--text-base-rgb),0.65)] line-clamp-2">
                          {text()}
                        </div>
                      )}
                    </Show>
                    <div class="flex flex-wrap gap-1">
                      <For each={entry.capabilities}>
                        {(capability) => (
                          <span class="text-[10px] rounded px-1 py-px bg-[rgba(var(--overlay-rgb),0.06)] text-[rgba(var(--text-base-rgb),0.65)]">
                            {capability}
                          </span>
                        )}
                      </For>
                    </div>
                    <div class="flex justify-end">{entryActions(entry)}</div>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </Show>
      </div>

      <Show when={preparedApp()}>
        {(prepared) => (
          <AppConsentDialog
            prepared={prepared()}
            busy={appsInstalling()}
            onCancel={() => cancelRegistryInstall()}
            onConfirm={(capabilities) => void confirmRegistryInstall(capabilities)}
          />
        )}
      </Show>
    </div>
  );
};

export default AppStore;
