// Micro-app transport (Tauri command wrappers).
//
// Micro-apps are independent little products: they use the host's models and their own
// data, never AIO's conversations/projects/memory. Components must call these wrappers —
// never `invoke` directly — so the command surface stays in one place.
import { invoke } from '@tauri-apps/api/core';

/** One installed micro-app as the host reports it. */
export interface InstalledApp {
  id: string;
  version: string;
  /** Localized names, keyed by locale (`zh-CN`, `en-US`, …). */
  name: Record<string, string>;
  capabilities: string[];
  uiMode: 'panel' | 'canvas' | 'inline';
  enabled: boolean;
  /** Registry revocation note, when the app was disabled for a security reason. */
  disabledReason: string | null;
  source: string;
  digest: string;
  installedAt: number;
  /** Platform-correct URL to load into the sandboxed iframe. */
  url: string;
  /** Tile icon URL from the bundle, when the manifest declares one. */
  iconUrl: string | null;
  /** Localized store description (may be empty). */
  description: Record<string, string>;
  author: string | null;
  homepage: string | null;
  license: string | null;
  tags: string[];
  /** Detail-page screenshots, served from the bundle. */
  screenshots: string[];
}

/** One entry of the bundled catalog (offline store content until the registry lands). */
export interface CatalogApp {
  id: string;
  name: Record<string, string>;
  version: string;
  capabilities: string[];
  uiMode: 'panel' | 'canvas' | 'inline';
  iconUrl: string | null;
  installed: boolean;
  /** Localized store description (may be empty). */
  description: Record<string, string>;
  author: string | null;
  homepage: string | null;
  license: string | null;
  tags: string[];
  /** Detail-page screenshots, served from the read-only catalog namespace. */
  screenshots: string[];
}

/** Host-selected model connection for `ai/chat`; never exposed to the sandbox. */
export interface BridgeModel {
  apiUrl: string;
  apiKey: string;
  modelId: string;
}

/** Structured bridge error (JSON-RPC-ish code + message). */
export interface BridgeError {
  code: string;
  message: string;
}

/** Reply envelope from `apps_bridge_call`. */
export interface BridgeResponse {
  ok: boolean;
  result?: unknown;
  error?: BridgeError;
}

/** Installed micro-apps, newest first. */
export const appsList = () => invoke<InstalledApp[]>('apps_list');

/** Installs (or reinstalls) a micro-app from a local bundle folder. */
export const appsInstallLocal = (path: string) =>
  invoke<InstalledApp>('apps_install_local', { path });

/** Bundled catalog entries the store can install (its offline content for now). */
export const appsCatalog = () => invoke<CatalogApp[]>('apps_catalog');

/** Installs one bundled catalog entry by id. */
export const appsInstallCatalog = (catalogId: string) =>
  invoke<InstalledApp>('apps_install_catalog', { catalogId });

/** Uninstalls a micro-app and deletes its data. */
export const appsRemove = (appId: string) => invoke<void>('apps_remove', { appId });

/**
 * Forwards one sandboxed bridge call.
 *
 * `appId` comes from the host's own routing (the open app), never from the miniapp payload;
 * `model` is the desktop's selected connection and stays out of the sandbox.
 */
export const appsBridgeCall = (
  appId: string,
  method: string,
  params: Record<string, unknown>,
  model?: BridgeModel,
) =>
  invoke<BridgeResponse>('apps_bridge_call', {
    appId,
    method,
    params,
    ...(model ? { model } : {}),
  });

// ----- Registry (M1) -----

/** Persisted registry configuration. */
export interface RegistryConfig {
  url: string | null;
  /** base64 ed25519 public key; required for remote registries. */
  publicKey: string | null;
}

/** Cached registry state for the store header. */
export interface RegistryStatus {
  configured: boolean;
  url: string | null;
  signed: boolean;
  updatedAt: string | null;
  apps: number;
  revoked: number;
  error: string | null;
}

/** One registry catalog entry merged with its installed state. */
export interface RegistryCatalogApp {
  id: string;
  version: string;
  name: Record<string, string>;
  description: Record<string, string>;
  author: string | null;
  license: string | null;
  tags: string[];
  capabilities: string[];
  uiMode: 'panel' | 'canvas' | 'inline';
  installedVersion: string | null;
  canUpdate: boolean;
  revoked: boolean;
  revokeReason: string | null;
  size: number | null;
}

/** A downloaded, verified bundle waiting for the user's consent. */
export interface PreparedApp {
  id: string;
  version: string;
  name: Record<string, string>;
  description: Record<string, string>;
  author: string | null;
  license: string | null;
  tags: string[];
  /** Everything the app declares. */
  capabilities: string[];
  /** Declared capabilities not granted yet (highlighted in the dialog). */
  newCapabilities: string[];
  digest: string;
  artifactSize: number;
  installedVersion: string | null;
}

/** Reads the registry configuration. */
export const appsRegistryConfig = () => invoke<RegistryConfig>('apps_registry_config');

/**
 * Saves the registry configuration. A remote URL requires `publicKey`: an unsigned remote
 * catalog would be arbitrary code delivery, so the backend refuses it.
 */
export const appsRegistrySetConfig = (url: string | null, publicKey: string | null) =>
  invoke<void>('apps_registry_set_config', { url, publicKey });

/** Cached registry status (counts, updatedAt, last error). */
export const appsRegistryStatus = () => invoke<RegistryStatus>('apps_registry_status');

/** Fetches + verifies the registry and applies revocations. */
export const appsRegistryRefresh = () => invoke<RegistryStatus>('apps_registry_refresh');

/** Registry catalog merged with installed versions and revocations. */
export const appsRegistryCatalog = () => invoke<RegistryCatalogApp[]>('apps_registry_catalog');

/** Downloads + verifies + stages one entry; the caller must then ask for consent. */
export const appsRegistryPrepare = (appId: string) =>
  invoke<PreparedApp>('apps_registry_prepare', { appId });

/** Installs the staged entry with exactly the granted capabilities. */
export const appsRegistryCommit = (appId: string, version: string, capabilities: string[]) =>
  invoke<InstalledApp>('apps_registry_commit', { appId, version, capabilities });

/** Enables or disables an installed app (manual override of a revocation). */
export const appsSetEnabled = (appId: string, enabled: boolean) =>
  invoke<InstalledApp>('apps_set_enabled', { appId, enabled });

/** One app-owned file as reported by the store. */
export interface AppFileEntry {
  name: string;
  size: number;
  modifiedAt: number;
}

/**
 * Copies a user-selected file into the app's storage (`import.file`).
 *
 * Called by the AppHost after the native open dialog; the app receives the entry, never the
 * path. The command checks the app is enabled and holds the grant.
 */
export const appsImportFile = (appId: string, sourcePath: string, name?: string) =>
  invoke<AppFileEntry>('apps_import_file', { appId, sourcePath, ...(name ? { name } : {}) });

/** Writes an app-owned file to a user-chosen path (`export.file`). Returns bytes written. */
export const appsExportFile = (appId: string, name: string, targetPath: string) =>
  invoke<number>('apps_export_file', { appId, name, targetPath });

/** One audit row: which capability an app used, when, and whether it succeeded. */
export interface AppAuditEntry {
  appId: string;
  capability: string;
  method: string;
  ok: boolean;
  at: number;
}

/** Recent bridge-call audit rows (metadata only, newest first). */
export const appsAudit = (appId?: string, limit = 50) =>
  invoke<AppAuditEntry[]>('apps_audit', { ...(appId ? { appId } : {}), limit });
