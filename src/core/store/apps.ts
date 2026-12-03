// Micro-app state: installed apps and the currently hosted app.
//
// Deliberately thin: install/uninstall go through the Rust layer (validation, copying,
// data purge), and the hosted app's runtime lives in `features/apps/AppHost`. Nothing
// here touches conversations or projects — micro-apps share the host's capabilities, not
// its data.
import { createSignal } from 'solid-js';
import {
  appsCatalog,
  appsInstallCatalog,
  appsInstallLocal,
  appsList,
  appsRegistryCatalog,
  appsRegistryCommit,
  appsRegistryConfig,
  appsRegistryPrepare,
  appsRegistryRefresh,
  appsRegistrySetConfig,
  appsRegistryStatus,
  appsRemove,
  appsSetEnabled,
  type CatalogApp,
  type InstalledApp,
  type PreparedApp,
  type RegistryCatalogApp,
  type RegistryConfig,
  type RegistryStatus,
} from '../api/apps';

/** Installed micro-apps (newest first). */
export const [installedApps, setInstalledApps] = createSignal<InstalledApp[]>([]);
/** The app currently shown in the host, or `null`. */
export const [activeAppId, setActiveAppId] = createSignal<string | null>(null);
/** Bundled catalog entries (store content shipped with the app). */
export const [catalogApps, setCatalogApps] = createSignal<CatalogApp[]>([]);
/** Registry configuration (URL + public key). */
export const [registryConfig, setRegistryConfig] = createSignal<RegistryConfig>({
  url: null,
  publicKey: null,
});
/** Cached registry status (counts, updatedAt, last error). */
export const [registryStatus, setRegistryStatus] = createSignal<RegistryStatus>({
  configured: false,
  url: null,
  signed: false,
  updatedAt: null,
  apps: 0,
  revoked: 0,
  error: null,
});
/** Registry catalog merged with installed state. */
export const [registryCatalog, setRegistryCatalog] = createSignal<RegistryCatalogApp[]>([]);
/**
 * A downloaded, verified bundle awaiting consent. Non-null opens the consent dialog; it is
 * the only path that reaches `apps_registry_commit`.
 */
export const [preparedApp, setPreparedApp] = createSignal<PreparedApp | null>(null);
/** Last install/remove failure, shown inline in the apps page. */
export const [appsError, setAppsError] = createSignal<string | null>(null);
/** True while a bundle is being installed (copy + validation). */
export const [appsInstalling, setAppsInstalling] = createSignal(false);

/** Localized name with a stable fallback chain. */
export function appDisplayName(app: InstalledApp, locale: string): string {
  return app.name[locale] || app.name['en-US'] || app.name['zh-CN'] || app.id;
}

/** Reloads the installed list; keeps the active app if it is still installed. */
export async function refreshInstalledApps(): Promise<void> {
  try {
    const list = await appsList();
    setInstalledApps(list);
    const active = activeAppId();
    if (active && !list.some((app) => app.id === active)) setActiveAppId(null);
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  }
}

/** Reloads the bundled catalog (call when the store opens). */
export async function refreshCatalog(): Promise<void> {
  try {
    setCatalogApps(await appsCatalog());
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  }
}

/** Installs one catalog entry and selects it. */
export async function installCatalogApp(catalogId: string): Promise<void> {
  setAppsInstalling(true);
  setAppsError(null);
  try {
    const app = await appsInstallCatalog(catalogId);
    await refreshInstalledApps();
    await refreshCatalog();
    setActiveAppId(app.id);
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  } finally {
    setAppsInstalling(false);
  }
}

/** Installs from a bundle folder and selects it. */
export async function installMicroApp(path: string): Promise<InstalledApp | null> {
  setAppsInstalling(true);
  setAppsError(null);
  try {
    const app = await appsInstallLocal(path);
    await refreshInstalledApps();
    setActiveAppId(app.id);
    return app;
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
    return null;
  } finally {
    setAppsInstalling(false);
  }
}

/** Uninstalls and clears the selection. */
export async function removeMicroApp(appId: string): Promise<void> {
  setAppsError(null);
  try {
    await appsRemove(appId);
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  } finally {
    if (activeAppId() === appId) setActiveAppId(null);
    await refreshInstalledApps();
    // Keep the store's installed badges in sync (it renders "open" vs "install").
    await refreshCatalog();
  }
}

/** Loads registry configuration + status (call when the store opens). */
export async function refreshRegistry(): Promise<void> {
  try {
    const [config, status] = await Promise.all([appsRegistryConfig(), appsRegistryStatus()]);
    setRegistryConfig(config);
    setRegistryStatus(status);
    if (status.configured) await refreshRegistryCatalog();
    else setRegistryCatalog([]);
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  }
}

/** Re-reads the registry catalog (installed versions, updates, revocations). */
export async function refreshRegistryCatalog(): Promise<void> {
  try {
    setRegistryCatalog(await appsRegistryCatalog());
  } catch (error) {
    setRegistryCatalog([]);
    setAppsError(typeof error === 'string' ? error : String(error));
  }
}

/**
 * Saves the registry location/key and refreshes. A remote URL without a key is rejected by
 * the backend, which is why the error is surfaced instead of swallowed.
 */
export async function saveRegistryConfig(
  url: string | null,
  publicKey: string | null,
): Promise<boolean> {
  setAppsError(null);
  try {
    await appsRegistrySetConfig(url, publicKey);
    const status = await appsRegistryRefresh();
    setRegistryStatus(status);
    setRegistryConfig(await appsRegistryConfig());
    await refreshRegistryCatalog();
    return true;
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
    // The config was persisted before the fetch: reflect it, and surface the cached
    // registry error (e.g. "signature does not match") instead of the previous status.
    const previousConfig = registryConfig();
    const previousStatus = registryStatus();
    setRegistryConfig(await appsRegistryConfig().catch(() => previousConfig));
    setRegistryStatus(await appsRegistryStatus().catch(() => previousStatus));
    return false;
  }
}

/** Refreshes the remote index (fetch + verify + revocations). */
export async function reloadRegistry(): Promise<void> {
  setAppsError(null);
  try {
    setRegistryStatus(await appsRegistryRefresh());
    await refreshRegistryCatalog();
    await refreshInstalledApps();
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
    // Snapshot before awaiting: reading a signal inside an async callback is untracked.
    const previous = registryStatus();
    setRegistryStatus(await appsRegistryStatus().catch(() => previous));
  }
}

/** Downloads and stages one entry; opens the consent dialog on success. */
export async function prepareRegistryInstall(appId: string): Promise<void> {
  setAppsInstalling(true);
  setAppsError(null);
  try {
    setPreparedApp(await appsRegistryPrepare(appId));
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  } finally {
    setAppsInstalling(false);
  }
}

/** Installs the staged bundle with the approved capabilities. */
export async function confirmRegistryInstall(capabilities: string[]): Promise<void> {
  const prepared = preparedApp();
  if (!prepared) return;
  setAppsInstalling(true);
  setAppsError(null);
  try {
    const app = await appsRegistryCommit(prepared.id, prepared.version, capabilities);
    setPreparedApp(null);
    await refreshInstalledApps();
    await refreshRegistryCatalog();
    setActiveAppId(app.id);
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  } finally {
    setAppsInstalling(false);
  }
}

/** Dismisses the consent dialog (the staged bundle is discarded on the next prepare). */
export function cancelRegistryInstall(): void {
  setPreparedApp(null);
}

/** Enables/disables an installed app (manual override of a revocation). */
export async function setAppEnabled(appId: string, enabled: boolean): Promise<void> {
  try {
    await appsSetEnabled(appId, enabled);
    await refreshInstalledApps();
    await refreshRegistryCatalog();
  } catch (error) {
    setAppsError(typeof error === 'string' ? error : String(error));
  }
}
