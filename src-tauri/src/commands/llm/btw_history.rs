//! `/btw` side-question history.
//!
//! Records live in their own table (never in `messages`): a side answer must not
//! enter the main request context, exports, token accounting, or cloud sync. The
//! panel reads them per topic; the streaming command checkpoints partial answers so
//! a crash leaves a recoverable `interrupted` row instead of losing the turn.

use crate::core::state::DbState;
use crate::utils::time::now_unix_secs;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tauri::State;

/// Lifecycle of one side-question turn.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BtwStatus {
    /// Streaming; checkpointed answers are visible while it runs.
    Running,
    Complete,
    Error,
    /// The process died mid-stream; a partial answer may still be present.
    Interrupted,
}

impl BtwStatus {
    fn as_db_str(self) -> &'static str {
        match self {
            BtwStatus::Running => "running",
            BtwStatus::Complete => "complete",
            BtwStatus::Error => "error",
            BtwStatus::Interrupted => "interrupted",
        }
    }

    /// Unknown values from a future build degrade to `Interrupted` (terminal,
    /// visible) rather than pretending the turn is still running.
    fn from_db_str(value: &str) -> Self {
        match value {
            "running" => BtwStatus::Running,
            "complete" => BtwStatus::Complete,
            "error" => BtwStatus::Error,
            _ => BtwStatus::Interrupted,
        }
    }
}

/// One persisted side-question record (serialized camelCase to the frontend).
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BtwMessage {
    pub id: String,
    pub assistant_id: String,
    pub topic_id: String,
    pub question: String,
    pub answer: String,
    pub status: BtwStatus,
    pub error: Option<String>,
    pub model_id: Option<String>,
    /// UNIX seconds.
    pub created_at: i64,
    /// UNIX seconds.
    pub updated_at: i64,
}

/// Inserts a new running turn. `OR REPLACE` keeps a retried overlay id idempotent.
pub(crate) fn start_turn(
    conn: &Connection,
    id: &str,
    assistant_id: &str,
    topic_id: &str,
    question: &str,
    model_id: &str,
) -> Result<(), String> {
    let now = now_unix_secs() as i64;
    conn.execute(
        "INSERT OR REPLACE INTO btw_messages
            (id, assistant_id, topic_id, question, answer, status, error, model_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, '', ?5, NULL, ?6, ?7, ?7)",
        params![
            id,
            assistant_id,
            topic_id,
            question,
            BtwStatus::Running.as_db_str(),
            model_id,
            now
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Checkpoints the visible answer so a crash preserves everything emitted so far.
pub(crate) fn update_answer(conn: &Connection, id: &str, answer: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE btw_messages SET answer = ?1, updated_at = ?2 WHERE id = ?3",
        params![answer, now_unix_secs() as i64, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Finalizes a turn with its terminal status (and optional error message).
pub(crate) fn finish_turn(
    conn: &Connection,
    id: &str,
    answer: &str,
    status: BtwStatus,
    error: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE btw_messages
            SET answer = ?1, status = ?2, error = ?3, updated_at = ?4
          WHERE id = ?5",
        params![
            answer,
            status.as_db_str(),
            error,
            now_unix_secs() as i64,
            id
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BtwMessage> {
    let status: String = row.get(5)?;
    Ok(BtwMessage {
        id: row.get(0)?,
        assistant_id: row.get(1)?,
        topic_id: row.get(2)?,
        question: row.get(3)?,
        answer: row.get(4)?,
        status: BtwStatus::from_db_str(&status),
        error: row.get(6)?,
        model_id: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

/// Lists one topic's side-question history, newest first.
fn list_for_topic(conn: &Connection, topic_id: &str) -> Result<Vec<BtwMessage>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, assistant_id, topic_id, question, answer, status, error, model_id,
                    created_at, updated_at
               FROM btw_messages
              WHERE topic_id = ?1
              ORDER BY created_at DESC, rowid DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([topic_id], map_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn delete_one(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM btw_messages WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn clear_for_topic(conn: &Connection, topic_id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM btw_messages WHERE topic_id = ?1", [topic_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn has_for_topic(conn: &Connection, topic_id: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM btw_messages WHERE topic_id = ?1)",
        [topic_id],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Whether a topic has any persisted `/btw` turns.
///
/// # Parameters
/// - `topic_id`: owning topic
#[tauri::command(async)]
pub fn has_btw_messages(db_state: State<'_, DbState>, topic_id: String) -> Result<bool, String> {
    let conn = db_state.0.lock();
    has_for_topic(&conn, &topic_id)
}

/// List the persisted `/btw` turns of one topic (newest first).
///
/// # Parameters
/// - `topic_id`: owning topic; records of other topics are never returned
#[tauri::command(async)]
pub fn list_btw_messages(
    db_state: State<'_, DbState>,
    topic_id: String,
) -> Result<Vec<BtwMessage>, String> {
    let conn = db_state.0.lock();
    list_for_topic(&conn, &topic_id)
}

/// Delete one persisted `/btw` turn.
///
/// # Parameters
/// - `id`: record id (the overlay id used when the turn started)
#[tauri::command(async)]
pub fn delete_btw_message(db_state: State<'_, DbState>, id: String) -> Result<(), String> {
    let conn = db_state.0.lock();
    delete_one(&conn, &id)
}

/// Delete every persisted `/btw` turn of one topic.
///
/// # Parameters
/// - `topic_id`: owning topic
#[tauri::command(async)]
pub fn clear_btw_messages(db_state: State<'_, DbState>, topic_id: String) -> Result<(), String> {
    let conn = db_state.0.lock();
    clear_for_topic(&conn, &topic_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db::{create_base_schema, CHAT_DB_MIGRATIONS};
    use crate::core::migrate::run_migrations;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute("PRAGMA foreign_keys = ON", []).unwrap();
        create_base_schema(&conn).unwrap();
        run_migrations(&conn, CHAT_DB_MIGRATIONS).unwrap();
        conn.execute(
            "INSERT INTO assistants (id, name, prompt) VALUES ('a1', 'A', '')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO topics (id, assistant_id, name) VALUES ('t1', 'a1', 'T1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO topics (id, assistant_id, name) VALUES ('t2', 'a1', 'T2')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn records_checkpoints_and_finishes_one_turn() {
        let conn = test_conn();
        start_turn(&conn, "b1", "a1", "t1", "为什么？", "model-x").unwrap();
        update_answer(&conn, "b1", "部分回答").unwrap();

        let rows = list_for_topic(&conn, "t1").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].question, "为什么？");
        assert_eq!(rows[0].answer, "部分回答");
        assert_eq!(rows[0].status, BtwStatus::Running);

        finish_turn(&conn, "b1", "完整回答", BtwStatus::Complete, None).unwrap();
        let rows = list_for_topic(&conn, "t1").unwrap();
        assert_eq!(rows[0].answer, "完整回答");
        assert_eq!(rows[0].status, BtwStatus::Complete);
    }

    #[test]
    fn list_is_scoped_to_topic_and_newest_first() {
        let conn = test_conn();
        start_turn(&conn, "old", "a1", "t1", "old", "m").unwrap();
        start_turn(&conn, "new", "a1", "t1", "new", "m").unwrap();
        start_turn(&conn, "other", "a1", "t2", "other", "m").unwrap();

        let rows = list_for_topic(&conn, "t1").unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["new", "old"]
        );
    }

    #[test]
    fn delete_and_clear_are_scoped() {
        let conn = test_conn();
        start_turn(&conn, "a", "a1", "t1", "a", "m").unwrap();
        start_turn(&conn, "b", "a1", "t1", "b", "m").unwrap();
        start_turn(&conn, "c", "a1", "t2", "c", "m").unwrap();

        delete_one(&conn, "a").unwrap();
        assert_eq!(list_for_topic(&conn, "t1").unwrap().len(), 1);
        clear_for_topic(&conn, "t1").unwrap();
        assert!(list_for_topic(&conn, "t1").unwrap().is_empty());
        assert_eq!(list_for_topic(&conn, "t2").unwrap().len(), 1);
    }

    #[test]
    fn has_for_topic_tracks_presence() {
        let conn = test_conn();
        assert!(!has_for_topic(&conn, "t1").unwrap());
        start_turn(&conn, "a", "a1", "t1", "a", "m").unwrap();
        assert!(has_for_topic(&conn, "t1").unwrap());
        assert!(!has_for_topic(&conn, "t2").unwrap());
        clear_for_topic(&conn, "t1").unwrap();
        assert!(!has_for_topic(&conn, "t1").unwrap());
    }

    #[test]
    fn unknown_status_is_treated_as_interrupted() {
        assert_eq!(BtwStatus::from_db_str("running"), BtwStatus::Running);
        assert_eq!(BtwStatus::from_db_str("weird"), BtwStatus::Interrupted);
    }
}
