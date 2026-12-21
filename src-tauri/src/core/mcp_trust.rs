//! Trust gate for project-level MCP configs (defense-in-depth layer for
//! P0-1 / MCP-1).
//!
//! Threat model: a cloned repository may ship its own
//! `.aio/mcp-servers.json` (`autoStart: true` plus arbitrary stdio command /
//! http url). Trust marks must live **outside the repository** (in the app
//! data directory), otherwise a malicious repo could self-declare trust.
//!
//! The key is (normalized project path, server_id); the value is a config
//! fingerprint — the SHA-256 of the transport's canonical JSON. Any change
//! to the repo content (different command / args / env / url / headers)
//! invalidates the match automatically and requires re-confirmation. The
//! `BTreeMap` ordering guarantees that reordering env/headers keys produces
//! no different fingerprint.
//!
//! Since 2026-12 the same store also carries whole-file confirmations for
//! `.aio/permissions.json` (the `permissions` key space: normalized project
//! path → rule-content fingerprint). Repository-supplied Allow rules take
//! part in permission decisions only after a one-time host confirmation;
//! Deny (and Ask) rules are always immediately effective — a repository can
//! only tighten, never loosen. Both key spaces share one file but separate
//! maps, without interference.

use crate::core::fs_util;
use crate::core::models::McpServerConfig;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const TRUST_FILE: &str = "mcp-trust.json";

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
struct TrustFile {
    #[serde(default)]
    version: u32,
    /// normalized project path → (server_id → config fingerprint)
    #[serde(default)]
    entries: BTreeMap<String, BTreeMap<String, String>>,
    /// normalized project path → `.aio/permissions.json` rule fingerprint
    /// (whole-file one-time confirmation; any rule change mismatches the
    /// fingerprint and returns the file to pending)
    #[serde(default)]
    permissions: BTreeMap<String, String>,
    /// normalized project path → fingerprints of individually confirmed
    /// single Allow rules (approval-derived writes; see plan 012). A rule
    /// trusted on its own content never vouches for the rest of the file.
    #[serde(default)]
    permissions_rules: BTreeMap<String, Vec<String>>,
}

/// Fingerprint of a project-level server config: covers only the fields that
/// decide "what runs / where it connects" (the whole transport); display and
/// assembly fields like id / autoStart / enabledTools stay out.
pub fn config_fingerprint(cfg: &McpServerConfig) -> String {
    // McpTransport is a plain derived Serialize (String/Vec/BTreeMap fields);
    // serde cannot fail here. If a non-string-keyed map is ever introduced,
    // this becomes a real error path - revisit then.
    let canonical =
        serde_json::to_string(&cfg.transport).expect("serde cannot fail: plain derived Serialize");
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Project path normalization (part of the trust key): physical path
/// preferred, fall back to the input verbatim on failure.
fn normalize_project_key(project_path: &str) -> String {
    std::fs::canonicalize(project_path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| project_path.to_string())
}

/// Trust store (`$APPDATA/mcp-trust.json`, atomic writes).
pub struct McpTrustStore {
    path: PathBuf,
}

/// Process-wide mutex serializing read-modify-write cycles on the trust file
/// (same pattern as secure_store's FALLBACK_MUTEX). Without it, two
/// concurrent `set_trusted` calls race last-write-wins → trust records
/// silently lost (the failure falls back to "untrusted" — fail-safe, but
/// the user's action is wasted).
fn trust_write_mutex() -> &'static std::sync::Mutex<()> {
    static M: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(()))
}

impl McpTrustStore {
    /// Opens (or lazily creates) the trust store in the app data directory.
    pub fn open(app_data: &Path) -> Self {
        Self {
            path: app_data.join(TRUST_FILE),
        }
    }

    /// Corrupt / missing files count as an empty store (fail-open to "all
    /// untrusted", never panic).
    fn load(&self) -> TrustFile {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self, file: &TrustFile) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
        fs_util::atomic_write(&self.path, &bytes).map_err(|e| e.to_string())
    }

    /// Whether this project-level server's trust is confirmed (the
    /// fingerprint must match exactly; config changes invalidate it).
    pub fn is_trusted(&self, project_path: &str, server_id: &str, fingerprint: &str) -> bool {
        let key = normalize_project_key(project_path);
        self.load()
            .entries
            .get(&key)
            .and_then(|servers| servers.get(server_id))
            .is_some_and(|fp| fp == fingerprint)
    }

    /// Records trust (atomic write; the process lock is held through the
    /// read-modify-write to prevent concurrent lost updates).
    pub fn set_trusted(
        &self,
        project_path: &str,
        server_id: &str,
        fingerprint: &str,
    ) -> Result<(), String> {
        let _guard = trust_write_mutex()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = normalize_project_key(project_path);
        let mut file = self.load();
        file.version = 1;
        file.entries
            .entry(key)
            .or_default()
            .insert(server_id.to_string(), fingerprint.to_string());
        self.save(&file)
    }

    /// Removes one server's trust entry under a project (called when the
    /// server is deleted; missing entries are a no-op; the process lock is
    /// held through the read-modify-write to prevent concurrent lost
    /// updates).
    pub fn remove_trust(&self, project_path: &str, server_id: &str) -> Result<(), String> {
        let _guard = trust_write_mutex()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = normalize_project_key(project_path);
        let mut file = self.load();
        let Some(servers) = file.entries.get_mut(&key) else {
            return Ok(());
        };
        if servers.remove(server_id).is_none() {
            return Ok(());
        }
        if servers.is_empty() {
            file.entries.remove(&key);
        }
        self.save(&file)
    }

    /// Whether the project's `.aio/permissions.json` has been confirmed by
    /// the host (the fingerprint must match exactly; rule changes
    /// invalidate it). Same store as server trust, different key space.
    pub fn is_permissions_trusted(&self, project_path: &str, fingerprint: &str) -> bool {
        let key = normalize_project_key(project_path);
        self.load()
            .permissions
            .get(&key)
            .is_some_and(|fp| fp == fingerprint)
    }

    /// Records the confirmation fingerprint of the project's
    /// `.aio/permissions.json` (atomic write; the process lock is held
    /// through the read-modify-write to prevent concurrent lost updates).
    /// The repository file never takes this path — only the host
    /// confirmation command and host-authorized rewrites (an approval's
    /// "always allow") do.
    pub fn set_permissions_trusted(
        &self,
        project_path: &str,
        fingerprint: &str,
    ) -> Result<(), String> {
        let _guard = trust_write_mutex()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = normalize_project_key(project_path);
        let mut file = self.load();
        file.version = 1;
        file.permissions.insert(key, fingerprint.to_string());
        self.save(&file)
    }

    /// Whether this single Allow rule was individually confirmed (an
    /// approval-derived write). Kept in a separate key space from the
    /// whole-file fingerprint so one confirmed rule never vouches for the
    /// rest of a repo-shipped file.
    pub fn is_permission_rule_trusted(&self, project_path: &str, rule_fp: &str) -> bool {
        let key = normalize_project_key(project_path);
        self.load()
            .permissions_rules
            .get(&key)
            .is_some_and(|fps| fps.iter().any(|fp| fp == rule_fp))
    }

    /// Records an individually confirmed rule fingerprint (approval-derived).
    pub fn set_permission_rule_trusted(
        &self,
        project_path: &str,
        rule_fp: &str,
    ) -> Result<(), String> {
        let _guard = trust_write_mutex()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = normalize_project_key(project_path);
        let mut file = self.load();
        file.version = 1;
        let fps = file.permissions_rules.entry(key).or_default();
        if !fps.iter().any(|fp| fp == rule_fp) {
            fps.push(rule_fp.to_string());
        }
        self.save(&file)
    }

    /// Removes a per-rule confirmation (the rule left the file — e.g. its
    /// MCP server was deleted); missing entries are fine.
    pub fn remove_permission_rule_trusted(
        &self,
        project_path: &str,
        rule_fp: &str,
    ) -> Result<(), String> {
        let _guard = trust_write_mutex()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = normalize_project_key(project_path);
        let mut file = self.load();
        if let Some(fps) = file.permissions_rules.get_mut(&key) {
            fps.retain(|fp| fp != rule_fp);
            if fps.is_empty() {
                file.permissions_rules.remove(&key);
            }
        }
        self.save(&file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::models::{McpServerConfig, McpTransport};
    use std::collections::BTreeMap;

    fn stdio_server(command: &str) -> McpServerConfig {
        let mut env = BTreeMap::new();
        env.insert("K".to_string(), "V".to_string());
        McpServerConfig {
            id: "srv".into(),
            display_name: "Server".into(),
            transport: McpTransport::Stdio {
                command: command.into(),
                args: vec!["--serve".into()],
                env,
                cwd: None,
            },
            enabled_tools: vec![],
            auto_start: false,
            has_stored_secret: false,
            trusted: false,
            from_catalog: None,
        }
    }

    fn temp_store(tag: &str) -> (McpTrustStore, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("aio-mcp-trust-{}-{}", tag, std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时目录失败");
        (McpTrustStore::open(&dir), dir)
    }

    #[test]
    fn fingerprint_is_deterministic_and_env_order_insensitive() {
        let a = stdio_server("node");
        let b = stdio_server("node");
        assert_eq!(config_fingerprint(&a), config_fingerprint(&b));
        // Non-execution fields like autoStart stay out of the fingerprint
        let mut c = stdio_server("node");
        c.auto_start = true;
        assert_eq!(config_fingerprint(&a), config_fingerprint(&c));
    }

    #[test]
    fn fingerprint_changes_when_command_changes() {
        let a = stdio_server("node");
        let b = stdio_server("powershell");
        assert_ne!(config_fingerprint(&a), config_fingerprint(&b));
    }

    #[test]
    fn trust_round_trip_and_fingerprint_mismatch() {
        let (store, dir) = temp_store("roundtrip");
        let fp = config_fingerprint(&stdio_server("node"));
        assert!(!store.is_trusted("/proj", "srv", &fp));
        store
            .set_trusted("/proj", "srv", &fp)
            .expect("写入信任失败");
        assert!(store.is_trusted("/proj", "srv", &fp));
        // Same id with a different fingerprint (repo changed the command)
        // → untrusted
        assert!(!store.is_trusted("/proj", "srv", "deadbeef"));
        // Different projects do not affect each other
        assert!(!store.is_trusted("/other", "srv", &fp));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_trust_file_treated_as_untrusted_everywhere() {
        let (store, dir) = temp_store("corrupt");
        std::fs::write(dir.join(TRUST_FILE), "not json at all").expect("准备坏文件失败");
        assert!(!store.is_trusted("/proj", "srv", "any"));
        // set_trusted rewrites the whole file, so a corrupt file self-heals
        store
            .set_trusted("/proj", "srv", "fp")
            .expect("覆盖坏文件失败");
        assert!(store.is_trusted("/proj", "srv", "fp"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn remove_trust_drops_only_the_named_entry() {
        let (store, dir) = temp_store("remove");
        store.set_trusted("/proj", "a", "fa").expect("写入 a 失败");
        store.set_trusted("/proj", "b", "fb").expect("写入 b 失败");
        store
            .set_trusted("/other", "a", "fa")
            .expect("写入 other 失败");
        // Removing an existing entry → other entries of the same project and
        // other projects are unaffected
        store.remove_trust("/proj", "a").expect("删除失败");
        assert!(!store.is_trusted("/proj", "a", "fa"));
        assert!(store.is_trusted("/proj", "b", "fb"));
        assert!(store.is_trusted("/other", "a", "fa"));
        // Missing entries / unknown projects → no-op, no error
        store.remove_trust("/proj", "a").expect("重复删除应 no-op");
        store
            .remove_trust("/never-existed", "x")
            .expect("未知项目应 no-op");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn permissions_trust_round_trip_and_content_change_revokes() {
        let (store, dir) = temp_store("perm-roundtrip");
        assert!(!store.is_permissions_trusted("/proj", "fp1"));
        store
            .set_permissions_trusted("/proj", "fp1")
            .expect("写入 permissions 信任失败");
        assert!(store.is_permissions_trusted("/proj", "fp1"));
        // Rule content change (new fingerprint) → auto-revoked; different
        // projects do not affect each other
        assert!(!store.is_permissions_trusted("/proj", "fp2"));
        assert!(!store.is_permissions_trusted("/other", "fp1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn permissions_trust_is_independent_of_server_entries() {
        let (store, dir) = temp_store("perm-independence");
        store
            .set_trusted("/proj", "srv", "srv-fp")
            .expect("写入 server 信任失败");
        store
            .set_permissions_trusted("/proj", "perm-fp")
            .expect("写入 permissions 信任失败");
        assert!(store.is_trusted("/proj", "srv", "srv-fp"));
        assert!(store.is_permissions_trusted("/proj", "perm-fp"));
        // Removing a server trust entry does not affect the permissions
        // confirmation (different key spaces)
        store
            .remove_trust("/proj", "srv")
            .expect("删除 server 信任失败");
        assert!(!store.is_trusted("/proj", "srv", "srv-fp"));
        assert!(store.is_permissions_trusted("/proj", "perm-fp"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
