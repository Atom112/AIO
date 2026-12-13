//! Chat attachment commands (attachment_*): storage, association, content extraction, cleanup.
//! Attachment file bodies are parsed in utils/file_parser.rs; this file only handles persistence and IPC.

use crate::core::models::{FileMeta, StoredAttachment};
use crate::core::state::DbState;
use crate::utils::file_parser::{
    attachment_mime_type, extract_file_content, validate_attachment_path,
};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub(crate) fn attachment_storage_path(
    app: &AppHandle,
    sha256: &str,
    extension: &str,
) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("attachments")
        .join(&sha256[..2]);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(format!("{}.{}", sha256, extension)))
}

/// Copies a selected chat attachment into app data, deduplicates it by SHA-256,
/// extracts supported document text, and returns metadata for the pending message.
#[tauri::command]
pub async fn store_chat_attachment(
    app: AppHandle,
    _state: tauri::State<'_, DbState>,
    path: String,
) -> Result<StoredAttachment, String> {
    // Plan 025: an attachment read is a user gesture. The path must come from
    // the backend file dialog or an OS drag-and-drop (the short poll covers the
    // JS-listener/IPC ordering race) — a renderer-supplied arbitrary path is
    // refused (a compromised webview must not read files off disk).
    {
        let canonical = std::fs::canonicalize(&path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.clone());
        if !crate::commands::export::is_approved_read_path(&canonical)
            && !crate::commands::export::approve_dropped_path(
                &path,
                std::time::Duration::from_secs(2),
            )
            .await
        {
            return Err(crate::ierr!(
                "附件必须通过文件选择器或拖放添加（未授权的路径）",
                "Attachments must be added through the file picker or drag-and-drop (unauthorized path)"
            ));
        }
    }
    tokio::task::spawn_blocking(move || {
        let source = validate_attachment_path(&path)?;
        let bytes = std::fs::read(&source).map_err(|e| e.to_string())?;
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("bin")
            .to_lowercase();
        let mime_type = attachment_mime_type(&extension).to_string();
        let file_name = source
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("attachment")
            .to_string();

        {
            let db_state = app.state::<DbState>();
            let conn = db_state.0.lock();
            if let Ok(mut existing) = conn.query_row(
                "SELECT id, file_name, mime_type, size, storage_path, sha256
                 FROM attachments WHERE sha256 = ?1",
                [&sha256],
                |row| {
                    Ok(StoredAttachment {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        mime_type: row.get(2)?,
                        size: row.get::<_, i64>(3)? as u64,
                        storage_path: row.get(4)?,
                        sha256: row.get(5)?,
                    })
                },
            ) {
                existing.name = file_name;
                return Ok(existing);
            }
        }

        let destination = attachment_storage_path(&app, &sha256, &extension)?;
        if !destination.exists() {
            crate::core::fs_util::atomic_write(&destination, &bytes).map_err(|e| e.to_string())?;
        }

        let extracted_text = match extract_file_content(&source, &extension) {
            Ok(text) => text,
            Err(error) => {
                let _ = std::fs::remove_file(&destination);
                return Err(error);
            }
        };
        let id = uuid::Uuid::new_v4().to_string();
        let size = bytes.len() as u64;
        let storage_path = destination.to_string_lossy().to_string();
        let db_state = app.state::<DbState>();
        let conn = db_state.0.lock();
        conn.execute(
            "INSERT INTO attachments
             (id, sha256, file_name, mime_type, size, storage_path, extracted_text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                id,
                sha256,
                file_name,
                mime_type,
                size as i64,
                storage_path,
                extracted_text
            ],
        )
        .map_err(|e| e.to_string())?;

        Ok(StoredAttachment {
            id,
            name: file_name,
            mime_type,
            size,
            storage_path,
            sha256,
        })
    })
    .await
    .map_err(|_| "文件处理线程异常".to_string())?
}

/// Deletes an unattached pending upload. Files referenced by any message are retained.
#[tauri::command]
pub fn discard_chat_attachment(
    state: tauri::State<'_, DbState>,
    attachment_id: String,
) -> Result<(), String> {
    let conn = state.0.lock();
    let referenced: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message_attachments WHERE attachment_id = ?1",
            [&attachment_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if referenced > 0 {
        return Ok(());
    }

    let path: Option<String> = conn
        .query_row(
            "SELECT storage_path FROM attachments WHERE id = ?1",
            [&attachment_id],
            |row| row.get(0),
        )
        .ok();
    conn.execute("DELETE FROM attachments WHERE id = ?1", [&attachment_id])
        .map_err(|e| e.to_string())?;
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

pub fn sync_message_attachments(
    conn: &Connection,
    message_id: &str,
    files: Option<&Vec<FileMeta>>,
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM message_attachments WHERE message_id = ?1",
        [message_id],
    )
    .map_err(|e| e.to_string())?;

    if let Some(files) = files {
        for (index, file) in files.iter().enumerate() {
            if let Some(attachment_id) = &file.id {
                conn.execute(
                    "INSERT OR IGNORE INTO message_attachments
                     (message_id, attachment_id, sort_order) VALUES (?1, ?2, ?3)",
                    params![message_id, attachment_id, index as i64],
                )
                .map_err(|e| e.to_string())?;
                // Cloud sync: a linked file is uploaded before the message that references it.
                crate::commands::cloud::outbox::enqueue_attachment(conn, attachment_id);
            }
        }
    }
    Ok(())
}

pub fn cleanup_attachment_ids(conn: &Connection, attachment_ids: &[String]) -> Result<(), String> {
    for attachment_id in attachment_ids {
        let referenced: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_attachments WHERE attachment_id = ?1",
                [attachment_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if referenced > 0 {
            continue;
        }
        let path: Option<String> = conn
            .query_row(
                "SELECT storage_path FROM attachments WHERE id = ?1",
                [attachment_id],
                |row| row.get(0),
            )
            .ok();
        conn.execute("DELETE FROM attachments WHERE id = ?1", [attachment_id])
            .map_err(|e| e.to_string())?;
        if let Some(path) = path {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(())
}

/// Load attachments for multiple messages in one batch, returning a message_id -> files map.
pub fn load_message_attachments_batch(
    conn: &Connection,
    msg_ids: &[String],
) -> Result<std::collections::HashMap<String, Vec<FileMeta>>, String> {
    let mut map: std::collections::HashMap<String, Vec<FileMeta>> =
        std::collections::HashMap::new();
    if msg_ids.is_empty() {
        return Ok(map);
    }

    // Chunked: SQLite's default host-parameter limit is 999; chunking lets the
    // loader pass ALL message ids at once (plan 020). 500 stays well clear.
    for chunk in msg_ids.chunks(500) {
        // Build the IN-clause placeholders
        let placeholders: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect();
        let sql = format!(
            "SELECT ma.message_id, a.id, a.file_name, a.mime_type, a.size, a.storage_path, a.sha256
             FROM message_attachments ma
             JOIN attachments a ON a.id = ma.attachment_id
             WHERE ma.message_id IN ({}) ORDER BY ma.sort_order",
            placeholders.join(", ")
        );

        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;

        let params: Vec<&dyn rusqlite::types::ToSql> = chunk
            .iter()
            .map(|id| id as &dyn rusqlite::types::ToSql)
            .collect();

        let rows = stmt
            .query_map(params.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?, // message_id
                    FileMeta {
                        id: Some(row.get(1)?),
                        name: row.get(2)?,
                        mime_type: Some(row.get(3)?),
                        size: Some(row.get::<_, i64>(4)? as u64),
                        storage_path: row.get(5)?,
                        sha256: row.get(6)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows {
            let (msg_id, file) = row.map_err(|e| e.to_string())?;
            map.entry(msg_id).or_default().push(file);
        }
    }

    Ok(map)
}

/// Processes a file and returns its content as text or base64-encoded data URI.
/// Delegates to the pure parsing functions in `utils::file_parser`.
#[tauri::command]
pub async fn process_file_content(_app: AppHandle, path: String) -> Result<String, String> {
    // Same gesture gate as store_chat_attachment (plan 025).
    {
        let canonical = std::fs::canonicalize(&path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.clone());
        if !crate::commands::export::is_approved_read_path(&canonical)
            && !crate::commands::export::approve_dropped_path(
                &path,
                std::time::Duration::from_secs(2),
            )
            .await
        {
            return Err(crate::ierr!(
                "附件必须通过文件选择器或拖放添加（未授权的路径）",
                "Attachments must be added through the file picker or drag-and-drop (unauthorized path)"
            ));
        }
    }
    crate::utils::file_parser::process_file_content(path).await
}
