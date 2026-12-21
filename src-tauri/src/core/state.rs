/// Global Tauri state definitions
use crate::core::models::{AgentTask, QuestionResponse};
use dashmap::DashMap;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Manages active LLM streaming tasks.
/// Key is an (assistant_id, topic_id) tuple — a structured key avoids the string-concat
/// ambiguity of "a-b"+"c" == "a"+"b-c" (UUIDs contain "-").
/// Each task carries a CancellationToken: stopping calls cancel() (not abort()),
/// so the task can exit gracefully in its select! branch and run its epilogue
/// (emit done + remove itself).
/// Task key: (assistant_id, topic_id).
pub type StreamTaskKey = (String, String);
/// One active LLM streaming task entry: (JoinHandle, cancellation token, turn_id).
/// `turn_id` identifies the generation (LOOP-1): a replacement turn's epilogue must
/// only remove ITS OWN entry — after the 10s replacement wait times out, the old
/// task can still be stuck in a long command and its keyed remove would otherwise
/// delete the NEW task's entry (orphan: stop can't find it, double main loops).
pub type StreamTaskEntry = (JoinHandle<()>, CancellationToken, String);

/// Outcome of [`StreamManager::stop_with_escalation`].
pub enum StopOutcome {
    /// No active task for the key (frontend state drifted; nothing to do).
    NotFound,
    /// The task acknowledged cancellation and removed its own entry within the grace window.
    Graceful,
    /// The task ignored cancellation past the grace window; its entry was removed and
    /// the JoinHandle aborted. Carries the aborted generation's `turn_id` so the caller
    /// can run that generation's terminal bookkeeping (checkpoints + done event).
    Aborted(String),
}

/// Concurrent map of active LLM streaming tasks.
///
/// The generation-replacement protocol (concurrent run_agent_turn replacing
/// an active turn) used to be inlined at two command-layer call sites
/// (call_llm_stream / run_agent_turn, each with its own remove→cancel→wait +
/// registration + identity-checked unregister) — the protocol now lives in
/// this type as the single source, with the concurrent replacement
/// semantics covered by integration tests (generation_tests: cooperative
/// exit within the window / an old generation lingering past the window
/// never corrupts the new entry / identity-mismatched unregistration is a
/// no-op).
#[derive(Clone)]
pub struct StreamManager(pub Arc<DashMap<StreamTaskKey, StreamTaskEntry>>);

impl StreamManager {
    pub fn new() -> Self {
        Self(Arc::new(DashMap::new()))
    }

    /// Registers a running stream task under `key` (assistant_id, topic_id).
    pub fn register(
        &self,
        key: StreamTaskKey,
        handle: JoinHandle<()>,
        token: CancellationToken,
        turn_id: String,
    ) {
        self.0.insert(key, (handle, token, turn_id));
    }

    /// stop_stream path: cancels the current task for `key` (cancel only, never abort —
    /// the epilogue is guaranteed and the task removes its own entry via [`remove_own`]).
    /// Returns whether a task was found.
    pub fn cancel(&self, key: &StreamTaskKey) -> bool {
        match self.0.get(key) {
            Some(entry) => {
                entry.1.cancel();
                true
            }
            None => false,
        }
    }

    /// All active stream keys — the frontend reconciles its stop-button stream
    /// ownership on startup (a webview reload loses the module-level keys while
    /// backend tasks keep running, leaving nothing for stop to target).
    pub fn keys(&self) -> Vec<StreamTaskKey> {
        self.0.iter().map(|e| e.key().clone()).collect()
    }

    /// Two-phase stop (mainstream parity: cooperative cancel, then a hard abort after
    /// a grace window — cf. Codex's drain budget): cancellation gives the task the
    /// chance to run its epilogue; if the entry is still present after `grace`, the
    /// task is stuck in an await that does not observe the token (a blocking wait, a
    /// sync mutex, or a regression), so it is aborted and the caller runs the terminal
    /// bookkeeping (checkpoints + terminal done event) in its place.
    ///
    /// The abort is identity-matched: if a replacement generation registered under the
    /// same key during the grace window, it is left running untouched.
    pub async fn stop_with_escalation(
        &self,
        key: &StreamTaskKey,
        grace: std::time::Duration,
    ) -> StopOutcome {
        let Some(turn_id) = self.0.get(key).map(|e| e.2.clone()) else {
            return StopOutcome::NotFound;
        };
        self.cancel(key);
        let deadline = tokio::time::Instant::now() + grace;
        loop {
            if !self.0.contains_key(key) {
                return StopOutcome::Graceful;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            tokio::time::sleep((deadline - now).min(std::time::Duration::from_millis(50))).await;
        }
        if let Some((_, (handle, _, _))) = self.0.remove_if(key, |_, (_, _, tid)| *tid == turn_id) {
            handle.abort();
            StopOutcome::Aborted(turn_id)
        } else {
            // The entry vanished at the last moment, or a new generation owns the key now.
            StopOutcome::Graceful
        }
    }

    /// Generation replacement (LOOP-1): takes the OLD entry out, cancels it, and
    /// awaits its epilogue bounded by `wait`. The old task's self-removal is
    /// identity-matched ([`remove_own`]), so even a task that outlives `wait` —
    /// e.g. stuck in a 300s command — can no longer corrupt the replacement's entry.
    pub async fn replace_generation(&self, key: &StreamTaskKey, wait: std::time::Duration) {
        if let Some((_, (old_handle, old_token, _))) = self.0.remove(key) {
            old_token.cancel();
            let _ = tokio::time::timeout(wait, old_handle).await;
        }
    }

    /// Identity-matched self-removal (epilogue): removes the entry only when it still
    /// belongs to THIS turn generation. After a replacement raced past its wait
    /// window, the entry under `key` may already belong to the NEW task — a keyed
    /// remove would orphan it (stop could never find it again). Returns whether the
    /// caller's own entry was actually removed.
    pub fn remove_own(&self, key: &StreamTaskKey, turn_id: &str) -> bool {
        self.0
            .remove_if(key, |_, (_, _, entry_turn)| entry_turn == turn_id)
            .is_some()
    }
}

#[cfg(test)]
mod generation_tests {
    //! Concurrent run_agent_turn generation replacement.
    //!
    //! The protocol lives in [`StreamManager`] (consolidated from two
    //! command-layer call sites); these tests drive the full replacement
    //! semantics with real spawned tasks + CancellationTokens —
    //! start_paused auto-advances time, making sleep sequencing
    //! deterministic and instantaneous.

    use super::*;
    use std::time::Duration;

    /// Old generation exits cooperatively: after cancel it finishes its
    /// epilogue and self-unregisters within the window; the new generation
    /// registered by the replacement is found and cancelled by stop (no
    /// orphans).
    #[tokio::test(start_paused = true)]
    async fn replacement_cancels_cooperative_old_generation_within_window() {
        let mgr = StreamManager::new();
        let key = ("assistant-1".to_string(), "topic-1".to_string());

        // Old task: waits on its token, then runs its epilogue (identity self-removal).
        let old_token = CancellationToken::new();
        let token_wait = old_token.clone();
        let mgr_inner = mgr.clone();
        let key_c = key.clone();
        let old_handle = tokio::spawn(async move {
            token_wait.cancelled().await;
            // Epilogue
            assert!(mgr_inner.remove_own(&key_c, "turn-old"));
        });
        mgr.register(key.clone(), old_handle, old_token, "turn-old".to_string());

        // Replacement: old task exits promptly → entry already gone when the window closes.
        mgr.replace_generation(&key, Duration::from_secs(10)).await;
        assert!(mgr.0.get(&key).is_none(), "协作旧代应在窗口内完成自注销");

        // New generation registers; stop must find and cancel it.
        let new_token = CancellationToken::new();
        let new_handle = tokio::spawn(std::future::pending::<()>());
        mgr.register(
            key.clone(),
            new_handle,
            new_token.clone(),
            "turn-new".to_string(),
        );
        assert!(mgr.cancel(&key), "stop 应找到新代条目");
        assert!(new_token.is_cancelled(), "stop 应取消新代令牌");
    }

    /// Old generation outlives the window (e.g. stuck in a 300s command):
    /// after the replacement's wait window times out, the new generation
    /// registers immediately — the lingering old generation runs its
    /// epilogue later, and its identity-checked unregister must not corrupt
    /// the new entry; stop still finds the new generation. This is the core
    /// LOOP-1 regression: the historic key-based unregister orphaned the new
    /// entry.
    #[tokio::test(start_paused = true)]
    async fn outliving_old_generation_cannot_corrupt_replacement_entry() {
        let mgr = StreamManager::new();
        let key = ("assistant-1".to_string(), "topic-2".to_string());

        // Old task: stuck in a "long command" (sleep), THEN runs its late epilogue.
        let old_token = CancellationToken::new();
        let mgr_inner = mgr.clone();
        let key_c = key.clone();
        let old_handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await; // stuck past the window
            let _removed = mgr_inner.remove_own(&key_c, "turn-old");
            // Identity mismatch: returns false, the new entry must be
            // untouched
            assert!(!_removed, "滞留旧代的注销不应命中任何条目");
        });
        mgr.register(key.clone(), old_handle, old_token, "turn-old".to_string());

        // Replacement waits only 50ms → the stuck old task outlives the window.
        mgr.replace_generation(&key, Duration::from_millis(50))
            .await;

        // New generation registers immediately.
        let new_token = CancellationToken::new();
        let new_handle = tokio::spawn(std::future::pending::<()>());
        mgr.register(
            key.clone(),
            new_handle,
            new_token.clone(),
            "turn-new".to_string(),
        );

        // Let the outliving old task run its late epilogue (auto-advanced time).
        tokio::time::sleep(Duration::from_millis(400)).await;

        let entry = mgr.0.get(&key);
        assert!(entry.is_some(), "新代条目不得被滞留旧代腐蚀删除");
        assert_eq!(entry.as_ref().unwrap().2, "turn-new");
        // stop_stream still finds the NEW generation (no orphan)
        assert!(mgr.cancel(&key));
        assert!(new_token.is_cancelled());
    }

    /// Identity unregister matrix: the holder's removal hits (returns
    /// true), a foreign turn_id's removal is inert (returns false, entry
    /// kept) — the old key-based unregister had no identity check, so any
    /// old generation's epilogue could delete the new entry; this
    /// assertion freezes the regression guard for that defect.
    #[tokio::test]
    async fn identity_mismatch_removal_is_inert() {
        let mgr = StreamManager::new();
        let key = ("assistant-2".to_string(), "topic-3".to_string());
        let token = CancellationToken::new();
        let handle = tokio::spawn(std::future::pending::<()>());
        mgr.register(key.clone(), handle, token, "turn-new".to_string());

        // A late OLD generation's epilogue (foreign turn id): inert.
        assert!(!mgr.remove_own(&key, "turn-old"));
        assert!(
            mgr.0.get(&key).is_some(),
            "身份不匹配的注销不得删除新代条目"
        );
        assert_eq!(mgr.0.get(&key).unwrap().2, "turn-new");

        // The owner's own removal works.
        assert!(mgr.remove_own(&key, "turn-new"));
        assert!(mgr.0.get(&key).is_none(), "持有者注销应清空条目");
        assert!(!mgr.cancel(&key), "清空后 stop 返回 false");
    }

    /// Two-phase stop: a cooperative task self-unregisters within the grace
    /// period → Graceful, no abort.
    #[tokio::test(start_paused = true)]
    async fn stop_with_escalation_graceful_within_window() {
        let mgr = StreamManager::new();
        let key = ("assistant-3".to_string(), "topic-1".to_string());
        let token = CancellationToken::new();
        let token_wait = token.clone();
        let mgr_inner = mgr.clone();
        let key_c = key.clone();
        let handle = tokio::spawn(async move {
            token_wait.cancelled().await;
            assert!(mgr_inner.remove_own(&key_c, "turn-coop"));
        });
        mgr.register(key.clone(), handle, token, "turn-coop".to_string());

        let outcome = mgr.stop_with_escalation(&key, Duration::from_secs(2)).await;
        assert!(
            matches!(outcome, StopOutcome::Graceful),
            "协作任务应走 Graceful 通道"
        );
        assert!(mgr.0.get(&key).is_none());
    }

    /// Two-phase stop: a task stuck in an await that never observes the
    /// token (e.g. a blocking mutex) → escalates to abort after the grace
    /// period, the entry is removed and the turn_id returned (the caller
    /// runs the terminal bookkeeping on its behalf).
    #[tokio::test(start_paused = true)]
    async fn stop_with_escalation_aborts_stuck_task() {
        let mgr = StreamManager::new();
        let key = ("assistant-3".to_string(), "topic-2".to_string());
        let token = CancellationToken::new();
        // Stuck task: never observes the token (std::future::pending).
        let handle = tokio::spawn(std::future::pending::<()>());
        mgr.register(key.clone(), handle, token.clone(), "turn-stuck".to_string());

        let outcome = mgr.stop_with_escalation(&key, Duration::from_secs(2)).await;
        match outcome {
            StopOutcome::Aborted(turn_id) => assert_eq!(turn_id, "turn-stuck"),
            _ => panic!("卡死任务必须升级为 Aborted"),
        }
        assert!(token.is_cancelled(), "协作取消仍应先发出");
        assert!(mgr.0.get(&key).is_none(), "abort 后条目必须移除");
    }

    /// Identity defense of the two-phase stop: a replacement generation
    /// registered during the grace period → the abort escalation must not
    /// kill it.
    #[tokio::test(start_paused = true)]
    async fn stop_with_escalation_never_aborts_replacement_generation() {
        let mgr = StreamManager::new();
        let key = ("assistant-3".to_string(), "topic-3".to_string());
        // Old stuck generation.
        let old_handle = tokio::spawn(std::future::pending::<()>());
        mgr.register(
            key.clone(),
            old_handle,
            CancellationToken::new(),
            "turn-old".to_string(),
        );

        let mgr_stop = mgr.clone();
        let key_stop = key.clone();
        let stop_fut = tokio::spawn(async move {
            mgr_stop
                .stop_with_escalation(&key_stop, Duration::from_secs(2))
                .await
        });

        // Mid-grace: a replacement takes over the key (replace_generation semantics).
        tokio::time::sleep(Duration::from_secs(1)).await;
        let new_token = CancellationToken::new();
        let new_handle = tokio::spawn(std::future::pending::<()>());
        mgr.register(
            key.clone(),
            new_handle,
            new_token.clone(),
            "turn-new".to_string(),
        );

        let outcome = stop_fut.await.expect("stop task panicked");
        assert!(
            matches!(outcome, StopOutcome::Graceful),
            "升级 abort 不得命中新代（应落回 Graceful）"
        );
        let entry = mgr.0.get(&key);
        assert!(entry.is_some(), "新代条目必须保留");
        assert_eq!(entry.as_ref().unwrap().2, "turn-new");
        assert!(!new_token.is_cancelled(), "新代令牌不得被取消");
    }

    /// Stopping with no active stream yields NotFound (the harmless path
    /// for frontend state drift).
    #[tokio::test]
    async fn stop_with_escalation_not_found() {
        let mgr = StreamManager::new();
        let key = ("assistant-9".to_string(), "topic-9".to_string());
        let outcome = mgr
            .stop_with_escalation(&key, Duration::from_millis(10))
            .await;
        assert!(matches!(outcome, StopOutcome::NotFound));
    }
}

/// Wraps the SQLite database connection
pub struct DbState(pub parking_lot::Mutex<rusqlite::Connection>);

/// Internal state of a local engine process
#[derive(Default)]
pub struct LocalEngineInner {
    /// Child process handle
    pub child_process: Option<std::process::Child>,
}

impl Drop for LocalEngineInner {
    fn drop(&mut self) {
        if let Some(mut child) = self.child_process.take() {
            tracing::debug!("[engine] Drop LocalEngineInner — 清理残留子进程");
            // ENG-06: wait after kill to avoid Unix zombie processes
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Currently running local inference engine processes (multiple engines may run concurrently).
/// key = engine_type (e.g. "llama_cpp", "vllm")
pub struct LocalEngineState(pub Mutex<HashMap<String, LocalEngineInner>>);

impl LocalEngineState {
    pub fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    pub fn lock(&self) -> parking_lot::MutexGuard<'_, HashMap<String, LocalEngineInner>> {
        self.0.lock()
    }
}

/// Background subagent entry: task handle + standalone cancellation token (child of the parent token, cancellable independently).
pub type SubagentEntry = (tokio::task::JoinHandle<()>, CancellationToken);

/// Handles of background subagents: subagent_id → (JoinHandle, CancellationToken).
/// Used to manage fire-and-forget subagent lifecycles and stop them individually (stop_subagent command).
pub struct SubagentHandles(pub DashMap<String, SubagentEntry>);

impl SubagentHandles {
    pub fn new() -> Self {
        Self(DashMap::new())
    }
}

/// Terminal run status of a background subagent (read over a pull channel;
/// the terminal state is written only in the fire-and-forget closure's
/// epilogue — stop_subagent merely cancels the token and lets the closure do
/// the bookkeeping, avoiding double-write races).
#[derive(Clone)]
pub enum SubagentRunStatus {
    Running,
    Done(String),
    Failed(String),
    Cancelled,
}

/// Status/result entry of one background subagent.
#[derive(Clone)]
pub struct SubagentOutcomeEntry {
    pub profile_name: String,
    /// Task summary (first 100 chars, shown in notifications and result queries)
    pub task_summary: String,
    pub status: SubagentRunStatus,
}

/// Completion notice to inject into the main session (push-queue payload;
/// outcome_text is already rendered per terminal status).
#[derive(Clone)]
pub struct SubagentNotice {
    pub subagent_id: String,
    pub profile_name: String,
    pub task_summary: String,
    pub outcome_text: String,
}

/// Background subagent completion registry:
/// - `outcomes`: result cache (read by get_subagent_result, not consumed);
/// - `pending`: notice queue awaiting injection (drained at main-loop turn
///   start / every turn, consume-once), key = (assistant_id, topic_id);
/// - `notify`: notify_waiters when any subagent reaches a terminal state,
///   waking blocked get_subagent_result calls (coarse-grained thundering
///   herd + short-polling fallback; wakees each re-check outcomes).
///
/// Memory semantics: background subagents die with the app; queues are not
/// persisted (consistent with the handoff docs).
pub struct SubagentCompletions {
    pub outcomes: DashMap<String, SubagentOutcomeEntry>,
    pub pending: DashMap<(String, String), std::collections::VecDeque<SubagentNotice>>,
    pub notify: tokio::sync::Notify,
}

impl SubagentCompletions {
    pub fn new() -> Self {
        Self {
            outcomes: DashMap::new(),
            pending: DashMap::new(),
            notify: tokio::sync::Notify::new(),
        }
    }
}

/// Main-agent task board: (assistant_id, topic_id) → ordered task list.
///
/// Memory-only (cleared on app exit, like SubagentCompletions); the frontend mirrors it
/// via the `agent-tasks-changed` event. Mutations happen only through the
/// `create_tasks` / `update_task` tools (commands/llm/tasks.rs).
pub struct AgentTaskBoard(pub Arc<DashMap<(String, String), Vec<AgentTask>>>);

impl AgentTaskBoard {
    pub fn new() -> Self {
        Self(Arc::new(DashMap::new()))
    }

    /// Current task list for the key (empty when none).
    pub fn tasks(&self, key: &(String, String)) -> Vec<AgentTask> {
        self.0
            .get(key)
            .map(|v| v.value().clone())
            .unwrap_or_default()
    }

    /// Replaces the whole list (create_tasks path: clear_existing or append).
    pub fn set_tasks(&self, key: (String, String), tasks: Vec<AgentTask>) {
        self.0.insert(key, tasks);
    }
}

/// Pending ask_user requests: request_id → oneshot sender for the user's response.
///
/// Mirrors PendingApprovals: the ask_user tool inserts a sender and awaits it; the
/// frontend resolves it via the `respond_agent_question` command. Token cancellation and
/// the wait timeout remove the entry to avoid leaks.
pub struct PendingAgentQuestions(pub Arc<DashMap<String, oneshot::Sender<QuestionResponse>>>);

impl PendingAgentQuestions {
    pub fn new() -> Self {
        Self(Arc::new(DashMap::new()))
    }

    /// Insert a pending question request and return its request_id.
    pub fn insert(&self, tx: oneshot::Sender<QuestionResponse>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.0.insert(id.clone(), tx);
        id
    }

    /// Remove and return the sender (consumed once by respond_agent_question).
    pub fn remove(&self, id: &str) -> Option<oneshot::Sender<QuestionResponse>> {
        self.0.remove(id).map(|(_, v)| v)
    }
}

/// Queued user messages for a running agent turn: (assistant_id, topic_id) → Vec<String>.
/// Mirrors omp's steering queue: the running turn's loop drains this at the top of
/// each round and injects the messages as role:"user" before the next LLM call.
/// Memory-only (like SubagentCompletions); turn-keyed so it dies with the stream
/// lifecycle, never with the app.
pub struct PendingUserMessages(pub Arc<DashMap<(String, String), Vec<String>>>);

impl PendingUserMessages {
    pub fn new() -> Self {
        Self(Arc::new(DashMap::new()))
    }

    /// Append one message for the stream key; returns the queue length after the push
    /// (frontend chip count display).
    pub fn push(&self, key: (String, String), text: String) -> usize {
        let mut entry = self.0.entry(key).or_default();
        entry.push(text);
        entry.len()
    }

    /// Take and clear the queue for the key (drain at round boundary).
    pub fn drain(&self, key: &(String, String)) -> Vec<String> {
        self.0.remove(key).map(|(_, v)| v).unwrap_or_default()
    }
}

#[cfg(test)]
mod pending_user_messages_tests {
    use super::*;

    /// push appends in order and returns the growing length; drain returns the
    /// batch in order and clears the queue; draining an empty key is a no-op.
    #[test]
    fn push_then_drain_clears_queue() {
        let q = PendingUserMessages::new();
        let key = ("a1".to_string(), "t1".to_string());
        assert_eq!(q.push(key.clone(), "first".into()), 1);
        assert_eq!(q.push(key.clone(), "second".into()), 2);
        assert_eq!(q.push(("other".into(), "t".into()), "unrelated".into()), 1);

        let drained = q.drain(&key);
        assert_eq!(drained, vec!["first".to_string(), "second".to_string()]);
        assert!(q.drain(&key).is_empty(), "drain 后队列应为空");
        assert!(
            q.drain(&("missing".into(), "missing".into())).is_empty(),
            "空键 drain 返回空 vec"
        );
        // Other keys keep their entries (independent streams).
        assert_eq!(
            q.drain(&("other".into(), "t".into())),
            vec!["unrelated".to_string()]
        );
    }
}
