//! Collaboration rooms: desktop transport for host-authoritative live sessions.
//!
//! A room belongs to one shared conversation. The host's app opens it, heartbeats its
//! liveness and executes guest prompts locally; a guest joins, is approved by the host
//! and then watches the room's frame stream. Frames are the only realtime surface:
//! `collab-event` carries `{ roomId, seq, type, payload }`, and the frontend reducer
//! owns every state transition, so no room data is ever written into local conversation
//! rows here.
//!
//! Non-negotiables encoded here:
//! - The host heartbeat is separate from the frame stream and dies with the app, so a
//!   room expires within a minute of the host disappearing (the server owns the rule).
//! - A guest's stream reconnects with `Last-Event-ID` until access is lost; `401/403/410`
//!   and `room.stopped` end it permanently instead of retrying forever.
//! - Stopping a room (or signing out) cancels both tasks, so nothing keeps heartbeating
//!   a room the user closed.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

use super::client::HttpError;
use super::{session_token, sync_ops, CloudState};

/// Cap for one SSE line (a frame is bounded server-side at 16 KiB; the slack covers JSON
/// escaping and a broken peer).
const COLLAB_SSE_LINE_LIMIT: usize = 64 * 1024;
/// Host liveness cadence. The server expires a room after 60 s of silence, so three
/// missed pings still leave margin for a slow link.
const HEARTBEAT_SECS: u64 = 15;
/// Reconnect ceiling for the frame stream.
const MAX_BACKOFF_SECS: u64 = 10;

/// One participant of a room as reported by the server.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabParticipant {
    pub user_id: String,
    pub name: String,
    pub access: String,
    pub status: String,
}

/// The caller's own participation (the server omits id/name for the caller's own row).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabRoomParticipant {
    pub access: String,
    pub status: String,
}

/// Latest room of a thread plus the caller's participation state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabRoom {
    pub id: String,
    pub thread_id: String,
    pub status: String,
    pub host_user_id: String,
    pub host_name: String,
    pub expires_at: String,
    #[serde(default)]
    pub participant: Option<CollabRoomParticipant>,
}

/// A live room the caller can discover from the sidebar.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveCollabRoom {
    pub room_id: String,
    pub thread_id: String,
    pub assistant_id: String,
    pub title: Option<String>,
    pub host_name: String,
    pub status: String,
    pub my_status: Option<String>,
    pub my_access: Option<String>,
}

/// One frame forwarded to the frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollabFrameEvent {
    pub room_id: String,
    pub seq: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub payload: Value,
}

/// Resolved account + session token, or a signed-out error.
fn collab_session(app: &AppHandle) -> Result<(super::outbox::Account, String), String> {
    let account = sync_ops::account(app)?
        .ok_or_else(|| crate::ierr!("尚未登录云同步", "Not signed in to cloud sync"))?;
    let token = session_token(app)
        .ok_or_else(|| crate::ierr!("尚未登录云同步", "Not signed in to cloud sync"))?;
    Ok((account, token))
}

/// Latest room of a thread, or `None` when it was never hosted.
#[tauri::command]
pub async fn cloud_collab_room(
    app: AppHandle,
    thread_id: String,
) -> Result<Option<CollabRoom>, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_room(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &thread_id,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Live rooms the caller can see in this workspace (guest discovery).
#[tauri::command]
pub async fn cloud_collab_active(app: AppHandle) -> Result<Vec<ActiveCollabRoom>, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_active(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Opens (or reopens) the room of a shared thread and starts the host heartbeat.
#[tauri::command]
pub async fn cloud_collab_start(app: AppHandle, thread_id: String) -> Result<CollabRoom, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    let room = super::client::collab_start(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &thread_id,
    )
    .await
    .map_err(HttpError::into_message)?;

    let cancel = CancellationToken::new();
    let handle = spawn_heartbeat(
        app.clone(),
        state.client.clone(),
        account.server_url.clone(),
        token,
        account.workspace_id.clone(),
        room.id.clone(),
        cancel.clone(),
    );
    let mut guard = state.room_heartbeat.lock();
    if let Some((_, existing, existing_cancel)) = guard.take() {
        existing_cancel.cancel();
        existing.abort();
    }
    *guard = Some((room.id.clone(), handle, cancel));
    Ok(room)
}

/// Ends a room and stops both background tasks.
#[tauri::command]
pub async fn cloud_collab_stop(app: AppHandle, room_id: String) -> Result<(), String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    let result = super::client::collab_stop(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
    )
    .await
    .map_err(HttpError::into_message);
    // Cancel even when the server call failed: the host's intent is to stop.
    stop_collab_tasks(&app);
    result
}

/// Asks to join a live room (`access` = `view` | `control`).
#[tauri::command]
pub async fn cloud_collab_join(
    app: AppHandle,
    room_id: String,
    access: String,
) -> Result<CollabParticipant, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_join(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        &access,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Leaves a room (a guest action; the host stops instead).
#[tauri::command]
pub async fn cloud_collab_leave(app: AppHandle, room_id: String) -> Result<(), String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    let result = super::client::collab_leave(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
    )
    .await
    .map_err(HttpError::into_message);
    stop_collab_tasks(&app);
    result
}

/// Approves a pending guest with the granted access level.
#[tauri::command]
pub async fn cloud_collab_approve(
    app: AppHandle,
    room_id: String,
    user_id: String,
    access: String,
) -> Result<CollabParticipant, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_decide(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        &user_id,
        "approve",
        Some(access.as_str()),
    )
    .await
    .map_err(HttpError::into_message)
}

/// Denies a pending guest.
#[tauri::command]
pub async fn cloud_collab_deny(
    app: AppHandle,
    room_id: String,
    user_id: String,
) -> Result<CollabParticipant, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_decide(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        &user_id,
        "deny",
        None,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Revokes an approved guest.
#[tauri::command]
pub async fn cloud_collab_revoke(
    app: AppHandle,
    room_id: String,
    user_id: String,
) -> Result<CollabParticipant, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_decide(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        &user_id,
        "revoke",
        None,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Participants of a room (host only).
#[tauri::command]
pub async fn cloud_collab_participants(
    app: AppHandle,
    room_id: String,
) -> Result<Vec<CollabParticipant>, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_participants(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Queues a prompt for the host and returns the frame id the host will answer.
#[tauri::command]
pub async fn cloud_collab_prompt(
    app: AppHandle,
    room_id: String,
    text: String,
) -> Result<i64, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_prompt(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        &text,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Accepts a queued prompt (host only).
#[tauri::command]
pub async fn cloud_collab_accept_prompt(
    app: AppHandle,
    room_id: String,
    frame_id: i64,
) -> Result<(), String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_resolve_prompt(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        frame_id,
        true,
        None,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Denies a queued prompt (host only), optionally with a reason shown to the guest.
#[tauri::command]
pub async fn cloud_collab_deny_prompt(
    app: AppHandle,
    room_id: String,
    frame_id: i64,
    reason: Option<String>,
) -> Result<(), String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_resolve_prompt(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        frame_id,
        false,
        reason.as_deref(),
    )
    .await
    .map_err(HttpError::into_message)
}

/// Asks the host to abort the running turn (advisory).
#[tauri::command]
pub async fn cloud_collab_abort(app: AppHandle, room_id: String) -> Result<(), String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_abort(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Publishes one host turn frame (allowlisted kinds only) and returns its frame id.
#[tauri::command]
pub async fn cloud_collab_publish(
    app: AppHandle,
    room_id: String,
    kind: String,
    payload: Value,
) -> Result<i64, String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    super::client::collab_publish(
        &state.client,
        &account.server_url,
        &token,
        &account.workspace_id,
        &room_id,
        &kind,
        &payload,
    )
    .await
    .map_err(HttpError::into_message)
}

/// Starts the frame stream for one room (idempotent for the same room).
#[tauri::command]
pub async fn cloud_collab_start_events(app: AppHandle, room_id: String) -> Result<(), String> {
    let (account, token) = collab_session(&app)?;
    let state = app.state::<CloudState>();
    let mut guard = state.room_events.lock();
    if let Some((existing_room, handle, _)) = guard.as_ref() {
        if existing_room == &room_id {
            return Ok(());
        }
        handle.abort();
    }
    let cancel = CancellationToken::new();
    let handle = spawn_frame_stream(
        app.clone(),
        state.client.clone(),
        account.server_url.clone(),
        account.workspace_id.clone(),
        token,
        room_id.clone(),
        cancel.clone(),
    );
    *guard = Some((room_id, handle, cancel));
    Ok(())
}

/// Stops the frame stream (the room itself keeps living; the host heartbeat does too).
#[tauri::command]
pub async fn cloud_collab_stop_events(app: AppHandle) -> Result<(), String> {
    let state = app.state::<CloudState>();
    let mut guard = state.room_events.lock();
    if let Some((_, handle, cancel)) = guard.take() {
        cancel.cancel();
        handle.abort();
    }
    Ok(())
}

/// Cancels the frame stream and the host heartbeat (sign-out, room end, explicit stop).
pub(crate) fn stop_collab_tasks(app: &AppHandle) {
    let state = app.state::<CloudState>();
    {
        let mut guard = state.room_events.lock();
        if let Some((_, handle, cancel)) = guard.take() {
            cancel.cancel();
            handle.abort();
        }
    }
    {
        let mut guard = state.room_heartbeat.lock();
        if let Some((_, handle, cancel)) = guard.take() {
            cancel.cancel();
            handle.abort();
        }
    }
}

/// Host liveness loop: one heartbeat per `HEARTBEAT_SECS` until cancelled or rejected.
fn spawn_heartbeat(
    app: AppHandle,
    client: reqwest::Client,
    server_url: String,
    token: String,
    workspace_id: String,
    room_id: String,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if cancel.is_cancelled() {
                return;
            }
            let result = super::client::collab_heartbeat(
                &client,
                &server_url,
                &token,
                &workspace_id,
                &room_id,
            )
            .await;
            match result {
                Ok(()) => {}
                Err(error) => {
                    // `410` means the room already expired (or was stopped): the host
                    // must stop heartbeating instead of resurrecting it.
                    if error.is_unauthorized() || matches!(error.status, Some(403) | Some(410)) {
                        tracing::info!("[collab] host heartbeat ended: {}", error.message);
                        let _ = app.emit(
                            crate::core::events::COLLAB_EVENT,
                            CollabFrameEvent {
                                room_id: room_id.clone(),
                                seq: 0,
                                kind: "heartbeat.failed".to_string(),
                                payload: serde_json::json!({ "status": error.status }),
                            },
                        );
                        return;
                    }
                    tracing::debug!("[collab] heartbeat failed: {}", error.message);
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_secs(HEARTBEAT_SECS)) => {}
            }
        }
    })
}

/// Frame stream loop: reconnects with `Last-Event-ID` until the room ends or access is lost.
fn spawn_frame_stream(
    app: AppHandle,
    client: reqwest::Client,
    server_url: String,
    workspace_id: String,
    token: String,
    room_id: String,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut cursor: i64 = 0;
        let mut backoff_secs = 1u64;
        loop {
            if cancel.is_cancelled() {
                return;
            }
            match stream_once(
                &app,
                &client,
                &server_url,
                &workspace_id,
                &token,
                &room_id,
                &mut cursor,
                &cancel,
            )
            .await
            {
                StreamOutcome::Ended => return,
                StreamOutcome::Reconnect => {}
            }
            let jitter_ms = (uuid::Uuid::new_v4().as_u128() % 500) as u64;
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_millis(
                    backoff_secs * 1000 + jitter_ms,
                )) => {}
            }
            backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);
        }
    })
}

enum StreamOutcome {
    /// Terminal: the room stopped, access was lost, or the caller cancelled.
    Ended,
    /// Network hiccup; reconnect with the cursor.
    Reconnect,
}

#[allow(
    clippy::too_many_arguments,
    reason = "one stream attempt keeps its connection state explicit"
)]
async fn stream_once(
    app: &AppHandle,
    client: &reqwest::Client,
    server_url: &str,
    workspace_id: &str,
    token: &str,
    room_id: &str,
    cursor: &mut i64,
    cancel: &CancellationToken,
) -> StreamOutcome {
    use futures_util::StreamExt as _;

    let mut pairs = vec![("workspaceId", workspace_id)];
    let cursor_text;
    if *cursor > 0 {
        cursor_text = cursor.to_string();
        pairs.push(("cursor", cursor_text.as_str()));
    }
    let url = super::client::with_query(
        &format!(
            "{}/v1/collab/rooms/{}/stream",
            server_url.trim_end_matches('/'),
            room_id
        ),
        &pairs,
    );
    let mut request = client
        .get(url)
        .bearer_auth(token)
        .header("x-workspace-id", workspace_id)
        .header("accept", "text/event-stream");
    if *cursor > 0 {
        request = request.header("last-event-id", cursor.to_string());
    }

    let response = tokio::select! {
        _ = cancel.cancelled() => return StreamOutcome::Ended,
        response = request.send() => response,
    };
    let Ok(response) = response else {
        return StreamOutcome::Reconnect;
    };
    let status = response.status().as_u16();
    if !response.status().is_success() {
        // `401/403/410` are authoritative: the session, the approval or the room is gone.
        if status == 401 || status == 403 || status == 410 {
            let payload = serde_json::json!({ "status": status });
            let _ = app.emit(
                crate::core::events::COLLAB_EVENT,
                CollabFrameEvent {
                    room_id: room_id.to_string(),
                    seq: 0,
                    kind: "stream.closed".to_string(),
                    payload,
                },
            );
            return StreamOutcome::Ended;
        }
        return StreamOutcome::Reconnect;
    }

    let mut stream = response.bytes_stream();
    let mut lines = crate::commands::llm::sse_lines::SseLineBuffer::new(COLLAB_SSE_LINE_LIMIT);
    let mut kind = String::new();
    let mut seq: i64 = 0;
    let mut data = String::new();

    loop {
        tokio::select! {
            _ = cancel.cancelled() => return StreamOutcome::Ended,
            chunk = stream.next() => {
                let Some(chunk) = chunk else { return StreamOutcome::Reconnect };
                let Ok(bytes) = chunk else { return StreamOutcome::Reconnect };
                if lines.push(&bytes).is_err() {
                    return StreamOutcome::Reconnect;
                }
                while let Some(line) = lines.next_line() {
                    if line.is_empty() {
                        if data.is_empty() {
                            kind.clear();
                            continue;
                        }
                        let payload = serde_json::from_str::<Value>(&data).unwrap_or(Value::Null);
                        *cursor = seq.max(*cursor);
                        let terminal = kind == "room.stopped";
                        let _ = app.emit(
                            crate::core::events::COLLAB_EVENT,
                            CollabFrameEvent {
                                room_id: room_id.to_string(),
                                seq,
                                kind: kind.clone(),
                                payload,
                            },
                        );
                        data.clear();
                        kind.clear();
                        if terminal {
                            return StreamOutcome::Ended;
                        }
                        continue;
                    }
                    if let Some(value) = line.strip_prefix("id:") {
                        seq = value.trim().parse().unwrap_or(seq);
                    } else if let Some(value) = line.strip_prefix("event:") {
                        kind = value.trim().to_string();
                    } else if let Some(value) = line.strip_prefix("data:") {
                        if !data.is_empty() {
                            data.push('\n');
                        }
                        data.push_str(value.trim_start());
                    }
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// One request the stub server received.
    #[derive(Debug, Clone)]
    struct Recorded {
        request_line: String,
        workspace: Option<String>,
        authorization: Option<String>,
        body: String,
    }

    /// Serves `replies` in order (one connection each) and returns the base URL plus the
    /// recorded requests. `(status, body)` pairs let a test assert the error mapping too.
    async fn spawn_stub(
        replies: Vec<(u16, &'static str)>,
    ) -> (String, Arc<tokio::sync::Mutex<Vec<Recorded>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
        let address = listener.local_addr().expect("stub address");
        let recorded = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let sink = recorded.clone();

        tokio::spawn(async move {
            for (status, reply) in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut raw = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&raw).to_string();
                    if let Some(split) = text.find("\r\n\r\n") {
                        let head = &text[..split];
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        if raw.len() >= split + 4 + length {
                            break;
                        }
                    }
                }

                let text = String::from_utf8_lossy(&raw).to_string();
                let (head, request_body) = match text.find("\r\n\r\n") {
                    Some(split) => (&text[..split], text[split + 4..].to_string()),
                    None => (text.as_str(), String::new()),
                };
                let mut lines = head.lines();
                let request_line = lines.next().unwrap_or_default().to_string();
                let mut workspace = None;
                let mut authorization = None;
                for line in lines {
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("x-workspace-id") {
                            workspace = Some(value.trim().to_string());
                        } else if name.eq_ignore_ascii_case("authorization") {
                            authorization = Some(value.trim().to_string());
                        }
                    }
                }
                sink.lock().await.push(Recorded {
                    request_line,
                    workspace,
                    authorization,
                    body: request_body,
                });

                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.flush().await;
            }
        });

        (format!("http://{address}"), recorded)
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder().build().expect("client")
    }

    /// Read + start + join + stop: the wire shape of the four room calls the host app makes
    /// before any frame flows (query parameter, JSON bodies, workspace and bearer headers,
    /// `204` handling and camelCase DTO parsing).
    #[tokio::test]
    async fn room_lifecycle_calls_match_the_server_contract() {
        let (base, recorded) = spawn_stub(vec![
            (
                200,
                r#"{"room":{"id":"room_1","threadId":"th_1","status":"live","hostUserId":"u_host","hostName":"Host","expiresAt":"2026-01-01T00:00:00.000Z","participant":null}}"#,
            ),
            (
                201,
                r#"{"id":"room_1","threadId":"th_1","status":"live","hostUserId":"u_host","hostName":"Host","expiresAt":"2026-01-01T00:00:00.000Z","participant":{"access":"control","status":"pending"}}"#,
            ),
            (
                202,
                r#"{"userId":"u_guest","name":"Guest","access":"control","status":"pending"}"#,
            ),
            (204, ""),
        ])
        .await;
        let client = test_client();

        let room = super::super::client::collab_room(&client, &base, "tok", "ws_1", "th_1")
            .await
            .expect("room read");
        let room = room.expect("room present");
        assert_eq!(room.id, "room_1");
        assert_eq!(room.status, "live");
        assert!(room.participant.is_none());

        let started = super::super::client::collab_start(&client, &base, "tok", "ws_1", "th_1")
            .await
            .expect("room start");
        assert_eq!(started.id, "room_1");
        assert_eq!(started.participant.expect("participant").status, "pending");

        let joined =
            super::super::client::collab_join(&client, &base, "tok", "ws_1", "room_1", "control")
                .await
                .expect("join");
        assert_eq!(joined.user_id, "u_guest");
        assert_eq!(joined.access, "control");

        super::super::client::collab_stop(&client, &base, "tok", "ws_1", "room_1")
            .await
            .expect("stop");

        let requests = recorded.lock().await;
        assert_eq!(requests.len(), 4);
        assert_eq!(
            requests[0].request_line,
            "GET /v1/collab/rooms?threadId=th_1 HTTP/1.1"
        );
        assert_eq!(requests[0].workspace.as_deref(), Some("ws_1"));
        assert_eq!(requests[0].authorization.as_deref(), Some("Bearer tok"));
        assert_eq!(requests[1].request_line, "POST /v1/collab/rooms HTTP/1.1");
        assert_eq!(requests[1].body, r#"{"threadId":"th_1"}"#);
        assert_eq!(
            requests[2].request_line,
            "POST /v1/collab/rooms/room_1/join HTTP/1.1"
        );
        assert_eq!(requests[2].body, r#"{"access":"control"}"#);
        assert_eq!(
            requests[3].request_line,
            "POST /v1/collab/rooms/room_1/stop HTTP/1.1"
        );
        // A body-less route still sends `{}`: the server validates the body schema.
        assert_eq!(requests[3].body, "{}");
    }

    /// Frames and prompts: the payload shape the server allowlists, plus the `frameId` the
    /// host correlates its decision with.
    #[tokio::test]
    async fn frame_and_prompt_calls_carry_the_expected_payloads() {
        let (base, recorded) = spawn_stub(vec![
            (202, r#"{"frameId":42}"#),
            (201, r#"{"frameId":43}"#),
            (
                200,
                r#"{"participants":[{"userId":"u_guest","name":"Guest","access":"view","status":"approved"}]}"#,
            ),
        ])
        .await;
        let client = test_client();

        let frame = super::super::client::collab_prompt(
            &client,
            &base,
            "tok",
            "ws_1",
            "room_1",
            "summarize",
        )
        .await
        .expect("prompt");
        assert_eq!(frame, 42);

        let published = super::super::client::collab_publish(
            &client,
            &base,
            "tok",
            "ws_1",
            "room_1",
            "turn.completed",
            &serde_json::json!({ "status": "done" }),
        )
        .await
        .expect("publish");
        assert_eq!(published, 43);

        let participants =
            super::super::client::collab_participants(&client, &base, "tok", "ws_1", "room_1")
                .await
                .expect("participants");
        assert_eq!(participants.len(), 1);
        assert_eq!(participants[0].access, "view");

        let requests = recorded.lock().await;
        assert_eq!(requests[0].body, r#"{"text":"summarize"}"#);
        assert_eq!(
            requests[1].body,
            r#"{"kind":"turn.completed","payload":{"status":"done"}}"#
        );
        assert_eq!(
            requests[2].request_line,
            "GET /v1/collab/rooms/room_1/participants HTTP/1.1"
        );
    }

    /// A closed room answers `410`; the transport must surface the status (the stream and
    /// heartbeat loops stop on it) and the server's message.
    #[tokio::test]
    async fn closed_room_status_is_preserved() {
        let (base, _recorded) = spawn_stub(vec![(
            410,
            r#"{"error":{"code":"room_closed","message":"collab room closed","requestId":"r1"}}"#,
        )])
        .await;
        let client = test_client();

        let error =
            super::super::client::collab_join(&client, &base, "tok", "ws_1", "room_1", "view")
                .await
                .expect_err("closed room must error");
        assert_eq!(error.status, Some(410));
        assert_eq!(error.code.as_deref(), Some("room_closed"));
        assert_eq!(error.message, "collab room closed");
    }
}
