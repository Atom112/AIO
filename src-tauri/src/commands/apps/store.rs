//! Per-app data store (`apps.db` + `<app_data>/appdata/<appId>/`).
//!
//! Micro-apps are independent of the host's data: nothing they store is written into
//! `chat_history.db`, the memory index, cloud sync or export. They get their own SQLite
//! file, and every statement is composed here with the `app_id` taken from the host's
//! session — an app can never name another app's namespace because it never passes an id.
//!
//! Deliberate boundaries:
//! - Separate connection/database file: never `ATTACH`ed to the main connection, so a
//!   cross-database transaction cannot quietly couple the two boundaries.
//! - KV-only for M0: documents/vectors arrive with `storage.file` / `vector.self`.
//! - Quotas are enforced on write, not by trusting the app.

use parking_lot::Mutex;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Largest single KV value. A micro-app is a workbench, not a blob store.
pub(crate) const MAX_KV_VALUE_BYTES: usize = 256 * 1024;
/// Largest key (it is an index value and a debug label).
pub(crate) const MAX_KV_KEY_BYTES: usize = 256;
/// Per-app storage ceiling for M0 (KV only; blobs are counted once `storage.file` lands).
pub(crate) const MAX_APP_BYTES: i64 = 500 * 1024 * 1024;

/// Largest single file an app may store or import.
pub(crate) const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// One app-owned file as the app sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppFileEntry {
    pub name: String,
    pub size: i64,
    pub modified_at: i64,
}

/// One KV entry returned to the host/app.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppKvEntry {
    pub key: String,
    pub value: String,
    pub updated_at: i64,
}

/// Owns the apps database handle plus the on-disk layout for app-owned data.
pub struct AppsStore {
    db: Mutex<Connection>,
    root: PathBuf,
}

impl AppsStore {
    /// Opens (and initializes) `<app_data>/appdata/apps.db`.
    ///
    /// WAL + busy timeout mirror the main database tuning: a canvas app may write while
    /// the host reads, and neither should see `SQLITE_BUSY` from a plain page render.
    pub fn init(app_data_dir: &Path) -> Result<Self, String> {
        let root = app_data_dir.join("appdata");
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let conn = Connection::open(root.join("apps.db")).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS app_meta (
                app_id TEXT PRIMARY KEY,
                schema_version INTEGER NOT NULL DEFAULT 1,
                bytes_used INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS app_kv (
                app_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (app_id, key)
             );
             CREATE TABLE IF NOT EXISTS app_vectors (
                app_id TEXT NOT NULL,
                doc_id TEXT NOT NULL,
                text TEXT NOT NULL,
                embedding BLOB NOT NULL,
                dim INTEGER NOT NULL,
                meta TEXT,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (app_id, doc_id)
             );",
        )
        .map_err(|e| e.to_string())?;
        // Self-heal byte accounting: older builds counted characters (SQLite
        // LENGTH on TEXT) but added bytes, so repeated CJK overwrites inflated
        // bytes_used and deletes undercounted. The sweep runs once per launch
        // and is O(keys); quota values are bytes everywhere after this.
        conn.execute(
            "UPDATE app_meta
                SET bytes_used = (
                  SELECT COALESCE(SUM(LENGTH(CAST(value AS BLOB))), 0)
                    FROM app_kv
                   WHERE app_kv.app_id = app_meta.app_id
                )",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            db: Mutex::new(conn),
            root,
        })
    }

    /// Directory holding one app's blobs (`appdata/<appId>/`), created on demand.
    ///
    /// Only exercised by tests until `storage.file` lands (M1): the path layout is fixed
    /// now so uninstall semantics stay true.
    #[cfg(test)]
    pub(crate) fn app_dir(&self, app_id: &str) -> Result<PathBuf, String> {
        let dir = self.app_root(app_id)?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }

    /// Validated per-app directory under the store root. Every id that reaches a
    /// filesystem join goes through here: a traversal-shaped id must be refused
    /// before the join, never after (the store must not depend on command-layer
    /// discipline).
    fn app_root(&self, app_id: &str) -> Result<PathBuf, String> {
        if !super::manifest::is_valid_app_id(app_id) {
            return Err(crate::ierr!(
                "非法的应用 ID: {}",
                "Illegal app id: {}",
                app_id
            ));
        }
        Ok(self.root.join(app_id))
    }

    /// Ensures the per-app bookkeeping row exists (called on first use, not on install,
    /// so an app that never stores anything leaves no row behind).
    fn ensure_meta(&self, conn: &Connection, app_id: &str) -> Result<(), String> {
        conn.execute(
            "INSERT INTO app_meta (app_id, schema_version, bytes_used, created_at)
             VALUES (?1, 1, 0, ?2)
             ON CONFLICT(app_id) DO NOTHING",
            params![app_id, now()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Reads one key inside the app's namespace.
    pub(crate) fn kv_get(&self, app_id: &str, key: &str) -> Result<Option<AppKvEntry>, String> {
        validate_kv_key(key)?;
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare("SELECT key, value, updated_at FROM app_kv WHERE app_id = ?1 AND key = ?2")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query(params![app_id, key])
            .map_err(|e| e.to_string())?;
        let row = rows.next().map_err(|e| e.to_string())?;
        Ok(row.map(|row| AppKvEntry {
            key: row.get(0).unwrap_or_default(),
            value: row.get(1).unwrap_or_default(),
            updated_at: row.get(2).unwrap_or(0),
        }))
    }

    /// Writes one key inside the app's namespace, enforcing value and quota limits.
    pub(crate) fn kv_set(&self, app_id: &str, key: &str, value: &str) -> Result<i64, String> {
        validate_kv_key(key)?;
        if value.len() > MAX_KV_VALUE_BYTES {
            return Err(crate::ierr!(
                "存储值超限（{} 字节 > {} 字节）",
                "Stored value too large ({} bytes > {} bytes)",
                value.len(),
                MAX_KV_VALUE_BYTES
            ));
        }
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        self.ensure_meta(&tx, app_id)?;

        let previous: i64 = tx
            .query_row(
                "SELECT LENGTH(CAST(value AS BLOB)) FROM app_kv WHERE app_id = ?1 AND key = ?2",
                params![app_id, key],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let used: i64 = tx
            .query_row(
                "SELECT bytes_used FROM app_meta WHERE app_id = ?1",
                params![app_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let next_used = used - previous + value.len() as i64;
        if next_used > MAX_APP_BYTES {
            return Err(crate::ierr!(
                "微应用存储已满（上限 {} MB）",
                "App storage is full (limit {} MB)",
                MAX_APP_BYTES / (1024 * 1024)
            ));
        }

        let at = now();
        tx.execute(
            "INSERT INTO app_kv (app_id, key, value, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(app_id, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![app_id, key, value, at],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE app_meta SET bytes_used = ?2 WHERE app_id = ?1",
            params![app_id, next_used],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(at)
    }

    /// Deletes one key; returns whether it existed.
    pub(crate) fn kv_delete(&self, app_id: &str, key: &str) -> Result<bool, String> {
        validate_kv_key(key)?;
        let conn = self.db.lock();
        let removed = conn
            .execute(
                "DELETE FROM app_kv WHERE app_id = ?1 AND key = ?2",
                params![app_id, key],
            )
            .map_err(|e| e.to_string())?;
        if removed > 0 {
            let _ = conn.execute(
                "UPDATE app_meta
                    SET bytes_used = (SELECT COALESCE(SUM(LENGTH(CAST(value AS BLOB))), 0) FROM app_kv WHERE app_id = ?1)
                  WHERE app_id = ?1",
                params![app_id],
            );
        }
        Ok(removed > 0)
    }

    /// Lists the app's own keys (prefix-filtered), never another namespace's.
    ///
    /// The prefix is used as a literal prefix (`%`/`_` inside it are escaped) so an app
    /// cannot turn its own listing into a wildcard scan by accident.
    pub(crate) fn kv_list(&self, app_id: &str, prefix: &str) -> Result<Vec<AppKvEntry>, String> {
        let pattern = format!(
            "{}%",
            prefix
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT key, value, updated_at FROM app_kv
                  WHERE app_id = ?1 AND key LIKE ?2 ESCAPE '\\'
                  ORDER BY key LIMIT 2000",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![app_id, pattern], |row| {
                Ok(AppKvEntry {
                    key: row.get(0)?,
                    value: row.get(1)?,
                    updated_at: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    // ----- App-owned vectors (`vector.self`) -----
    //
    // Vectors are f32 little-endian blobs keyed by `doc_id`; search is brute-force cosine
    // inside the app's namespace only. Embeddings come from the app (normally via
    // `ai/embed`), so the host never decides what is indexed on the app's behalf.

    /// Stores (or replaces) one document vector.
    pub(crate) fn vector_upsert(
        &self,
        app_id: &str,
        doc_id: &str,
        text: &str,
        vector: &[f32],
        meta: Option<&str>,
    ) -> Result<(), String> {
        if doc_id.is_empty() || doc_id.len() > 120 || doc_id.contains('\0') {
            return Err(crate::ierr!("文档 ID 非法", "Invalid document id"));
        }
        if vector.is_empty() || vector.len() > 4096 {
            return Err(crate::ierr!(
                "向量维度必须在 1-4096 之间",
                "Vector dimension must be within 1-4096"
            ));
        }
        if text.len() > 64 * 1024 {
            return Err(crate::ierr!(
                "文档文本超限",
                "The document text is too large"
            ));
        }
        let blob = vector
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<u8>>();
        let conn = self.db.lock();
        conn.execute(
            "INSERT INTO app_vectors (app_id, doc_id, text, embedding, dim, meta, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(app_id, doc_id) DO UPDATE SET
                text = excluded.text,
                embedding = excluded.embedding,
                dim = excluded.dim,
                meta = excluded.meta,
                updated_at = excluded.updated_at",
            params![app_id, doc_id, text, blob, vector.len() as i64, meta, now()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Cosine-similarity search inside one app's namespace.
    pub(crate) fn vector_query(
        &self,
        app_id: &str,
        query: &[f32],
        top_k: usize,
    ) -> Result<Vec<(String, String, f64)>, String> {
        if query.is_empty() || query.len() > 4096 {
            return Err(crate::ierr!(
                "查询向量维度非法",
                "Invalid query vector dimension"
            ));
        }
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT doc_id, text, embedding, dim FROM app_vectors
                  WHERE app_id = ?1 AND dim = ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![app_id, query.len() as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let query_norm = query.iter().map(|v| v * v).sum::<f32>().sqrt();
        let mut scored: Vec<(String, String, f64)> = Vec::new();
        for row in rows.flatten() {
            let (doc_id, text, blob) = row;
            let vector = bytes_to_f32(&blob);
            if vector.len() != query.len() {
                continue;
            }
            let dot: f32 = query.iter().zip(&vector).map(|(a, b)| a * b).sum();
            let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt() * query_norm;
            let score = if norm > 0.0 { dot / norm } else { 0.0 };
            scored.push((doc_id, text, score as f64));
        }
        scored.sort_by(|left, right| right.2.total_cmp(&left.2));
        scored.truncate(top_k.clamp(1, 100));
        Ok(scored)
    }

    /// Deletes one document vector; returns whether it existed.
    pub(crate) fn vector_delete(&self, app_id: &str, doc_id: &str) -> Result<bool, String> {
        let conn = self.db.lock();
        let removed = conn
            .execute(
                "DELETE FROM app_vectors WHERE app_id = ?1 AND doc_id = ?2",
                params![app_id, doc_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(removed > 0)
    }

    /// Lists the app's indexed documents (no embeddings; they can be large).
    pub(crate) fn vector_list(&self, app_id: &str) -> Result<Vec<(String, String, i64)>, String> {
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT doc_id, text, dim FROM app_vectors WHERE app_id = ?1 ORDER BY updated_at DESC LIMIT 1000",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![app_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    // ----- App-owned files (`storage.file`) -----
    //
    // Files live under `<appdata>/<appId>/files/`. Names are flat (no separators) so a name
    // can never escape the directory, and the quota is enforced on write by summing the
    // directory. Binary content is carried as base64 because the bridge is JSON.

    /// Directory holding one app's files, created on demand.
    pub(crate) fn files_dir(&self, app_id: &str) -> Result<PathBuf, String> {
        let dir = self.app_root(app_id)?.join("files");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }

    fn file_path(&self, app_id: &str, name: &str) -> Result<PathBuf, String> {
        validate_file_name(name)?;
        Ok(self.files_dir(app_id)?.join(name))
    }

    /// Bytes currently stored for one app (files plus KV), for quota reporting.
    pub(crate) fn bytes_used(&self, app_id: &str) -> i64 {
        let mut total = 0i64;
        if let Ok(dir) = self.files_dir(app_id) {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if let Ok(meta) = entry.metadata() {
                        if meta.is_file() {
                            total += meta.len() as i64;
                        }
                    }
                }
            }
        }
        let conn = self.db.lock();
        let kv: i64 = conn
            .query_row(
                "SELECT bytes_used FROM app_meta WHERE app_id = ?1",
                params![app_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        total + kv
    }

    /// Writes (or replaces) one file, enforcing the per-app quota.
    pub(crate) fn file_write(&self, app_id: &str, name: &str, bytes: &[u8]) -> Result<i64, String> {
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(crate::ierr!(
                "文件超限（{} 字节 > {} 字节）",
                "File too large ({} bytes > {} bytes)",
                bytes.len(),
                MAX_FILE_BYTES
            ));
        }
        let path = self.file_path(app_id, name)?;
        let previous = std::fs::metadata(&path)
            .map(|m| m.len() as i64)
            .unwrap_or(0);
        let used = self.bytes_used(app_id) - previous;
        if used + bytes.len() as i64 > MAX_APP_BYTES {
            return Err(crate::ierr!(
                "微应用存储已满（上限 {} MB）",
                "App storage is full (limit {} MB)",
                MAX_APP_BYTES / (1024 * 1024)
            ));
        }
        crate::core::fs_util::atomic_write(&path, bytes).map_err(|e| e.to_string())?;
        Ok(bytes.len() as i64)
    }

    /// Reads one file back.
    pub(crate) fn file_read(&self, app_id: &str, name: &str) -> Result<Vec<u8>, String> {
        let path = self.file_path(app_id, name)?;
        let meta = std::fs::metadata(&path)
            .map_err(|_| crate::ierr!("文件不存在: {}", "File does not exist: {}", name))?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return Err(crate::ierr!("文件不可读", "The file cannot be read"));
        }
        std::fs::read(&path).map_err(|e| e.to_string())
    }

    /// Lists one app's files (newest first).
    pub(crate) fn file_list(&self, app_id: &str) -> Result<Vec<AppFileEntry>, String> {
        let dir = self.files_dir(app_id)?;
        let mut entries: Vec<AppFileEntry> = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|entry| {
                let meta = entry.metadata().ok()?;
                if !meta.is_file() {
                    return None;
                }
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                Some(AppFileEntry {
                    name: entry.file_name().to_string_lossy().to_string(),
                    size: meta.len() as i64,
                    modified_at: modified,
                })
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.modified_at));
        Ok(entries)
    }

    /// Deletes one file; returns whether it existed.
    pub(crate) fn file_delete(&self, app_id: &str, name: &str) -> Result<bool, String> {
        let path = self.file_path(app_id, name)?;
        if !path.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Copies a user-selected file into the app's storage under a flat name.
    pub(crate) fn import_file(
        &self,
        app_id: &str,
        source: &Path,
        name: Option<&str>,
    ) -> Result<AppFileEntry, String> {
        let meta = std::fs::metadata(source).map_err(|e| {
            crate::ierr!(
                "无法读取所选文件: {}",
                "Cannot read the selected file: {}",
                e
            )
        })?;
        if !meta.is_file() {
            return Err(crate::ierr!(
                "所选路径不是文件",
                "The selected path is not a file"
            ));
        }
        if meta.len() as u64 > MAX_FILE_BYTES {
            return Err(crate::ierr!(
                "文件超过 {} MB 上限",
                "The file exceeds the {} MB limit",
                MAX_FILE_BYTES / (1024 * 1024)
            ));
        }
        let bytes = std::fs::read(source).map_err(|e| e.to_string())?;
        let fallback = source
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| String::from("imported"));
        let name = match name {
            Some(value) if !value.trim().is_empty() => value.to_string(),
            _ => fallback,
        };
        let name = sanitize_file_name(&name)?;
        self.file_write(app_id, &name, &bytes)?;
        Ok(AppFileEntry {
            name,
            size: bytes.len() as i64,
            modified_at: now(),
        })
    }

    /// Writes one app file to a user-chosen destination (export dialog path).
    pub(crate) fn export_file(
        &self,
        app_id: &str,
        name: &str,
        target: &Path,
    ) -> Result<i64, String> {
        if !target.is_absolute() {
            return Err(crate::ierr!(
                "导出目标必须是绝对路径",
                "The export target must be an absolute path"
            ));
        }
        let bytes = self.file_read(app_id, name)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        crate::core::fs_util::atomic_write(target, &bytes).map_err(|e| e.to_string())?;
        Ok(bytes.len() as i64)
    }

    /// Removes every row and file belonging to one app (uninstall path).
    ///
    /// The id reaches a recursive delete: it is validated before any join, and the
    /// delete happens only when it resolves inside the store root.
    pub(crate) fn purge_app(&self, app_id: &str) -> Result<(), String> {
        if !super::manifest::is_valid_app_id(app_id) {
            return Err(crate::ierr!(
                "非法的应用 ID: {}",
                "Illegal app id: {}",
                app_id
            ));
        }
        {
            let conn = self.db.lock();
            conn.execute("DELETE FROM app_kv WHERE app_id = ?1", params![app_id])
                .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM app_meta WHERE app_id = ?1", params![app_id])
                .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM app_vectors WHERE app_id = ?1", params![app_id])
                .map_err(|e| e.to_string())?;
        }
        let dir = self.app_root(app_id)?;
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Decodes a little-endian f32 blob (vectors are stored without a self-describing header).
fn bytes_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// Flat file names only: no separators, no traversal, no NUL, bounded length.
pub(crate) fn validate_file_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 120
        && !name.contains('\0')
        && !name.contains('/')
        && !name.contains('\\')
        && name != "."
        && name != ".."
        && !name.starts_with('.');
    if !valid {
        return Err(crate::ierr!(
            "非法文件名（需为 1-120 字符且不含路径分隔符）",
            "Invalid file name (1-120 characters, no path separators)"
        ));
    }
    Ok(())
}

/// Normalises an imported name into a flat file name the store accepts.
fn sanitize_file_name(raw: &str) -> Result<String, String> {
    let flattened = raw
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            ch if (ch as u32) < 0x20 => '-',
            ch => ch,
        })
        .collect::<String>();
    let trimmed = flattened.trim().trim_start_matches('.').to_string();
    let name = if trimmed.is_empty() {
        String::from("imported")
    } else if trimmed.chars().count() > 120 {
        trimmed.chars().take(120).collect()
    } else {
        trimmed
    };
    validate_file_name(&name)?;
    Ok(name)
}

fn validate_kv_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_KV_KEY_BYTES || key.contains('\0') {
        return Err(crate::ierr!(
            "存储键非法（需为 1-{} 字节且不含 NUL）",
            "Invalid storage key (1-{} bytes, no NUL)",
            MAX_KV_KEY_BYTES
        ));
    }
    Ok(())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (AppsStore, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("aio-apps-store-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = AppsStore::init(&dir).expect("store");
        (store, dir)
    }

    /// Namespaces are the isolation boundary: identical keys in two apps must not collide,
    /// and a list in one app must never see the other's rows.
    #[test]
    fn kv_is_namespaced_per_app() {
        let (store, dir) = temp_store();
        store.kv_set("io.a.one", "note", "first").expect("set a");
        store.kv_set("io.b.two", "note", "second").expect("set b");

        assert_eq!(
            store.kv_get("io.a.one", "note").unwrap().unwrap().value,
            "first"
        );
        assert_eq!(
            store.kv_get("io.b.two", "note").unwrap().unwrap().value,
            "second"
        );
        let listed = store.kv_list("io.a.one", "").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].value, "first");

        // Deleting in one namespace leaves the other untouched.
        assert!(store.kv_delete("io.a.one", "note").unwrap());
        assert!(store.kv_get("io.a.one", "note").unwrap().is_none());
        assert!(store.kv_get("io.b.two", "note").unwrap().is_some());

        let _ = std::fs::remove_dir_all(dir);
    }

    /// Prefix filtering is literal, not a wildcard: `%` must not match everything.
    #[test]
    fn kv_list_prefix_is_literal() {
        let (store, dir) = temp_store();
        store.kv_set("io.a.one", "alpha", "1").expect("set");
        store.kv_set("io.a.one", "beta", "2").expect("set");
        let listed = store.kv_list("io.a.one", "%").unwrap();
        assert!(listed.is_empty());
        let listed = store.kv_list("io.a.one", "al").unwrap();
        assert_eq!(listed.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Plan 017: quota counts UTF-8 bytes, not characters. Overwriting the same
    /// key with CJK text must not inflate bytes_used (the old character read
    /// minus byte add grew usage by 2×(bytes−chars) per save).
    #[test]
    fn kv_quota_counts_utf8_bytes_not_characters() {
        let (store, dir) = temp_store();
        // "汉字" = 6 bytes, 2 chars
        store.kv_set("io.a.one", "k", "汉字").expect("set");
        assert_eq!(store.bytes_used("io.a.one"), 6);
        // Overwrite: usage follows the new value's byte length exactly.
        store.kv_set("io.a.one", "k", "日本語").expect("set"); // 9 bytes
        assert_eq!(store.bytes_used("io.a.one"), 9);
        store.kv_set("io.a.one", "k", "abc").expect("set");
        assert_eq!(store.bytes_used("io.a.one"), 3);
        // A second key adds, delete recomputes from the table.
        store.kv_set("io.a.one", "k2", "汉字").expect("set2");
        assert_eq!(store.bytes_used("io.a.one"), 9);
        store.kv_delete("io.a.one", "k").expect("delete");
        assert_eq!(store.bytes_used("io.a.one"), 6);
        store.kv_delete("io.a.one", "k2").expect("delete2");
        assert_eq!(store.bytes_used("io.a.one"), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn quota_and_value_limits_are_enforced() {
        let (store, dir) = temp_store();
        let oversized = "x".repeat(MAX_KV_VALUE_BYTES + 1);
        assert!(store.kv_set("io.a.one", "big", &oversized).is_err());
        assert!(store.kv_set("io.a.one", "", "value").is_err());
        assert!(store
            .kv_set("io.a.one", &"k".repeat(MAX_KV_KEY_BYTES + 1), "v")
            .is_err());

        let _ = std::fs::remove_dir_all(dir);
    }

    /// Vector search is namespaced and ranked by cosine similarity.
    #[test]
    fn vector_search_is_namespaced_and_ranked() {
        let (store, dir) = temp_store();
        store
            .vector_upsert("io.a.one", "close", "close text", &[1.0, 0.0], None)
            .unwrap();
        store
            .vector_upsert("io.a.one", "far", "far text", &[0.0, 1.0], None)
            .unwrap();
        store
            .vector_upsert("io.b.two", "other", "other app", &[1.0, 0.0], None)
            .unwrap();
        let hits = store.vector_query("io.a.one", &[1.0, 0.0], 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].0, "close");
        assert!(hits[0].2 > 0.99);
        assert_eq!(hits[1].0, "far");
        assert!(store.vector_delete("io.a.one", "close").unwrap());
        assert_eq!(store.vector_list("io.a.one").unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// File names are flat: anything that could escape the per-app directory is refused.
    #[test]
    fn file_names_cannot_escape_the_app_directory() {
        let (store, dir) = temp_store();
        assert!(store.file_write("io.a.one", "note.txt", b"hello").is_ok());
        assert!(store.file_write("io.a.one", "../escape.txt", b"x").is_err());
        assert!(store.file_write("io.a.one", "a/b.txt", b"x").is_err());
        assert!(store.file_write("io.a.one", ".hidden", b"x").is_err());
        assert_eq!(store.file_read("io.a.one", "note.txt").unwrap(), b"hello");
        let listed = store.file_list("io.a.one").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "note.txt");
        assert!(store.file_delete("io.a.one", "note.txt").unwrap());
        assert!(!store.file_delete("io.a.one", "note.txt").unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Import flattens a hostile source name and export refuses relative targets.
    #[test]
    fn import_and_export_are_bounded() {
        let (store, dir) = temp_store();
        let source = dir.join("source.txt");
        std::fs::write(&source, b"imported").unwrap();
        let entry = store.import_file("io.a.one", &source, None).unwrap();
        assert_eq!(entry.name, "source.txt");
        assert_eq!(
            store.file_read("io.a.one", "source.txt").unwrap(),
            b"imported"
        );

        let target = dir.join("exported.txt");
        store
            .export_file("io.a.one", "source.txt", &target)
            .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"imported");
        let relative = std::path::Path::new("exported.txt");
        assert!(store
            .export_file("io.a.one", "source.txt", relative)
            .is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn purge_removes_rows_and_blob_directory() {
        let (store, dir) = temp_store();
        store.kv_set("io.a.one", "note", "value").expect("set");
        let blob_dir = store.app_dir("io.a.one").expect("app dir");
        std::fs::write(blob_dir.join("file.txt"), b"data").expect("blob");

        store.purge_app("io.a.one").expect("purge");
        assert!(store.kv_get("io.a.one", "note").unwrap().is_none());
        assert!(!blob_dir.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A traversal-shaped id must be refused before the join: neither `purge_app`
    /// nor `files_dir` may touch the filesystem for an id that could escape the
    /// store root.
    #[test]
    fn illegal_app_ids_are_refused_before_any_join() {
        let (store, dir) = temp_store();
        let marker = dir.join("sentinel.txt");
        std::fs::write(&marker, b"survivor").expect("marker");

        for id in ["../evil", "..\\evil", "../../evil"] {
            assert!(store.purge_app(id).is_err(), "purge_app must refuse {id}");
            assert!(store.files_dir(id).is_err(), "files_dir must refuse {id}");
        }
        assert!(
            marker.exists(),
            "nothing outside the store root was deleted"
        );
        // The purge path is reachable: a valid id still purges.
        assert!(store.purge_app("io.a.one").is_ok());

        let _ = std::fs::remove_dir_all(dir);
    }
}
