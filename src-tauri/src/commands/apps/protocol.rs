//! `aio-app://` protocol: serves an installed micro-app bundle to its sandboxed iframe.
//!
//! Why a protocol instead of loading the bundle from disk or inlining it:
//! - The iframe gets its own document origin and its own CSP; the host page keeps its
//!   policy untouched.
//! - File access stays inside one bundle directory: the request path is validated with the
//!   shared `safe_join` rules (no `..`, no absolute paths, no Windows drive prefixes), then
//!   canonicalized and re-checked against the bundle root, so neither a crafted URL nor a
//!   planted symlink can escape.
//!
//! Bundles may be multi-file: the per-app CSP allows inline markup plus subresources from the
//! bundle's own origin (`aio-app:` / `http://aio-app.localhost`), so vendored SDKs and
//! stylesheets work while remote code stays blocked (`connect-src 'none'`, no other origins).

use std::path::{Path, PathBuf};
use tauri::http::header::{self, HeaderValue};
use tauri::{Runtime, UriSchemeContext};

use super::manifest;
use super::resolve_bundle_dir;

/// Largest file the scheme will serve (matches the bundle ceiling).
const MAX_FILE_BYTES: u64 = manifest::MAX_BUNDLE_BYTES;

/// Hosts allowed to frame an app: the packaged webview origin and the dev server.
///
/// `frame-ancestors` replaces the older `X-Frame-Options`; listing exact origins keeps a
/// malicious page (e.g. an opened link) from embedding an installed app.
const FRAME_ANCESTORS: &str =
    "frame-ancestors tauri://localhost http://tauri.localhost http://localhost:1420";

/// Origin a bundle is served from on this platform (used as the only subresource source).
fn bundle_origin() -> &'static str {
    if cfg!(windows) {
        "http://aio-app.localhost"
    } else {
        "aio-app:"
    }
}

/// Per-app policy. `connect-src 'none'` is deliberate: network access must go through the
/// host bridge, where it can be audited and rate-limited. The bundle origin is allowed for
/// scripts/styles/images/fonts so multi-file bundles (vendored SDK, component stylesheet)
/// work without opening the door to any remote server.
fn content_security_policy() -> String {
    let origin = bundle_origin();
    format!(
        "default-src 'none'; script-src 'unsafe-inline' {origin}; \
         style-src 'unsafe-inline' {origin}; img-src data: blob: {origin}; \
         media-src data: blob: {origin}; font-src data: {origin}; connect-src 'none'; \
         base-uri 'none'; form-action 'none'; {FRAME_ANCESTORS}"
    )
}

/// Response builders kept small so the handler stays readable.
fn respond(status: u16, body: Vec<u8>, content_type: &str) -> tauri::http::Response<Vec<u8>> {
    let mut builder = tauri::http::Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::REFERRER_POLICY, "no-referrer");
    if status == 200 {
        builder = builder.header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_maybe_shared(content_security_policy())
                .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'")),
        );
    }
    builder
        .body(body)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

fn plain_error(status: u16, message: &str) -> tauri::http::Response<Vec<u8>> {
    respond(
        status,
        message.as_bytes().to_vec(),
        "text/plain; charset=utf-8",
    )
}

/// Maps a bundle extension to a conservative MIME type.
pub(crate) fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// One parsed request: either an installed bundle or the read-only catalog namespace.
#[derive(Debug)]
pub(crate) enum RequestTarget {
    /// `/@catalog/<catalogAppId>/<file>` — icons of not-yet-installed store entries.
    Catalog { app_id: String, file: String },
    /// `/<appId>/<file>` — an installed bundle.
    Installed { app_id: String, file: String },
}

/// Splits the request path into its namespace, app id and file.
pub(crate) fn parse_request_path(path: &str) -> Option<RequestTarget> {
    let trimmed = path.trim_start_matches('/');
    let decoded = percent_encoding::percent_decode_str(trimmed)
        .decode_utf8()
        .ok()?
        .to_string();
    if let Some(rest) = decoded.strip_prefix("@catalog/") {
        let (app_id, file) = rest.split_once('/')?;
        if !manifest::is_valid_app_id(app_id) || file.is_empty() {
            return None;
        }
        return Some(RequestTarget::Catalog {
            app_id: app_id.to_string(),
            file: file.to_string(),
        });
    }
    let (app_id, file) = decoded.split_once('/')?;
    if !manifest::is_valid_app_id(app_id) || file.is_empty() {
        return None;
    }
    Some(RequestTarget::Installed {
        app_id: app_id.to_string(),
        file: file.to_string(),
    })
}

/// Resolves a catalog file: the store shows icons before the app is installed, so these
/// reads come from the bundled examples (read-only) instead of an installed bundle.
fn resolve_catalog_file<R: Runtime>(
    app: &tauri::AppHandle<R>,
    app_id: &str,
    file: &str,
) -> Option<std::path::PathBuf> {
    for dir in super::bundled_app_dirs(app) {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let bundle = entry.path();
            if !bundle.is_dir() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(bundle.join("aio.app.json")) else {
                continue;
            };
            let Ok(parsed) = manifest::AppManifest::parse(&raw) else {
                continue;
            };
            if parsed.id == app_id {
                return resolve_file(&bundle, file).ok();
            }
        }
    }
    None
}

/// Resolves a requested file inside a bundle, refusing anything outside it.
///
/// Two layers on purpose: `safe_join` rejects the obvious attacks lexically, and the
/// canonicalized result must still start with the canonical bundle root (catches symlinked
/// directories that a Windows/macOS filesystem may resolve).
pub(crate) fn resolve_file(bundle_root: &Path, relative: &str) -> Result<PathBuf, ()> {
    let candidate = crate::core::path_safety::safe_join(bundle_root, relative).map_err(|_| ())?;
    let canonical_root = bundle_root.canonicalize().map_err(|_| ())?;
    let canonical = candidate.canonicalize().map_err(|_| ())?;
    if !canonical.starts_with(&canonical_root) {
        return Err(());
    }
    let meta = std::fs::metadata(&canonical).map_err(|_| ())?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Err(());
    }
    Ok(canonical)
}

/// The `aio-app://` handler. Registered on the Tauri builder.
pub(crate) fn serve<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let Some(target) = parse_request_path(request.uri().path()) else {
        return plain_error(400, "bad app path");
    };
    let file = match target {
        RequestTarget::Catalog { app_id, file } => {
            match resolve_catalog_file(ctx.app_handle(), &app_id, &file) {
                Some(path) => path,
                None => return plain_error(404, "catalog file not found"),
            }
        }
        RequestTarget::Installed { app_id, file } => {
            let bundle_root = match resolve_bundle_dir(ctx.app_handle(), &app_id) {
                Ok(dir) => dir,
                Err(reason) if reason == "disabled" => return plain_error(403, "app is disabled"),
                Err(_) => return plain_error(404, "app not found"),
            };
            match resolve_file(&bundle_root, &file) {
                Ok(path) => path,
                Err(()) => return plain_error(404, "file not found"),
            }
        }
    };
    let mime = mime_for(&file);
    match std::fs::read(&file) {
        Ok(bytes) => respond(200, bytes, mime),
        Err(_) => plain_error(500, "failed to read app file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_paths_split_app_id_and_relative_file() {
        match parse_request_path("/io.aio.hello-echo/index.html") {
            Some(RequestTarget::Installed { app_id, file }) => {
                assert_eq!(app_id, "io.aio.hello-echo");
                assert_eq!(file, "index.html");
            }
            other => panic!("unexpected target: {other:?}"),
        }
        match parse_request_path("/@catalog/io.aio.hello-echo/icon.svg") {
            Some(RequestTarget::Catalog { app_id, file }) => {
                assert_eq!(app_id, "io.aio.hello-echo");
                assert_eq!(file, "icon.svg");
            }
            other => panic!("unexpected target: {other:?}"),
        }
        // Percent-encoded separators must not create a new path segment after decoding.
        assert!(parse_request_path("/..%2fetc/passwd").is_none());
        assert!(parse_request_path("/io.aio.hello-echo/").is_none());
        assert!(parse_request_path("/io.aio.hello-echo").is_none());
        assert!(parse_request_path("/UPPER/index.html").is_none());
        assert!(parse_request_path("/@catalog/../x").is_none());
    }

    #[test]
    fn traversal_outside_the_bundle_is_refused() {
        let root = std::env::temp_dir().join(format!(
            "aio-apps-protocol-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let bundle = root.join("bundle");
        std::fs::create_dir_all(&bundle).expect("bundle");
        std::fs::write(bundle.join("index.html"), b"<html></html>").expect("entry");
        std::fs::write(root.join("secret.txt"), b"secret").expect("secret");

        assert!(resolve_file(&bundle, "index.html").is_ok());
        assert!(resolve_file(&bundle, "../secret.txt").is_err());
        assert!(resolve_file(&bundle, "/etc/passwd").is_err());
        assert!(resolve_file(&bundle, "..\\secret.txt").is_err());
        assert!(resolve_file(&bundle, "missing.html").is_err());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn csp_allows_only_the_bundle_origin_for_subresources() {
        let csp = content_security_policy();
        let origin = bundle_origin();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("connect-src 'none'"));
        assert!(csp.contains("frame-ancestors tauri://localhost"));
        // The bundle origin is the only http/scheme source in the policy.
        assert!(csp.contains(&format!("script-src 'unsafe-inline' {origin}")));
        assert!(csp.contains(&format!("style-src 'unsafe-inline' {origin}")));
        assert!(!csp.contains("http://*"));
        assert!(!csp.contains("https:"));
        // No source expression beyond inline and the bundle origin. `frame-ancestors` is
        // excluded on purpose: it names the host origins that may embed the app.
        for directive in csp.split(';') {
            let directive = directive.trim();
            if directive.starts_with("frame-ancestors") {
                continue;
            }
            for scheme in ["http://", "https://"] {
                if let Some(rest) = directive.split(scheme).nth(1) {
                    let host = rest.split_whitespace().next().unwrap_or("");
                    assert!(
                        scheme == "http://" && host.starts_with("aio-app.localhost"),
                        "unexpected remote source in: {directive}"
                    );
                }
            }
        }
    }

    #[test]
    fn mime_types_are_conservative() {
        assert_eq!(mime_for(Path::new("a.html")), "text/html; charset=utf-8");
        assert_eq!(mime_for(Path::new("a.woff2")), "font/woff2");
        assert_eq!(mime_for(Path::new("a.exe")), "application/octet-stream");
    }
}
