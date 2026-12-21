//! Session registry and open/close orchestration.
//!
//! One session per profile key (= per project, `global` without a project). All
//! topics of a project share it; the per-session `tokio::sync::Mutex` serializes
//! actions, so parallel tool calls cannot interleave snapshots and clicks.
//!
//! Teardown is process-tree based: `browser.close()` is best effort, and
//! `taskkill /T /F` (Windows) / `kill -9` (Unix) guarantees the browser and its
//! renderer children never outlive the app.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Manager};

use super::session::{launch_session, BrowserSession, SessionView};
use super::snapshot::SnapshotMeta;
use crate::core::browser::{profile_dir, BrowserConfig};
use crate::ierr;
use crate::utils::exec_resolve::HiddenConsole;

/// Session idle limit before a background profile's browser is closed.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Per-key session handle: lives in the manager map for the whole process so a
/// dead session can be relaunched without losing the view.
pub struct SessionHandle {
    /// Live session; `None` before the first open or after a close.
    pub session: tokio::sync::Mutex<Option<BrowserSession>>,
    /// Model-facing view (read without awaiting, e.g. in approval reasons)
    pub view: parking_lot::RwLock<SessionView>,
    /// Refs of the newest snapshot
    pub snapshot: parking_lot::RwLock<Option<SnapshotMeta>>,
    /// Browser process id (0 = none); readable without taking the session lock
    pub pid: AtomicU32,
    /// Shared with the handler task; `false` once the CDP connection ends
    pub alive: Arc<AtomicBool>,
}

impl SessionHandle {
    /// Fresh, closed handle.
    fn new() -> Self {
        Self {
            session: tokio::sync::Mutex::new(None),
            view: parking_lot::RwLock::new(SessionView::default()),
            snapshot: parking_lot::RwLock::new(None),
            pid: AtomicU32::new(0),
            alive: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Drop the view/snapshot state (after close or a relaunch).
    pub fn reset_view(&self) {
        *self.view.write() = SessionView::default();
        *self.snapshot.write() = None;
    }
}

/// Process-wide browser session registry (Tauri managed state).
#[derive(Default)]
pub struct BrowserManager {
    sessions: parking_lot::Mutex<HashMap<String, Arc<SessionHandle>>>,
}

impl BrowserManager {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Existing handle for `key`.
    pub fn handle(&self, key: &str) -> Option<Arc<SessionHandle>> {
        self.sessions.lock().get(key).cloned()
    }

    /// Existing handle or a freshly inserted closed one.
    pub fn handle_or_create(&self, key: &str) -> Arc<SessionHandle> {
        let mut map = self.sessions.lock();
        map.entry(key.to_string())
            .or_insert_with(|| Arc::new(SessionHandle::new()))
            .clone()
    }

    /// Remove and return the handle for `key`.
    pub fn remove(&self, key: &str) -> Option<Arc<SessionHandle>> {
        self.sessions.lock().remove(key)
    }

    /// Kill every browser process tree and clear the registry. Synchronous on
    /// purpose: it runs from the window-destroy handler, which must not await.
    pub fn shutdown_all(&self) {
        let handles: Vec<Arc<SessionHandle>> = {
            let mut map = self.sessions.lock();
            map.drain().map(|(_, h)| h).collect()
        };
        for handle in handles {
            let pid = handle.pid.swap(0, Ordering::Relaxed);
            handle.alive.store(false, Ordering::SeqCst);
            if pid != 0 {
                kill_process_tree(pid);
            }
            handle.reset_view();
        }
    }

    /// Close browsers of other profiles that have been idle beyond `max_idle`.
    /// Skipped (not waited on) when a session is busy with a tool call.
    pub async fn prune_idle(&self, keep: &str, max_idle: Duration) {
        let candidates: Vec<(String, Arc<SessionHandle>)> = {
            let map = self.sessions.lock();
            map.iter()
                .filter(|(k, _)| k.as_str() != keep)
                .map(|(k, h)| (k.clone(), h.clone()))
                .collect()
        };
        for (key, handle) in candidates {
            if !handle.alive.load(Ordering::Relaxed) {
                continue;
            }
            let Ok(mut guard) = handle.session.try_lock() else {
                continue;
            };
            let idle = guard
                .as_ref()
                .map(|s| s.last_used.elapsed() > max_idle)
                .unwrap_or(false);
            if !idle {
                continue;
            }
            if let Some(session) = guard.take() {
                let pid = session.pid;
                handle.pid.store(0, Ordering::Relaxed);
                handle.alive.store(false, Ordering::SeqCst);
                session.shutdown().await;
                handle.reset_view();
                tracing::info!("[browser] 空闲回收 profile {}（pid {}）", key, pid);
            }
            drop(guard);
            self.remove(&key);
        }
    }
}

/// Kill a browser process tree. Best effort: every failure is ignored (the
/// process may already be gone).
pub fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let mut cmd =
            std::process::Command::new(crate::utils::exec_resolve::resolve_or_keep("taskkill"));
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .hidden_console();
        let _ = cmd.status();
    }
    #[cfg(not(windows))]
    {
        let mut cmd = std::process::Command::new("kill");
        cmd.args(["-9", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // No-op off Windows, kept so both spawn paths share one shape.
            .hidden_console();
        let _ = cmd.status();
    }
}

/// What `open_browser` reports back to the model.
pub struct OpenInfo {
    /// Browser product string
    pub version: String,
    /// Executable that was launched
    pub executable: std::path::PathBuf,
    /// Profile directory in use
    pub profile_dir: std::path::PathBuf,
    /// Active tab id
    pub tab_id: String,
    /// Active tab URL (raw; callers redact)
    pub url: String,
    /// Whether the session runs headless
    pub headless: bool,
}

/// Open (or reuse) the session of `key`.
///
/// `url` navigates the active tab after the session is up. The URL is validated
/// by the caller (`prepare_arguments`) before approval, so a policy error here
/// means the *final* page redirected somewhere else — the session is then
/// removed and the error returned.
pub async fn open_browser(
    app: &AppHandle,
    project_id: Option<&str>,
    cfg: &BrowserConfig,
    url: Option<&str>,
) -> Result<OpenInfo, String> {
    let key = crate::core::browser::profile_key(project_id);
    let manager = app.state::<BrowserManager>();
    manager.prune_idle(&key, IDLE_TIMEOUT).await;
    let handle = manager.handle_or_create(&key);
    let dir = profile_dir(app, project_id)?;
    let mut guard = handle.session.lock().await;

    // Reuse a live session when nothing navigates it away.
    let reuse = {
        let alive = handle.alive.load(Ordering::Relaxed);
        match guard.as_ref() {
            Some(session) if alive => session.browser.version().await.is_ok(),
            _ => false,
        }
    };
    if reuse {
        if let Some(session) = guard.as_mut() {
            session.last_used = std::time::Instant::now();
            if let Some(target) = url {
                let tab = session.active_tab()?;
                let page = tab.page.clone();
                goto_and_settle(&page, target).await?;
            }
            let view = session.view().await;
            *handle.view.write() = view;
            let tab = session.active_tab()?;
            let tab_id = tab.id.clone();
            let url = tab.page.url().await.ok().flatten().unwrap_or_default();
            return Ok(OpenInfo {
                version: session.version.clone(),
                executable: session.executable.clone(),
                profile_dir: session.profile_dir.clone(),
                tab_id,
                url,
                headless: session.headless,
            });
        }
    }

    // Dead session: kill the leftovers before relaunching on the same profile.
    if let Some(dead) = guard.take() {
        let pid = dead.pid;
        handle.pid.store(0, Ordering::Relaxed);
        handle.alive.store(false, Ordering::SeqCst);
        kill_process_tree(pid);
        dead.shutdown().await;
        handle.reset_view();
    }

    let mut session = launch_session(cfg, dir, handle.alive.clone()).await?;
    handle.pid.store(session.pid, Ordering::Relaxed);
    handle.alive.store(true, Ordering::SeqCst);

    if let Some(target) = url {
        let result = {
            let tab = session.active_tab()?;
            let page = tab.page.clone();
            goto_and_settle(&page, target).await
        };
        if let Err(e) = result {
            let pid = session.pid;
            handle.pid.store(0, Ordering::Relaxed);
            handle.alive.store(false, Ordering::SeqCst);
            kill_process_tree(pid);
            session.shutdown().await;
            handle.reset_view();
            return Err(e);
        }
    }

    let view = session.view().await;
    *handle.view.write() = view;
    let tab = session.active_tab()?;
    let tab_id = tab.id.clone();
    let url = tab.page.url().await.ok().flatten().unwrap_or_default();
    let info = OpenInfo {
        version: session.version.clone(),
        executable: session.executable.clone(),
        profile_dir: session.profile_dir.clone(),
        tab_id,
        url,
        headless: session.headless,
    };
    *guard = Some(session);
    Ok(info)
}

/// Close the session of `key`. Idempotent: no session is success.
pub async fn close_browser(app: &AppHandle, project_id: Option<&str>) -> Result<(), String> {
    let key = crate::core::browser::profile_key(project_id);
    let manager = app.state::<BrowserManager>();
    let Some(handle) = manager.remove(&key) else {
        return Ok(());
    };
    let mut guard = handle.session.lock().await;
    if let Some(session) = guard.take() {
        handle.pid.store(0, Ordering::Relaxed);
        handle.alive.store(false, Ordering::SeqCst);
        session.shutdown().await;
    }
    handle.reset_view();
    Ok(())
}

/// Navigate and wait for the document to settle (readyState interactive/complete).
/// A load that is still in progress after 10s is not an error: the navigation
/// already happened.
pub async fn goto_and_settle(page: &chromiumoxide::Page, url: &str) -> Result<(), String> {
    let nav = tokio::time::timeout(Duration::from_secs(30), page.goto(url)).await;
    match nav {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            return Err(ierr!(
                "打开页面失败({}): {}",
                "Failed to open the page ({}): {}",
                super::url_policy::redact_url(url),
                e
            ))
        }
        Err(_) => {
            return Err(ierr!(
                "打开页面超时（30s）: {}",
                "Opening the page timed out (30s): {}",
                super::url_policy::redact_url(url)
            ))
        }
    }
    wait_ready(page, Duration::from_secs(10), &["interactive", "complete"]).await;
    Ok(())
}

/// Poll `document.readyState` until it reaches one of `states` or the timeout.
/// Returns whether the target state was observed.
pub async fn wait_ready(page: &chromiumoxide::Page, timeout: Duration, states: &[&str]) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let state = read_ready_state(page).await.unwrap_or_default();
        if states.iter().any(|s| *s == state) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `document.readyState` of the page (`None` on evaluation failure).
pub async fn read_ready_state(page: &chromiumoxide::Page) -> Option<String> {
    page.evaluate("document.readyState")
        .await
        .ok()
        .and_then(|r| r.into_value::<String>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_or_create_is_stable_and_removable() {
        let manager = BrowserManager::new();
        let a = manager.handle_or_create("global");
        let b = manager.handle_or_create("global");
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!a.alive.load(Ordering::Relaxed));
        assert!(manager.handle("global").is_some());
        assert!(manager.remove("global").is_some());
        assert!(manager.handle("global").is_none());
    }

    #[test]
    fn shutdown_all_clears_every_profile() {
        let manager = BrowserManager::new();
        manager.handle_or_create("global");
        manager.handle_or_create("p_x");
        manager.shutdown_all();
        assert!(manager.handle("global").is_none());
        assert!(manager.handle("p_x").is_none());
    }

    #[test]
    fn kill_process_tree_ignores_pid_zero() {
        // Must not spawn anything (and never panic) for the "no session" value.
        kill_process_tree(0);
    }
}
