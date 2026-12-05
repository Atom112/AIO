//! Safety validation for frontend-supplied path parameters over IPC (the
//! implementation side of the "frontend parameters are untrusted" rule).
//!
//! Rule: any IPC command accepting a parameter that is "a path / id /
//! filename relative to some controlled root" must validate it through
//! [`safe_join`] before joining. Rust's `Path::join` **wholly replaces**
//! the base path when given an absolute path, and `..` components also
//! escape at syscall time — any JS in the webview (XSS / a poisoned
//! dependency) can then do arbitrary recursive deletes / arbitrary-path
//! writes through `invoke`.
//!
//! Rules (the Windows-reserved-character rules are enforced on all
//! platforms — those characters are illegal anyway in relative paths
//! inside controlled directories):
//! - reject empty strings, absolute paths (including Windows drive letters
//!   `C:`, roots `\` / `/`, UNC prefixes)
//! - reject any `..` component (`./` is allowed)
//! - reject the reserved characters `<>:"|?*`, control characters,
//!   segments ending with a dot/space, and reserved device names
//!   (CON/NUL/COM1..)
//!
//! After validation every component is `Normal`, so the result is
//! guaranteed to stay inside `base`.

use crate::ierr;
use std::path::{Component, Path, PathBuf};

/// Windows reserved device names (reserved with or without an extension)
const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validates a single path component.
fn validate_component(component: &str) -> Result<(), String> {
    if component.is_empty() {
        return Err(ierr!("非法的空路径段", "Illegal empty path segment"));
    }
    if component.len() > 255 {
        return Err(ierr!(
            "路径段过长: {}",
            "Path segment is too long: {}",
            component
        ));
    }
    for ch in component.chars() {
        let invalid = (ch as u32) < 0x20 || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*');
        if invalid {
            return Err(ierr!(
                "路径段含非法字符 \"{}\": {}",
                "Path segment contains an illegal character \"{}\": {}",
                ch,
                component
            ));
        }
    }
    if component.ends_with('.') || component.ends_with(' ') {
        return Err(ierr!(
            "路径段不能以点或空格结尾: {}",
            "Path segment must not end with a dot or a space: {}",
            component
        ));
    }
    let stem = component
        .split('.')
        .next()
        .unwrap_or(component)
        .to_ascii_uppercase();
    if RESERVED_DEVICE_NAMES.contains(&stem.as_str()) {
        return Err(ierr!(
            "路径段为系统保留设备名: {}",
            "Path segment is a reserved device name: {}",
            component
        ));
    }
    Ok(())
}

/// Validates a frontend-supplied relative path and joins it under `base`.
///
/// Every component of the returned [`PathBuf`] is `Normal`, so it always
/// stays inside `base`; validation failures return user-readable errors
/// (the command layer passes them through with `?`).
pub fn safe_join(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err(ierr!(
            "路径参数不能为空",
            "Path parameter must not be empty"
        ));
    }
    let rel_path = Path::new(trimmed);
    if rel_path.is_absolute() || rel_path.has_root() {
        return Err(ierr!(
            "路径参数必须为相对路径: {}",
            "Path parameter must be relative: {}",
            trimmed
        ));
    }
    for component in rel_path.components() {
        match component {
            Component::Normal(part) => validate_component(&part.to_string_lossy())?,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ierr!(
                    "路径参数不允许上级目录回溯或盘符前缀: {}",
                    "Path parameter must not contain parent traversal or a drive prefix: {}",
                    trimmed
                ));
            }
        }
    }
    Ok(base.join(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "/data/models";

    #[test]
    fn accepts_normal_relative_ids() {
        let base = Path::new(BASE);
        assert!(safe_join(base, "Qwen3-14B-Q4_K_M").is_ok());
        assert!(safe_join(base, "user/Qwen2.5-7B/model-Q4.gguf").is_ok());
        assert!(safe_join(base, "./nested/deep/file.bin").is_ok());
        assert_eq!(safe_join(base, "abc").unwrap(), base.join("abc"));
    }

    #[test]
    fn rejects_parent_traversal() {
        let base = Path::new(BASE);
        for evil in ["..", "../etc", "a/../../b", "a/../..", "./..", "a/./../b"] {
            assert!(safe_join(base, evil).is_err(), "应拒绝: {evil}");
        }
    }

    #[test]
    fn rejects_rooted_paths() {
        let base = Path::new(BASE);
        // Unix absolute paths are rejected by has_root on both platforms
        for evil in ["/etc/passwd", "/data/models/../../etc"] {
            assert!(safe_join(base, evil).is_err(), "应拒绝: {evil}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_windows_absolute_and_drive_prefixed() {
        let base = Path::new(r"C:\data\models");
        for evil in [
            r"C:\Users\x\Documents",
            "C:Users\\x\\Documents",
            r"\\server\share\evil",
            "C:\\",
            r"\Windows\System32",
        ] {
            assert!(safe_join(base, evil).is_err(), "应拒绝: {evil}");
        }
    }

    #[test]
    fn rejects_reserved_chars_and_device_names() {
        let base = Path::new(BASE);
        for evil in [
            "a<b",
            "a>b",
            "a:b",
            "a\"b",
            "a|b",
            "a?b",
            "a*b",
            "CON",
            "con.txt",
            "NUL.bin",
            "com1",
            "lpt9.cfg",
            "a/con.txt",
            "x/COM1",
        ] {
            assert!(safe_join(base, evil).is_err(), "应拒绝: {evil}");
        }
    }

    #[test]
    fn rejects_control_chars_and_bad_suffixes() {
        let base = Path::new(BASE);
        assert!(safe_join(base, "a\u{01}b").is_err());
        // Trailing dot/space applies only to inner components (leading and
        // trailing whitespace of the whole input gets trimmed)
        assert!(safe_join(base, "x/ trail.").is_err());
        assert!(safe_join(base, "trail . gguf").is_ok());
    }

    #[test]
    fn result_always_stays_under_base() {
        let base = Path::new(BASE);
        let joined = safe_join(base, "a/b/c.gguf").unwrap();
        assert!(joined.starts_with(base));
    }
}
