//! Atomic write utility (the shared implementation for persisting files,
//! landing HOR-1).
//!
//! All JSON / config persistence files uniformly go through temp + fsync +
//! rename: a crash or power loss leaves at most one `.tmp` leftover; the
//! target is either the old content or the new content, never a truncated
//! half-written state. `std::fs::rename` atomically replaces on Unix and
//! replaces an existing target with `MOVEFILE_REPLACE_EXISTING` semantics
//! on Windows.
//!
//! Semantics align with the existing correct implementation
//! (`core/config.rs`'s save_app_config): `sync_all` after writing, then
//! rename — power-loss safety does not depend on the filesystem journal.

use std::io;
use std::path::{Path, PathBuf};

/// Atomic write: first write a hidden temp file in the same directory
/// (`.<name>.<unique>.tmp`, fsynced after writing), then rename over the
/// target. Best-effort temp cleanup on failure. Same directory guarantees
/// the rename never crosses volumes.
///
/// The temp file name carries a unique suffix: when two concurrent
/// `atomic_write`s target the same file (e.g. the read-modify-write cycles
/// of the MCP trust store and mcp-servers.json), a fixed tmp name would let
/// B's `File::create` truncate the temp file A is still writing — A's
/// rename could then carry B's half-written content, breaking the "never a
/// half-write" promise.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "目标路径没有父目录"))?;
    std::fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "目标路径没有文件名"))?
        .to_string_lossy()
        .into_owned();
    // Unique suffix: concurrent writes within one process are separated by
    // uuid; across processes each holds its own tmp, rename is an atomic
    // replace, and the last writer wins (same final semantics as serial
    // writes).
    let tmp: PathBuf = path.with_file_name(format!(
        ".{file_name}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    if let Err(e) = write_and_sync(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Write + fsync (data hits the disk before the rename).
fn write_and_sync(tmp: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(tmp)?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aio-fs-util-test-{}-{}", tag, std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时目录失败");
        dir.join("target.json")
    }

    #[test]
    fn atomic_write_round_trip_and_overwrite() {
        let path = temp_path("roundtrip");
        atomic_write(&path, b"{\"a\":1}").expect("首次写入失败");
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"a\":1}");
        // Overwrite: rename semantics must replace the old content
        atomic_write(&path, b"{\"a\":2}").expect("覆盖写入失败");
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"a\":2}");
        // No temp files left after success (unique-suffix form
        // `.<name>.<uuid>.tmp`)
        let dir = path.parent().unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "成功后应清理临时文件: {:?}",
            leftovers
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Concurrent writes to the same target must not pollute each other:
    /// two concurrent atomic_writes each land complete content, and the
    /// final target is exactly one of the two complete payloads (never a
    /// splice of half-writes). Before unique tmp suffixes, both fought over
    /// one .tmp file, producing truncation/mixing.
    #[test]
    fn atomic_write_concurrent_writes_never_interleave() {
        let dir = std::env::temp_dir().join(format!("aio-fs-util-conc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时目录失败");
        let target = dir.join("target.json");
        let path_t1 = target.clone();
        let path_t2 = target.clone();
        let payload_a = "A".repeat(64 * 1024);
        let payload_b = "B".repeat(64 * 1024);
        let a_payload = payload_a.clone();
        let t1 = std::thread::spawn(move || {
            for _ in 0..20 {
                atomic_write(&path_t1, a_payload.as_bytes()).unwrap();
            }
        });
        let b_payload = payload_b.clone();
        let t2 = std::thread::spawn(move || {
            for _ in 0..20 {
                atomic_write(&path_t2, b_payload.as_bytes()).unwrap();
            }
        });
        t1.join().unwrap();
        t2.join().unwrap();
        let final_content = std::fs::read_to_string(&target).unwrap();
        assert!(
            final_content == payload_a || final_content == payload_b,
            "最终内容必须是某一方的完整写入（长度 {}）",
            final_content.len()
        );
        // No tmp leftovers
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "并发写后无 tmp 残留: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_cleans_tmp_on_failure() {
        // Point at a path whose "parent directory" is actually a file, so
        // the write must fail
        let dir = std::env::temp_dir().join(format!("aio-fs-util-file-{}", std::process::id()));
        std::fs::write(&dir, b"i am a file").expect("准备失败路径失败");
        let target = dir.join("child.json");
        assert!(atomic_write(&target, b"x").is_err());
        // The target must not have been created
        assert!(!target.exists());
        let _ = std::fs::remove_file(&dir);
    }
}
