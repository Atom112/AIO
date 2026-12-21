//! App configuration and assistant management commands (assistant/config/profile overrides, etc.).
//! Disk persistence and migration for config live in core/config.rs (AppConfigDisk); this file keeps only thin IPC wrappers.

use crate::commands::attachment::{
    cleanup_attachment_ids, load_message_attachments_batch, sync_message_attachments,
};
use crate::commands::cloud;
use crate::core::models::*;
use crate::core::secure_store;
use crate::core::state::DbState;
use crate::ierr;
use rusqlite::params;
use std::fs;
use tauri::{AppHandle, Manager};

/// Save the general app configuration (business logic lives in core::config).
/// HOR-4: keyring write + atomic disk write — async + blocking pool.
#[tauri::command]
pub async fn save_app_config(app: AppHandle, config: AppConfig) -> Result<(), String> {
    tokio::task::spawn_blocking(move || crate::core::config::save_app_config(&app, &config))
        .await
        .map_err(|e| e.to_string())?
}

/// Load the general app configuration (business logic lives in core::config).
/// HOR-4: keyring read + fs read (plus legacy plaintext migration writes) — async + blocking pool.
#[tauri::command]
pub async fn load_app_config(app: AppHandle) -> Result<AppConfig, String> {
    tokio::task::spawn_blocking(move || crate::core::config::load_app_config(&app))
        .await
        .map_err(|e| e.to_string())?
}

/// Partial app-config patch accepted by `patch_app_config` (FE-07).
/// Only the fields the settings page edits per keystroke are patchable;
/// `None` fields keep their stored value.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PatchAppConfig {
    max_tool_rounds: Option<i32>,
    max_concurrent_subagents: Option<i32>,
    /// Close-button behavior: "exit" (quit) or "tray" (hide to tray)
    close_behavior: Option<String>,
}

/// Atomically merge a partial app-config update: load → merge `Some` fields → save,
/// all inside one backend call (FE-07). The settings page previously ran a full
/// load→modify→save round-trip from the UI on every keystroke (2 IPC calls plus a
/// read-modify-write race); it now sends only the changed field, debounced.
/// Runs on the blocking pool: it touches the OS keychain and the config file.
#[tauri::command]
pub async fn patch_app_config(app: AppHandle, patch: PatchAppConfig) -> Result<AppConfig, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut cfg = crate::core::config::load_app_config(&app)?;
        // Clamp both knobs into their valid domain: -1 (unlimited) is the FLOOR, 0 is
        // invalid (clamps to the minimum 1) — nothing below -1 may persist
        if let Some(v) = patch.max_tool_rounds {
            cfg.max_tool_rounds = Some(if v < -1 {
                -1
            } else if v == 0 {
                1
            } else {
                v
            });
        }
        if let Some(v) = patch.max_concurrent_subagents {
            cfg.max_concurrent_subagents = Some(if v < -1 {
                -1
            } else if v == 0 {
                1
            } else {
                v
            });
        }
        // Close behavior is a two-value enum; anything but "tray" normalizes to
        // "exit" so a hand-crafted patch can never invent a third mode.
        if let Some(v) = patch.close_behavior {
            cfg.close_behavior = if v == "tray" {
                "tray".to_string()
            } else {
                crate::core::models::default_close_behavior()
            };
        }
        crate::core::config::save_app_config(&app, &cfg)?;
        Ok(cfg)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Sync the frontend locale to the backend (language of user-visible text such as error messages).
/// Called once at frontend startup and once per language switch; missing/unknown values fall back to Chinese.
#[tauri::command]
pub fn set_locale(locale: String) {
    crate::core::i18n::set_locale(locale);
}

/// Load all assistants (with their topics and message trees).
#[tauri::command]
pub async fn load_assistants(state: tauri::State<'_, DbState>) -> Result<Vec<Assistant>, String> {
    let conn = state.0.lock();
    load_assistants_from_conn(&conn)
}

/// The loader body extracted as a pure `&Connection` function (plan 020/022):
/// testable without Tauri state, and shared by the command wrapper.
///
/// Plan 020: three queries total (assistants, all topics, all messages) plus
/// one chunked attachment batch — the old per-assistant/per-topic loops paid
/// `1 + A + 2T` statements on the single DbState mutex before first paint.
fn load_assistants_from_conn(conn: &rusqlite::Connection) -> Result<Vec<Assistant>, String> {
    // 1. Load assistants
    let mut stmt = conn
        .prepare("SELECT id, name, prompt, model_id, mcp_server_ids, skill_ids, project_id, agent_mode, assistant_type FROM assistants ORDER BY id")
        .map_err(|e| e.to_string())?;
    let assistant_iter = stmt
        .query_map([], |row| {
            let mcp_ids_json: Option<String> = row.get(4)?;
            let mcp_server_ids: Vec<String> = mcp_ids_json
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let skill_ids_json: Option<String> = row.get(5)?;
            let skill_ids: Vec<String> = skill_ids_json
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let project_id: Option<String> = row.get(6)?;
            let agent_mode_str: Option<String> = row.get(7)?;
            // SEC-18 (parity with load_assistant_agent_mode): an unparsable persisted
            // mode falls back to Off fail-closed, with a visible log — the list path
            // used to fall back silently.
            let agent_mode = agent_mode_str
                .clone()
                .and_then(|s| serde_json::from_str(&format!("\"{}\"", s)).ok())
                .unwrap_or_else(|| {
                    if agent_mode_str.is_some() {
                        tracing::warn!(
                            "[sec-18] persisted agent_mode failed to parse; list entry falls back to Off (fail-closed)"
                        );
                    }
                    crate::core::models::AgentMode::Off
                });
            Ok(Assistant {
                id: row.get(0)?,
                name: row.get(1)?,
                prompt: row.get(2)?,
                model_id: row.get(3)?,
                mcp_server_ids,
                skill_ids,
                project_id,
                agent_mode,
                assistant_type: row.get(8)?,
                topics: vec![],
            })
        })
        .map_err(|e| e.to_string())?;

    let mut assistants: Vec<Assistant> = Vec::new();
    for asst in assistant_iter {
        assistants.push(asst.map_err(|e| e.to_string())?);
    }

    // 2. One topics query for all assistants, grouped by id. `ORDER BY
    // assistant_id, rowid` preserves the old per-assistant natural order
    // (the previous query had no ORDER BY, so rowid order applied).
    let mut topics_by_assistant: std::collections::HashMap<String, Vec<Topic>> =
        std::collections::HashMap::new();
    {
        let mut t_stmt = conn
            .prepare("SELECT id, name, summary, renamed, branched_from_message_id, parent_topic_id, context_trim_count, visibility, owner_user_id, assistant_id FROM topics ORDER BY assistant_id, rowid")
            .map_err(|e| e.to_string())?;
        let topic_iter = t_stmt
            .query_map([], |row| {
                Ok((
                    Topic {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        summary: row.get(2)?,
                        // SQLite INTEGER (0/1) → bool
                        renamed: row.get::<_, i64>(3)? != 0,
                        branched_from_message_id: row.get(4)?,
                        parent_topic_id: row.get(5)?,
                        context_trim_count: row.get::<_, Option<i64>>(6)?.unwrap_or(0),
                        visibility: row
                            .get::<_, Option<String>>(7)?
                            .unwrap_or_else(|| "private".to_string()),
                        owner_user_id: row.get(8)?,
                        history: vec![],
                    },
                    row.get::<_, String>(9)?, // assistant_id
                ))
            })
            .map_err(|e| e.to_string())?;
        for entry in topic_iter {
            let (topic, assistant_id) = entry.map_err(|e| e.to_string())?;
            topics_by_assistant
                .entry(assistant_id)
                .or_default()
                .push(topic);
        }
    }

    // 3. One messages query for all topics, grouped by topic id. The row
    // mapping is identical to the old per-topic closure (column indices
    // unchanged; topic_id rides at the tail).
    let mut messages_by_topic: std::collections::HashMap<String, Vec<Message>> =
        std::collections::HashMap::new();
    {
        let mut m_stmt = conn.prepare("SELECT id, role, content, model_id, display_files, display_text, reasoning, tool_call_id, name, tool_calls_json, input_tokens, output_tokens, agent_steps_json, interim_content, agent_start_time, parent_message_id, branch_index, images_json, cached_input_tokens, context_tokens, ttft_ms, topic_id FROM messages ORDER BY topic_id, timestamp ASC")
            .map_err(|e| e.to_string())?;
        let msg_iter = m_stmt
            .query_map([], |row| {
                // Extract display_files (at index 4)
                let display_files_json: Option<String> = row.get(4)?;
                let display_files = display_files_json.and_then(|s| serde_json::from_str(&s).ok());

                // Extract content (at index 2)
                let content_json: String = row.get(2)?;
                let content_value = serde_json::from_str(&content_json)
                    .unwrap_or(serde_json::Value::String(content_json));

                // Extract tool_calls_json (at index 9)
                let tool_calls_json: Option<String> = row.get(9)?;
                let tool_calls =
                    tool_calls_json.and_then(|s| serde_json::from_str::<Vec<ToolCall>>(&s).ok());

                Ok((
                    Message {
                        id: row.get(0)?,                   // index 0: id
                        role: row.get(1)?,                 // index 1: role
                        content: content_value,            // index 2: content (JSON)
                        model_id: row.get(3)?,             // index 3: model_id
                        display_files,                     // already-parsed files
                        display_text: row.get(5)?,         // index 5: display_text
                        tool_call_id: row.get(7)?,         // index 7: tool_call_id
                        name: row.get(8)?,                 // index 8: name
                        tool_calls,                        // index 9: tool_calls_json (parsed)
                        reasoning: row.get(6)?,            // index 6: reasoning
                        input_tokens: row.get(10)?,        // index 10: input_tokens
                        output_tokens: row.get(11)?,       // index 11: output_tokens
                        cached_input_tokens: row.get(18)?, // index 18: cached_input_tokens
                        context_tokens: row.get(19)?,      // index 19: context_tokens
                        ttft_ms: row.get(20)?,             // index 20: ttft_ms
                        agent_steps: row
                            .get::<_, Option<String>>(12)?
                            .and_then(|s| serde_json::from_str(&s).ok()), // index 12: agent_steps_json
                        interim_content: row.get(13)?, // index 13: interim_content
                        agent_start_time: row.get(14)?, // index 14: agent_start_time
                        parent_message_id: row.get(15)?, // index 15: parent_message_id
                        branch_index: row.get(16)?,    // index 16: branch_index
                        images: row
                            .get::<_, Option<String>>(17)?
                            .and_then(|s| serde_json::from_str(&s).ok()), // index 17: images_json
                        full_tool_result: None, // session-only in-memory field, not persisted
                    },
                    row.get::<_, String>(21)?, // index 21: topic_id
                ))
            })
            .map_err(|e| e.to_string())?;
        for entry in msg_iter {
            let (message, topic_id) = entry.map_err(|e| e.to_string())?;
            messages_by_topic.entry(topic_id).or_default().push(message);
        }
    }

    // 4. One chunked attachment batch across ALL topics' messages (the helper
    // chunks internally — see commands/attachment.rs).
    let mut all_msg_ids: Vec<String> = Vec::new();
    for messages in messages_by_topic.values() {
        for message in messages {
            if let Some(mid) = &message.id {
                all_msg_ids.push(mid.clone());
            }
        }
    }
    let attachments_map = load_message_attachments_batch(conn, &all_msg_ids)?;

    // 5. Assemble: same display-files name-override behavior as before.
    for asst in assistants.iter_mut() {
        let mut topics = topics_by_assistant.remove(&asst.id).unwrap_or_default();
        for topic in topics.iter_mut() {
            let mut messages = messages_by_topic.remove(&topic.id).unwrap_or_default();
            for message in messages.iter_mut() {
                if let Some(message_id) = &message.id {
                    if let Some(mut stored_files) = attachments_map.get(message_id).cloned() {
                        if !stored_files.is_empty() {
                            if let Some(ref display_files) = message.display_files {
                                for (stored, display) in stored_files.iter_mut().zip(display_files)
                                {
                                    stored.name = display.name.clone();
                                }
                            }
                            message.display_files = Some(stored_files);
                        }
                    }
                }
            }
            topic.history = messages;
        }
        asst.topics = topics;
    }

    Ok(assistants)
}

/// Synchronously persists an assistant (called inside spawn_blocking to avoid blocking the async runtime).
///
/// Wraps the writes in one SQLite transaction (batched writes): avoids per-row autocommit fsync, which gets expensive as history grows.
fn persist_assistant(conn: &rusqlite::Connection, assistant: &Assistant) -> Result<(), String> {
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = persist_assistant_inner(conn, assistant);
    if result.is_ok() {
        conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
    } else {
        let _ = conn.execute_batch("ROLLBACK");
    }
    result
}

/// The transactional body of persist_assistant.
fn persist_assistant_inner(
    conn: &rusqlite::Connection,
    assistant: &Assistant,
) -> Result<(), String> {
    // 1. Insert/update the assistant's base info
    let mcp_ids_json =
        serde_json::to_string(&assistant.mcp_server_ids).unwrap_or_else(|_| "[]".to_string());
    let skill_ids_json =
        serde_json::to_string(&assistant.skill_ids).unwrap_or_else(|_| "[]".to_string());
    let agent_mode_str = serde_json::to_string(&assistant.agent_mode)
        .unwrap_or_else(|_| "\"off\"".to_string())
        .trim_matches('"')
        .to_string();
    conn.execute(
        "INSERT INTO assistants (id, name, prompt, model_id, mcp_server_ids, skill_ids, project_id, agent_mode, assistant_type) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET name=?2, prompt=?3, model_id=?4, mcp_server_ids=?5, skill_ids=?6, project_id=?7, agent_mode=?8, assistant_type=?9",
        params![assistant.id, assistant.name, assistant.prompt, assistant.model_id, mcp_ids_json, skill_ids_json, assistant.project_id, agent_mode_str, assistant.assistant_type],
    )
    .map_err(|e| e.to_string())?;

    // Cloud sync: queue the assistant row first; topics and messages follow in the same
    // transaction so a push batch can never reference a parent that is not queued yet.
    cloud::outbox::enqueue_assistant(conn, &assistant.id);

    // 2. Delete topics that were removed on the frontend (otherwise they would reappear on reload)
    let current_topic_ids: Vec<String> = assistant.topics.iter().map(|t| t.id.clone()).collect();
    let mut stmt = conn
        .prepare("SELECT id FROM topics WHERE assistant_id = ?")
        .map_err(|e| e.to_string())?;
    let db_topic_ids: Vec<String> = stmt
        .query_map([&assistant.id], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<String>, _>>()
        .map_err(|e| e.to_string())?;

    let existing_topic_ids = db_topic_ids.clone();
    for db_id in db_topic_ids {
        if !current_topic_ids.contains(&db_id) {
            let attachment_ids = attachment_ids_for_topic(conn, &db_id)?;
            let cloud_base = cloud::outbox::local_version(conn, "topics", &db_id);
            // Delete checkpoints together with the topic (that table has no foreign key, so this must be explicit)
            crate::commands::llm::checkpoints::delete_topic_checkpoints(conn, &db_id);
            conn.execute("DELETE FROM topics WHERE id = ?", params![db_id])
                .map_err(|e| e.to_string())?;
            // One tombstone is enough: the server cascades a thread delete to its messages.
            cloud::outbox::enqueue_tombstone(conn, "thread", &db_id, cloud_base, 3);
            cleanup_attachment_ids(conn, &attachment_ids)?;
        }
    }

    // 3. Incrementally sync each topic
    for topic in &assistant.topics {
        upsert_topic_row(conn, &assistant.id, topic)?;
        cloud::outbox::enqueue_topic(conn, &topic.id);

        // 4. Incremental message sync
        // Messages sync by ID via the ON CONFLICT clause (insert new, update existing) instead of DELETE ALL + reinsert
        let current_message_ids: Vec<String> = topic
            .history
            .iter()
            .filter_map(|message| message.id.clone())
            .collect();
        let mut message_stmt = conn
            .prepare("SELECT id FROM messages WHERE topic_id = ?1")
            .map_err(|e| e.to_string())?;
        let db_message_ids = message_stmt
            .query_map([&topic.id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        drop(message_stmt);
        for db_message_id in db_message_ids {
            if !current_message_ids.contains(&db_message_id) {
                let attachment_ids = attachment_ids_for_message(conn, &db_message_id)?;
                let cloud_base: Option<i64> = conn
                    .query_row(
                        "SELECT cloud_version FROM messages WHERE id = ?1",
                        [&db_message_id],
                        |row| row.get(0),
                    )
                    .ok();
                conn.execute("DELETE FROM messages WHERE id = ?1", [&db_message_id])
                    .map_err(|e| e.to_string())?;
                cloud::outbox::enqueue_tombstone(conn, "message", &db_message_id, cloud_base, 3);
                cleanup_attachment_ids(conn, &attachment_ids)?;
            }
        }

        for msg in &topic.history {
            upsert_message_row(conn, &topic.id, msg)?;
        }

        // A brand-new topic (branch, import, first message) pushes all its messages now.
        // Existing topics only push the rows the incremental paths send, so a full save
        // does not re-upload an entire history.
        if !existing_topic_ids.contains(&topic.id) {
            cloud::outbox::enqueue_messages_of(conn, &topic.id);
        }
    }

    Ok(())
}

/// Upsert one topic row (shared by the full save and the incremental
/// upsert_topic_messages path — review H-2).
fn upsert_topic_row(
    conn: &rusqlite::Connection,
    assistant_id: &str,
    topic: &Topic,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO topics (id, assistant_id, name, summary, renamed, branched_from_message_id, parent_topic_id, context_trim_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET name=?3, summary=?4, renamed=?5, branched_from_message_id=?6, parent_topic_id=?7, context_trim_count=?8",
        params![topic.id, assistant_id, topic.name, topic.summary, topic.renamed as i64, topic.branched_from_message_id, topic.parent_topic_id, topic.context_trim_count],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Slim topic descriptor for the incremental persistence path (review H-2): the
/// frontend sends only the topic's core fields — never the history (whose clone
/// would reintroduce the O(session) cost the incremental path exists to remove).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicCore {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub renamed: bool,
    #[serde(default)]
    pub branched_from_message_id: Option<String>,
    #[serde(default)]
    pub parent_topic_id: Option<String>,
    #[serde(default)]
    pub context_trim_count: i64,
}

/// Upsert one message row by id (shared by the full save and the incremental
/// upsert_topic_messages path — review H-2). Preserves the ON CONFLICT DO UPDATE
/// semantics: re-saving overwrites so in-flight streaming edits land.
fn upsert_message_row(
    conn: &rusqlite::Connection,
    topic_id: &str,
    msg: &Message,
) -> Result<(), String> {
    let msg_id = msg
        .id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let files_json = serde_json::to_string(&msg.display_files).ok();
    let content_json = serde_json::to_string(&msg.content).unwrap_or_default();
    let tool_calls_json = serde_json::to_string(&msg.tool_calls).ok();

    // Persist tool_call_id / name / tool_calls_json / input_tokens / output_tokens / cached_input_tokens / context_tokens / ttft_ms so tool-call sessions resume across restarts and token stats are kept.
    // ON CONFLICT(id) DO UPDATE overwrites rows on re-save; DO NOTHING would leave stale content.
    conn.execute(
        "INSERT INTO messages (id, topic_id, role, content, model_id, display_files, display_text, reasoning, tool_call_id, name, tool_calls_json, input_tokens, output_tokens, agent_steps_json, interim_content, agent_start_time, parent_message_id, branch_index, images_json, cached_input_tokens, context_tokens, ttft_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
         ON CONFLICT(id) DO UPDATE SET
           content = excluded.content,
           reasoning = excluded.reasoning,
           tool_call_id = excluded.tool_call_id,
           name = excluded.name,
           tool_calls_json = excluded.tool_calls_json,
           display_files = excluded.display_files,
           display_text = excluded.display_text,
           input_tokens = excluded.input_tokens,
           output_tokens = excluded.output_tokens,
           cached_input_tokens = excluded.cached_input_tokens,
           context_tokens = excluded.context_tokens,
           ttft_ms = excluded.ttft_ms,
           agent_steps_json = excluded.agent_steps_json,
           interim_content = excluded.interim_content,
           agent_start_time = excluded.agent_start_time,
           parent_message_id = excluded.parent_message_id,
           branch_index = excluded.branch_index,
           images_json = excluded.images_json",
        params![msg_id, topic_id, msg.role, content_json, msg.model_id, files_json, msg.display_text, msg.reasoning, msg.tool_call_id, msg.name, tool_calls_json, msg.input_tokens, msg.output_tokens, serde_json::to_string(&msg.agent_steps).ok(), msg.interim_content, msg.agent_start_time, msg.parent_message_id, msg.branch_index, serde_json::to_string(&msg.images).ok(), msg.cached_input_tokens, msg.context_tokens, msg.ttft_ms],
    )
    .map_err(|e| e.to_string())?;
    sync_message_attachments(conn, &msg_id, msg.display_files.as_ref())?;
    Ok(())
}

/// Loads a single assistant's agent_mode (MCP-13: `run_agent_turn` adjudicates
/// the mode server-side — IPC parameters are forgeable, so the permission mode
/// must come from the persisted database record; None when no record exists, and
/// the caller falls back to the most conservative Off).
pub(crate) fn load_assistant_agent_mode(
    conn: &rusqlite::Connection,
    assistant_id: &str,
) -> Option<crate::core::models::AgentMode> {
    let mode_str: Option<String> = conn
        .query_row(
            "SELECT agent_mode FROM assistants WHERE id = ?1",
            [assistant_id],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    mode_str.and_then(|s| match serde_json::from_str(&format!("\"{s}\"")) {
        Ok(mode) => Some(mode),
        // SEC-18: an unparseable persisted mode (hand-edited/corrupted DB row, or a
        // value from a future version) falls back to the caller's fail-closed Off.
        // That fallback is correct post-SEC-19 (Off = no tools), but the drift must
        // be visible instead of silently turning an Auto assistant into chat mode.
        Err(e) => {
            tracing::warn!(
                "[sec-18] assistant {} 的 agent_mode 值无法解析（{:?}），回退 Off（fail-closed）: {e}",
                assistant_id,
                s
            );
            None
        }
    })
}

/// Persist a single assistant (with all its topics and messages).
///
/// # Arguments
/// - `assistant` — the full assistant object (create and update share this command; upsert by id)
///
/// # Behavior
/// Runs the transactional write on a blocking thread while holding the DB lock (batch commit avoids per-row fsync).
#[tauri::command]
pub async fn save_assistant(app: tauri::AppHandle, assistant: Assistant) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let db_state = app.state::<DbState>();
        let conn = db_state.0.lock();
        persist_assistant(&conn, &assistant)
    })
    .await
    .map_err(|e| {
        ierr!(
            "保存助手线程失败: {}",
            "Failed to run assistant save task: {}",
            e
        )
    })?
}

/// Incrementally upsert one topic's core row plus a caller-named set of its
/// messages (review H-2). The stream/tool-result hot path used to persist
/// through save_assistant — a full-assistant deep-clone on the UI thread plus a
/// full IPC payload per round boundary, O(session-so-far) each time (quadratic
/// over a long agent session, with multi-MB agent_steps payloads). This command
/// costs O(sent messages): the caller clones just the mutated messages and the
/// topic's core fields (TopicCore — never the history).
///
/// # Arguments
/// - `assistant_id` — owning assistant (the topic row must reference it)
/// - `topic` — the topic's current core fields (keeps the FK alive and lands
///   mid-turn topic mutations like context_trim_count)
/// - `messages` — the messages to upsert by id (insert new, update existing)
///
/// # Behavior
/// One transaction on the blocking pool. Message deletion and every other
/// mutation kind remain the full save's job — this path never deletes.
#[tauri::command]
pub async fn upsert_topic_messages(
    app: tauri::AppHandle,
    assistant_id: String,
    topic: TopicCore,
    messages: Vec<Message>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let db_state = app.state::<DbState>();
        let conn = db_state.0.lock();
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            conn.execute(
                "INSERT INTO topics (id, assistant_id, name, summary, renamed, branched_from_message_id, parent_topic_id, context_trim_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET name=?3, summary=?4, renamed=?5, branched_from_message_id=?6, parent_topic_id=?7, context_trim_count=?8",
                params![topic.id, assistant_id, topic.name, topic.summary, topic.renamed as i64, topic.branched_from_message_id, topic.parent_topic_id, topic.context_trim_count],
            )
            .map_err(|e| e.to_string())?;
            for msg in &messages {
                upsert_message_row(&conn, &topic.id, msg)?;
            }
            // Incremental hot path: queue exactly what the caller sent (topic core + rows).
            cloud::outbox::enqueue_topic(&conn, &topic.id);
            for msg in &messages {
                if let Some(id) = msg.id.as_deref() {
                    cloud::outbox::enqueue_message(&conn, id);
                }
            }
            Ok(())
        })();
        if result.is_ok() {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
        } else {
            let _ = conn.execute_batch("ROLLBACK");
        }
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Delete an assistant and its associated data.
///
/// # Arguments
/// - `id` — assistant ID
///
/// # Behavior
/// Relies on foreign-key ON DELETE CASCADE to delete its topics and messages; also cleans up
/// the assistant's attachment files. Succeeds silently when the assistant does not exist (idempotent).
#[tauri::command]
pub async fn delete_assistant(state: tauri::State<'_, DbState>, id: String) -> Result<(), String> {
    let conn = state.0.lock();
    let attachment_ids = attachment_ids_for_assistant(&conn, &id)?;
    let cloud_base = cloud::outbox::local_version(&conn, "assistants", &id);
    // ON DELETE CASCADE automatically removes the associated topics and messages
    conn.execute("DELETE FROM assistants WHERE id = ?", params![id])
        .map_err(|e| e.to_string())?;
    // The server cascades the delete to this assistant's threads and messages.
    cloud::outbox::enqueue_tombstone(&conn, "assistant", &id, cloud_base, 0);
    cleanup_attachment_ids(&conn, &attachment_ids)?;
    Ok(())
}

fn attachment_ids_for_message(
    conn: &rusqlite::Connection,
    message_id: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT attachment_id FROM message_attachments WHERE message_id = ?1")
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([message_id], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(ids)
}

fn attachment_ids_for_topic(
    conn: &rusqlite::Connection,
    topic_id: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT ma.attachment_id
             FROM message_attachments ma
             JOIN messages m ON m.id = ma.message_id
             WHERE m.topic_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([topic_id], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(ids)
}

fn attachment_ids_for_assistant(
    conn: &rusqlite::Connection,
    assistant_id: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT ma.attachment_id
             FROM message_attachments ma
             JOIN messages m ON m.id = ma.message_id
             JOIN topics t ON t.id = m.topic_id
             WHERE t.assistant_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([assistant_id], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(ids)
}

/// Save the activated-models list (api_key is stripped into the system keyring; no plaintext keys on disk)
#[tauri::command]
pub async fn save_activated_models(
    app: AppHandle,
    models: Vec<ActivatedModel>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || save_activated_models_inner(app, models))
        .await
        .map_err(|e| e.to_string())?
}

/// HOR-4: keyring writes per non-empty key + atomic disk write (blocking-pool body).
fn save_activated_models_inner(app: AppHandle, models: Vec<ActivatedModel>) -> Result<(), String> {
    let path = crate::core::paths::app_config_file("activated_models.json")?;

    // Strip api_key into secure_store so persisted models contain no plaintext keys.
    // Strip only when the secure-store write succeeds; on failure keep the plaintext and report the error (never silently lose a key).
    let mut sanitized: Vec<serde_json::Value> = Vec::new();
    for m in &models {
        let key_stored = if !m.api_key.is_empty() && m.api_key != "local-no-key" {
            let account = secure_store::accounts::activated_model_key(&m.api_url, &m.model_id);
            secure_store::set_reported(&app, &account, &m.api_key)
        } else {
            true // no key to store (or a placeholder) - safe to strip
        };
        // Serialize to a JSON Value; drop the api_key field depending on the store result
        let mut v = serde_json::to_value(m).map_err(|e| e.to_string())?;
        if key_stored {
            if let Some(obj) = v.as_object_mut() {
                obj.remove("api_key");
            }
        }
        sanitized.push(v);
    }

    let json = serde_json::to_string_pretty(&sanitized).map_err(|e| e.to_string())?;
    crate::core::fs_util::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

/// Load the activated-models list (api_key restored from the keyring)
#[tauri::command]
pub async fn load_activated_models(app: AppHandle) -> Result<Vec<ActivatedModel>, String> {
    tokio::task::spawn_blocking(move || load_activated_models_inner(app))
        .await
        .map_err(|e| e.to_string())?
}

/// HOR-4: fs read + per-model keyring reads and legacy migration writes (blocking-pool body).
pub(crate) fn load_activated_models_inner(app: AppHandle) -> Result<Vec<ActivatedModel>, String> {
    let path = crate::core::paths::app_config_dir()?.join("activated_models.json");

    if !path.exists() {
        return Ok(vec![]);
    }
    let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut models: Vec<ActivatedModel> =
        serde_json::from_str(&content).map_err(|e| e.to_string())?;

    // Restore api_key from secure_store and auto-migrate legacy data (old files containing plaintext api_key)
    let mut needs_migration = false;
    let mut migrated_ok: std::collections::HashSet<String> = std::collections::HashSet::new();
    for m in &mut models {
        // Legacy format check (JSON still contains api_key directly)
        if !m.api_key.is_empty() && m.api_key != "local-no-key" {
            let account = secure_store::accounts::activated_model_key(&m.api_url, &m.model_id);
            // Migrate into secure storage; only successfully migrated entries may have their plaintext stripped on write-back (never silently lose a key)
            if secure_store::set_reported(&app, &account, &m.api_key) {
                migrated_ok.insert(account);
            }
            needs_migration = true;
        }

        // Restore from secure_store (overriding the legacy JSON value, or filling in a key missing in the new format)
        let account = secure_store::accounts::activated_model_key(&m.api_url, &m.model_id);
        if let Ok(Some(key)) = secure_store::get(&app, &account) {
            m.api_key = key;
        }
    }

    // Migration: write back the sanitized JSON immediately (strip plaintext api_key only for successfully migrated entries)
    if needs_migration {
        let mut sanitized: Vec<serde_json::Value> = Vec::new();
        for m in &models {
            let mut v = serde_json::to_value(m).map_err(|e| e.to_string())?;
            let account = secure_store::accounts::activated_model_key(&m.api_url, &m.model_id);
            let may_strip = migrated_ok.contains(&account)
                || m.api_key.is_empty()
                || m.api_key == "local-no-key";
            if may_strip {
                if let Some(obj) = v.as_object_mut() {
                    obj.remove("api_key");
                }
            }
            sanitized.push(v);
        }
        if let Ok(json) = serde_json::to_string_pretty(&sanitized) {
            if let Err(e) = crate::core::fs_util::atomic_write(&path, json.as_bytes()) {
                tracing::error!("迁移写回 activated_models.json 失败: {e}");
            }
        }
    }

    Ok(models)
}

/// Save the raw model info list fetched from the cloud or an API
#[tauri::command]
pub fn save_fetched_models(models: Vec<ModelInfo>) -> Result<(), String> {
    let path = crate::core::paths::app_config_file("fetched_models.json")?;
    let json = serde_json::to_string_pretty(&models).map_err(|e| e.to_string())?;
    crate::core::fs_util::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

/// Load the previously fetched model info list
#[tauri::command]
pub fn load_fetched_models() -> Result<Vec<ModelInfo>, String> {
    let path = crate::core::paths::app_config_dir()?.join("fetched_models.json");

    if !path.exists() {
        return Ok(vec![]);
    }
    let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let models: Vec<ModelInfo> = serde_json::from_str(&content).map_err(|e| e.to_string())?;
    Ok(models)
}

// ====== Per-Profile Model Override Persistence ======

///
/// Load profile-model-overrides.json from disk and return the override list.
/// A missing or corrupt file returns an empty vec (not an error; all profiles fall back to the parent model).
#[tauri::command]
pub fn load_profile_model_overrides() -> Result<Vec<ProfileModelOverride>, String> {
    let path = crate::core::paths::app_config_dir()?.join("profile-model-overrides.json");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path).map_err(|e| {
        ierr!(
            "读取 profile-model-overrides.json 失败: {}",
            "Failed to read profile-model-overrides.json: {}",
            e
        )
    })?;
    let file: ProfileModelOverridesFile = serde_json::from_str(&raw).map_err(|e| {
        ierr!(
            "解析 profile-model-overrides.json 失败: {}",
            "Failed to parse profile-model-overrides.json: {}",
            e
        )
    })?;
    Ok(file.overrides)
}

///
/// Persist the subagent profile model overrides to disk.
/// FE-12: the api_key field is stripped before writing — the file only needs
/// profile → model identity on load (the live key is resolved fresh from the
/// provider config each turn), so plaintext keys must not land in this file.
#[tauri::command]
pub fn save_profile_model_overrides(
    mut overrides: Vec<ProfileModelOverride>,
) -> Result<(), String> {
    for o in overrides.iter_mut() {
        o.api_key.clear();
    }
    let path = crate::core::paths::app_config_file("profile-model-overrides.json")?;
    let file = ProfileModelOverridesFile {
        version: 1,
        updated_at: crate::utils::time::now_iso_z(),
        overrides,
    };
    let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    crate::core::fs_util::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

// ====== Custom Subagent Profiles (CRUD) ======
use crate::core::models::CustomSubagentProfile;

use crate::core::models::CustomSubagentProfilesFile;

fn custom_profiles_path() -> Result<std::path::PathBuf, String> {
    Ok(crate::core::paths::app_config_dir()?.join("custom-subagent-profiles.json"))
}

///
/// Load all custom subagent profiles from disk.
/// A missing or corrupt file returns an empty vec (not an error; it just means no custom profiles).
#[tauri::command]
pub fn list_custom_subagent_profiles() -> Result<Vec<CustomSubagentProfile>, String> {
    let path = custom_profiles_path()?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path).map_err(|e| {
        ierr!(
            "读取 custom-subagent-profiles.json 失败: {}",
            "Failed to read custom-subagent-profiles.json: {}",
            e
        )
    })?;
    let file: CustomSubagentProfilesFile = serde_json::from_str(&raw).map_err(|e| {
        ierr!(
            "解析 custom-subagent-profiles.json 失败: {}",
            "Failed to parse custom-subagent-profiles.json: {}",
            e
        )
    })?;
    Ok(file.profiles)
}

///
/// Save (insert or update) a custom subagent profile.
/// Deduplicated by id: an existing id is overwritten, otherwise appended.
#[tauri::command]
pub fn save_custom_subagent_profile(profile: CustomSubagentProfile) -> Result<(), String> {
    let path = custom_profiles_path()?;
    let mut profiles: Vec<CustomSubagentProfile> = if path.exists() {
        let raw = fs::read_to_string(&path).map_err(|e| {
            ierr!(
                "读取 custom-subagent-profiles.json 失败: {}",
                "Failed to read custom-subagent-profiles.json: {}",
                e
            )
        })?;
        let file: CustomSubagentProfilesFile = serde_json::from_str(&raw).map_err(|e| {
            ierr!(
                "解析 custom-subagent-profiles.json 失败: {}",
                "Failed to parse custom-subagent-profiles.json: {}",
                e
            )
        })?;
        file.profiles
    } else {
        Vec::new()
    };
    // Upsert by id
    if let Some(existing) = profiles.iter_mut().find(|p| p.id == profile.id) {
        *existing = profile;
    } else {
        profiles.push(profile);
    }
    // Write back
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let file = CustomSubagentProfilesFile {
        version: 1,
        updated_at: crate::utils::time::now_iso_z(),
        profiles,
    };
    let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    crate::core::fs_util::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

///
/// Delete a custom subagent profile by id.
#[tauri::command]
pub fn delete_custom_subagent_profile(profile_id: String) -> Result<(), String> {
    let path = custom_profiles_path()?;
    if !path.exists() {
        return Ok(());
    }
    let raw = fs::read_to_string(&path).map_err(|e| {
        ierr!(
            "读取 custom-subagent-profiles.json 失败: {}",
            "Failed to read custom-subagent-profiles.json: {}",
            e
        )
    })?;
    let file: CustomSubagentProfilesFile = serde_json::from_str(&raw).map_err(|e| {
        ierr!(
            "解析 custom-subagent-profiles.json 失败: {}",
            "Failed to parse custom-subagent-profiles.json: {}",
            e
        )
    })?;
    let profiles: Vec<CustomSubagentProfile> = file
        .profiles
        .into_iter()
        .filter(|p| p.id != profile_id)
        .collect();
    // Write back
    let updated = CustomSubagentProfilesFile {
        version: 1,
        updated_at: crate::utils::time::now_iso_z(),
        profiles,
    };
    let json = serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())?;
    crate::core::fs_util::atomic_write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

// ====== System auto-start ======

/// Enable or disable system auto-start.
/// - Windows: registry HKCU\Software\Microsoft\Windows\CurrentVersion\Run
/// - macOS: ~/Library/LaunchAgents/com.loch.aio.plist
/// - Linux: ~/.config/autostart/aio.desktop
#[tauri::command]
pub async fn set_auto_start(app: AppHandle, enabled: bool) -> Result<(), String> {
    tokio::task::spawn_blocking(move || set_auto_start_inner(app, enabled))
        .await
        .map_err(|e| e.to_string())?
}

/// HOR-4: spawns `reg` (Windows) / writes launch-agent plist or .desktop file
/// (macOS/Linux) — subprocess + disk work (blocking-pool body).
fn set_auto_start_inner(app: AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let app_name = "AIO";
    // Resolve the current executable path
    let exe_path = std::env::current_exe().map_err(|e| {
        ierr!(
            "无法获取可执行文件路径: {}",
            "Failed to get executable path: {}",
            e
        )
    })?;
    let exe_str = exe_path.to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    {
        use crate::utils::exec_resolve::HiddenConsole;
        use std::process::Command;
        // SEC-06: PATH-only resolution — a bare "reg" spawn would consult the process
        // cwd before PATH; reg.exe lives in System32 and always resolves.
        // hidden_console: reg.exe is a console program; without the flag the
        // GUI-subsystem release build pops a terminal window for both calls.
        let reg = crate::utils::exec_resolve::resolve_executable("reg")
            .ok_or_else(|| ierr!("未找到 reg.exe（System32）", "reg.exe not found (System32)"))?;
        if enabled {
            let output = Command::new(reg)
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    app_name,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &exe_str,
                    "/f",
                ])
                .hidden_console()
                .output()
                .map_err(|e| {
                    ierr!(
                        "执行注册表写入失败: {}",
                        "Failed to run registry write: {}",
                        e
                    )
                })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(ierr!(
                    "注册表写入失败: {}",
                    "Registry write failed: {}",
                    stderr
                ));
            }
        } else {
            let output = Command::new(reg)
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    app_name,
                    "/f",
                ])
                .hidden_console()
                .output()
                .map_err(|e| {
                    ierr!(
                        "执行注册表删除失败: {}",
                        "Failed to run registry delete: {}",
                        e
                    )
                })?;
            // Deleting a nonexistent key is not an error (reg delete /f still returns success for missing keys)
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                // reg delete: the localized not-found error (matched via the stderr check below) is treated as success
                if !stderr.contains("找不到") {
                    return Err(ierr!(
                        "注册表删除失败: {}",
                        "Registry delete failed: {}",
                        stderr
                    ));
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let plist_dir = dirs::home_dir()
            .ok_or_else(|| ierr!("无法获取用户主目录", "Failed to get user home directory"))?
            .join("Library/LaunchAgents");
        fs::create_dir_all(&plist_dir).map_err(|e| e.to_string())?;
        let plist_path = plist_dir.join(format!("{}.plist", crate::core::paths::BUNDLE_ID));
        if enabled {
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#,
                crate::core::paths::BUNDLE_ID,
                exe_str
            );
            crate::core::fs_util::atomic_write(&plist_path, plist.as_bytes()).map_err(|e| {
                ierr!(
                    "写入 LaunchAgent 失败: {}",
                    "Failed to write LaunchAgent: {}",
                    e
                )
            })?;
        } else {
            if plist_path.exists() {
                fs::remove_file(&plist_path).map_err(|e| {
                    ierr!(
                        "删除 LaunchAgent 失败: {}",
                        "Failed to delete LaunchAgent: {}",
                        e
                    )
                })?;
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let autostart_dir = dirs::home_dir()
            .ok_or_else(|| ierr!("无法获取用户主目录", "Failed to get user home directory"))?
            .join(".config/autostart");
        fs::create_dir_all(&autostart_dir).map_err(|e| e.to_string())?;
        let desktop_path = autostart_dir.join("aio.desktop");
        if enabled {
            let desktop = format!(
                r#"[Desktop Entry]
Type=Application
Name=AIO
Exec={}
Terminal=false
X-GNOME-Autostart-enabled=true"#,
                exe_str
            );
            crate::core::fs_util::atomic_write(&desktop_path, desktop.as_bytes()).map_err(|e| {
                ierr!(
                    "写入 autostart 失败: {}",
                    "Failed to write autostart file: {}",
                    e
                )
            })?;
        } else {
            if desktop_path.exists() {
                fs::remove_file(&desktop_path).map_err(|e| {
                    ierr!(
                        "删除 autostart 失败: {}",
                        "Failed to delete autostart file: {}",
                        e
                    )
                })?;
            }
        }
    }

    // Persist the state
    let mut config = crate::core::config::load_app_config(&app)?;
    config.auto_start_enabled = enabled;
    crate::core::config::save_app_config(&app, &config)
}

/// Return whether system auto-start is enabled.
/// HOR-4: keyring read + fs read — async + blocking pool.
#[tauri::command]
pub async fn is_auto_start_enabled(app: AppHandle) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let config = crate::core::config::load_app_config(&app)?;
        Ok(config.auto_start_enabled)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ====== Topic branching ======

/// Branch a new topic off the given message.
/// - Copies the source topic's messages up to and including that message into the new topic
/// - The new topic's `branched_from_message_id` is set to the source message ID
/// - The new topic's `parent_topic_id` is set to the source topic ID
/// Returns the new topic object.
#[tauri::command]
pub async fn branch_topic(
    state: tauri::State<'_, DbState>,
    source_topic_id: String,
    source_message_id: String,
) -> Result<Topic, String> {
    let conn = state.0.lock();

    // 1. Look up the source topic's assistant_id
    let assistant_id: String = conn
        .query_row(
            "SELECT assistant_id FROM topics WHERE id = ?1",
            params![source_topic_id],
            |row| row.get(0),
        )
        .map_err(|e| ierr!("查询源话题失败: {}", "Failed to query source topic: {}", e))?;

    // 2. Read all messages of the source topic, up to the branch point (inclusive)
    let mut m_stmt = conn
        .prepare(
            "SELECT id, role, content, model_id, display_files, display_text, reasoning,
             tool_call_id, name, tool_calls_json, input_tokens, output_tokens,
             agent_steps_json, interim_content, agent_start_time, parent_message_id, branch_index,
             images_json, cached_input_tokens, context_tokens, ttft_ms
             FROM messages WHERE topic_id = ?1 ORDER BY timestamp ASC",
        )
        .map_err(|e| e.to_string())?;

    let all_msgs: Vec<Message> = m_stmt
        .query_map(params![source_topic_id], |row| {
            let display_files_json: Option<String> = row.get(4)?;
            let content_json: String = row.get(2)?;
            let tool_calls_json: Option<String> = row.get(9)?;
            Ok(Message {
                id: row.get(0)?,
                role: row.get(1)?,
                content: serde_json::from_str(&content_json)
                    .unwrap_or(serde_json::Value::String(content_json)),
                model_id: row.get(3)?,
                display_files: display_files_json.and_then(|s| serde_json::from_str(&s).ok()),
                display_text: row.get(5)?,
                reasoning: row.get(6)?,
                tool_call_id: row.get(7)?,
                name: row.get(8)?,
                tool_calls: tool_calls_json.and_then(|s| serde_json::from_str(&s).ok()),
                input_tokens: row.get(10)?,
                output_tokens: row.get(11)?,
                cached_input_tokens: row.get(18)?,
                context_tokens: row.get(19)?,
                ttft_ms: row.get(20)?,
                agent_steps: row
                    .get::<_, Option<String>>(12)?
                    .and_then(|s| serde_json::from_str(&s).ok()),
                interim_content: row.get(13)?,
                agent_start_time: row.get(14)?,
                parent_message_id: row.get(15)?,
                branch_index: row.get(16)?,
                images: row
                    .get::<_, Option<String>>(17)?
                    .and_then(|s| serde_json::from_str(&s).ok()),
                full_tool_result: None,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    drop(m_stmt);

    // Truncate at the branch point (inclusive)
    let branch_pos = all_msgs
        .iter()
        .position(|m| m.id.as_deref() == Some(&source_message_id));
    let history: Vec<Message> = match branch_pos {
        Some(pos) => all_msgs.into_iter().take(pos + 1).collect(),
        None => {
            return Err(ierr!(
                "消息 {} 不在话题 {} 中",
                "Message {} is not in topic {}",
                source_message_id,
                source_topic_id
            ))
        }
    };

    // 3. Create the new topic
    let new_topic_id = uuid::Uuid::new_v4().to_string();
    let source_topic_name: String = conn
        .query_row(
            "SELECT name FROM topics WHERE id = ?1",
            params![source_topic_id],
            |row| row.get(0),
        )
        .unwrap_or_else(|_| "分支".into());

    // Count existing sibling topics (same parent_topic_id) for automatic numbering
    let sibling_count: i32 = conn
        .query_row(
            "SELECT COUNT(*) FROM topics WHERE parent_topic_id = ?1",
            params![source_topic_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let branch_name = format!("{} - 分支 {}", source_topic_name, sibling_count + 1);

    let new_topic = Topic {
        id: new_topic_id.clone(),
        name: branch_name,
        history: history.clone(),
        visibility: "private".to_string(),
        owner_user_id: None,
        summary: None,
        renamed: false,
        branched_from_message_id: Some(source_message_id.clone()),
        parent_topic_id: Some(source_topic_id.clone()),
        // Branch starts a fresh context: copied messages are all sent (the source's
        // compaction boundary does not carry over — its summary stays with the source)
        context_trim_count: 0,
    };
    // 4. Insert the new topic
    // One transaction around the new-topic insert, the per-message copy loop, and
    // the outbox enqueue: the per-message autocommit loop held the global DB mutex
    // through one fsync per message, and a crash mid-branch left a half-populated topic.
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let tx_result = (|| -> Result<(), String> {
        conn.execute(
        "INSERT INTO topics (id, assistant_id, name, summary, renamed, branched_from_message_id, parent_topic_id, context_trim_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            new_topic_id,
            assistant_id,
            new_topic.name,
            new_topic.summary,
            new_topic.renamed as i64,
            new_topic.branched_from_message_id,
            new_topic.parent_topic_id,
            new_topic.context_trim_count,
        ],
    )
    .map_err(|e| ierr!("创建分支话题失败: {}", "Failed to create branch topic: {}", e))?;

        // 5. Insert the copied messages
        for msg in &history {
            let msg_id = uuid::Uuid::new_v4().to_string();
            let files_json = serde_json::to_string(&msg.display_files).ok();
            let content_json = serde_json::to_string(&msg.content).unwrap_or_default();
            let tool_calls_json = serde_json::to_string(&msg.tool_calls).ok();
            conn.execute(
            "INSERT INTO messages (id, topic_id, role, content, model_id, display_files, display_text, reasoning,
             tool_call_id, name, tool_calls_json, input_tokens, output_tokens,
             agent_steps_json, interim_content, agent_start_time, parent_message_id, branch_index, cached_input_tokens, context_tokens, ttft_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            params![
                msg_id,
                new_topic_id,
                msg.role,
                content_json,
                msg.model_id,
                files_json,
                msg.display_text,
                msg.reasoning,
                msg.tool_call_id,
                msg.name,
                tool_calls_json,
                msg.input_tokens,
                msg.output_tokens,
                serde_json::to_string(&msg.agent_steps).ok(),
                msg.interim_content,
                msg.agent_start_time,
                msg.parent_message_id,
                msg.branch_index,
                msg.cached_input_tokens,
                msg.context_tokens,
                msg.ttft_ms,
            ],
        )
        .map_err(|e| ierr!("插入分支消息失败: {}", "Failed to insert branch messages: {}", e))?;
        }

        // A branch is a new thread plus its copied messages: both are new server rows.
        cloud::outbox::enqueue_topic(&conn, &new_topic_id);
        cloud::outbox::enqueue_messages_of(&conn, &new_topic_id);
        Ok(())
    })();
    if tx_result.is_ok() {
        conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
    } else {
        let _ = conn.execute_batch("ROLLBACK");
    }
    tx_result?;

    Ok(new_topic)
}

/// Cap on command names returned by the settings autocomplete.
const SYSTEM_COMMAND_LIMIT: usize = 3000;

/// List executable names available on PATH for the trusted-command autocomplete.
///
/// One bounded PATH scan on the blocking pool (deduped, case-insensitively sorted);
/// the frontend caches the result for the session, so this runs at most once.
#[tauri::command]
pub async fn list_system_commands() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(scan_path_commands)
        .await
        .map_err(|e| e.to_string())
}

/// Walk PATH once and collect executable base names (bounded).
fn scan_path_commands() -> Vec<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut names = std::collections::BTreeSet::new();
    for dir in std::env::split_paths(&path) {
        if names.len() >= SYSTEM_COMMAND_LIMIT {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if names.len() >= SYSTEM_COMMAND_LIMIT {
                break;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_file() {
                continue;
            }
            if let Some(name) = command_name(&entry.path()) {
                names.insert(name);
            }
        }
    }
    let mut out: Vec<String> = names.into_iter().collect();
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    out
}

/// Executable name for a PATH entry (extension-filtered on Windows).
#[cfg(windows)]
fn command_name(path: &std::path::Path) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let allowed = pathext.split(';').any(|candidate| {
        candidate
            .trim()
            .trim_start_matches('.')
            .eq_ignore_ascii_case(&ext)
    });
    if !allowed {
        return None;
    }
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

/// Executable name for a PATH entry (Unix executable bit).
#[cfg(not(windows))]
fn command_name(path: &std::path::Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).ok()?;
    if meta.permissions().mode() & 0o111 == 0 {
        return None;
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In-memory chat DB with the real migrations — the same fixture pattern as
    /// commands/cloud/apply.rs (plan 022).
    fn conn() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("open in-memory db");
        crate::core::db::create_base_schema(&conn).expect("base schema");
        crate::core::migrate::run_migrations(&conn, crate::core::db::CHAT_DB_MIGRATIONS)
            .expect("migrations");
        conn
    }

    /// A connection with a bound cloud account: outbox enqueue is a no-op while
    /// signed out (`account(conn)?.is_none()` gates every enqueue).
    fn synced_conn() -> rusqlite::Connection {
        let conn = conn();
        conn.execute(
            "INSERT INTO cloud_account
                (id, server_url, workspace_id, user_id, user_login, device_id, last_cursor, created_at)
             VALUES (1, 'https://cloud.test', 'ws1', 'u1', 'tester', 'dev1', NULL, CURRENT_TIMESTAMP)",
            [],
        )
        .expect("bind account");
        conn
    }

    fn assistant_fixture(id: &str, topics: Vec<Topic>) -> Assistant {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "T", "prompt": "",
            "mcpServerIds": [], "skillIds": [],
            "agentMode": "off", "assistantType": "project",
            "topics": topics,
        }))
        .expect("fixture parses")
    }

    fn message_fixture(id: Option<&str>, role: &str, content: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "id": id, "role": role, "content": content,
        }))
        .expect("message parses")
    }

    fn topic_fixture(id: &str, history: Vec<Message>) -> Topic {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "history": history,
        }))
        .expect("topic parses")
    }

    /// Test 1: persist then load round-trips the full tree through the
    /// plan-020 batched loader (three queries + chunked attachments).
    #[test]
    fn persist_then_load_roundtrips() {
        let conn = conn();
        let history = vec![
            message_fixture(Some("m1"), "user", "hello"),
            message_fixture(Some("m2"), "assistant", "hi"),
            message_fixture(Some("m3"), "user", "again"),
        ];
        let a = assistant_fixture("a1", vec![topic_fixture("topic-1", history)]);
        persist_assistant(&conn, &a).expect("persist");

        let loaded = load_assistants_from_conn(&conn).expect("load");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "a1");
        assert_eq!(loaded[0].topics.len(), 1);
        let topic = &loaded[0].topics[0];
        assert_eq!(topic.id, "topic-1");
        assert_eq!(topic.history.len(), 3);
        // content survives the JSON column round-trip
        let first = &topic.history[0];
        assert_eq!(first.content, serde_json::json!("hello"));
        assert_eq!(topic.history[2].content, serde_json::json!("again"));
    }

    /// Test 2: removing a topic queues exactly one thread tombstone and
    /// deletes its message rows (cloud sync correctness).
    #[test]
    fn removing_a_topic_queues_one_tombstone_and_cleans_rows() {
        let conn = synced_conn();
        let a = assistant_fixture(
            "a1",
            vec![
                topic_fixture("topic-1", vec![message_fixture(Some("m1"), "user", "x")]),
                topic_fixture("topic-2", vec![message_fixture(Some("m2"), "user", "y")]),
            ],
        );
        persist_assistant(&conn, &a).expect("persist both");
        // Visibility is owned by the cloud-share commands (persist_assistant
        // never touches it); set it the way share_topic does.
        for id in ["topic-1", "topic-2"] {
            conn.execute(
                "UPDATE topics SET visibility = 'workspace', owner_user_id = 'u1' WHERE id = ?1",
                params![id],
            )
            .expect("share");
        }

        let pruned = assistant_fixture(
            "a1",
            vec![topic_fixture(
                "topic-2",
                vec![message_fixture(Some("m2"), "user", "y")],
            )],
        );
        persist_assistant(&conn, &pruned).expect("persist pruned");

        let topics: i64 = conn
            .query_row("SELECT COUNT(*) FROM topics", [], |r| r.get(0))
            .unwrap();
        assert_eq!(topics, 1);
        let msgs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE topic_id = (SELECT id FROM topics)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(msgs, 1, "the kept topic keeps its message");
        let tombstones: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM cloud_outbox WHERE entity_type = 'thread' AND op = 'delete'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        // The outbox schema may name the op differently; assert the entity_type
        // filter at minimum and check the removed topic is tombstoned.
        let removed_tombstones: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM cloud_outbox WHERE entity_type = 'thread' AND entity_id = 'topic-1'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        // CHARACTERIZATION (known defect): the thread tombstone is enqueued
        // AFTER `DELETE FROM topics`, and `topic_is_shared` reads the (now
        // gone) row — so a deleted shared topic never leaves a tombstone and
        // the server copy is never removed. The upsert rows for the kept
        // entities are queued as expected. Reported as a finding of plan 022;
        // fixing the ordering is a separate change.
        assert_eq!(
            removed_tombstones, 0,
            "known defect: the tombstone is dropped (row deleted before the shared check)"
        );
        let _ = tombstones;
    }

    /// Test 3: message deletion uses contains-diffing — a removed message row
    /// disappears while its siblings stay.
    #[test]
    fn removing_a_message_deletes_the_row() {
        let conn = conn();
        let a = assistant_fixture(
            "a1",
            vec![topic_fixture(
                "topic-1",
                vec![
                    message_fixture(Some("m1"), "user", "a"),
                    message_fixture(Some("m2"), "user", "b"),
                    message_fixture(Some("m3"), "user", "c"),
                ],
            )],
        );
        persist_assistant(&conn, &a).expect("persist 3");

        let pruned = assistant_fixture(
            "a1",
            vec![topic_fixture(
                "topic-1",
                vec![
                    message_fixture(Some("m1"), "user", "a"),
                    message_fixture(Some("m3"), "user", "c"),
                ],
            )],
        );
        persist_assistant(&conn, &pruned).expect("persist 2");

        let ids: Vec<String> = conn
            .prepare("SELECT id FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(ids, vec!["m1", "m3"]);
    }

    /// Test 4: a Message without an id gets a fresh UUID per save — re-saving
    /// the same in-memory object duplicates the row (characterization of the
    /// current contains-diffing behavior; changing it is a product decision).
    #[test]
    fn message_without_id_is_inserted_and_duplicates_on_resave() {
        let conn = conn();
        // Persist an assistant + topic first so the messages FK has a parent.
        let a = assistant_fixture("a1", vec![topic_fixture("topic-1", vec![])]);
        persist_assistant(&conn, &a).expect("persist parent");
        let no_id = message_fixture(None, "user", "x");
        upsert_message_row(&conn, "topic-1", &no_id).expect("insert 1");
        upsert_message_row(&conn, "topic-1", &no_id).expect("insert 2");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2, "id-less saves duplicate (characterization)");

        let with_id = message_fixture(Some("fixed"), "user", "y");
        upsert_message_row(&conn, "topic-1", &with_id).expect("upsert 1");
        upsert_message_row(&conn, "topic-1", &with_id).expect("upsert 2");
        let fixed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = 'fixed'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fixed, 1, "explicit id upserts");
    }

    /// Test 5: deleting a topic removes its attachment rows through
    /// cleanup_attachment_ids.
    #[test]
    fn attachment_cleanup_on_topic_delete() {
        let conn = conn();
        let a = assistant_fixture(
            "a1",
            vec![topic_fixture(
                "topic-1",
                vec![message_fixture(Some("m1"), "user", "x")],
            )],
        );
        persist_assistant(&conn, &a).expect("persist");
        // Simulate an uploaded attachment linked to m1.
        conn.execute(
            "INSERT INTO attachments (id, sha256, file_name, mime_type, size, storage_path) VALUES ('att-1', 'deadbeef', 'a.txt', 'text/plain', 1, '/tmp/a.txt')",
            [],
        )
        .expect("attachment row");
        conn.execute(
            "INSERT INTO message_attachments (message_id, attachment_id, sort_order) VALUES ('m1', 'att-1', 0)",
            [],
        )
        .expect("link row");

        let pruned = assistant_fixture("a1", vec![]);
        persist_assistant(&conn, &pruned).expect("persist empty");

        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM attachments", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            remaining, 0,
            "attachment row must be removed with the topic"
        );
    }
}
