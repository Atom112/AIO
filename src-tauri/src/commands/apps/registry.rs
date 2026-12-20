//! Micro-app registry (M1): fetch, verify, stage and commit remote apps.
//!
//! The registry is a small JSON envelope plus content-addressed archives:
//!
//! ```jsonc
//! {
//!   "schema": 1,
//!   // base64 of the canonical payload JSON: { "updatedAt": …, "apps": […], "revoked": […] }
//!   "payload": "…",
//!   // base64 ed25519 signature over the decoded payload bytes
//!   "signature": "…"
//! }
//! ```
//!
//! Signing the payload bytes (not the envelope) avoids JSON canonicalization entirely: the
//! publisher signs the exact bytes, the host verifies them and only then parses.
//!
//! Trust rules:
//! - An `http(s)` registry **requires** a configured public key and a valid signature; an
//!   unsigned remote registry would be arbitrary code delivery.
//! - A local path / `file:` registry may be unsigned (developer and enterprise use), and
//!   artifacts are still digest-checked.
//! - Every artifact is sha256-verified against the index and extracted through the same
//!   bundle rules as local installs (extensions, size, paths, no symlinks).
//!
//! Install is two-phase on purpose: `prepare` downloads and stages, the user consents to the
//! declared capabilities, and `commit` installs with **only the granted** capabilities.
//! The bridge authorizes against grants, not against the manifest, so consent is real.

use base64::Engine as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::manifest::{self, AppManifest};

/// Largest registry document we will parse (a catalog, not a dataset).
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
/// Largest artifact we will download (matches the bundle ceiling plus zip overhead).
const MAX_ARTIFACT_BYTES: u64 = manifest::MAX_BUNDLE_BYTES + 8 * 1024 * 1024;

/// Persisted registry configuration (`<app_data>/appdata/registry-config.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryConfig {
    /// `https://…/registry.json`, an absolute filesystem path, or `file:` URL.
    #[serde(default)]
    pub url: Option<String>,
    /// base64 ed25519 public key (32 raw bytes). Required for remote registries.
    #[serde(default)]
    pub public_key: Option<String>,
}

/// Status shown in the store header.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RegistryStatus {
    pub configured: bool,
    pub url: Option<String>,
    /// Whether a public key is configured (remote registries require it).
    pub signed: bool,
    pub updated_at: Option<String>,
    pub apps: usize,
    pub revoked: usize,
    /// Last refresh failure, kept until the next successful refresh.
    pub error: Option<String>,
}

/// One catalog entry from the index.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexApp {
    pub id: String,
    pub version: String,
    pub manifest: AppManifest,
    pub artifact: Artifact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    /// Absolute URL, absolute path, `file:` URL, or path relative to the registry.
    pub url: String,
    /// Hex sha256 of the archive bytes (the identity a revocation can target).
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokedEntry {
    pub id: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IndexPayload {
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    apps: Vec<IndexApp>,
    #[serde(default)]
    revoked: Vec<RevokedEntry>,
}

#[derive(Debug, Deserialize)]
struct Envelope {
    schema: u32,
    payload: String,
    #[serde(default)]
    signature: Option<String>,
}

/// What a prepared install tells the consent dialog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedApp {
    pub id: String,
    pub version: String,
    pub name: BTreeMap<String, String>,
    pub description: BTreeMap<String, String>,
    pub author: Option<String>,
    pub license: Option<String>,
    pub tags: Vec<String>,
    /// Declared capabilities (what the app asks for).
    pub capabilities: Vec<String>,
    /// Declared capabilities the user has not granted yet — highlighted in the dialog.
    pub new_capabilities: Vec<String>,
    pub digest: String,
    pub artifact_size: u64,
    /// Version already installed, when this is an update.
    pub installed_version: Option<String>,
}

/// One entry the store renders, merged with its installed state.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryCatalogApp {
    pub id: String,
    pub version: String,
    pub name: BTreeMap<String, String>,
    pub description: BTreeMap<String, String>,
    pub author: Option<String>,
    pub license: Option<String>,
    pub tags: Vec<String>,
    pub capabilities: Vec<String>,
    pub ui_mode: String,
    pub installed_version: Option<String>,
    pub can_update: bool,
    pub revoked: bool,
    pub revoke_reason: Option<String>,
    pub size: Option<u64>,
}

/// Cached registry state (index payload plus the fetch error, if any).
#[derive(Default)]
pub(crate) struct RegistryCache {
    pub payload: Option<IndexPayload>,
    pub error: Option<String>,
    /// Where the registry document came from (used to resolve relative artifact URLs).
    pub source: Option<String>,
}

/// Registry state owned by `AppsState`.
pub(crate) struct RegistryState {
    pub config_path: PathBuf,
    pub cache_path: PathBuf,
    pub etag_path: PathBuf,
    pub staging_root: PathBuf,
    pub cache: Mutex<RegistryCache>,
}

impl RegistryState {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let root = data_dir.join("appdata").join("registry");
        let _ = std::fs::create_dir_all(&root);
        Self {
            config_path: data_dir.join("appdata").join("registry-config.json"),
            cache_path: root.join("registry.json"),
            etag_path: root.join("registry.etag"),
            staging_root: data_dir.join("staging"),
            cache: Mutex::new(RegistryCache::default()),
        }
    }

    pub(crate) fn load_config(&self) -> RegistryConfig {
        super::read_atomic_text(&self.config_path)
            .and_then(|raw| serde_json::from_str::<RegistryConfig>(&raw).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save_config(&self, config: &RegistryConfig) -> Result<(), String> {
        let raw = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
        crate::core::fs_util::atomic_write(&self.config_path, raw.as_bytes())
            .map_err(|e| e.to_string())
    }

    /// Public key parsed into raw bytes; `None` when unset or malformed.
    pub(crate) fn public_key(&self) -> Option<Vec<u8>> {
        let encoded = self.load_config().public_key?;
        base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .ok()
            .filter(|bytes| bytes.len() == 32)
    }

    /// Cached status, for the store header.
    pub(crate) fn status(&self) -> RegistryStatus {
        let config = self.load_config();
        let guard = self.cache.lock();
        let signed = self.public_key().is_some();
        let mut status = status_from(&config, guard.payload.as_ref(), None, signed);
        status.error = guard.error.clone();
        status
    }

    /// Cached payload (used by revocation and the catalog).
    pub(crate) fn payload(&self) -> Option<IndexPayload> {
        self.cache.lock().payload.clone()
    }

    /// Catalog merged with the installed rows.
    pub(crate) fn catalog(
        &self,
        installed: &BTreeMap<String, InstalledSnapshot>,
    ) -> Vec<RegistryCatalogApp> {
        let guard = self.cache.lock();
        guard
            .payload
            .as_ref()
            .map(|payload| catalog_from_index(payload, installed))
            .unwrap_or_default()
    }

    /// Downloads and stages one entry (`prepare_app` does the work).
    pub(crate) async fn prepare(
        &self,
        client: &reqwest::Client,
        paths: &AppsPaths<'_>,
        app_id: &str,
    ) -> Result<PreparedApp, String> {
        prepare_app(client, self, paths, app_id).await
    }

    /// Fetches (or reuses) the registry and stores the parsed payload.
    pub(crate) async fn refresh(&self, client: &reqwest::Client) -> Result<RegistryStatus, String> {
        refresh_registry(client, self).await
    }
}

/// Resolves a registry location into something both `reqwest` and the filesystem accept.
enum Location {
    Remote(String),
    Local(PathBuf),
}

/// Validates a registry location string (scheme or absolute path), for the settings command.
pub(crate) fn validate_location(raw: &str) -> Result<(), String> {
    classify(raw).map(|_| ())
}

/// Validates a base64 ed25519 public key (exactly 32 raw bytes).
pub(crate) fn validate_public_key(encoded: &str) -> Result<(), String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| {
            crate::ierr!(
                "公钥不是合法的 base64",
                "The public key is not valid base64"
            )
        })?;
    if raw.len() != 32 {
        return Err(crate::ierr!(
            "公钥长度必须是 32 字节（ed25519）",
            "The public key must be 32 bytes (ed25519)"
        ));
    }
    Ok(())
}

fn classify(raw: &str) -> Result<Location, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(crate::ierr!("注册表地址为空", "The registry URL is empty"));
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Ok(Location::Remote(trimmed.to_string()));
    }
    if let Some(path) = trimmed.strip_prefix("file://") {
        return Ok(Location::Local(PathBuf::from(path)));
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        return Ok(Location::Local(path));
    }
    Err(crate::ierr!(
        "注册表地址必须是 http(s)、file: 或绝对路径：{}",
        "The registry location must be http(s), file: or an absolute path: {}",
        trimmed
    ))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Verifies the envelope signature over the decoded payload bytes.
fn verify_envelope(
    envelope: &Envelope,
    public_key: Option<&[u8]>,
    remote: bool,
) -> Result<Vec<u8>, String> {
    let payload = base64::engine::general_purpose::STANDARD
        .decode(envelope.payload.trim())
        .map_err(|_| {
            crate::ierr!(
                "注册表 payload 不是合法的 base64",
                "The registry payload is not valid base64"
            )
        })?;
    if payload.len() as u64 > MAX_INDEX_BYTES {
        return Err(crate::ierr!(
            "注册表 payload 过大",
            "The registry payload is too large"
        ));
    }
    match (public_key, envelope.signature.as_deref()) {
        (Some(key), Some(signature)) => {
            let sig = base64::engine::general_purpose::STANDARD
                .decode(signature.trim())
                .map_err(|_| crate::ierr!("注册表签名不是合法的 base64", "The registry signature is not valid base64"))?;
            ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
                .verify(&payload, &sig)
                .map_err(|_| {
                    crate::ierr!(
                        "注册表签名校验失败（公钥与发布者不匹配）",
                        "The registry signature does not match the configured public key"
                    )
                })?;
            Ok(payload)
        }
        (Some(_), None) => Err(crate::ierr!(
            "注册表缺少签名（已配置公钥）",
            "The registry has no signature although a public key is configured"
        )),
        (None, _) if remote => Err(crate::ierr!(
            "远程注册表必须配置公钥并签名；本地注册表可不签名",
            "A remote registry requires a configured public key and a signature; local registries may be unsigned"
        )),
        (None, _) => Ok(payload),
    }
}

/// The installed-row fields the registry needs (and nothing else).
#[derive(Debug, Clone)]
pub(crate) struct InstalledSnapshot {
    pub version: String,
    pub digest: String,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

/// Merges an installed row's version and revocation state into the catalog.
fn revocations_for<'a>(
    payload: &'a IndexPayload,
    id: &str,
    digest: &str,
    version: &str,
) -> Option<&'a RevokedEntry> {
    payload.revoked.iter().find(|entry| {
        if entry.id != id {
            return false;
        }
        let digest_match = entry
            .digest
            .as_deref()
            .is_some_and(|revoked_digest| revoked_digest.eq_ignore_ascii_case(digest));
        let version_match = entry.version.as_deref().is_some_and(|v| v == version);
        digest_match || version_match
    })
}

/// Builds the store list from the cached index and the installed rows.
fn catalog_from_index(
    payload: &IndexPayload,
    installed: &BTreeMap<String, InstalledSnapshot>,
) -> Vec<RegistryCatalogApp> {
    payload
        .apps
        .iter()
        .map(|entry| {
            let installed_row = installed.get(&entry.id);
            let installed_version = installed_row.map(|row| row.version.clone());
            let revoked = installed_row
                .map(|row| revocations_for(payload, &entry.id, &row.digest, &row.version).is_some())
                .unwrap_or(false)
                || revocations_for(payload, &entry.id, &entry.artifact.sha256, &entry.version)
                    .is_some();
            let revoke_reason = installed_row
                .and_then(|row| revocations_for(payload, &entry.id, &row.digest, &row.version))
                .and_then(|entry| entry.reason.clone())
                // The stored note is what the launcher shows; prefer it when present.
                .or_else(|| installed_row.and_then(|row| row.disabled_reason.clone()));
            RegistryCatalogApp {
                id: entry.id.clone(),
                version: entry.version.clone(),
                name: entry.manifest.name.clone(),
                description: entry.manifest.description.clone(),
                author: entry.manifest.author.clone(),
                license: entry.manifest.license.clone(),
                tags: entry.manifest.tags.clone(),
                capabilities: entry.manifest.capabilities.clone(),
                ui_mode: entry.manifest.ui.mode.as_str().to_string(),
                can_update: installed_version
                    .as_deref()
                    .is_some_and(|version| version != entry.version)
                    && !revoked,
                installed_version,
                revoked,
                revoke_reason,
                size: entry.artifact.size,
            }
        })
        .collect()
}

/// Resolves an artifact reference relative to the registry location.
fn resolve_artifact(reference: &str, registry_source: Option<&str>) -> Result<Location, String> {
    if reference.starts_with("http://")
        || reference.starts_with("https://")
        || reference.starts_with("file:")
    {
        return classify(reference);
    }
    let absolute = PathBuf::from(reference);
    if absolute.is_absolute() {
        return Ok(Location::Local(absolute));
    }
    let Some(source) = registry_source else {
        return Err(crate::ierr!(
            "相对产物地址需要已知的注册表位置",
            "A relative artifact URL requires a known registry location"
        ));
    };
    if source.starts_with("http://") || source.starts_with("https://") {
        let base = source.trim_end_matches('/');
        let base = base.rsplit_once('/').map(|(dir, _)| dir).unwrap_or(base);
        return Ok(Location::Remote(format!("{base}/{reference}")));
    }
    let path = PathBuf::from(source);
    let dir = path.parent().unwrap_or(&path);
    Ok(Location::Local(dir.join(reference)))
}

/// Reads bytes from a location, returning `(bytes, etag)`.
async fn read_location(
    client: &reqwest::Client,
    location: &Location,
    etag: Option<&str>,
) -> Result<(Vec<u8>, Option<String>), String> {
    match location {
        Location::Local(path) => {
            let meta = std::fs::metadata(path).map_err(|_| {
                crate::ierr!(
                    "注册表文件不存在: {}",
                    "The registry file does not exist: {}",
                    path.display()
                )
            })?;
            if meta.len() > MAX_INDEX_BYTES {
                return Err(crate::ierr!(
                    "注册表文件过大",
                    "The registry file is too large"
                ));
            }
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            Ok((bytes, None))
        }
        Location::Remote(url) => {
            let mut request = client.get(url).header("accept", "application/json");
            if let Some(etag) = etag {
                request = request.header("if-none-match", etag);
            }
            let response = request.send().await.map_err(|e| {
                crate::ierr!(
                    "注册表请求失败: {}",
                    "Registry request failed: {}",
                    crate::plugins::provider::redact_urls_in(&e.to_string())
                )
            })?;
            if response.status() == reqwest::StatusCode::NOT_MODIFIED {
                return Err(String::from("not_modified"));
            }
            if !response.status().is_success() {
                return Err(crate::ierr!(
                    "注册表返回 HTTP {}",
                    "The registry answered HTTP {}",
                    response.status().as_u16()
                ));
            }
            let etag = response
                .headers()
                .get("etag")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response.bytes().await.map_err(|e| e.to_string())?;
            if body.len() as u64 > MAX_INDEX_BYTES {
                return Err(crate::ierr!(
                    "注册表文件过大",
                    "The registry file is too large"
                ));
            }
            Ok((body.to_vec(), etag))
        }
    }
}

/// Parses and verifies a registry document. `remote` decides whether a signature is required.
pub(crate) fn parse_registry(
    raw: &[u8],
    public_key: Option<&[u8]>,
    remote: bool,
) -> Result<IndexPayload, String> {
    let envelope: Envelope = serde_json::from_slice(raw).map_err(|e| {
        crate::ierr!(
            "注册表 JSON 解析失败: {}",
            "Failed to parse the registry JSON: {}",
            e
        )
    })?;
    if envelope.schema != 1 {
        return Err(crate::ierr!(
            "不支持的注册表 schema: {}",
            "Unsupported registry schema: {}",
            envelope.schema
        ));
    }
    let payload_bytes = verify_envelope(&envelope, public_key, remote)?;
    let payload: IndexPayload = serde_json::from_slice(&payload_bytes).map_err(|e| {
        crate::ierr!(
            "注册表 payload 解析失败: {}",
            "Failed to parse the registry payload: {}",
            e
        )
    })?;
    if payload.apps.len() > 500 {
        return Err(crate::ierr!(
            "注册表条目过多",
            "The registry lists too many apps"
        ));
    }
    for entry in &payload.apps {
        let manifest = manifest::AppManifest::parse(
            &serde_json::to_string(&entry.manifest).unwrap_or_default(),
        )?;
        if !manifest::is_valid_app_id(&entry.id)
            || !manifest::is_valid_version(&entry.version)
            || entry.id != manifest.id
            || entry.version != manifest.version
        {
            return Err(crate::ierr!(
                "注册表条目与微应用清单不一致: {}@{}",
                "Registry entry does not match its manifest: {}@{}",
                entry.id,
                entry.version
            ));
        }
        let sha256 = &entry.artifact.sha256;
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(crate::ierr!(
                "微应用 {} 的产物哈希非法",
                "The artifact hash of app {} is invalid",
                entry.id
            ));
        }
    }
    Ok(payload)
}

/// Extracts a verified archive into a staging directory using the bundle rules.
pub(crate) fn extract_artifact(bytes: &[u8], dest: &Path) -> Result<(), String> {
    use zip::ZipArchive;
    if dest.exists() {
        std::fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let mut archive = ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| {
        crate::ierr!(
            "产物不是有效的 zip: {}",
            "The artifact is not a valid zip: {}",
            e
        )
    })?;
    if archive.len() > manifest::MAX_BUNDLE_FILES {
        return Err(crate::ierr!(
            "产物文件过多",
            "The artifact contains too many files"
        ));
    }
    let mut total: u64 = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.to_string();
        // Reject absolute paths, `..`, backslashes and symlinked entries before touching disk.
        if !manifest::is_safe_bundle_path(&name) {
            return Err(crate::ierr!(
                "产物包含不安全的路径: {}",
                "The artifact contains an unsafe path: {}",
                name
            ));
        }
        if entry.is_dir() {
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(crate::ierr!(
                "产物包含符号链接: {}",
                "The artifact contains a symlink: {}",
                name
            ));
        }
        if !manifest::is_allowed_bundle_extension(&name) {
            return Err(crate::ierr!(
                "产物包含不允许的文件类型: {}",
                "The artifact contains a disallowed file type: {}",
                name
            ));
        }
        total = total.saturating_add(entry.size());
        if total > manifest::MAX_BUNDLE_BYTES {
            return Err(crate::ierr!(
                "产物解压后体积超限",
                "The extracted artifact is too large"
            ));
        }
        let target = dest.join(&name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut out).map_err(|e| e.to_string())?;
        std::fs::write(&target, &out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ----- Command-facing helpers (called from `mod.rs`) -----

/// Loads the installed rows the catalog merge needs.
pub(crate) fn installed_snapshot(
    conn: &rusqlite::Connection,
) -> Result<BTreeMap<String, InstalledSnapshot>, String> {
    let mut stmt = conn
        .prepare("SELECT id, version, digest, enabled, disabled_reason FROM installed_apps")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                InstalledSnapshot {
                    version: row.get(1)?,
                    digest: row.get(2)?,
                    enabled: row.get::<_, i64>(3)? != 0,
                    disabled_reason: row.get(4)?,
                },
            ))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(|e| e.to_string())
}

/// Fetches (or reuses) the registry and stores the parsed payload.
async fn refresh_registry(
    client: &reqwest::Client,
    registry: &RegistryState,
) -> Result<RegistryStatus, String> {
    let config = registry.load_config();
    let Some(url) = config.url.clone().filter(|value| !value.trim().is_empty()) else {
        registry.cache.lock().payload = None;
        return Ok(RegistryStatus {
            configured: false,
            ..Default::default()
        });
    };
    let location = classify(&url)?;
    let remote = matches!(location, Location::Remote(_));
    let public_key = registry.public_key();
    let etag = std::fs::read_to_string(&registry.etag_path).ok();
    let fetched = read_location(client, &location, etag.as_deref()).await;
    let (raw, new_etag) = match fetched {
        Ok(value) => value,
        Err(error) if error == "not_modified" => {
            // Cache is still authoritative; keep the parsed payload.
            let payload = registry.cache.lock().payload.clone();
            return Ok(status_from(
                &config,
                payload.as_ref(),
                None,
                public_key.is_some(),
            ));
        }
        Err(error) => {
            registry.cache.lock().error = Some(error.clone());
            return Err(error);
        }
    };
    let payload = match parse_registry(&raw, public_key.as_deref(), remote) {
        Ok(payload) => payload,
        Err(error) => {
            // Keep the failure visible in `status()` so the store can show why the refresh
            // was refused (bad signature, schema, artifact hash…), not just a toast.
            registry.cache.lock().error = Some(error.clone());
            return Err(error);
        }
    };
    let _ = crate::core::fs_util::atomic_write(&registry.cache_path, &raw);
    match new_etag {
        Some(etag) => {
            let _ = crate::core::fs_util::atomic_write(&registry.etag_path, etag.as_bytes());
        }
        None => {
            let _ = std::fs::remove_file(&registry.etag_path);
        }
    }
    let mut guard = registry.cache.lock();
    guard.payload = Some(payload.clone());
    guard.error = None;
    guard.source = Some(url.clone());
    Ok(status_from(
        &config,
        Some(&payload),
        None,
        public_key.is_some(),
    ))
}

fn status_from(
    config: &RegistryConfig,
    payload: Option<&IndexPayload>,
    error: Option<String>,
    signed: bool,
) -> RegistryStatus {
    RegistryStatus {
        configured: config.url.is_some(),
        url: config.url.clone(),
        signed,
        updated_at: payload.map(|payload| payload.updated_at.clone()),
        apps: payload.map(|payload| payload.apps.len()).unwrap_or(0),
        revoked: payload.map(|payload| payload.revoked.len()).unwrap_or(0),
        error,
    }
}

/// Applies revocations to installed rows; returns how many apps were disabled.
pub(crate) fn apply_revocations(
    conn: &rusqlite::Connection,
    payload: &IndexPayload,
) -> Result<usize, String> {
    let installed = installed_snapshot(conn)?;
    let mut disabled = 0usize;
    for (id, row) in installed {
        let Some(entry) = revocations_for(payload, &id, &row.digest, &row.version) else {
            continue;
        };
        if !row.enabled {
            // Already disabled. A user who re-enabled after a false positive keeps their
            // override: revocations act on the enabled -> disabled transition only, and the
            // catalog still flags the app as revoked so the warning stays visible.
            continue;
        }
        let reason = entry.reason.clone().unwrap_or_else(|| {
            crate::ierr!(
                "该版本已被注册表撤销",
                "This version was revoked by the registry"
            )
        });
        conn.execute(
            "UPDATE installed_apps SET enabled = 0, disabled_reason = ?2 WHERE id = ?1",
            rusqlite::params![id, reason],
        )
        .map_err(|e| e.to_string())?;
        disabled += 1;
    }
    Ok(disabled)
}

/// Downloads, verifies and stages one index entry. Returns the data the consent dialog needs.
async fn prepare_app(
    client: &reqwest::Client,
    registry: &RegistryState,
    conn_paths: &AppsPaths<'_>,
    app_id: &str,
) -> Result<PreparedApp, String> {
    let (entry, source) = {
        let guard = registry.cache.lock();
        let payload = guard.payload.as_ref().ok_or_else(|| {
            crate::ierr!("注册表尚未刷新", "The registry has not been refreshed yet")
        })?;
        let entry = payload
            .apps
            .iter()
            .find(|entry| entry.id == app_id)
            .ok_or_else(|| {
                crate::ierr!(
                    "注册表中没有该微应用: {}",
                    "The registry does not list this micro app: {}",
                    app_id
                )
            })?;
        (entry.clone(), guard.source.clone())
    };
    if !manifest::is_valid_app_id(&entry.id) || !manifest::is_valid_version(&entry.version) {
        return Err(crate::ierr!(
            "注册表条目的应用 ID 或版本号非法: {}@{}",
            "Registry entry has an illegal app id or version: {}@{}",
            entry.id,
            entry.version
        ));
    }
    let location = resolve_artifact(&entry.artifact.url, source.as_deref())?;
    let bytes = match &location {
        Location::Local(path) => std::fs::read(path)
            .map_err(|e| crate::ierr!("读取产物失败: {}", "Failed to read the artifact: {}", e))?,
        Location::Remote(url) => {
            let response = client.get(url).send().await.map_err(|e| {
                crate::ierr!(
                    "产物下载失败: {}",
                    "Artifact download failed: {}",
                    crate::plugins::provider::redact_urls_in(&e.to_string())
                )
            })?;
            if !response.status().is_success() {
                return Err(crate::ierr!(
                    "产物下载返回 HTTP {}",
                    "The artifact download answered HTTP {}",
                    response.status().as_u16()
                ));
            }
            response.bytes().await.map_err(|e| e.to_string())?.to_vec()
        }
    };
    if bytes.len() as u64 > MAX_ARTIFACT_BYTES {
        return Err(crate::ierr!("产物过大", "The artifact is too large"));
    }
    let digest = sha256_hex(&bytes);
    if !digest.eq_ignore_ascii_case(&entry.artifact.sha256) {
        return Err(crate::ierr!(
            "产物哈希不匹配（期望 {}，实际 {}）",
            "Artifact hash mismatch (expected {}, got {})",
            entry.artifact.sha256,
            digest
        ));
    }
    // A fresh prepare supersedes anything staged earlier for this app: a declined version,
    // a half-finished download, or a sidecar from a previous attempt must not linger.
    let app_staging = crate::core::path_safety::safe_join(&conn_paths.staging, &entry.id)?;
    if app_staging.exists() {
        std::fs::remove_dir_all(&app_staging).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&app_staging).map_err(|e| e.to_string())?;
    let staged = crate::core::path_safety::safe_join(&app_staging, &entry.version)?;
    extract_artifact(&bytes, &staged)?;
    // Sidecar next to the staged bundle: the artifact digest is what a revocation targets,
    // and recomputing it from extracted files would produce a different value.
    let sidecar = app_staging.join(format!("{}.digest.json", entry.version));
    let _ = crate::core::fs_util::atomic_write(
        &sidecar,
        serde_json::to_string(&serde_json::json!({
            "digest": digest,
            "size": bytes.len(),
        }))
        .unwrap_or_default()
        .as_bytes(),
    );

    // The archive's own manifest must agree with the index entry: metadata cannot be spoofed
    // by swapping the artifact while keeping the signed catalog entry.
    let staged_raw = std::fs::read_to_string(staged.join("aio.app.json"))
        .map_err(|_| crate::ierr!("产物缺少 aio.app.json", "The artifact has no aio.app.json"))?;
    let staged_manifest = AppManifest::parse(&staged_raw)?;
    if staged_manifest.id != entry.id || staged_manifest.version != entry.version {
        return Err(crate::ierr!(
            "产物与注册表条目不匹配（{}@{} vs {}@{}）",
            "The artifact does not match the registry entry ({}@{} vs {}@{})",
            staged_manifest.id,
            staged_manifest.version,
            entry.id,
            entry.version
        ));
    }
    if !staged.join(&staged_manifest.entry).is_file() {
        return Err(crate::ierr!(
            "产物入口文件不存在",
            "The artifact entry file is missing"
        ));
    }

    let installed_version = {
        let conn = conn_paths.db.lock();
        super::read_installed_version(&conn, &entry.id)?
    };
    let granted = {
        let conn = conn_paths.db.lock();
        super::read_grants(&conn, &entry.id)?
    };
    let new_capabilities = staged_manifest
        .capabilities
        .iter()
        .filter(|capability| !granted.contains(capability))
        .cloned()
        .collect();

    Ok(PreparedApp {
        id: entry.id.clone(),
        version: entry.version.clone(),
        name: staged_manifest.name,
        description: staged_manifest.description,
        author: staged_manifest.author,
        license: staged_manifest.license,
        tags: staged_manifest.tags,
        capabilities: staged_manifest.capabilities,
        new_capabilities,
        digest,
        artifact_size: bytes.len() as u64,
        installed_version,
    })
}

/// Paths the registry needs to stage and commit an install.
pub(crate) struct AppsPaths<'a> {
    pub db: &'a parking_lot::Mutex<rusqlite::Connection>,
    pub staging: PathBuf,
}

/// Commits a staged install with exactly the granted capabilities.
///
/// Steps: verify the staged bundle's manifest matches the id/version being installed, keep
/// only grants the app actually declared, move the bundle into place, and write the
/// bookkeeping rows (`installed_apps` + `app_grants`). The staging sidecar supplies the
/// artifact digest so a later registry revocation can match this install.
pub(crate) fn commit_install(
    db_state: &tauri::State<'_, crate::core::state::DbState>,
    state: &super::AppsState,
    app_id: &str,
    version: &str,
    capabilities: &[String],
) -> Result<super::InstalledApp, String> {
    let staging_root = &state.registry.staging_root;
    if !manifest::is_valid_app_id(app_id) || !manifest::is_valid_version(version) {
        return Err(crate::ierr!(
            "注册表条目的应用 ID 或版本号非法: {}@{}",
            "Registry entry has an illegal app id or version: {}@{}",
            app_id,
            version
        ));
    }
    let app_staging = crate::core::path_safety::safe_join(staging_root, app_id)?;
    let staged = crate::core::path_safety::safe_join(&app_staging, version)?;
    if !staged.is_dir() {
        return Err(crate::ierr!(
            "没有已准备的安装（请重新下载）",
            "No prepared install found (download it again)"
        ));
    }
    let raw = std::fs::read_to_string(staged.join("aio.app.json")).map_err(|e| e.to_string())?;
    let manifest = AppManifest::parse(&raw)?;
    if manifest.id != app_id || manifest.version != version {
        return Err(crate::ierr!(
            "暂存目录与要安装的版本不一致",
            "The staged bundle does not match the version being installed"
        ));
    }
    // Grants must be a subset of what the app declared; an unknown capability in the
    // request is a bug or an attack, never something to persist.
    let mut granted: Vec<String> = Vec::new();
    for capability in capabilities {
        if !manifest.capabilities.contains(capability) {
            return Err(crate::ierr!(
                "能力未被微应用声明: {}",
                "The app did not declare this capability: {}",
                capability
            ));
        }
        if !granted.contains(capability) {
            granted.push(capability.clone());
        }
    }

    let digest = std::fs::read_to_string(app_staging.join(format!("{version}.digest.json")))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| {
            value
                .get("digest")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();

    let dest = state.bundle_dir(app_id, version)?;
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    match std::fs::rename(&staged, &dest) {
        Ok(()) => {}
        Err(_) => {
            // Cross-device fallback (staging and apps live under the same root, so this is
            // only a safety net for unusual mounts).
            copy_dir_all(&staged, &dest)?;
            let _ = std::fs::remove_dir_all(&staged);
        }
    }
    let _ = std::fs::remove_file(app_staging.join(format!("{version}.digest.json")));
    // `rename` moved the version directory out; the app folder is empty now.
    let _ = std::fs::remove_dir(&app_staging);

    {
        let conn = db_state.0.lock();
        let names = serde_json::to_string(&manifest.name).map_err(|e| e.to_string())?;
        let declared = serde_json::to_string(&manifest.capabilities).map_err(|e| e.to_string())?;
        let at = super::now_secs();
        conn.execute(
            "INSERT INTO installed_apps
                (id, version, name_json, manifest_json, capabilities_json, ui_mode,
                 enabled, source, digest, installed_at, disabled_reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'registry', ?7, ?8, NULL)
             ON CONFLICT(id) DO UPDATE SET
                version = excluded.version,
                name_json = excluded.name_json,
                manifest_json = excluded.manifest_json,
                capabilities_json = excluded.capabilities_json,
                ui_mode = excluded.ui_mode,
                enabled = 1,
                source = excluded.source,
                digest = excluded.digest,
                installed_at = excluded.installed_at,
                disabled_reason = NULL",
            rusqlite::params![
                app_id,
                version,
                names,
                raw,
                declared,
                manifest.ui.mode.as_str(),
                digest,
                at
            ],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM app_grants WHERE app_id = ?1",
            rusqlite::params![app_id],
        )
        .map_err(|e| e.to_string())?;
        for capability in &granted {
            conn.execute(
                "INSERT OR IGNORE INTO app_grants (app_id, capability, granted_at)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![app_id, capability, at],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    super::cleanup_other_versions(state, app_id, version);
    let row = {
        let conn = db_state.0.lock();
        super::read_row(&conn, app_id)?
    };
    let Some(row) = row else {
        return Err(crate::ierr!(
            "安装后读取微应用记录失败",
            "Failed to read the app record after install"
        ));
    };
    Ok(super::to_view(row, state))
}

/// Recursive copy used only when `rename` crosses a filesystem boundary.
fn copy_dir_all(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use ring::signature::KeyPair as _;

    fn keypair() -> (Vec<u8>, ring::signature::Ed25519KeyPair, Vec<u8>) {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).expect("generate");
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("pair");
        let public = pair.public_key().as_ref().to_vec();
        (pkcs8.as_ref().to_vec(), pair, public)
    }

    fn payload_json() -> Vec<u8> {
        serde_json::json!({
            "updatedAt": "2026-11-23T00:00:00Z",
            "apps": [{
                "id": "io.aio.hello-echo",
                "version": "0.1.0",
                "manifest": {
                    "id": "io.aio.hello-echo",
                    "name": { "en-US": "Hello Echo" },
                    "version": "0.1.0",
                    "entry": "index.html",
                    "ui": { "mode": "canvas" },
                    "capabilities": ["storage.kv"]
                },
                "artifact": { "url": "hello-echo-0.1.0.zip", "sha256": "a".repeat(64) }
            }],
            "revoked": []
        })
        .to_string()
        .into_bytes()
    }

    fn envelope(payload: &[u8], signature: Option<&[u8]>) -> Vec<u8> {
        let mut value = serde_json::json!({
            "schema": 1,
            "payload": base64::engine::general_purpose::STANDARD.encode(payload),
        });
        if let Some(signature) = signature {
            value["signature"] =
                Value::String(base64::engine::general_purpose::STANDARD.encode(signature));
        }
        serde_json::to_vec(&value).expect("envelope")
    }

    /// Remote registries must be signed; a wrong key is refused; the right key parses.
    #[test]
    fn signature_rules_are_enforced() {
        let (_pkcs8, pair, public) = keypair();
        let payload = payload_json();
        let signature = pair.sign(&payload);

        let signed = envelope(&payload, Some(signature.as_ref()));
        assert!(parse_registry(&signed, Some(&public), true).is_ok());

        let other = keypair();
        let err = parse_registry(&signed, Some(&other.2), true).expect_err("wrong key");
        assert!(err.contains("签名"));

        let unsigned = envelope(&payload, None);
        assert!(parse_registry(&unsigned, None, true).is_err());
        // A local registry may be unsigned.
        assert!(parse_registry(&unsigned, None, false).is_ok());
    }

    /// The artifact hash must be 64 hex characters; a sloppy index is rejected outright.
    #[test]
    fn malformed_artifact_hash_is_rejected() {
        let payload = serde_json::json!({
            "updatedAt": "",
            "apps": [{
                "id": "io.a.bad",
                "version": "0.1.0",
                "manifest": {
                    "id": "io.a.bad",
                    "name": { "en-US": "Bad" },
                    "version": "0.1.0",
                    "entry": "index.html",
                    "ui": { "mode": "canvas" },
                    "capabilities": []
                },
                "artifact": { "url": "x.zip", "sha256": "abc" }
            }],
            "revoked": []
        })
        .to_string()
        .into_bytes();
        let err = parse_registry(&envelope(&payload, None), None, false).expect_err("bad hash");
        assert!(err.contains("artifact") || err.contains("哈希"));

        // 64 characters that are not hex must be rejected too: the old check
        // compared the digest with itself and let this shape through.
        let payload = serde_json::json!({
            "updatedAt": "",
            "apps": [{
                "id": "io.a.bad",
                "version": "0.1.0",
                "manifest": {
                    "id": "io.a.bad",
                    "name": { "en-US": "Bad" },
                    "version": "0.1.0",
                    "entry": "index.html",
                    "ui": { "mode": "canvas" },
                    "capabilities": []
                },
                "artifact": { "url": "x.zip", "sha256": "z".repeat(64) }
            }],
            "revoked": []
        })
        .to_string()
        .into_bytes();
        let err = parse_registry(&envelope(&payload, None), None, false)
            .expect_err("non-hex 64-char hash");
        assert!(err.contains("artifact") || err.contains("哈希"));
    }

    /// Zip entries may not escape the staging directory or carry executables.
    #[test]
    fn extraction_rejects_unsafe_entries() {
        use std::io::Write as _;
        let dir =
            std::env::temp_dir().join(format!("aio-registry-x-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let build = |name: &str| -> Vec<u8> {
            let mut cursor = std::io::Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut cursor);
                let options = zip::write::SimpleFileOptions::default();
                writer.start_file(name, options).expect("start");
                writer.write_all(b"data").expect("write");
                writer.finish().expect("finish");
            }
            cursor.into_inner()
        };
        let dest = dir.join("out");
        assert!(extract_artifact(&build("index.html"), &dest).is_ok());
        assert!(extract_artifact(&build("../escape.html"), &dir.join("out2")).is_err());
        assert!(extract_artifact(&build("payload.exe"), &dir.join("out3")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A version-only revocation matches; an unrelated app is left alone.
    #[test]
    fn revocation_matching_targets_id_and_digest_or_version() {
        let payload = IndexPayload {
            updated_at: String::new(),
            apps: Vec::new(),
            revoked: vec![RevokedEntry {
                id: "io.a.one".to_string(),
                version: Some("0.1.0".to_string()),
                digest: None,
                reason: Some("malicious".to_string()),
            }],
        };
        assert!(revocations_for(&payload, "io.a.one", "unused", "0.1.0").is_some());
        assert!(revocations_for(&payload, "io.a.one", "unused", "0.2.0").is_none());
        assert!(revocations_for(&payload, "io.b.two", "unused", "0.1.0").is_none());
    }

    /// Catalog merge exposes the installed version, update availability and revocation.
    #[test]
    fn catalog_marks_updates_and_revocations() {
        let payload = IndexPayload {
            updated_at: "2026-11-23".to_string(),
            apps: vec![IndexApp {
                id: "io.a.one".to_string(),
                version: "0.2.0".to_string(),
                manifest: AppManifest::parse(
                    &serde_json::json!({
                        "id": "io.a.one",
                        "name": { "en-US": "One" },
                        "version": "0.2.0",
                        "entry": "index.html",
                        "ui": { "mode": "canvas" },
                        "capabilities": ["storage.kv"]
                    })
                    .to_string(),
                )
                .expect("manifest"),
                artifact: Artifact {
                    url: "a.zip".to_string(),
                    sha256: "b".repeat(64),
                    size: Some(10),
                },
            }],
            revoked: Vec::new(),
        };
        let mut installed = BTreeMap::new();
        installed.insert(
            "io.a.one".to_string(),
            InstalledSnapshot {
                version: "0.1.0".to_string(),
                digest: "d".repeat(64),
                enabled: true,
                disabled_reason: None,
            },
        );
        let entries = catalog_from_index(&payload, &installed);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].installed_version.as_deref(), Some("0.1.0"));
        assert!(entries[0].can_update);
        assert!(!entries[0].revoked);
    }

    /// Entry id/version become staging directory names; traversal shapes must be rejected
    /// even when the embedded manifest is valid on its own.
    #[test]
    fn parse_registry_rejects_entry_path_segments() {
        let payload =
            |entry_id: &str, entry_version: &str, manifest_id: &str, manifest_version: &str| {
                serde_json::json!({
                    "updatedAt": "",
                    "apps": [{
                        "id": entry_id,
                        "version": entry_version,
                        "manifest": {
                            "id": manifest_id,
                            "name": { "en-US": "Bad" },
                            "version": manifest_version,
                            "entry": "index.html",
                            "ui": { "mode": "canvas" },
                            "capabilities": []
                        },
                        "artifact": { "url": "x.zip", "sha256": "a".repeat(64) }
                    }],
                    "revoked": []
                })
                .to_string()
                .into_bytes()
            };

        // Case A: traversal id in the index entry while the manifest id is valid.
        let bad_id = payload("../escape", "0.1.0", "io.a.bad", "0.1.0");
        assert!(parse_registry(&envelope(&bad_id, None), None, false).is_err());

        // Case B: traversal version in the index entry while the manifest version is valid.
        let bad_version = payload("io.a.bad", "1.0.0-../../escape", "io.a.bad", "0.1.0");
        assert!(parse_registry(&envelope(&bad_version, None), None, false).is_err());

        // A consistent entry still parses.
        let normal = payload("io.a.bad", "0.1.0", "io.a.bad", "0.1.0");
        assert!(parse_registry(&envelope(&normal, None), None, false).is_ok());
    }
}
