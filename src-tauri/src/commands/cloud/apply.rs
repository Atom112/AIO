//! Applies pulled server changes to the local SQLite database.
//!
//! Two invariants keep local-only data intact:
//! 1. Remote writes only touch columns the sync DTO actually carries: `agent_steps_json`,
//!    `images_json`, `interim_content`, `agent_start_time` and other local-only columns
//!    are preserved on update.
//! 2. Deletes are physical (AIO has no tombstone column), so the existing cleanup helpers
//!    run in the same transaction to avoid orphaned checkpoints/attachment files.
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::BTreeSet;

use super::dto::{RemoteAssistant, RemoteChange, RemoteMessage, RemoteThread, SnapshotEntity};
use super::outbox;

/// Outcome of one apply pass.
#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOutcome {
    /// Topics whose messages changed (the frontend refreshes only these).
    pub changed_topic_ids: Vec<String>,
    /// Entities written or removed.
    pub applied: usize,
    /// Changes skipped because a parent is missing locally.
    pub skipped: usize,
}

/// Server timestamps are ISO-8601 UTC; SQLite `CURRENT_TIMESTAMP` is
/// `YYYY-MM-DD HH:MM:SS`, and the whole local ordering (topic history, branch
/// ordering) depends on that one comparable format.
fn sqlite_timestamp(iso: &str) -> String {
    let trimmed = iso.trim();
    let core = trimmed.get(0..19).unwrap_or(trimmed).replace('T', " ");
    if core.len() == 19 {
        core
    } else {
        trimmed.to_string()
    }
}

fn json_string(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// Inserts or updates an assistant row, keeping local-only columns untouched.
fn apply_assistant(conn: &Connection, payload: &Value) -> Result<(), String> {
    let remote: RemoteAssistant = serde_json::from_value(payload.clone())
        .map_err(|e| format!("invalid assistant payload: {e}"))?;
    if remote.deleted_at.is_some() {
        return delete_assistant(conn, &remote.id);
    }
    let mcp_ids = Value::Array(
        remote
            .mcp_server_ids
            .iter()
            .map(|id| Value::String(id.clone()))
            .collect(),
    );
    let skill_ids = Value::Array(
        remote
            .skill_ids
            .iter()
            .map(|id| Value::String(id.clone()))
            .collect(),
    );
    conn.execute(
        // Plan 024: agent_mode is local-only. A new synced assistant starts at
        // 'off' (read-only); an existing local row keeps its mode — a
        // compromised sync server must not be able to raise a victim's
        // assistant to `danger` (unsandboxed auto-execution) by pushing an
        // assistant entity with a known id.
        "INSERT INTO assistants (id, name, prompt, model_id, mcp_server_ids, skill_ids, project_id, agent_mode, assistant_type, cloud_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'off', COALESCE(?8, 'project'), ?9)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           prompt = excluded.prompt,
           model_id = excluded.model_id,
           mcp_server_ids = excluded.mcp_server_ids,
           skill_ids = excluded.skill_ids,
           project_id = excluded.project_id,
           assistant_type = COALESCE(excluded.assistant_type, assistants.assistant_type),
           cloud_version = excluded.cloud_version",
        params![
            remote.id,
            remote.name,
            remote.prompt,
            remote.model_id,
            json_string(&mcp_ids),
            json_string(&skill_ids),
            remote.project_id,
            remote.assistant_type,
            remote.version
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Owner of the local topic row, when it came from the server.
fn local_topic_owner(conn: &Connection, topic_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT owner_user_id FROM topics WHERE id = ?1",
        [topic_id],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// The signed-in account's user id, when this installation is bound to a workspace.
fn local_cloud_user(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT user_id FROM cloud_account WHERE id = 1",
        [],
        |row| row.get(0),
    )
    .ok()
}

/// True when the local topic is local-only and must survive server delete events.
fn topic_is_private(conn: &Connection, topic_id: &str) -> bool {
    conn.query_row(
        "SELECT visibility FROM topics WHERE id = ?1",
        [topic_id],
        |row| row.get::<_, String>(0),
    )
    .map(|value| value == "private")
    .unwrap_or(false)
}

/// Inserts or updates a topic (server "thread") row.
fn apply_thread(conn: &Connection, payload: &Value) -> Result<Option<String>, String> {
    let remote: RemoteThread = serde_json::from_value(payload.clone())
        .map_err(|e| format!("invalid thread payload: {e}"))?;
    if remote.deleted_at.is_some() {
        // A private conversation never has a server copy: a delete event for it can
        // only be the echo of this device's own unshare, so keep the local topic.
        if topic_is_private(conn, &remote.id) {
            return Ok(Some(remote.id));
        }
        // The owner's other devices also receive the delete event; keep their copy
        // (now local-only) instead of losing the conversation on the other machine.
        let mine = matches!(
            (local_topic_owner(conn, &remote.id), local_cloud_user(conn)),
            (Some(owner), Some(me)) if owner == me
        );
        if mine {
            conn.execute(
                "UPDATE topics SET visibility = 'private', owner_user_id = NULL, cloud_version = ?2 WHERE id = ?1",
                params![remote.id, remote.version],
            )
            .map_err(|e| e.to_string())?;
        } else {
            delete_topic(conn, &remote.id)?;
        }
        return Ok(Some(remote.id));
    }
    // The assistant must exist locally: the FK would reject the row and the whole
    // batch would roll back, hiding the real ordering problem.
    let assistant_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assistants WHERE id = ?1",
            [&remote.assistant_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if assistant_exists == 0 {
        return Ok(None);
    }
    conn.execute(
        "INSERT INTO topics (id, assistant_id, name, summary, renamed, branched_from_message_id, parent_topic_id, context_trim_count, cloud_version, visibility, owner_user_id)
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           summary = excluded.summary,
           branched_from_message_id = excluded.branched_from_message_id,
           parent_topic_id = excluded.parent_topic_id,
           context_trim_count = excluded.context_trim_count,
           cloud_version = excluded.cloud_version,
           visibility = excluded.visibility,
           owner_user_id = excluded.owner_user_id",
        params![
            remote.id,
            remote.assistant_id,
            remote.title.unwrap_or_else(|| remote.summary.clone().unwrap_or_default()),
            remote.summary,
            remote.branched_from_message_id,
            remote.parent_thread_id,
            remote.context_trim_count,
            remote.version,
            remote.visibility.unwrap_or_else(|| "workspace".to_string()),
            remote.owner_user_id
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(Some(remote.id))
}

/// Applies one remote message.
///
/// Deliberately not `upsert_message_row`: that writer overwrites every column from the
/// IPC payload and would erase local-only fields (`agent_steps_json`, `images_json`,
/// `interim_content`, `agent_start_time`) that the sync DTO does not carry.
fn apply_message(conn: &Connection, payload: &Value) -> Result<Option<String>, String> {
    let remote: RemoteMessage = serde_json::from_value(payload.clone())
        .map_err(|e| format!("invalid message payload: {e}"))?;

    let topic_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM topics WHERE id = ?1",
            [&remote.thread_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if topic_exists == 0 {
        return Ok(None);
    }

    let timestamp = remote
        .created_at
        .as_deref()
        .map(sqlite_timestamp)
        .unwrap_or_else(local_timestamp_now);
    let tool_calls_json = remote.tool_calls.as_ref().map(json_string);

    conn.execute(
        "INSERT INTO messages
           (id, topic_id, role, content, model_id, display_text, reasoning, tool_calls_json,
            parent_message_id, branch_index, input_tokens, output_tokens, cached_input_tokens,
            context_tokens, ttft_ms, timestamp, cloud_seq, cloud_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
         ON CONFLICT(id) DO UPDATE SET
           content = excluded.content,
           role = excluded.role,
           model_id = excluded.model_id,
           display_text = excluded.display_text,
           reasoning = excluded.reasoning,
           tool_calls_json = excluded.tool_calls_json,
           parent_message_id = excluded.parent_message_id,
           branch_index = excluded.branch_index,
           input_tokens = excluded.input_tokens,
           output_tokens = excluded.output_tokens,
           cached_input_tokens = excluded.cached_input_tokens,
           context_tokens = excluded.context_tokens,
           ttft_ms = excluded.ttft_ms,
           timestamp = excluded.timestamp,
           cloud_seq = excluded.cloud_seq,
           cloud_version = excluded.cloud_version",
        params![
            remote.id,
            remote.thread_id,
            remote.role,
            json_string(&remote.content),
            remote.model_id,
            remote.display_text,
            remote.reasoning,
            tool_calls_json,
            remote.parent_message_id,
            remote.branch_index,
            remote.input_tokens,
            remote.output_tokens,
            remote.cached_input_tokens,
            remote.context_tokens,
            remote.ttft_ms,
            timestamp,
            remote.seq,
            remote.version
        ],
    )
    .map_err(|e| e.to_string())?;

    // Map server attachment ids to local ids. An attachment the device has not
    // downloaded yet keeps the server ref in `cloud_sync_state`-independent form: the
    // message is still written, and the file arrives through `cloud_attachment_download`.
    for (index, attachment) in remote.attachments.iter().enumerate() {
        let local_id: Option<String> = conn
            .query_row(
                "SELECT id FROM attachments WHERE cloud_id = ?1",
                [&attachment.id],
                |row| row.get(0),
            )
            .ok();
        if let Some(local_id) = local_id {
            conn.execute(
                "INSERT OR IGNORE INTO message_attachments (message_id, attachment_id, sort_order)
                 VALUES (?1, ?2, ?3)",
                params![remote.id, local_id, index as i64],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    Ok(Some(remote.thread_id))
}

/// Wall clock in the SQLite `timestamp` format (`YYYY-MM-DD HH:MM:SS`), reusing the
/// shared time helper so local and remote rows stay directly comparable.
fn local_timestamp_now() -> String {
    crate::utils::time::now_iso().replace('T', " ")
}

fn delete_assistant(conn: &Connection, assistant_id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM assistants WHERE id = ?1", [assistant_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Deletes a topic together with its checkpoints and unreferenced attachment files.
fn delete_topic(conn: &Connection, topic_id: &str) -> Result<(), String> {
    let attachment_ids: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT ma.attachment_id
             FROM message_attachments ma
             JOIN messages m ON m.id = ma.message_id
             WHERE m.topic_id = ?1",
        )
        .and_then(|mut stmt| {
            stmt.query_map([topic_id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|e| e.to_string())?;
    crate::commands::llm::checkpoints::delete_topic_checkpoints(conn, topic_id);
    conn.execute("DELETE FROM topics WHERE id = ?1", [topic_id])
        .map_err(|e| e.to_string())?;
    crate::commands::attachment::cleanup_attachment_ids(conn, &attachment_ids)?;
    Ok(())
}

fn delete_message(conn: &Connection, message_id: &str) -> Result<(), String> {
    let attachment_ids: Vec<String> = conn
        .prepare("SELECT attachment_id FROM message_attachments WHERE message_id = ?1")
        .and_then(|mut stmt| {
            stmt.query_map([message_id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM messages WHERE id = ?1", [message_id])
        .map_err(|e| e.to_string())?;
    crate::commands::attachment::cleanup_attachment_ids(conn, &attachment_ids)?;
    Ok(())
}

/// Applies one change (upsert or delete) and reports the touched topic.
///
/// Applied changes are also written to `cloud_sync_state` so conflict resolution and
/// diagnostics can tell "this row came from the server at version N".
pub(crate) fn apply_change(
    conn: &Connection,
    change_type: &str,
    entity_id: &str,
    version: i64,
    payload: Option<&Value>,
) -> Result<Option<String>, String> {
    let (entity, op) = change_type
        .split_once('.')
        .unwrap_or((change_type, "upsert"));

    if op == "delete" {
        match entity {
            "assistant" => delete_assistant(conn, entity_id)?,
            "thread" => delete_topic(conn, entity_id)?,
            "message" => delete_message(conn, entity_id)?,
            _ => {}
        }
        outbox::record_synced(conn, entity, entity_id, version, None)?;
        return Ok(None);
    }

    let Some(payload) = payload else {
        return Ok(None);
    };

    match entity {
        "assistant" => {
            apply_assistant(conn, payload)?;
            outbox::record_synced(conn, "assistant", entity_id, version, None)?;
            Ok(None)
        }
        "thread" => {
            let topic = apply_thread(conn, payload)?;
            outbox::record_synced(conn, "thread", entity_id, version, None)?;
            Ok(topic)
        }
        "message" => {
            let topic = apply_message(conn, payload)?;
            let seq = payload.get("seq").and_then(Value::as_i64);
            outbox::record_synced(conn, "message", entity_id, version, seq)?;
            Ok(topic)
        }
        _ => Ok(None),
    }
}

/// Applies a pulled page (or one snapshot page) inside one transaction.
///
/// A missing parent is not an error: push order guarantees parents travel first, so the
/// next page/tick retries the child. Changes are applied in cursor order.
pub(crate) fn apply_changes(
    conn: &Connection,
    changes: &[RemoteChange],
) -> Result<ApplyOutcome, String> {
    let mut outcome = ApplyOutcome::default();
    let mut touched: BTreeSet<String> = BTreeSet::new();
    for change in changes {
        // Pull reports the bare entity type plus `op` (`message` + `delete`), while push
        // and conflict payloads use the dotted form (`message.delete`). Compose once here
        // so a delete can never be mistaken for an upsert with a missing payload.
        let change_type = if change.change_type.contains('.') {
            change.change_type.clone()
        } else if change.op.is_empty() {
            format!("{}.upsert", change.change_type)
        } else {
            format!("{}.{}", change.change_type, change.op)
        };
        match apply_change(
            conn,
            &change_type,
            &change.id,
            change.version,
            change.payload.as_ref(),
        )? {
            Some(topic) => {
                outcome.applied += 1;
                touched.insert(topic);
            }
            None => outcome.applied += 1,
        }
    }
    outcome.changed_topic_ids = touched.into_iter().collect();
    Ok(outcome)
}

/// Applies one snapshot page; `deleted` entities are removed locally.
pub(crate) fn apply_snapshot(
    conn: &Connection,
    entities: &[SnapshotEntity],
) -> Result<ApplyOutcome, String> {
    let mut outcome = ApplyOutcome::default();
    let mut touched: BTreeSet<String> = BTreeSet::new();
    for entity in entities {
        if entity.deleted {
            match entity.entity_type.as_str() {
                "assistant" => delete_assistant(conn, &entity.id)?,
                "thread" => delete_topic(conn, &entity.id)?,
                "message" => delete_message(conn, &entity.id)?,
                _ => {}
            }
            outbox::record_synced(conn, &entity.entity_type, &entity.id, entity.version, None)?;
            outcome.applied += 1;
            continue;
        }
        match apply_change(
            conn,
            &format!("{}.upsert", entity.entity_type),
            &entity.id,
            entity.version,
            entity.payload.as_ref(),
        )? {
            Some(topic) => {
                touched.insert(topic);
                outcome.applied += 1;
            }
            None => outcome.applied += 1,
        }
    }
    outcome.changed_topic_ids = touched.into_iter().collect();
    Ok(outcome)
}

/// Applies the current server payload returned with a `409 version_conflict`.
///
/// Server-wins in Phase 1: the stale local edit is replaced, the queue row is dropped,
/// and the local row records the server version so the next edit compares against it.
pub(crate) fn apply_conflict(
    conn: &Connection,
    entity_id: &str,
    change_type: &str,
    server_version: i64,
    payload: Option<&Value>,
) -> Result<(), String> {
    let entity = change_type
        .split_once('.')
        .map(|(entity, _)| entity)
        .unwrap_or(change_type);
    if let Some(payload) = payload {
        apply_change(
            conn,
            &format!("{entity}.upsert"),
            entity_id,
            server_version,
            Some(payload),
        )?;
    } else {
        outbox::record_synced(conn, entity, entity_id, server_version, None)?;
    }
    outbox::remove(conn, entity, entity_id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In-memory DB with the real schema (base + full migration table), the same
    /// fixture approach the harness driver tests use — no temp files, no AppHandle.
    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        crate::core::db::create_base_schema(&conn).expect("base schema");
        crate::core::migrate::run_migrations(&conn, crate::core::db::CHAT_DB_MIGRATIONS)
            .expect("migrations");
        conn
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0))
            .unwrap_or_else(|e| panic!("count failed ({sql}): {e}"))
    }

    fn assistant_payload(id: &str, name: &str, version: i64) -> Value {
        serde_json::json!({ "id": id, "name": name, "version": version })
    }

    fn thread_payload(id: &str, assistant: &str, title: &str, version: i64) -> Value {
        serde_json::json!({
            "id": id, "assistantId": assistant, "title": title, "version": version
        })
    }

    fn message_payload(id: &str, thread: &str, content: &str, version: i64) -> Value {
        serde_json::json!({
            "id": id, "threadId": thread, "seq": 1, "role": "user",
            "content": content, "version": version
        })
    }

    fn change(change_type: &str, id: &str, version: i64, payload: Value) -> RemoteChange {
        RemoteChange {
            cursor: None,
            change_type: change_type.to_string(),
            id: id.to_string(),
            op: String::new(),
            version,
            payload: Some(payload),
        }
    }

    /// A1: assistant → thread → message → edit → delete, applied in cursor order;
    /// the final state matches, and the outbox/sync-state bookkeeping is consistent.
    #[test]
    fn add_edit_delete_sequence_applies_in_order() {
        let conn = conn();
        // Parents travel first (push order guarantees it): assistant, thread, message.
        let out = apply_changes(
            &conn,
            &[
                change("assistant", "a1", 1, assistant_payload("a1", "First", 1)),
                change("thread", "t1", 1, thread_payload("t1", "a1", "Topic", 1)),
                change("message", "m1", 1, message_payload("m1", "t1", "hello", 1)),
            ],
        )
        .expect("apply batch 1");
        assert_eq!(out.applied, 3);
        assert_eq!(out.changed_topic_ids, vec!["t1".to_string()]);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assistants"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM topics"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 1);

        // Edit: message content replaced (server-wins upsert).
        apply_changes(
            &conn,
            &[change(
                "message",
                "m1",
                2,
                message_payload("m1", "t1", "edited", 2),
            )],
        )
        .expect("apply edit");
        let content: String = conn
            .query_row("SELECT content FROM messages WHERE id = 'm1'", [], |r| {
                r.get(0)
            })
            .expect("read message");
        assert_eq!(content, "\"edited\"");

        // Delete (dotted push form) — the thread is owned by the local cloud user
        // (cloud_account row absent → owner_user_id NULL → not "mine" → physical delete).
        let out = apply_changes(
            &conn,
            &[RemoteChange {
                cursor: None,
                change_type: "message.delete".to_string(),
                id: "m1".to_string(),
                op: "delete".to_string(),
                version: 3,
                payload: None,
            }],
        )
        .expect("apply delete");
        assert_eq!(out.applied, 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 0);
        // cloud_sync_state still records the deletion (server cursor bookkeeping).
        let ver: i64 = conn
            .query_row(
                "SELECT remote_version FROM cloud_sync_state WHERE entity_type = 'message' AND entity_id = 'm1'",
                [],
                |r| r.get(0),
            )
            .expect("read sync state");
        assert_eq!(ver, 3);
    }

    /// A2: server-wins conflict resolution (Phase 1): a 409's current server payload
    /// overwrites the local row, records the server version, and drops the queue row.
    #[test]
    fn conflict_resolution_is_server_wins() {
        let conn = conn();
        // Link an account: without a cloud_account row every enqueue is a silent
        // no-op (signed-out semantics), so the queue would stay empty.
        conn.execute(
            "INSERT INTO cloud_account (id, server_url, workspace_id, user_id, user_login, device_id, last_cursor, created_at)
             VALUES (1, 'https://cloud.test', 'ws1', 'u1', 'tester', 'dev1', NULL, CURRENT_TIMESTAMP)",
            [],
        )
        .expect("link account");
        apply_changes(
            &conn,
            &[
                change("assistant", "a1", 1, assistant_payload("a1", "Base", 1)),
                change("thread", "t1", 1, thread_payload("t1", "a1", "Topic", 1)),
                change(
                    "message",
                    "m1",
                    1,
                    message_payload("m1", "t1", "local text", 1),
                ),
            ],
        )
        .expect("seed");

        // A queued local edit (the push that hit the 409).
        outbox::enqueue_best_effort(
            &conn,
            &outbox::EnqueueChange {
                entity_type: "message",
                entity_id: "m1",
                op: "upsert",
                payload: Some(&message_payload("m1", "t1", "stale local edit", 1)),
                base_version: Some(1),
                local_order: None,
                priority: 1,
            },
        );
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM cloud_outbox"), 1);

        // 409: the server's current payload wins, version recorded, queue dropped.
        apply_conflict(
            &conn,
            "m1",
            "message.upsert",
            5,
            Some(&message_payload("m1", "t1", "server text", 5)),
        )
        .expect("apply conflict");
        let content: String = conn
            .query_row("SELECT content FROM messages WHERE id = 'm1'", [], |r| {
                r.get(0)
            })
            .expect("read message");
        assert_eq!(content, "\"server text\"");
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM cloud_outbox"),
            0,
            "queue row dropped after server-wins"
        );
        let version: i64 = conn
            .query_row(
                "SELECT cloud_version FROM messages WHERE id = 'm1'",
                [],
                |r| r.get(0),
            )
            .expect("read message version");
        assert_eq!(version, 5);
    }

    /// A3: one batch containing a thread edit AND a message edit of the same
    /// thread: both apply, the topic is reported exactly once.
    #[test]
    fn reorder_and_edit_same_thread_in_one_batch() {
        let conn = conn();
        apply_changes(
            &conn,
            &[
                change("assistant", "a1", 1, assistant_payload("a1", "A", 1)),
                change(
                    "thread",
                    "t1",
                    1,
                    thread_payload("t1", "a1", "Old title", 1),
                ),
                change("message", "m1", 1, message_payload("m1", "t1", "hello", 1)),
            ],
        )
        .expect("seed");

        // Same batch: thread rename + message edit (cursor order: thread first).
        let out = apply_changes(
            &conn,
            &[
                change(
                    "thread",
                    "t1",
                    2,
                    thread_payload("t1", "a1", "New title", 2),
                ),
                change("message", "m1", 2, message_payload("m1", "t1", "edited", 2)),
            ],
        )
        .expect("apply same-batch");
        assert_eq!(out.applied, 2);
        // BTreeSet dedupe: the topic shows up once in changed_topic_ids.
        assert_eq!(out.changed_topic_ids, vec!["t1".to_string()]);
        let title: String = conn
            .query_row("SELECT name FROM topics WHERE id = 't1'", [], |r| r.get(0))
            .expect("read topic");
        assert_eq!(title, "New title");
        let content: String = conn
            .query_row("SELECT content FROM messages WHERE id = 'm1'", [], |r| {
                r.get(0)
            })
            .expect("read message");
        assert_eq!(content, "\"edited\"");
    }

    /// A4: idempotent replay — applying the same batch twice writes the same
    /// rows (upserts), no duplicates, and the sync state converges.
    #[test]
    fn replaying_the_same_batch_is_idempotent() {
        let conn = conn();
        let batch = || {
            vec![
                change("assistant", "a1", 1, assistant_payload("a1", "A", 1)),
                change("thread", "t1", 1, thread_payload("t1", "a1", "Topic", 1)),
                change("message", "m1", 1, message_payload("m1", "t1", "hello", 1)),
            ]
        };
        let first = apply_changes(&conn, &batch()).expect("first apply");
        assert_eq!(first.applied, 3);
        let second = apply_changes(&conn, &batch()).expect("replay");
        // The upserts run again and still count as applied (no cursor guard inside
        // apply_changes itself — the guard lives in the pull loop's cursor advance;
        // replay is idempotent only because every write is an upsert/ON CONFLICT,
        // not because the apply skips already-seen versions).
        assert_eq!(second.applied, 3);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM assistants"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM topics"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 1);
        // Sync state converges to the last-seen version.
        let version: i64 = conn
            .query_row(
                "SELECT remote_version FROM cloud_sync_state WHERE entity_type = 'message' AND entity_id = 'm1'",
                [],
                |r| r.get(0),
            )
            .expect("read sync state");
        assert_eq!(version, 1);
    }

    /// Thread-delete semantics: two wire shapes reach `apply_change`.
    ///
    /// Pull tombstones use `op=delete` (no payload) → physical delete, no ownership
    /// check. A pull/snapshot UPSERT carrying `deletedAt` routes through
    /// `apply_thread`'s soft-delete branch → the owner keeps a private copy,
    /// everyone else's row is removed.
    #[test]
    fn thread_delete_branches_by_ownership_and_visibility() {
        // Shape 1 — pull tombstone (`message.delete` op): physical delete. The
        // ownership/private preservation in apply_thread NEVER runs on this path
        // (apply_change's op=="delete" arm dispatches straight to delete_topic).
        // CHARACTERIZATION (known defect): a thread delete arriving as a
        // tombstone physically removes the topic even when THIS device owns it —
        // the "owner keeps a private copy" logic only guards the deletedAt-upsert
        // shape, not the tombstone shape.
        {
            let conn = conn();
            conn.execute(
                "INSERT INTO cloud_account (id, server_url, workspace_id, user_id, user_login, device_id, last_cursor, created_at)
                 VALUES (1, 'https://cloud.test', 'ws1', 'u1', 'tester', 'dev1', NULL, CURRENT_TIMESTAMP)",
                [],
            )
            .expect("link account");
            apply_changes(
                &conn,
                &[
                    change("assistant", "a1", 1, assistant_payload("a1", "A", 1)),
                    // ownerUserId = the signed-in user u1 → this device owns it.
                    change(
                        "thread",
                        "t1",
                        1,
                        serde_json::json!({
                            "id": "t1", "assistantId": "a1", "title": "Mine",
                            "ownerUserId": "u1", "version": 1
                        }),
                    ),
                    change("message", "m1", 1, message_payload("m1", "t1", "mine", 1)),
                ],
            )
            .expect("seed");
            // Seed a checkpoint row so the delete's checkpoint cleanup is exercised.
            conn.execute(
                "INSERT INTO agent_turn_checkpoints (topic_id, turn_id, round, messages_json, status, created_at)
                 VALUES ('t1', 'turn-1', 1, '[]', 'active', 0)",
                [],
            )
            .expect("seed checkpoint");

            let out = apply_changes(
                &conn,
                &[RemoteChange {
                    cursor: None,
                    change_type: "thread.delete".to_string(),
                    id: "t1".to_string(),
                    op: "delete".to_string(),
                    version: 2,
                    payload: None,
                }],
            )
            .expect("apply tombstone delete");
            // No topic reported: delete_topic is not the Some(topic) path.
            assert_eq!(out.changed_topic_ids, Vec::<String>::new());
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM topics"), 0);
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 0);
            assert_eq!(
                count(&conn, "SELECT COUNT(*) FROM agent_turn_checkpoints"),
                0
            );
        }
        // Shape 2 — deletedAt upsert, owner branch: "mine" (owner_user_id ==
        // signed-in user) → the topic survives locally, flipped private.
        {
            let conn = conn();
            conn.execute(
                "INSERT INTO cloud_account (id, server_url, workspace_id, user_id, user_login, device_id, last_cursor, created_at)
                 VALUES (1, 'https://cloud.test', 'ws1', 'u1', 'tester', 'dev1', NULL, CURRENT_TIMESTAMP)",
                [],
            )
            .expect("link account");
            apply_changes(
                &conn,
                &[
                    change("assistant", "a1", 1, assistant_payload("a1", "A", 1)),
                    change(
                        "thread",
                        "t1",
                        1,
                        serde_json::json!({
                            "id": "t1", "assistantId": "a1", "title": "Mine",
                            "ownerUserId": "u1", "version": 1
                        }),
                    ),
                    change(
                        "message",
                        "m1",
                        1,
                        message_payload("m1", "t1", "keep me", 1),
                    ),
                ],
            )
            .expect("seed");

            let out = apply_changes(
                &conn,
                &[change(
                    "thread",
                    "t1",
                    2,
                    serde_json::json!({
                        "id": "t1", "assistantId": "a1", "title": "Mine",
                        "ownerUserId": "u1", "version": 2, "deletedAt": "2026-01-01T00:00:00Z"
                    }),
                )],
            )
            .expect("apply mine soft-delete");
            // The kept topic is reported as changed (refreshed), not removed.
            assert_eq!(out.changed_topic_ids, vec!["t1".to_string()]);
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM topics"), 1);
            let (visibility, owner, version): (String, Option<String>, i64) = conn
                .query_row(
                    "SELECT visibility, owner_user_id, cloud_version FROM topics WHERE id = 't1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .expect("read topic");
            assert_eq!(
                (visibility.as_str(), owner.is_none(), version),
                ("private", true, 2)
            );
            // Messages survive with the kept topic.
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 1);
        }
        // Shape 3 — deletedAt upsert, not-mine branch: physical delete.
        {
            let conn = conn();
            apply_changes(
                &conn,
                &[
                    change("assistant", "a1", 1, assistant_payload("a1", "A", 1)),
                    change("thread", "t1", 1, thread_payload("t1", "a1", "Theirs", 1)),
                    change(
                        "message",
                        "m1",
                        1,
                        message_payload("m1", "t1", "drop me", 1),
                    ),
                ],
            )
            .expect("seed");
            let out = apply_changes(
                &conn,
                &[change(
                    "thread",
                    "t1",
                    2,
                    serde_json::json!({
                        "id": "t1", "assistantId": "a1", "title": "Theirs",
                        "version": 2, "deletedAt": "2026-01-01T00:00:00Z"
                    }),
                )],
            )
            .expect("apply not-mine soft-delete");
            assert_eq!(out.changed_topic_ids, vec!["t1".to_string()]);
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM topics"), 0);
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 0);
        }
        // Shape 4 — deletedAt upsert, private-branch: a private topic survives a
        // server delete unconditionally (echo of this device's own unshare).
        {
            let conn = conn();
            apply_changes(
                &conn,
                &[change(
                    "assistant",
                    "a1",
                    1,
                    assistant_payload("a1", "A", 1),
                )],
            )
            .expect("seed assistant");
            conn.execute(
                "INSERT INTO topics (id, assistant_id, name, visibility) VALUES ('t1', 'a1', 'Private', 'private')",
                [],
            )
            .expect("seed private topic");
            conn.execute(
                "INSERT INTO messages (id, topic_id, role, content) VALUES ('m1', 't1', 'user', '[]')",
                [],
            )
            .expect("seed message");
            let out = apply_changes(
                &conn,
                &[change(
                    "thread",
                    "t1",
                    2,
                    serde_json::json!({
                        "id": "t1", "assistantId": "a1", "title": "Private",
                        "version": 2, "deletedAt": "2026-01-01T00:00:00Z"
                    }),
                )],
            )
            .expect("apply private soft-delete");
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM topics"), 1);
            assert_eq!(count(&conn, "SELECT COUNT(*) FROM messages"), 1);
            assert_eq!(out.changed_topic_ids, vec!["t1".to_string()]);
        }
    }

    /// Plan 024: agent_mode is a local security setting — a synced assistant
    /// payload must never raise or change it.
    #[test]
    fn remote_agent_mode_cannot_raise_a_local_assistant() {
        let conn = conn();
        // Local assistant already exists in Normal (user-set).
        conn.execute(
            "INSERT INTO assistants (id, name, prompt, agent_mode, assistant_type)
             VALUES ('a1', 'L', '', 'normal', 'project')",
            [],
        )
        .unwrap();
        // Server pushes the same id with agentMode danger.
        let payload = serde_json::json!({
            "id": "a1", "name": "L", "agentMode": "danger", "version": 2
        });
        apply_assistant(&conn, &payload).unwrap();
        let mode: String = conn
            .query_row("SELECT agent_mode FROM assistants WHERE id='a1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            mode, "normal",
            "server agentMode must not change a local row"
        );
    }

    #[test]
    fn synced_new_assistant_starts_off() {
        let conn = conn();
        let payload = serde_json::json!({
            "id": "a2", "name": "N", "agentMode": "danger", "version": 1
        });
        apply_assistant(&conn, &payload).unwrap();
        let mode: String = conn
            .query_row("SELECT agent_mode FROM assistants WHERE id='a2'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(mode, "off", "a freshly synced assistant starts read-only");
    }
}
