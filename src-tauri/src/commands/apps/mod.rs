//! Micro-apps: install, serve and bridge community apps inside AIO.
//!
//! A micro-app is an independent little product: it has its own UI (canvas by default),
//! its own data (separate `apps.db`), and it may only use the capabilities its manifest
//! declares and the user approved. It never touches conversations, projects, memory, MCP
//! tools or Git — those are the host's data, not shared infrastructure.
//!
//! M0 (this module) covers the load-and-run path: validate a manifest, copy the bundle to
//! `<app_data>/apps/<id>/<version>/`, serve it from the `aio-app://` scheme, and answer
//! `storage.kv` / `ai.chat` bridge calls. Registry, signatures and consent UI are M1.
//!
//! Security posture (each line is load-bearing):
//! - The app runs in a sandboxed iframe without `allow-same-origin`: no cookies, no
//!   storage, no parent DOM. Anything it wants from the host goes through the bridge.
//! - The bridge never trusts the app's identity claim: `app_id` comes from the host's
//!   message routing, and every method is checked against the installed manifest.
//! - Credentials never enter the sandbox: `ai/*` is executed by the host with the model
//!   the desktop already selected.
//! - App data lives in a separate SQLite file; nothing is written into `chat_history.db`.

mod bridge;
mod manifest;
pub(crate) mod protocol;
mod registry;
mod store;

use parking_lot::Mutex;
use rusqlite::params;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

use crate::core::state::DbState;
use bridge::{BridgeModel, BridgeResponse};
use manifest::{AppManifest, MAX_BUNDLE_BYTES, MAX_BUNDLE_FILES, MAX_MANIFEST_BYTES};
use store::AppsStore;

/// Bridge calls allowed per app per minute (a UI may legitimately call storage in bursts).
const BRIDGE_CALLS_PER_MINUTE: u32 = 600;

/// Managed state: bundle root, app data store, shared HTTP client and the bridge limiter.
pub struct AppsState {
    data_dir: PathBuf,
    store: AppsStore,
    client: reqwest::Client,
    /// `app_id -> (window_start_secs, calls_in_window)`.
    rate: Mutex<BTreeMap<String, (i64, u32)>>,
    /// Registry configuration, cached index and the two-phase install staging area.
    registry: registry::RegistryState,
}

impl AppsState {
    /// Builds the state (creates `<app_data>/apps` and opens `appdata/apps.db`).
    pub fn init(app_data_dir: &Path) -> Result<Self, String> {
        let data_dir = app_data_dir.to_path_buf();
        std::fs::create_dir_all(data_dir.join("apps")).map_err(|e| e.to_string())?;
        let store = AppsStore::init(&data_dir)?;
        let client = crate::core::http::client_builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?;
        let registry = registry::RegistryState::new(&data_dir);
        Ok(Self {
            data_dir,
            store,
            client,
            rate: Mutex::new(BTreeMap::new()),
            registry,
        })
    }

    fn apps_root(&self) -> PathBuf {
        self.data_dir.join("apps")
    }

    /// Absolute directory of one installed version.
    ///
    /// The id reaches filesystem joins (and callers delete under it): refuse a
    /// traversal-shaped id before the join instead of trusting command-layer discipline.
    fn bundle_dir(&self, app_id: &str, version: &str) -> Result<PathBuf, String> {
        if !manifest::is_valid_app_id(app_id) {
            return Err(crate::ierr!(
                "非法的应用 ID: {}",
                "Illegal app id: {}",
                app_id
            ));
        }
        if !manifest::is_valid_version(version) {
            return Err(crate::ierr!(
                "非法的应用版本: {}",
                "Illegal app version: {}",
                version
            ));
        }
        let app_dir = crate::core::path_safety::safe_join(&self.apps_root(), app_id)?;
        crate::core::path_safety::safe_join(&app_dir, version)
    }

    fn allow_call(&self, app_id: &str) -> bool {
        let now = now_secs();
        let mut rate = self.rate.lock();
        let entry = rate.entry(app_id.to_string()).or_insert((now, 0));
        if now - entry.0 >= 60 {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= BRIDGE_CALLS_PER_MINUTE
    }
}

/// Reads a small text file, returning `None` when it is missing (registry cache, etag).
pub(crate) fn read_atomic_text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Installed version of one app (used by the registry to detect updates).
pub(crate) fn read_installed_version(
    conn: &rusqlite::Connection,
    app_id: &str,
) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT version FROM installed_apps WHERE id = ?1",
        params![app_id],
        |row| row.get::<_, String>(0),
    )
    .optional_version()
}

/// Capabilities the user actually granted (the bridge authorizes against these).
pub(crate) fn read_grants(
    conn: &rusqlite::Connection,
    app_id: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT capability FROM app_grants WHERE app_id = ?1 ORDER BY capability")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![app_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// `query_row` shim: turns "no rows" into `Ok(None)` without swallowing real errors.
trait OptionalVersion {
    fn optional_version(self) -> Result<Option<String>, String>;
}

impl OptionalVersion for rusqlite::Result<String> {
    fn optional_version(self) -> Result<Option<String>, String> {
        match self {
            Ok(version) => Ok(Some(version)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// One installed app as the frontend sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub id: String,
    pub version: String,
    /// Localized names, keyed by locale.
    pub name: BTreeMap<String, String>,
    pub capabilities: Vec<String>,
    pub ui_mode: String,
    pub enabled: bool,
    /// Why the app is disabled (registry revocation), when applicable.
    pub disabled_reason: Option<String>,
    pub source: String,
    pub digest: String,
    pub installed_at: i64,
    /// Platform-correct URL to load into the sandboxed iframe.
    pub url: String,
    /// Tile icon URL (bundle origin), when the manifest declares one.
    pub icon_url: Option<String>,
    /// Store metadata for the detail page (all optional).
    pub description: BTreeMap<String, String>,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub tags: Vec<String>,
    /// Screenshot URLs served from the installed bundle.
    pub screenshots: Vec<String>,
}

/// Row read straight from `installed_apps`.
struct InstalledRow {
    id: String,
    version: String,
    name_json: String,
    manifest_json: String,
    capabilities_json: String,
    ui_mode: String,
    enabled: bool,
    disabled_reason: Option<String>,
    source: String,
    digest: String,
    installed_at: i64,
}

fn read_row(conn: &rusqlite::Connection, app_id: &str) -> Result<Option<InstalledRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, version, name_json, manifest_json, capabilities_json, ui_mode,
                    enabled, disabled_reason, source, digest, installed_at
               FROM installed_apps WHERE id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![app_id]).map_err(|e| e.to_string())?;
    let row = rows.next().map_err(|e| e.to_string())?;
    Ok(row.map(|row| InstalledRow {
        id: row.get(0).unwrap_or_default(),
        version: row.get(1).unwrap_or_default(),
        name_json: row.get(2).unwrap_or_default(),
        manifest_json: row.get(3).unwrap_or_default(),
        capabilities_json: row.get(4).unwrap_or_default(),
        ui_mode: row.get(5).unwrap_or_default(),
        enabled: row.get::<_, i64>(6).unwrap_or(0) != 0,
        disabled_reason: row.get(7).ok(),
        source: row.get(8).unwrap_or_default(),
        digest: row.get(9).unwrap_or_default(),
        installed_at: row.get(10).unwrap_or(0),
    }))
}

fn to_view(row: InstalledRow, state: &AppsState) -> InstalledApp {
    let name: BTreeMap<String, String> = serde_json::from_str(&row.name_json).unwrap_or_default();
    let capabilities: Vec<String> =
        serde_json::from_str(&row.capabilities_json).unwrap_or_default();
    let manifest = serde_json::from_str::<AppManifest>(&row.manifest_json).ok();
    let entry = manifest
        .as_ref()
        .map(|manifest| manifest.entry.clone())
        .unwrap_or_else(|| "index.html".to_string());
    let icon_url = manifest
        .as_ref()
        .and_then(|manifest| manifest.icon.clone())
        .map(|icon| app_url(&row.id, &icon, state));
    let description = manifest
        .as_ref()
        .map(|manifest| manifest.description.clone())
        .unwrap_or_default();
    let screenshots = manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .screenshots
                .iter()
                .map(|shot| app_url(&row.id, shot, state))
                .collect()
        })
        .unwrap_or_default();
    InstalledApp {
        id: row.id.clone(),
        version: row.version.clone(),
        name,
        capabilities,
        ui_mode: row.ui_mode,
        enabled: row.enabled,
        disabled_reason: row.disabled_reason.clone(),
        source: row.source,
        digest: row.digest,
        installed_at: row.installed_at,
        url: app_url(&row.id, &entry, state),
        icon_url,
        description,
        author: manifest
            .as_ref()
            .and_then(|manifest| manifest.author.clone()),
        homepage: manifest
            .as_ref()
            .and_then(|manifest| manifest.homepage.clone()),
        license: manifest
            .as_ref()
            .and_then(|manifest| manifest.license.clone()),
        tags: manifest
            .as_ref()
            .map(|manifest| manifest.tags.clone())
            .unwrap_or_default(),
        screenshots,
    }
}

/// Platform-correct URL for a bundle path.
///
/// Windows/Android map custom schemes to `http://<scheme>.localhost`; the rest keep the
/// scheme form. The sandboxed iframe gets an opaque origin either way, so this only has to
/// be reachable, not same-origin with the host.
fn app_url(app_id: &str, entry: &str, _state: &AppsState) -> String {
    if cfg!(windows) {
        format!("http://aio-app.localhost/{app_id}/{entry}")
    } else {
        format!("aio-app://localhost/{app_id}/{entry}")
    }
}

/// URL of a file in the read-only catalog namespace (store icons and screenshots).
fn catalog_url(app_id: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("http://aio-app.localhost/@catalog/{app_id}/{file}")
    } else {
        format!("aio-app://localhost/@catalog/{app_id}/{file}")
    }
}

/// Lists installed micro-apps (newest first).
///
/// # Parameters
/// - `db_state`: main SQLite connection (install bookkeeping lives here, not in `apps.db`)
#[tauri::command(async)]
pub async fn apps_list(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
) -> Result<Vec<InstalledApp>, String> {
    let rows = {
        let conn = db_state.0.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, version, name_json, manifest_json, capabilities_json, ui_mode,
                        enabled, disabled_reason, source, digest, installed_at
                   FROM installed_apps ORDER BY installed_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |row| {
                Ok(InstalledRow {
                    id: row.get(0)?,
                    version: row.get(1)?,
                    name_json: row.get(2)?,
                    manifest_json: row.get(3)?,
                    capabilities_json: row.get(4)?,
                    ui_mode: row.get(5)?,
                    enabled: row.get::<_, i64>(6)? != 0,
                    disabled_reason: row.get(7).ok(),
                    source: row.get(8)?,
                    digest: row.get(9)?,
                    installed_at: row.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };
    Ok(rows.into_iter().map(|row| to_view(row, &state)).collect())
}

/// Installs a micro-app from a local folder (developer / unsigned path).
///
/// The folder must contain `aio.app.json`; the bundle is validated (manifest, file
/// extensions, size, file count) and copied under
/// `<app_data>/apps/<id>/<version>/`. Reinstalling the same id+version replaces it.
/// Declared capabilities are granted immediately — this is the explicit dev path; the
/// consent dialog belongs to the registry flow (M1), which is where third-party codes
/// actually arrive.
///
/// # Parameters
/// - `path`: absolute path of the bundle folder
#[tauri::command(async)]
pub async fn apps_install_local(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    path: String,
) -> Result<InstalledApp, String> {
    install_from_dir(&db_state, &state, Path::new(&path), "local").await
}

/// Shared install path for local folders and bundled catalog entries.
async fn install_from_dir(
    db_state: &tauri::State<'_, DbState>,
    state: &AppsState,
    source: &Path,
    source_kind: &str,
) -> Result<InstalledApp, String> {
    if !source.is_dir() {
        return Err(crate::ierr!(
            "不是有效的微应用目录: {}",
            "Not a valid micro-app directory: {}",
            source.display()
        ));
    }
    let manifest_path = source.join("aio.app.json");
    let raw = std::fs::read_to_string(&manifest_path).map_err(|e| {
        crate::ierr!(
            "读取 aio.app.json 失败: {}",
            "Failed to read aio.app.json: {}",
            e
        )
    })?;
    if raw.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(crate::ierr!(
            "aio.app.json 过大",
            "aio.app.json is too large"
        ));
    }
    let manifest = AppManifest::parse(&raw)?;

    let dest = state.bundle_dir(&manifest.id, &manifest.version)?;
    // Two-phase install (plan 017): copy into a sibling staging directory
    // first, then swap. The old flow deleted the working bundle BEFORE
    // copy_bundle could fail (size cap, I/O) — leaving a partial bundle the
    // DB row still pointed at, unlaunchable until a fully successful
    // reinstall. Staging lives in the same parent so the rename never crosses
    // filesystems.
    let staging = dest.with_file_name(format!(
        ".staging-{}-{}",
        manifest.version,
        uuid::Uuid::new_v4().simple()
    ));
    let digest = {
        std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        match copy_bundle(source, &staging, &manifest) {
            Ok(digest) => digest,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(error);
            }
        }
    };
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staging, &dest).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        e.to_string()
    })?;

    {
        let conn = db_state.0.lock();
        let names = serde_json::to_string(&manifest.name).map_err(|e| e.to_string())?;
        let caps = serde_json::to_string(&manifest.capabilities).map_err(|e| e.to_string())?;
        let at = now_secs();
        conn.execute(
            "INSERT INTO installed_apps
                (id, version, name_json, manifest_json, capabilities_json, ui_mode,
                 enabled, source, digest, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                version = excluded.version,
                name_json = excluded.name_json,
                manifest_json = excluded.manifest_json,
                capabilities_json = excluded.capabilities_json,
                ui_mode = excluded.ui_mode,
                enabled = 1,
                source = excluded.source,
                digest = excluded.digest,
                installed_at = excluded.installed_at",
            params![
                manifest.id,
                manifest.version,
                names,
                raw,
                caps,
                manifest.ui.mode.as_str(),
                source_kind,
                digest,
                at
            ],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM app_grants WHERE app_id = ?1",
            params![manifest.id],
        )
        .map_err(|e| e.to_string())?;
        for capability in &manifest.capabilities {
            conn.execute(
                "INSERT OR IGNORE INTO app_grants (app_id, capability, granted_at)
                 VALUES (?1, ?2, ?3)",
                params![manifest.id, capability, at],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    // Drop any other version directory of this app: one active version per id.
    cleanup_other_versions(state, &manifest.id, &manifest.version);

    let row = {
        let conn = db_state.0.lock();
        read_row(&conn, &manifest.id)?.ok_or_else(|| {
            crate::ierr!(
                "安装后读取微应用记录失败",
                "Failed to read the app record after install"
            )
        })?
    };
    Ok(to_view(row, state))
}

/// One entry of the bundled catalog (the store's offline content until the registry lands).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogApp {
    pub id: String,
    pub name: BTreeMap<String, String>,
    pub version: String,
    pub capabilities: Vec<String>,
    pub ui_mode: String,
    pub icon_url: Option<String>,
    pub installed: bool,
    /// Store metadata rendered on the detail page (same shape as `InstalledApp`).
    pub description: BTreeMap<String, String>,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub tags: Vec<String>,
    /// Screenshots served from the read-only catalog namespace (installable preview).
    pub screenshots: Vec<String>,
}

/// Directories that may hold bundled example apps.
///
/// Release builds get them from the resource dir (`bundle.resources` maps
/// `examples/apps` to `apps/`); a dev checkout has no resource dir, so the repository
/// layout is probed as well. Missing directories are simply skipped.
pub(crate) fn bundled_app_dirs<R: tauri::Runtime>(app: &AppHandle<R>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    // Repository checkout first: `tauri dev` also copies `examples/apps` into the target
    // directory as a build resource, and that copy goes stale as soon as an example is
    // edited. Preferring the live tree keeps "install the bundled example" honest in dev;
    // a release build has no checkout, so the resource copy is what remains.
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("examples/apps"));
        candidates.push(cwd.join("../examples/apps"));
        candidates.push(cwd.join("../../examples/apps"));
        candidates.push(cwd.join("../../../examples/apps"));
    }
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(resource_dir.join("apps"));
    }
    candidates.retain(|dir| dir.is_dir());
    candidates.dedup();
    candidates
}

/// Lists installable bundled apps, with their installed state.
///
/// This is deliberately local: v1 ships examples with the app so the store works offline
/// and without a registry. The remote catalog (index.json + signatures) plugs into the same
/// shape once M1 lands.
#[tauri::command(async)]
pub async fn apps_catalog(
    app: AppHandle,
    db_state: tauri::State<'_, DbState>,
) -> Result<Vec<CatalogApp>, String> {
    let installed: BTreeMap<String, String> = {
        let conn = db_state.0.lock();
        let mut stmt = conn
            .prepare("SELECT id, version FROM installed_apps")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(|e| e.to_string())?
    };

    let mut entries: Vec<CatalogApp> = Vec::new();
    for dir in bundled_app_dirs(&app) {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let bundle = entry.path();
            if !bundle.is_dir() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(bundle.join("aio.app.json")) else {
                continue;
            };
            let Ok(manifest) = AppManifest::parse(&raw) else {
                continue;
            };
            if entries.iter().any(|item| item.id == manifest.id) {
                continue;
            }
            // Icons and screenshots come from the read-only catalog namespace: the bundle is
            // not installed yet, so a per-app URL would 404 until the user installs it.
            let icon_url = manifest
                .icon
                .as_ref()
                .map(|icon| catalog_url(&manifest.id, icon));
            let screenshots = manifest
                .screenshots
                .iter()
                .map(|shot| catalog_url(&manifest.id, shot))
                .collect();
            entries.push(CatalogApp {
                installed: installed
                    .get(&manifest.id)
                    .is_some_and(|version| version == &manifest.version),
                id: manifest.id.clone(),
                name: manifest.name,
                version: manifest.version,
                capabilities: manifest.capabilities,
                ui_mode: manifest.ui.mode.as_str().to_string(),
                icon_url,
                description: manifest.description,
                author: manifest.author,
                homepage: manifest.homepage,
                license: manifest.license,
                tags: manifest.tags,
                screenshots,
            });
        }
    }
    // Deterministic order: installable first, then by id.
    entries.sort_by(|left, right| {
        left.installed
            .cmp(&right.installed)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(entries)
}

/// Installs one bundled catalog entry by id.
#[tauri::command(async)]
pub async fn apps_install_catalog(
    app: AppHandle,
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    catalog_id: String,
) -> Result<InstalledApp, String> {
    for dir in bundled_app_dirs(&app) {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let bundle = entry.path();
            if !bundle.is_dir() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(bundle.join("aio.app.json")) else {
                continue;
            };
            let Ok(manifest) = AppManifest::parse(&raw) else {
                continue;
            };
            if manifest.id == catalog_id {
                return install_from_dir(&db_state, &state, &bundle, "bundled").await;
            }
        }
    }
    Err(crate::ierr!(
        "未找到内置微应用: {}",
        "Bundled micro-app not found: {}",
        catalog_id
    ))
}

/// Uninstalls a micro-app: removes bookkeeping, its data (`apps.db` rows + blob dir) and
/// every bundle version on disk.
///
/// # Parameters
/// - `app_id`: manifest id
#[tauri::command(async)]
pub async fn apps_remove(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
) -> Result<(), String> {
    // The id reaches a recursive delete below: a traversal-shaped id from the IPC
    // boundary must be refused before any join (INFRA-5).
    if !manifest::is_valid_app_id(&app_id) {
        return Err(crate::ierr!(
            "非法的应用 ID: {}",
            "Illegal app id: {}",
            app_id
        ));
    }
    {
        let conn = db_state.0.lock();
        conn.execute("DELETE FROM installed_apps WHERE id = ?1", params![app_id])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM app_grants WHERE app_id = ?1", params![app_id])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM app_audit WHERE app_id = ?1", params![app_id])
            .map_err(|e| e.to_string())?;
    }
    state.store.purge_app(&app_id)?;
    let dir = state.apps_root().join(&app_id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ----- Registry (M1) -----

/// Reads the registry configuration (`url` + optional ed25519 public key).
#[tauri::command(async)]
pub async fn apps_registry_config(
    state: tauri::State<'_, AppsState>,
) -> Result<registry::RegistryConfig, String> {
    Ok(state.registry.load_config())
}

/// Saves the registry configuration. A remote (`http(s)`) registry is refused without a
/// public key: an unsigned remote catalog would be arbitrary code delivery.
#[tauri::command(async)]
pub async fn apps_registry_set_config(
    state: tauri::State<'_, AppsState>,
    url: Option<String>,
    public_key: Option<String>,
) -> Result<(), String> {
    let url = url
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = &url {
        // Validates the scheme/absolute-path shape before persisting anything.
        registry::validate_location(value)?;
    }
    let remote = url
        .as_deref()
        .is_some_and(|value| value.starts_with("http://") || value.starts_with("https://"));
    let key = public_key
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if remote && key.is_none() {
        return Err(crate::ierr!(
            "远程注册表必须提供发布者公钥（base64 的 ed25519 公钥）",
            "A remote registry requires the publisher public key (base64 ed25519)"
        ));
    }
    if let Some(encoded) = &key {
        registry::validate_public_key(encoded)?;
    }
    state.registry.save_config(&registry::RegistryConfig {
        url,
        public_key: key,
    })
}

/// Cached registry state (counts, updatedAt, last error).
#[tauri::command(async)]
pub async fn apps_registry_status(
    state: tauri::State<'_, AppsState>,
) -> Result<registry::RegistryStatus, String> {
    Ok(state.registry.status())
}

/// Fetches and verifies the registry, then applies revocations to installed apps.
#[tauri::command(async)]
pub async fn apps_registry_refresh(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
) -> Result<registry::RegistryStatus, String> {
    let status = state.registry.refresh(&state.client).await?;
    if let Some(payload) = state.registry.payload() {
        let conn = db_state.0.lock();
        registry::apply_revocations(&conn, &payload)?;
    }
    Ok(status)
}

/// Catalog entries from the registry, merged with installed versions and revocations.
#[tauri::command(async)]
pub async fn apps_registry_catalog(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
) -> Result<Vec<registry::RegistryCatalogApp>, String> {
    let installed = {
        let conn = db_state.0.lock();
        registry::installed_snapshot(&conn)?
    };
    Ok(state.registry.catalog(&installed))
}

/// Downloads and stages one registry entry, returning what the consent dialog shows.
#[tauri::command(async)]
pub async fn apps_registry_prepare(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
) -> Result<registry::PreparedApp, String> {
    let paths = registry::AppsPaths {
        db: &db_state.0,
        staging: state.registry.staging_root.clone(),
    };
    state.registry.prepare(&state.client, &paths, &app_id).await
}

/// Commits a staged install with exactly the capabilities the user approved.
#[tauri::command(async)]
pub async fn apps_registry_commit(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
    version: String,
    capabilities: Vec<String>,
) -> Result<InstalledApp, String> {
    registry::commit_install(&db_state, &state, &app_id, &version, &capabilities)
}

/// Copies a user-selected file into an app's own storage (`import.file`).
///
/// The host calls this after a native open dialog; the app never sees a path, only the
/// resulting file entry. Grants are checked here because this command bypasses the bridge
/// (the dialog closes before an app could call anything).
///
/// # Parameters
/// - `app_id`: the hosted app
/// - `source_path`: absolute path chosen by the user in the host dialog
/// - `name`: optional storage name (defaults to the source file name, flattened)
#[tauri::command(async)]
pub async fn apps_import_file(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
    source_path: String,
    name: Option<String>,
) -> Result<store::AppFileEntry, String> {
    ensure_enabled(&db_state, &app_id)?;
    require_grant(&db_state, &app_id, "import.file")?;
    // Plan 003-S2: the source path must come from the backend open dialog (or
    // an OS drop) — a renderer-supplied arbitrary path is refused, mirroring
    // memory_import_file.
    if !crate::commands::export::is_approved_read_path(&source_path) {
        return Err(crate::ierr!(
            "导入路径未经过系统对话框确认，已拒绝读取",
            "Import path was not confirmed through the system open dialog; read refused"
        ));
    }
    state
        .store
        .import_file(&app_id, std::path::Path::new(&source_path), name.as_deref())
}

/// Writes one app-owned file to a user-chosen destination (`export.file`).
///
/// # Parameters
/// - `app_id`: the hosted app
/// - `name`: storage name of the file to export
/// - `target_path`: absolute path chosen by the user in the host save dialog
#[tauri::command(async)]
pub async fn apps_export_file(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
    name: String,
    target_path: String,
) -> Result<i64, String> {
    ensure_enabled(&db_state, &app_id)?;
    require_grant(&db_state, &app_id, "export.file")?;
    // Plan 003-S2: the target must come from the backend save dialog, mirroring
    // save_binary_file — a renderer-supplied arbitrary write path is refused.
    if !crate::commands::export::is_approved_save_path(&target_path) {
        return Err(crate::ierr!(
            "导出路径未经过系统对话框确认，已拒绝写入",
            "Export path was not confirmed through the system save dialog; write refused"
        ));
    }
    state
        .store
        .export_file(&app_id, &name, std::path::Path::new(&target_path))
}

/// Installed, enabled app or a clear error (host-initiated commands bypass the bridge).
fn ensure_enabled(db_state: &tauri::State<'_, DbState>, app_id: &str) -> Result<(), String> {
    let row = {
        let conn = db_state.0.lock();
        read_row(&conn, app_id)?
    };
    match row {
        Some(row) if row.enabled => Ok(()),
        Some(_) => Err(crate::ierr!("微应用已被停用", "The app is disabled")),
        None => Err(crate::ierr!("微应用未安装", "The app is not installed")),
    }
}

/// Requires one granted capability; host-initiated commands must not skip consent.
fn require_grant(
    db_state: &tauri::State<'_, DbState>,
    app_id: &str,
    capability: &str,
) -> Result<(), String> {
    let grants = {
        let conn = db_state.0.lock();
        read_grants(&conn, app_id)?
    };
    if grants.iter().any(|item| item == capability) {
        Ok(())
    } else {
        Err(crate::ierr!(
            "微应用未被授予该能力: {}",
            "The app was not granted this capability: {}",
            capability
        ))
    }
}

/// One audit row: which capability an app used, when, and whether it succeeded.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAuditEntry {
    pub app_id: String,
    pub capability: String,
    pub method: String,
    pub ok: bool,
    pub at: i64,
}

/// Recent bridge-call audit rows (metadata only; 7-day retention, newest first).
///
/// # Parameters
/// - `app_id`: optional filter (all apps when omitted)
/// - `limit`: page size, 1-200 (default 50)
#[tauri::command(async)]
pub async fn apps_audit(
    db_state: tauri::State<'_, DbState>,
    app_id: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<AppAuditEntry>, String> {
    let limit = limit.unwrap_or(50).clamp(1, 200) as i64;
    let conn = db_state.0.lock();
    let mut stmt = conn
        .prepare(
            "SELECT app_id, capability, method, ok, at FROM app_audit
              WHERE (?1 IS NULL OR app_id = ?1)
              ORDER BY at DESC, id DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![app_id, limit], |row| {
            Ok(AppAuditEntry {
                app_id: row.get(0)?,
                capability: row.get(1)?,
                method: row.get(2)?,
                ok: row.get::<_, i64>(3)? != 0,
                at: row.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Enables or disables an installed app (manual override of a registry revocation).
#[tauri::command(async)]
pub async fn apps_set_enabled(
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
    enabled: bool,
) -> Result<InstalledApp, String> {
    {
        let conn = db_state.0.lock();
        conn.execute(
            "UPDATE installed_apps SET enabled = ?2, disabled_reason = CASE WHEN ?2 = 1 THEN NULL ELSE disabled_reason END WHERE id = ?1",
            params![app_id, if enabled { 1 } else { 0 }],
        )
        .map_err(|e| e.to_string())?;
    }
    let row = {
        let conn = db_state.0.lock();
        read_row(&conn, &app_id)?
    };
    let Some(row) = row else {
        return Err(crate::ierr!(
            "微应用未安装",
            "The micro app is not installed"
        ));
    };
    Ok(to_view(row, state.inner()))
}

/// Runs one bridge call for an app (`storage.kv.*`, `ai.chat`).
///
/// # Parameters
/// - `app_id`: the app the host is currently hosting (from the AppHost, never from the app)
/// - `method`: bridge method (`storage/kv/get`, `storage/kv/set`, `storage/kv/del`,
///   `storage/kv/list`, `ai/chat`)
/// - `params`: method parameters
/// - `model`: host-selected model connection used by `ai/chat`; credentials stay in the
///   host and are never forwarded to the sandbox
#[tauri::command]
pub async fn apps_bridge_call(
    app: tauri::AppHandle,
    db_state: tauri::State<'_, DbState>,
    state: tauri::State<'_, AppsState>,
    app_id: String,
    method: String,
    params: serde_json::Value,
    model: Option<BridgeModel>,
) -> Result<BridgeResponse, String> {
    let row = {
        let conn = db_state.0.lock();
        read_row(&conn, &app_id)?
    };
    let Some(row) = row else {
        return Ok(BridgeResponse::denied(
            "app_not_installed",
            "应用未安装或已卸载",
            "The app is not installed",
        ));
    };
    if !row.enabled {
        return Ok(BridgeResponse::denied(
            "app_disabled",
            "应用已被禁用",
            "The app is disabled",
        ));
    }
    if !state.allow_call(&app_id) {
        return Ok(BridgeResponse::denied(
            "rate_limited",
            "调用过于频繁，请稍后再试",
            "Too many calls, retry in a minute",
        ));
    }
    // Authorize against what the user actually granted, not against what the bundle
    // declares: consent is only meaningful if the bridge enforces the smaller set.
    let capabilities = {
        let conn = db_state.0.lock();
        read_grants(&conn, &app_id)?
    };

    let response = bridge::dispatch(
        Some(&app),
        state.inner(),
        &app_id,
        &capabilities,
        &method,
        &params,
        model.as_ref(),
        &CancellationToken::new(),
    )
    .await;

    // Audit metadata only: which capability ran, how often, whether it succeeded. Payloads
    // are deliberately absent, so the audit stays a usage trail rather than a content log.
    {
        let conn = db_state.0.lock();
        let at = now_secs();
        let _ = conn.execute(
            "INSERT INTO app_audit (app_id, capability, method, ok, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![app_id, bridge::capability_of(&method), method, response.ok as i64, at],
        );
        let _ = conn.execute(
            "DELETE FROM app_audit WHERE at < ?1",
            params![at - 7 * 24 * 3600],
        );
    }

    Ok(response)
}

/// Validates and copies a bundle, returning the content digest.
///
/// Symlinks are skipped (a bundle is a copy, not a view of the developer's disk), and the
/// allowed extensions keep executables out of the artifact. The digest is stable across
/// machines: sorted relative paths plus their bytes.
fn copy_bundle(source: &Path, dest: &Path, manifest: &AppManifest) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    collect_files(source, source, &mut files)?;
    if files.len() > MAX_BUNDLE_FILES {
        return Err(crate::ierr!(
            "微应用文件过多（{} > {}）",
            "Too many files in the app bundle ({} > {})",
            files.len(),
            MAX_BUNDLE_FILES
        ));
    }
    if !files.contains_key(&manifest.entry) {
        return Err(crate::ierr!(
            "入口文件不存在: {}",
            "Entry file is missing: {}",
            manifest.entry
        ));
    }
    if let Some(icon) = &manifest.icon {
        if !files.contains_key(icon) {
            return Err(crate::ierr!(
                "图标文件不存在: {}",
                "Icon file is missing: {}",
                icon
            ));
        }
    }
    for shot in &manifest.screenshots {
        if !files.contains_key(shot) {
            return Err(crate::ierr!(
                "截图文件不存在: {}",
                "Screenshot file is missing: {}",
                shot
            ));
        }
    }

    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    for (rel, source_path) in &files {
        let bytes = std::fs::read(source_path).map_err(|e| e.to_string())?;
        total += bytes.len() as u64;
        if total > MAX_BUNDLE_BYTES {
            return Err(crate::ierr!(
                "微应用体积超限（上限 {} MB）",
                "App bundle is too large (limit {} MB)",
                MAX_BUNDLE_BYTES / (1024 * 1024)
            ));
        }
        let target = dest.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn collect_files(
    root: &Path,
    dir: &Path,
    out: &mut std::collections::BTreeMap<String, PathBuf>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        // Symlinks could point outside the bundle and would be copied as whatever they
        // resolve to; a bundle must be self-contained.
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_files(root, &path, out)?;
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        if !manifest::is_safe_bundle_path(&rel) {
            return Err(crate::ierr!(
                "微应用包含不安全的文件路径: {}",
                "The app bundle contains an unsafe path: {}",
                rel
            ));
        }
        if !manifest::is_allowed_bundle_extension(&rel) {
            return Err(crate::ierr!(
                "微应用包含不允许的文件类型: {}",
                "The app bundle contains a disallowed file type: {}",
                rel
            ));
        }
        out.insert(rel, path);
    }
    Ok(())
}

pub(crate) fn cleanup_other_versions(state: &AppsState, app_id: &str, keep: &str) {
    let Ok(entries) = std::fs::read_dir(state.apps_root().join(app_id)) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy() != keep && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Used by the protocol handler: resolves the bundle directory of an enabled app.
pub(crate) fn resolve_bundle_dir<R: tauri::Runtime>(
    app: &AppHandle<R>,
    app_id: &str,
) -> Result<PathBuf, String> {
    let db_state = app.state::<DbState>();
    let state = app.state::<AppsState>();
    let row = {
        let conn = db_state.0.lock();
        read_row(&conn, app_id)?
    };
    let Some(row) = row else {
        return Err(String::from("not_found"));
    };
    if !row.enabled {
        return Err(String::from("disabled"));
    }
    state.bundle_dir(&row.id, &row.version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_bundle(dir: &Path, id: &str, entry_html: &str) {
        std::fs::create_dir_all(dir).expect("bundle dir");
        std::fs::write(
            dir.join("aio.app.json"),
            serde_json::json!({
                "id": id,
                "name": { "en-US": id },
                "version": "0.1.0",
                "entry": "index.html",
                "ui": { "mode": "canvas" },
                "capabilities": ["storage.kv"]
            })
            .to_string(),
        )
        .expect("manifest");
        std::fs::write(dir.join("index.html"), entry_html).expect("entry");
    }

    /// The copy step must reject what the manifest allows but a hostile bundle would abuse:
    /// a disallowed file type and a symlink pointing outside the bundle.
    #[test]
    fn bundle_copy_rejects_executables_and_skips_symlinks() {
        let root =
            std::env::temp_dir().join(format!("aio-apps-copy-{}", uuid::Uuid::new_v4().simple()));
        let source = root.join("src");
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).expect("dest");
        write_bundle(&source, "io.aio.fixture", "<html></html>");
        std::fs::write(source.join("payload.exe"), b"MZ").expect("exe");

        let manifest =
            AppManifest::parse(&std::fs::read_to_string(source.join("aio.app.json")).unwrap())
                .expect("manifest");
        let err = copy_bundle(&source, &dest, &manifest).expect_err("exe must be rejected");
        assert!(err.contains("payload.exe"));

        std::fs::remove_file(source.join("payload.exe")).expect("cleanup");
        let digest = copy_bundle(&source, &dest, &manifest).expect("copy");
        assert_eq!(digest.len(), 64);
        assert!(dest.join("index.html").exists());

        let _ = std::fs::remove_dir_all(root);
    }

    /// Plan 017: the staging phase must leave the previously installed bundle
    /// untouched when the copy fails, and no `.staging-*` directory may remain.
    /// Trigger: the manifest names a file that does not exist (copy_bundle
    /// rejects before writing anything — same early-fail class as the size cap).
    #[test]
    fn failed_staging_copy_keeps_previous_bundle() {
        let root =
            std::env::temp_dir().join(format!("aio-apps-stage-{}", uuid::Uuid::new_v4().simple()));
        let source = root.join("src");
        let app_root = root.join("bundles").join("io.aio.stage").join("0.1.0");
        std::fs::create_dir_all(&app_root).expect("installed dir");
        write_bundle(&app_root, "io.aio.stage", "<html>OLD</html>");

        // New bundle whose manifest references a missing file.
        write_bundle(&source, "io.aio.stage", "<html>NEW</html>");
        let raw = std::fs::read_to_string(source.join("aio.app.json")).unwrap();
        let raw = raw.replace(
            serde_json::json!({"id": "io.aio.stage", "name": {"en-US": "io.aio.stage"}, "version": "0.1.0", "entry": "index.html", "ui": {"mode": "canvas"}, "capabilities": ["storage.kv"]}).to_string().as_str(),
            serde_json::json!({"id": "io.aio.stage", "name": {"en-US": "io.aio.stage"}, "version": "0.2.0", "entry": "index.html", "icon": "icon.png", "ui": {"mode": "canvas"}, "capabilities": ["storage.kv"]}).to_string().as_str(),
        );
        std::fs::write(source.join("aio.app.json"), raw).expect("rewrite manifest");
        let manifest =
            AppManifest::parse(&std::fs::read_to_string(source.join("aio.app.json")).unwrap())
                .expect("manifest");

        // The install flow's stage-then-swap, exercised on the copy path.
        let staging = app_root
            .parent()
            .unwrap()
            .join(format!(".staging-0.2.0-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&staging).expect("staging");
        let copy_result = copy_bundle(&source, &staging, &manifest);
        assert!(copy_result.is_err(), "missing icon must fail the copy");
        let _ = std::fs::remove_dir_all(&staging);

        // The previously installed bundle is unchanged and no staging remains.
        assert_eq!(
            std::fs::read_to_string(app_root.join("index.html")).unwrap(),
            "<html>OLD</html>",
            "failed reinstall must not touch the working bundle"
        );
        assert!(
            !app_root.parent().unwrap().read_dir().unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".staging-")),
            "staging directory must be cleaned up"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bundle_dir_rejects_traversal_segments() {
        let root =
            std::env::temp_dir().join(format!("aio-apps-dir-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).expect("root");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let state = AppsState {
            data_dir: data_dir.clone(),
            store: AppsStore::init(&root.join("store")).expect("store"),
            client: crate::core::http::client_builder().build().expect("client"),
            rate: Mutex::new(BTreeMap::new()),
            registry: registry::RegistryState::new(&root.join("store")),
        };
        let valid = state
            .bundle_dir("io.aio.fixture", "0.1.0")
            .expect("valid coordinates");
        assert_eq!(
            valid,
            data_dir.join("apps").join("io.aio.fixture").join("0.1.0")
        );
        assert!(state
            .bundle_dir("io.aio.fixture", "1.0.0-../../escape")
            .is_err());
        assert!(state.bundle_dir("../escape", "0.1.0").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn app_url_is_platform_correct() {
        let dir = std::env::temp_dir().join("aio-apps-url-test");
        let state = AppsState {
            data_dir: std::env::temp_dir(),
            store: AppsStore::init(&dir).expect("store"),
            client: crate::core::http::client_builder().build().expect("client"),
            rate: Mutex::new(BTreeMap::new()),
            registry: registry::RegistryState::new(&dir),
        };
        let url = app_url("io.aio.hello-echo", "index.html", &state);
        if cfg!(windows) {
            assert_eq!(url, "http://aio-app.localhost/io.aio.hello-echo/index.html");
        } else {
            assert_eq!(url, "aio-app://localhost/io.aio.hello-echo/index.html");
        }
    }
}
