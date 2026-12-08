//! Console and network capture for a browser tab.
//!
//! Boundaries: page output only (`console.*`, uncaught exceptions, request/
//! response metadata). Headers, cookies, request bodies and response bodies are
//! never read — the buffers are shown to the model verbatim, so anything that
//! could carry credentials stays out. Every URL passes through
//! `url_policy::redact_url` (query/fragment stripped).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use chromiumoxide::cdp::browser_protocol::network::{
    EventLoadingFailed, EventRequestWillBeSent, EventResponseReceived,
};
use chromiumoxide::cdp::js_protocol::runtime::{EventConsoleApiCalled, EventExceptionThrown};
use chromiumoxide::Page;
use futures_util::StreamExt;
use parking_lot::Mutex;

use super::url_policy::redact_url;

/// Per-tab ring buffer capacity (oldest entries drop first).
const BUFFER_CAP: usize = 500;
/// Per-argument console text cap.
const ARG_MAX: usize = 500;
/// Per-line console text cap.
const LINE_MAX: usize = 2_000;

/// One console message.
#[derive(Clone, Debug)]
pub struct ConsoleEntry {
    /// `log` / `info` / `warning` / `error` / … / `exception`
    pub level: String,
    /// Formatted arguments (already truncated)
    pub text: String,
    /// Capture time (the formatter renders relative offsets)
    pub at: Instant,
}

/// One network request (query string already redacted).
#[derive(Clone, Debug)]
pub struct NetworkEntry {
    /// CDP request id — matching key for response/failure updates only; never shown.
    pub request_id: String,
    /// HTTP method
    pub method: String,
    /// Redacted URL
    pub url: String,
    /// Response status, `None` while pending or on failure
    pub status: Option<i64>,
    /// Response MIME type
    pub mime: String,
    /// Failure text (`net::ERR_…`)
    pub error: Option<String>,
    /// Request start time
    pub at: Instant,
    /// Time to response/failure in milliseconds
    pub duration_ms: Option<u64>,
}

/// Shared console buffer of one tab.
pub type ConsoleBuffer = Arc<Mutex<VecDeque<ConsoleEntry>>>;
/// Shared network buffer of one tab.
pub type NetworkBuffer = Arc<Mutex<VecDeque<NetworkEntry>>>;

/// Subscribe to `Runtime.consoleAPICalled` and `Runtime.exceptionThrown`.
/// Requires `page.enable_runtime()` first.
pub async fn spawn_console_listener(
    page: &Page,
) -> Result<(ConsoleBuffer, tokio::task::JoinHandle<()>), String> {
    let mut api = page
        .event_listener::<EventConsoleApiCalled>()
        .await
        .map_err(|e| format!("console listener: {e}"))?;
    let mut thrown = page
        .event_listener::<EventExceptionThrown>()
        .await
        .map_err(|e| format!("exception listener: {e}"))?;
    let buf: ConsoleBuffer = Arc::new(Mutex::new(VecDeque::with_capacity(64)));
    let buf_task = buf.clone();
    let handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(ev) = api.next() => {
                    let level = ev.r#type.as_ref().to_string();
                    let mut parts: Vec<String> = Vec::with_capacity(ev.args.len());
                    for arg in &ev.args {
                        parts.push(arg_text(arg));
                    }
                    let text = parts.join(" ");
                    push_console(&buf_task, level, text);
                }
                Some(ev) = thrown.next() => {
                    let details = &ev.exception_details;
                    let text = details
                        .exception
                        .as_ref()
                        .map(arg_text)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| details.text.clone());
                    push_console(&buf_task, "exception".into(), text);
                }
                else => break,
            }
        }
    });
    Ok((buf, handle))
}

/// Subscribe to `Network.requestWillBeSent` / `responseReceived` / `loadingFailed`.
/// Requires `Network.enable` first.
pub async fn spawn_network_listener(
    page: &Page,
) -> Result<(NetworkBuffer, tokio::task::JoinHandle<()>), String> {
    let mut sent = page
        .event_listener::<EventRequestWillBeSent>()
        .await
        .map_err(|e| format!("network request listener: {e}"))?;
    let mut received = page
        .event_listener::<EventResponseReceived>()
        .await
        .map_err(|e| format!("network response listener: {e}"))?;
    let mut failed = page
        .event_listener::<EventLoadingFailed>()
        .await
        .map_err(|e| format!("network failure listener: {e}"))?;
    let buf: NetworkBuffer = Arc::new(Mutex::new(VecDeque::with_capacity(64)));
    let buf_task = buf.clone();
    let handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(ev) = sent.next() => {
                    let entry = NetworkEntry {
                        request_id: ev.request_id.as_ref().to_string(),
                        method: ev.request.method.clone(),
                        url: redact_url(&ev.request.url),
                        status: None,
                        mime: String::new(),
                        error: None,
                        at: Instant::now(),
                        duration_ms: None,
                    };
                    push_network(&buf_task, entry);
                }
                Some(ev) = received.next() => {
                    let status = ev.response.status;
                    let mime = ev.response.mime_type.clone();
                    update_network(&buf_task, ev.request_id.as_ref(), |e| {
                        e.status = Some(status);
                        e.mime = mime.clone();
                    });
                }
                Some(ev) = failed.next() => {
                    let error = ev.error_text.clone();
                    update_network(&buf_task, ev.request_id.as_ref(), |e| {
                        e.error = Some(error.clone());
                    });
                }
                else => break,
            }
        }
    });
    Ok((buf, handle))
}

/// Push a console entry, dropping the oldest beyond the cap.
fn push_console(buf: &ConsoleBuffer, level: String, text: String) {
    let trimmed = if text.chars().count() > LINE_MAX {
        crate::utils::truncate::truncate_chars_head(&text, LINE_MAX)
    } else {
        text
    };
    let mut q = buf.lock();
    if q.len() >= BUFFER_CAP {
        q.pop_front();
    }
    q.push_back(ConsoleEntry {
        level,
        text: trimmed,
        at: Instant::now(),
    });
}

/// Push a network entry, dropping the oldest beyond the cap.
fn push_network(buf: &NetworkBuffer, entry: NetworkEntry) {
    let mut q = buf.lock();
    if q.len() >= BUFFER_CAP {
        q.pop_front();
    }
    q.push_back(entry);
}

/// Update the newest still-pending entry of `request_id` and stamp its duration.
/// Entries are matched by the request id carried in the entry itself, so eviction
/// of the oldest entries cannot desynchronize the update (unlike indices).
fn update_network(buf: &NetworkBuffer, request_id: &str, apply: impl FnOnce(&mut NetworkEntry)) {
    let now = Instant::now();
    let mut q = buf.lock();
    if let Some(entry) = q
        .iter_mut()
        .rev()
        .find(|e| e.request_id == request_id && e.duration_ms.is_none())
    {
        apply(entry);
        entry.duration_ms = Some(now.duration_since(entry.at).as_millis() as u64);
    }
}

/// Render the last `limit` console entries (chronological), optionally filtered
/// case-insensitively on level+text.
pub fn format_console(
    entries: &VecDeque<ConsoleEntry>,
    limit: usize,
    filter: Option<&str>,
) -> String {
    if entries.is_empty() {
        return "No console messages captured.".to_string();
    }
    let Some(origin_at) = entries.front().map(|e| e.at) else {
        return "No console messages captured.".to_string();
    };
    let filter_lower = filter.map(|f| f.to_lowercase());
    let matched: Vec<&ConsoleEntry> = entries
        .iter()
        .filter(|e| match &filter_lower {
            Some(f) => {
                e.level.to_lowercase().contains(f.as_str())
                    || e.text.to_lowercase().contains(f.as_str())
            }
            None => true,
        })
        .collect();
    let shown = limit.clamp(1, 200);
    let start = matched.len().saturating_sub(shown);
    let mut out = format!(
        "Console ({} total, showing {}):",
        entries.len(),
        matched.len() - start
    );
    for entry in &matched[start..] {
        let offset = entry.at.duration_since(origin_at).as_millis();
        out.push_str(&format!(
            "\n[+{}ms] {}: {}",
            offset, entry.level, entry.text
        ));
    }
    out
}

/// Render the last `limit` network entries (chronological), optionally filtered
/// case-insensitively on method/url/mime/error.
pub fn format_network(
    entries: &VecDeque<NetworkEntry>,
    limit: usize,
    filter: Option<&str>,
) -> String {
    if entries.is_empty() {
        return "No network requests captured.".to_string();
    }
    let Some(origin_at) = entries.front().map(|e| e.at) else {
        return "No network requests captured.".to_string();
    };
    let filter_lower = filter.map(|f| f.to_lowercase());
    let matched: Vec<&NetworkEntry> = entries
        .iter()
        .filter(|e| match &filter_lower {
            Some(f) => {
                e.method.to_lowercase().contains(f.as_str())
                    || e.url.to_lowercase().contains(f.as_str())
                    || e.mime.to_lowercase().contains(f.as_str())
                    || e.error
                        .as_deref()
                        .map(|err| err.to_lowercase().contains(f.as_str()))
                        .unwrap_or(false)
            }
            None => true,
        })
        .collect();
    let shown = limit.clamp(1, 200);
    let start = matched.len().saturating_sub(shown);
    let mut out = format!(
        "Network ({} total, showing {}):",
        entries.len(),
        matched.len() - start
    );
    for entry in &matched[start..] {
        let offset = entry.at.duration_since(origin_at).as_millis();
        let tail = if let Some(err) = &entry.error {
            format!("-> FAILED {}", err)
        } else {
            format!(
                "-> {} {} ({}ms)",
                entry
                    .status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "?".into()),
                if entry.mime.is_empty() {
                    "-"
                } else {
                    entry.mime.as_str()
                },
                entry.duration_ms.unwrap_or(0)
            )
        };
        out.push_str(&format!(
            "\n[+{}ms] {} {} {}",
            offset, entry.method, entry.url, tail
        ));
    }
    out
}

/// One console argument as text: `value`, else `description`, else its type.
fn arg_text(obj: &chromiumoxide::cdp::js_protocol::runtime::RemoteObject) -> String {
    let raw = match &obj.value {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => match &obj.description {
            Some(desc) => desc.clone(),
            None => obj.r#type.as_ref().to_string(),
        },
    };
    crate::utils::truncate::truncate_chars_head(raw.trim(), ARG_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console(level: &str, text: &str, ms: u64, origin: Instant) -> ConsoleEntry {
        ConsoleEntry {
            level: level.into(),
            text: text.into(),
            at: origin + std::time::Duration::from_millis(ms),
        }
    }

    fn network(
        url: &str,
        status: Option<i64>,
        error: Option<&str>,
        ms: u64,
        origin: Instant,
    ) -> NetworkEntry {
        NetworkEntry {
            request_id: format!("r-{url}"),
            method: if error.is_some() { "POST" } else { "GET" }.into(),
            url: url.into(),
            status,
            mime: if status.is_some() {
                "text/html".into()
            } else {
                String::new()
            },
            error: error.map(Into::into),
            at: origin + std::time::Duration::from_millis(ms),
            duration_ms: Some(12),
        }
    }

    #[test]
    fn console_format_filters_and_limits() {
        let origin = Instant::now();
        let mut q = VecDeque::new();
        q.push_back(console("log", "hello", 0, origin));
        q.push_back(console("error", "boom", 10, origin));
        q.push_back(console("log", "world", 20, origin));
        let all = format_console(&q, 50, None);
        assert!(all.starts_with("Console (3 total, showing 3):"), "{all}");
        assert!(all.contains("[+10ms] error: boom"), "{all}");
        let limited = format_console(&q, 1, None);
        assert!(limited.contains("showing 1"), "{limited}");
        assert!(
            limited.contains("world") && !limited.contains("hello"),
            "{limited}"
        );
        let filtered = format_console(&q, 50, Some("ERR"));
        assert!(
            filtered.contains("showing 1") && filtered.contains("boom"),
            "{filtered}"
        );
    }

    #[test]
    fn console_empty_message() {
        assert_eq!(
            format_console(&VecDeque::new(), 10, None),
            "No console messages captured."
        );
    }

    #[test]
    fn network_format_shows_status_and_failures() {
        let origin = Instant::now();
        let mut q = VecDeque::new();
        q.push_back(network("https://example.com/a", Some(200), None, 0, origin));
        q.push_back(network(
            "https://example.com/b",
            None,
            Some("net::ERR_FAILED"),
            5,
            origin,
        ));
        let out = format_network(&q, 50, None);
        assert!(out.starts_with("Network (2 total, showing 2):"), "{out}");
        assert!(
            out.contains("GET https://example.com/a -> 200 text/html (12ms)"),
            "{out}"
        );
        assert!(
            out.contains("POST https://example.com/b -> FAILED net::ERR_FAILED"),
            "{out}"
        );
        assert!(format_network(&VecDeque::new(), 5, None).starts_with("No network requests"));
    }

    #[test]
    fn updates_match_by_request_id_even_after_eviction() {
        let buf: NetworkBuffer = Arc::new(Mutex::new(VecDeque::new()));
        let origin = Instant::now();
        // Fill past the cap so the oldest entries are evicted; every entry is
        // still pending (no response yet).
        for i in 0..BUFFER_CAP + 5 {
            push_network(
                &buf,
                NetworkEntry {
                    request_id: format!("r-{i}"),
                    method: "GET".into(),
                    url: format!("https://e.test/{i}"),
                    status: None,
                    mime: String::new(),
                    error: None,
                    at: origin + std::time::Duration::from_millis(i as u64),
                    duration_ms: None,
                },
            );
        }
        let newest = BUFFER_CAP + 4;
        update_network(&buf, &format!("r-{newest}"), |e| e.status = Some(204));
        let q = buf.lock();
        assert_eq!(q.len(), BUFFER_CAP);
        let last = q.back().expect("non-empty");
        assert_eq!(last.url, format!("https://e.test/{newest}"));
        assert_eq!(last.status, Some(204));
        assert!(last.duration_ms.is_some());
        // Unknown request ids are ignored.
        drop(q);
        update_network(&buf, "nope", |e| e.status = Some(500));
        assert!(buf.lock().iter().all(|e| e.status != Some(500)));
    }
}
