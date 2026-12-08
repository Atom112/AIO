//! Browser session runtime: one Chrome/Edge process per project profile, tabs,
//! and the per-tab capture wiring.
//!
//! Lifecycle: `launch_session` spawns the process, connects CDP, creates `t1`,
//! and starts the console/network listeners. The returned session owns the
//! browser handle; dropping it without `shutdown` leaks the child, so every
//! caller goes through `manager::close_browser` / `shutdown_all`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chromiumoxide::cdp::browser_protocol::browser::{
    SetDownloadBehaviorBehavior, SetDownloadBehaviorParams,
};
use chromiumoxide::cdp::browser_protocol::network::EnableParams as NetworkEnableParams;
use chromiumoxide::cdp::browser_protocol::target::CreateTargetParams;
use chromiumoxide::{Browser, Page};
use futures_util::StreamExt;

use super::detect;
use super::logs::{self, ConsoleBuffer, NetworkBuffer};
use super::manager::kill_process_tree;
use crate::core::browser::BrowserConfig;
use crate::ierr;

/// Viewport used for both headed and headless sessions.
pub const WINDOW_WIDTH: u32 = 1440;
/// Viewport used for both headed and headless sessions.
pub const WINDOW_HEIGHT: u32 = 900;

/// One browser tab known to the session.
pub struct BrowserTab {
    /// Session-local id (`t1`, `t2`, …), never reused inside one session.
    pub id: String,
    /// CDP page handle
    pub page: Page,
    /// Console buffer shared with the console listener task
    pub console: ConsoleBuffer,
    /// Network buffer shared with the network listener task
    pub network: NetworkBuffer,
    /// Listener task handles (aborted when the tab/session closes)
    pub listeners: Vec<tokio::task::JoinHandle<()>>,
}

/// Tab summary exposed to approvals/results (`TargetId` is never exposed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    /// `t1`, `t2`, …
    pub id: String,
    /// Page title at the last refresh
    pub title: String,
    /// Page URL (may carry a query string — redact before display)
    pub url: String,
    /// Whether this is the active tab
    pub active: bool,
}

/// Snapshot of the session shown to the model and the approval prompt.
#[derive(Clone, Debug, Default)]
pub struct SessionView {
    /// Whether a session is running
    pub open: bool,
    /// Active tab URL
    pub current_url: Option<String>,
    /// Active tab title
    pub current_title: Option<String>,
    /// All tabs
    pub tabs: Vec<TabInfo>,
    /// Index into `tabs`
    pub active: usize,
}

/// A live CDP browser session.
pub struct BrowserSession {
    /// Browser handle (commands + child process)
    pub browser: Browser,
    /// CDP handler task; ends when the connection dies
    pub handler: tokio::task::JoinHandle<()>,
    /// Tabs in creation order
    pub tabs: Vec<BrowserTab>,
    /// Active tab index
    pub active: usize,
    /// Profile directory in use (kept for the profile-lock error hint)
    pub profile_dir: PathBuf,
    /// Executable that was launched
    pub executable: PathBuf,
    /// Product string from `Browser.getVersion`
    pub version: String,
    /// OS process id of the browser (0 when unknown)
    pub pid: u32,
    /// Whether the session runs headless
    pub headless: bool,
    /// Last successful tool use (idle pruning)
    pub last_used: Instant,
    /// Next tab id counter (`tN`)
    pub next_tab_id: u64,
}

impl BrowserSession {
    /// Active tab or an error when the session has none (never expected).
    pub fn active_tab(&self) -> Result<&BrowserTab, String> {
        self.tabs
            .get(self.active)
            .ok_or_else(|| ierr!("浏览器没有可用标签页", "The browser has no usable tab"))
    }

    /// Resolve a `tN` id to its index; the error lists the valid ids.
    pub fn tab_by_id(&self, id: &str) -> Result<usize, String> {
        self.tabs.iter().position(|t| t.id == id).ok_or_else(|| {
            let ids: Vec<&str> = self.tabs.iter().map(|t| t.id.as_str()).collect();
            ierr!(
                "未知标签页 {}（可用: {}）",
                "Unknown tab {} (available: {})",
                id,
                ids.join(", ")
            )
        })
    }

    /// Open a new tab at `url` and make it active.
    pub async fn new_tab(&mut self, url: &str) -> Result<&BrowserTab, String> {
        let mut params = CreateTargetParams::new(url);
        params.background = Some(false);
        let page = self
            .browser
            .new_page(params)
            .await
            .map_err(|e| ierr!("新建标签页失败: {}", "Failed to open a new tab: {}", e))?;
        let (console, network, listeners) = attach_capture(&page).await;
        let id = format!("t{}", self.next_tab_id);
        self.next_tab_id += 1;
        self.tabs.push(BrowserTab {
            id,
            page,
            console,
            network,
            listeners,
        });
        self.active = self.tabs.len() - 1;
        let _ = self.tabs[self.active].page.bring_to_front().await;
        Ok(&self.tabs[self.active])
    }

    /// Close tab `id` (the last tab cannot be closed).
    pub async fn close_tab(&mut self, id: &str) -> Result<(), String> {
        if self.tabs.len() <= 1 {
            return Err(ierr!("不能关闭最后一个标签页", "Cannot close the last tab"));
        }
        let index = self.tab_by_id(id)?;
        let tab = self.tabs.remove(index);
        for listener in &tab.listeners {
            listener.abort();
        }
        // Page::close consumes the handle; the browser stays alive.
        if let Err(e) = tab.page.close().await {
            tracing::warn!("[browser] 关闭标签页 {} 失败: {}", tab.id, e);
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        Ok(())
    }

    /// Current view snapshot (titles/urls refreshed from the active tab).
    pub async fn view(&mut self) -> SessionView {
        let mut tabs = Vec::with_capacity(self.tabs.len());
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let url = tab.page.url().await.ok().flatten().unwrap_or_default();
            // A tab that lost its target reports an empty URL; keep the last known
            // value only for the active tab, which is refreshed on every action.
            let title = if idx == self.active || !url.is_empty() {
                tab.page
                    .get_title()
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            tabs.push(TabInfo {
                id: tab.id.clone(),
                title,
                url,
                active: idx == self.active,
            });
        }
        let current = tabs.get(self.active).cloned();
        SessionView {
            open: true,
            current_url: current.as_ref().map(|t| t.url.clone()),
            current_title: current.as_ref().map(|t| t.title.clone()),
            tabs,
            active: self.active,
        }
    }

    /// Close the browser process and its listeners. Errors are logged, never
    /// propagated: teardown must always finish.
    pub async fn shutdown(mut self) {
        for tab in &self.tabs {
            for listener in &tab.listeners {
                listener.abort();
            }
        }
        let close = tokio::time::timeout(Duration::from_secs(5), self.browser.close()).await;
        if close.is_err() {
            tracing::warn!("[browser] 关闭浏览器超时，强制结束进程树");
        }
        let _ = self.browser.kill().await;
        self.handler.abort();
        kill_process_tree(self.pid);
    }
}

/// Launch a browser process against `profile_dir`.
///
/// `alive` is shared with the handler task: it flips to `false` when the CDP
/// connection ends, which is how `open_browser` decides between reuse and
/// relaunch.
pub async fn launch_session(
    cfg: &BrowserConfig,
    profile_dir: PathBuf,
    alive: Arc<AtomicBool>,
) -> Result<BrowserSession, String> {
    let install = detect::detect_browser(cfg)?.ok_or_else(|| {
        ierr!(
            "未找到 Chrome/Edge/Chromium，请在设置中指定浏览器路径",
            "No Chrome/Edge/Chromium found; set the browser path in Settings"
        )
    })?;
    // The profile directory must exist before launch; a fresh directory is a
    // signed-out browser by design.
    std::fs::create_dir_all(&profile_dir).map_err(|e| {
        ierr!(
            "创建 profile 目录失败: {}",
            "Failed to create the profile directory: {}",
            e
        )
    })?;

    let mut builder = chromiumoxide::BrowserConfig::builder()
        .chrome_executable(&install.path)
        .user_data_dir(&profile_dir)
        .window_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .launch_timeout(Duration::from_secs(30))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--hide-crash-restore-bubble");
    builder = if cfg.headless {
        builder.new_headless_mode()
    } else {
        builder.with_head()
    };
    let browser_cfg = builder.build().map_err(|e| {
        ierr!(
            "浏览器启动配置无效: {}（{}）",
            "Invalid browser launch configuration: {} ({})",
            e,
            install.path.display()
        )
    })?;

    let (mut browser, mut handler) = Browser::launch(browser_cfg).await.map_err(|e| {
        let detail = e.to_string();
        let first = detail.lines().next().unwrap_or("").trim().to_string();
        let mut msg = ierr!(
            "启动浏览器失败（{}）: {}",
            "Failed to launch the browser ({}): {}",
            install.path.display(),
            first
        );
        if detail.contains("user data directory is already in use")
            || detail.contains("SingletonLock")
        {
            msg.push_str(&ierr!(
                "\n请先关闭 AIO 浏览器窗口（或停止另一个 AIO 实例）后重试。",
                "\nClose the AIO browser window (or stop the other AIO instance) and retry."
            ));
        }
        msg
    })?;

    // The chromiumoxide child wrapper exposes the OS process only through its
    // inner std/tokio Child (the wrapper itself has no id accessor).
    let pid = browser
        .get_mut_child()
        .and_then(|c| c.as_mut_inner().id())
        .unwrap_or(0);
    let alive_task = alive.clone();
    let handler_task = tokio::spawn(async move {
        while handler.next().await.is_some() {}
        alive_task.store(false, Ordering::SeqCst);
    });

    // Downloads are unsupported in this change: deny them at the session level so
    // a page cannot silently drop a file into the user's Downloads folder.
    if let Err(e) = browser
        .execute(SetDownloadBehaviorParams::new(
            SetDownloadBehaviorBehavior::Deny,
        ))
        .await
    {
        tracing::warn!("[browser] 禁止下载失败: {}", e);
    }

    let version = browser
        .version()
        .await
        .map(|v| v.product)
        .unwrap_or_else(|e| {
            tracing::warn!("[browser] 读取浏览器版本失败: {}", e);
            "unknown".into()
        });

    let page = browser
        .new_page(CreateTargetParams::new("about:blank"))
        .await
        .map_err(|e| {
            ierr!(
                "创建首个标签页失败: {}",
                "Failed to create the first tab: {}",
                e
            )
        })?;
    // Headless windows cannot be brought to front; the failure is irrelevant.
    let _ = page.bring_to_front().await;
    let (console, network, listeners) = attach_capture(&page).await;

    alive.store(true, Ordering::SeqCst);
    Ok(BrowserSession {
        browser,
        handler: handler_task,
        tabs: vec![BrowserTab {
            id: "t1".into(),
            page,
            console,
            network,
            listeners,
        }],
        active: 0,
        profile_dir,
        executable: install.path,
        version,
        pid,
        headless: cfg.headless,
        last_used: Instant::now(),
        next_tab_id: 2,
    })
}

/// Enable console/network capture on `page` and start the listener tasks.
/// Capture must be enabled before the first navigation so the initial document
/// load is visible.
async fn attach_capture(
    page: &Page,
) -> (
    ConsoleBuffer,
    NetworkBuffer,
    Vec<tokio::task::JoinHandle<()>>,
) {
    if let Err(e) = page.enable_runtime().await {
        tracing::warn!("[browser] 启用 Runtime 失败: {}", e);
    }
    if let Err(e) = page.enable_log().await {
        tracing::warn!("[browser] 启用 Log 失败: {}", e);
    }
    if let Err(e) = page.execute(NetworkEnableParams::default()).await {
        tracing::warn!("[browser] 启用 Network 失败: {}", e);
    }
    let mut listeners = Vec::new();
    let console = match logs::spawn_console_listener(page).await {
        Ok((buf, handle)) => {
            listeners.push(handle);
            buf
        }
        Err(e) => {
            tracing::warn!("[browser] 控制台捕获不可用: {}", e);
            Arc::new(parking_lot::Mutex::new(Default::default()))
        }
    };
    let network = match logs::spawn_network_listener(page).await {
        Ok((buf, handle)) => {
            listeners.push(handle);
            buf
        }
        Err(e) => {
            tracing::warn!("[browser] 网络捕获不可用: {}", e);
            Arc::new(parking_lot::Mutex::new(Default::default()))
        }
    };
    (console, network, listeners)
}

/// One-line session summary (never echoes a query string).
pub fn describe_session(
    version: &str,
    executable: &Path,
    profile_dir: &Path,
    headless: bool,
) -> String {
    ierr!(
        "浏览器已启动: {} | 执行文件: {} | profile: {} | 模式: {}",
        "Browser started: {} | executable: {} | profile: {} | mode: {}",
        version,
        executable.display(),
        profile_dir.display(),
        if headless { "headless" } else { "headed" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// One-thread static HTML server on a loopback port.
    fn serve_once(html: &'static str) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = html.as_bytes();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        port
    }

    /// Manual CDP acceptance test (needs an installed Chrome/Edge):
    /// `cargo +stable test --manifest-path src-tauri/Cargo.toml \
    ///   utils::browser::session::tests::launch_snapshot_click -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "requires Chrome/Edge"]
    async fn launch_snapshot_click() {
        let html = r#"<!doctype html><html><head><title>Browser Test</title></head><body>
<button id="b" onclick="document.getElementById('out').textContent='clicked'; console.log('clicked-log')">Click</button>
<input id="name" placeholder="Name">
<div id="out">idle</div>
</body></html>"#;
        let port = serve_once(html);
        let cfg = BrowserConfig {
            enabled: true,
            executable_path: String::new(),
            headless: true,
            allowed_origins: Vec::new(),
        };
        let profile = std::env::temp_dir().join(format!(
            "aio-browser-cdp-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let alive = Arc::new(AtomicBool::new(false));
        let session = match launch_session(&cfg, profile.clone(), alive.clone()).await {
            Ok(session) => session,
            Err(e) => {
                eprintln!("SKIP: no browser available for the CDP test ({e})");
                let _ = std::fs::remove_dir_all(&profile);
                return;
            }
        };
        let page = session.active_tab().expect("active tab").page.clone();
        super::super::manager::goto_and_settle(&page, &format!("http://127.0.0.1:{port}/"))
            .await
            .expect("navigate");

        let first = super::super::snapshot::take(&page, 100)
            .await
            .expect("snapshot");
        assert!(
            first.elements.iter().any(|e| e.role == "button"),
            "snapshot lists the button: {:?}",
            first.elements
        );
        assert!(
            first.elements.iter().any(|e| e.role == "textbox"),
            "snapshot lists the input: {:?}",
            first.elements
        );
        let button_ref = first
            .elements
            .iter()
            .find(|e| e.role == "button")
            .map(|e| e.r#ref.clone())
            .expect("button ref");
        let meta = super::super::snapshot::meta_of(&first);
        let info = super::super::snapshot::lookup_ref(&meta, &button_ref).expect("ref info");
        let element = super::super::snapshot::find_ref(&page, &button_ref)
            .await
            .expect("live element");
        super::super::snapshot::verify_ref(&element, &info)
            .await
            .expect("ref still matches");
        element.click().await.expect("click");
        tokio::time::sleep(Duration::from_millis(300)).await;

        let second = super::super::snapshot::take(&page, 100)
            .await
            .expect("snapshot");
        assert!(
            second.text.contains("clicked"),
            "page text: {}",
            second.text
        );
        let console = session.active_tab().expect("tab").console.clone();
        let text = super::super::logs::format_console(&console.lock(), 50, None);
        assert!(text.contains("clicked-log"), "console: {text}");

        session.shutdown().await;
        let _ = std::fs::remove_dir_all(&profile);
    }
}
