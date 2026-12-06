//! Shared resumable-download engine (the isomorphic implementations of
//! `commands/local_model_download` and `commands/model_download`
//! consolidated into a single source).
//!
//! Both downloaders historically carried private copies of the same machinery:
//! the per-id control table (pause/cancel flags), the control-registration guard,
//! and the streamed copy tail (append/truncate by resume semantics → chunk loop
//! with throttled progress events → pause/cancel polling → flush → final-length
//! check → atomic rename). The copies had already drifted once (ENG-5's
//! identity-matched unregister existed only in one of the two). This module is
//! the single implementation; the commands keep only their domain specifics
//! (multi-source fallback, If-Range/ETag, space pre-check, GGUF magic verify).

use crate::ierr;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Control flags for an in-flight download (registered per id).
#[derive(Clone)]
pub(crate) struct DownloadControl {
    pub cancel: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
}

/// Global control table. Shared by every downloader domain — embedding/rerank
/// models and local GGUF market downloads key on disjoint id namespaces (manifest
/// slugs vs full repo ids), so one table is sufficient.
pub(crate) fn download_controls() -> &'static Mutex<HashMap<String, DownloadControl>> {
    static CONTROLS: OnceLock<Mutex<HashMap<String, DownloadControl>>> = OnceLock::new();
    CONTROLS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// ENG-5: removes only the registering task's own control entry on drop
/// (identity-matched by the cancel flag's Arc pointer) — a successor's entry is
/// never dropped by a predecessor's exit.
pub(crate) struct UnregisterGuard {
    id: String,
    cancel: Arc<AtomicBool>,
}

impl UnregisterGuard {
    /// Creates the guard; the caller registers the control BEFORE constructing it.
    pub(crate) fn new(id: &str, control: &DownloadControl) -> Self {
        Self {
            id: id.to_string(),
            cancel: control.cancel.clone(),
        }
    }
}

impl Drop for UnregisterGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = download_controls().lock() {
            if let Some(current) = map.get(&self.id) {
                if Arc::ptr_eq(&current.cancel, &self.cancel) {
                    map.remove(&self.id);
                }
            }
        }
    }
}

/// Sets a download flag for the given id; returns whether a download is in flight.
pub(crate) fn signal_download(id: &str, set: impl Fn(&DownloadControl)) -> bool {
    match download_controls().lock() {
        Ok(map) => match map.get(id) {
            Some(c) => {
                set(c);
                true
            }
            None => false,
        },
        Err(_) => false,
    }
}

/// Why the streamed copy ended early (None = the file completed and was renamed).
#[derive(Debug)]
pub(crate) enum DownloadInterrupt {
    Cancelled,
    Paused,
}

/// Streamed copy tail shared by both downloaders: opens the checkpoint file
/// (append when `resume_from > 0`, truncate otherwise), copies the response
/// stream with throttled progress events merged with `progress_extras`
/// (`{"id":…}` / `{"id":…, "source":…}` — `file`/`downloaded`/`total` are added
/// by the engine), polls pause/cancel, flushes, verifies the final length
/// (ENG-04: a truncated stream is never renamed into a "permanent completion")
/// and atomically renames to `dest`. `etag_sidecar` (the `.etag` path paired
/// with the `.part` checkpoint) is removed on cancel and after a successful
/// rename.
///
/// The caller has already validated the resume semantics (206 + Content-Range
/// start match / Range-ignored reset) and keeps its domain specifics: the local
/// GGUF downloader does the ENG-11 space pre-check before calling and the GGUF
/// magic verify after `Ok(None)`.
///
/// `emit` receives `(event, payload)` — the caller wraps its window; taking a
/// closure instead of `&Window` keeps the engine testable without a Tauri app
/// (the kill-recovery integration tests below drive it with synthetic 206
/// responses).
#[allow(clippy::too_many_arguments)] // one streamed-copy engine, parameterized by event/payload/cleanup
pub(crate) async fn stream_to_checkpoint(
    emit: impl Fn(&str, Value),
    event: &str,
    progress_extras: &Value,
    file_name: &str,
    resp: reqwest::Response,
    tmp: &Path,
    dest: &Path,
    resume_from: u64,
    control: &DownloadControl,
    etag_sidecar: Option<&Path>,
) -> Result<Option<DownloadInterrupt>, String> {
    let total = resume_from + resp.content_length().unwrap_or(0);
    let mut stream = resp.bytes_stream();
    let mut out = if resume_from > 0 {
        tokio::fs::OpenOptions::new().append(true).open(tmp).await
    } else {
        tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(tmp)
            .await
    }
    .map_err(|e| {
        ierr!(
            "创建临时文件失败: {}",
            "Failed to create temporary file: {}",
            e
        )
    })?;
    use tokio::io::AsyncWriteExt as _;
    let mut downloaded: u64 = resume_from;
    let mut interrupted: Option<DownloadInterrupt> = None;
    let mut last_emit: Option<Instant> = None;
    use futures_util::StreamExt as _;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ierr!("下载中断: {}", "Download interrupted: {}", e))?;
        out.write_all(&chunk)
            .await
            .map_err(|e| ierr!("写入失败: {}", "Write failed: {}", e))?;
        downloaded += chunk.len() as u64;
        // Throttle progress events (the first chunk is emitted immediately)
        if last_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(200)) {
            last_emit = Some(Instant::now());
            let mut payload = progress_extras.clone();
            if let Value::Object(map) = &mut payload {
                map.insert("file".into(), Value::String(file_name.to_string()));
                map.insert("downloaded".into(), Value::from(downloaded));
                map.insert("total".into(), Value::from(total));
            }
            emit(event, payload);
        }
        if control.cancel.load(Ordering::Relaxed) {
            interrupted = Some(DownloadInterrupt::Cancelled);
            break;
        }
        if control.pause.load(Ordering::Relaxed) {
            interrupted = Some(DownloadInterrupt::Paused);
            break;
        }
    }
    out.flush()
        .await
        .map_err(|e| ierr!("落盘失败: {}", "Failed to flush to disk: {}", e))?;
    drop(out);
    if let Some(DownloadInterrupt::Cancelled) = interrupted {
        let _ = tokio::fs::remove_file(tmp).await;
        if let Some(etag) = etag_sidecar {
            let _ = tokio::fs::remove_file(etag).await;
        }
        return Ok(Some(DownloadInterrupt::Cancelled));
    }
    if interrupted.is_some() {
        return Ok(Some(DownloadInterrupt::Paused));
    }
    // ENG-04: final-length check — a truncated stream is never renamed into
    // a "permanent completion"
    if total > 0 && downloaded != total {
        return Err(ierr!(
            "下载不完整（{}/{} 字节），检查点已保留可续传",
            "Download incomplete ({}/{} bytes); checkpoint kept, resumable",
            downloaded,
            total
        ));
    }
    std::fs::rename(tmp, dest).map_err(|e| ierr!("重命名失败: {}", "Failed to rename: {}", e))?;
    if let Some(etag) = etag_sidecar {
        let _ = std::fs::remove_file(etag);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: control-table registration + ENG-5 identity-matched
    /// unregister — a predecessor's exit must not drop its successor's
    /// entry.
    #[test]
    fn control_unregister_is_identity_matched() {
        let id = "test-model-x";
        let first = DownloadControl {
            cancel: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
        };
        download_controls()
            .lock()
            .unwrap()
            .insert(id.to_string(), first.clone());
        {
            let _guard = UnregisterGuard::new(id, &first);
            // The successor registers while the predecessor is still around
            // (overwriting the table entry, but first still holds its own Arc)
            let second = DownloadControl {
                cancel: Arc::new(AtomicBool::new(false)),
                pause: Arc::new(AtomicBool::new(false)),
            };
            download_controls()
                .lock()
                .unwrap()
                .insert(id.to_string(), second.clone());
            // Predecessor exits: ptr_eq mismatch → the successor's entry must
            // stay
            drop(_guard);
            assert!(
                download_controls().lock().unwrap().contains_key(id),
                "前任退出不得移除继任的控制条目"
            );
            // The successor's flag is settable (the signal hits the successor)
            assert!(signal_download(id, |c| c
                .pause
                .store(true, Ordering::Relaxed)));
            let second_flag = second.pause.load(Ordering::Relaxed);
            assert!(second_flag);
            // Successor exits: the entry now points at the successor →
            // normal removal
            let _guard2 = UnregisterGuard::new(id, &second);
        }
        assert!(!download_controls().lock().unwrap().contains_key(id));
        assert!(!signal_download(id, |c| c
            .cancel
            .store(true, Ordering::Relaxed)));
    }
}

#[cfg(test)]
mod kill_recovery_tests {
    //! Kill-during-download recovery.
    //!
    //! Synthetic 206/200 responses built from `http::Response`
    //! (`reqwest::Response: From<http::Response>`, http is already in the
    //! dependency tree) drive the shared download engine directly, without a
    //! real HTTP server. Covers:
    //! - A. retry after a process kill: `.part` checkpoint resume → append →
    //!   final-length check → atomic rename → complete file
    //! - B. server dropping the stream mid-way (inflated Content-Length):
    //!   reports "incomplete" and keeps the received bytes in the checkpoint
    //! - C. cancel: `.part` and `.etag` sidecar are cleaned up together
    //! - D. pause: the checkpoint is kept (prefix + received bytes) and
    //!   continues next time
    //! - E. fresh download (Range ignored / no checkpoint): the truncate
    //!   branch, a stale checkpoint is wholly overwritten

    use super::*;
    use std::path::PathBuf;

    /// Bytes already on disk when the kill happened (GGUF magic prefix,
    /// close to a real artifact).
    const PREFIX: &[u8] = b"GGUF\x03\x00\x00\x00\x12\x34\x56\x78\x9a\xbc";
    /// Remaining bytes carried by the resume response.
    const SUFFIX: &[u8] = b"0123456789abcdefghijklmnopqrstuv";

    /// Synthesizes a (status, headers, body) response for the engine to
    /// consume as a stream.
    fn synth_response(status: u16, headers: &[(&str, &str)], body: Vec<u8>) -> reqwest::Response {
        let mut builder = http::Response::builder().status(status);
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        reqwest::Response::from(builder.body(body).expect("静态响应构造必然成功"))
    }

    fn fresh_control() -> DownloadControl {
        DownloadControl {
            cancel: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
        }
    }

    struct KillDir {
        root: PathBuf,
    }

    impl KillDir {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("aio-kill-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            Self { root }
        }
        fn part(&self) -> PathBuf {
            self.root.join("model.gguf.part")
        }
        fn etag(&self) -> PathBuf {
            self.root.join("model.gguf.part.etag")
        }
        fn dest(&self) -> PathBuf {
            self.root.join("model.gguf")
        }
        /// Simulates being killed after PREFIX bytes were written: checkpoint
        /// + ETag sidecar left on disk.
        fn killed_state(&self) {
            std::fs::write(self.part(), PREFIX).unwrap();
            std::fs::write(self.etag(), "\"etag-v1\"").unwrap();
        }
    }

    impl Drop for KillDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn noop_emit() -> impl Fn(&str, Value) {
        |_: &str, _: Value| {}
    }

    /// A. Main recovery path: retry after a kill gets a 206 → append → rename
    /// yields the complete file, sidecar cleaned up.
    #[tokio::test]
    async fn kill_then_resume_appends_and_renames_complete_file() {
        let dir = KillDir::new();
        dir.killed_state();
        let total_len = (PREFIX.len() + SUFFIX.len() - 1).to_string();
        let resp = synth_response(
            206,
            &[
                ("Content-Type", "application/octet-stream"),
                ("Content-Length", &SUFFIX.len().to_string()),
                (
                    "Content-Range",
                    &format!(
                        "bytes {}-{}/{}",
                        PREFIX.len(),
                        total_len,
                        PREFIX.len() + SUFFIX.len()
                    ),
                ),
            ],
            SUFFIX.to_vec(),
        );
        let control = fresh_control();
        let out = stream_to_checkpoint(
            noop_emit(),
            "local-model-download-progress",
            &serde_json::json!({ "id": "test-model" }),
            "model.gguf",
            resp,
            &dir.part(),
            &dir.dest(),
            PREFIX.len() as u64,
            &control,
            Some(&dir.etag()),
        )
        .await;
        assert!(
            matches!(out, Ok(None)),
            "完整续传应以 Ok(None) 完成: {out:?}"
        );
        // Final file = prefix + resumed bytes (not one byte of the killed
        // download lost)
        let content = std::fs::read(dir.dest()).unwrap();
        assert_eq!(content, [PREFIX, SUFFIX].concat());
        // Both .part and .etag are cleaned up
        assert!(!dir.part().exists());
        assert!(!dir.etag().exists());
    }

    /// B. Server drops the stream mid-way: declares 32 bytes but delivers
    /// only 10 — the final-length check reports "incomplete" and keeps the
    /// checkpoint holding prefix + received bytes (the next Range resumes
    /// from there); a half-file is never renamed. A real drop is "headers
    /// sent, body truncated": built with wrap_stream (unknown size_hint) so
    /// content_length comes from the Content-Length header rather than the
    /// exact length of the complete body.
    #[tokio::test]
    async fn server_kill_midstream_keeps_resumable_checkpoint() {
        let dir = KillDir::new();
        dir.killed_state();
        let truncated = &SUFFIX[..10];
        // wrap_stream: unknown body length → content_length() falls back to the header
        let body = reqwest::Body::wrap_stream(futures_util::stream::once(async move {
            Ok::<Vec<u8>, std::io::Error>(truncated.to_vec())
        }));
        let http_resp = http::Response::builder()
            .status(206)
            .header("Content-Length", SUFFIX.len().to_string())
            .header(
                "Content-Range",
                format!(
                    "bytes {}-{}/{}",
                    PREFIX.len(),
                    PREFIX.len() + SUFFIX.len() - 1,
                    PREFIX.len() + SUFFIX.len()
                ),
            )
            .body(body)
            .expect("静态响应构造必然成功");
        let resp = reqwest::Response::from(http_resp);
        let control = fresh_control();
        let out = stream_to_checkpoint(
            noop_emit(),
            "local-model-download-progress",
            &serde_json::json!({ "id": "test-model" }),
            "model.gguf",
            resp,
            &dir.part(),
            &dir.dest(),
            PREFIX.len() as u64,
            &control,
            Some(&dir.etag()),
        )
        .await;
        let err = out.expect_err("截断流必须报错");
        assert!(err.contains("下载不完整"), "终长核对必须报不完整: {err}");
        // Checkpoint = prefix + the 10 received bytes
        let part = std::fs::read(dir.part()).unwrap();
        assert_eq!(part, [PREFIX, truncated].concat());
        assert!(dir.etag().exists(), "ETag sidecar 保留供下次 If-Range");
        assert!(!dir.dest().exists(), "不得 rename 半截文件");
    }

    /// C. Cancel: the `.part` checkpoint and `.etag` sidecar are cleaned up
    /// together.
    #[tokio::test]
    async fn cancel_midstream_removes_checkpoint_and_sidecar() {
        let dir = KillDir::new();
        dir.killed_state();
        let control = fresh_control();
        control.cancel.store(true, Ordering::Relaxed);
        let resp = synth_response(
            206,
            &[("Content-Length", &SUFFIX.len().to_string())],
            SUFFIX.to_vec(),
        );
        let out = stream_to_checkpoint(
            noop_emit(),
            "local-model-download-progress",
            &serde_json::json!({ "id": "test-model" }),
            "model.gguf",
            resp,
            &dir.part(),
            &dir.dest(),
            PREFIX.len() as u64,
            &control,
            Some(&dir.etag()),
        )
        .await;
        assert!(matches!(out, Ok(Some(DownloadInterrupt::Cancelled))));
        assert!(!dir.part().exists(), "取消应删除检查点");
        assert!(!dir.etag().exists(), "取消应删除 sidecar");
        assert!(!dir.dest().exists());
    }

    /// D. Pause: the checkpoint keeps prefix + bytes received this round and
    /// the sidecar stays — the next Range resumes from there.
    #[tokio::test]
    async fn pause_midstream_preserves_checkpoint_for_next_resume() {
        let dir = KillDir::new();
        dir.killed_state();
        let control = fresh_control();
        control.pause.store(true, Ordering::Relaxed);
        let resp = synth_response(
            206,
            &[("Content-Length", &SUFFIX.len().to_string())],
            SUFFIX.to_vec(),
        );
        let out = stream_to_checkpoint(
            noop_emit(),
            "local-model-download-progress",
            &serde_json::json!({ "id": "test-model" }),
            "model.gguf",
            resp,
            &dir.part(),
            &dir.dest(),
            PREFIX.len() as u64,
            &control,
            Some(&dir.etag()),
        )
        .await;
        assert!(matches!(out, Ok(Some(DownloadInterrupt::Paused))));
        let part = std::fs::read(dir.part()).unwrap();
        assert_eq!(part, [PREFIX, SUFFIX].concat(), "暂停保留全部已收字节");
        assert!(dir.etag().exists());
        assert!(!dir.dest().exists());
    }

    /// E. Fresh download (server ignores Range and answers 200 / no
    /// checkpoint): the truncate branch — a stale checkpoint on disk is
    /// wholly overwritten and the final file contains only the new
    /// response's bytes.
    #[tokio::test]
    async fn fresh_download_truncates_stale_checkpoint() {
        let dir = KillDir::new();
        // Stale checkpoint left by a previous interruption (without truncate
        // it would splice with the new response into a corrupted file)
        std::fs::write(dir.part(), b"stale-bytes-from-previous-attempt").unwrap();
        let resp = synth_response(
            200,
            &[("Content-Length", &SUFFIX.len().to_string())],
            SUFFIX.to_vec(),
        );
        let control = fresh_control();
        let out = stream_to_checkpoint(
            noop_emit(),
            "local-model-download-progress",
            &serde_json::json!({ "id": "test-model" }),
            "model.gguf",
            resp,
            &dir.part(),
            &dir.dest(),
            0,
            &control,
            Some(&dir.etag()),
        )
        .await;
        assert!(matches!(out, Ok(None)));
        let content = std::fs::read(dir.dest()).unwrap();
        assert_eq!(content, SUFFIX, "陈旧检查点必须被 truncate 覆盖");
        assert!(!dir.part().exists());
    }
}
