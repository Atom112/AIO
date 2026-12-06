//! Shared conventions for outbound HTTP (default identity / client
//! bootstrap).
//!
//! **reqwest does not send a `User-Agent` by default** (unlike curl and
//! browsers) — this has already caused a real outage in this project, so
//! it is not a style matter:
//!
//! - 2026-10: local-model market downloads from ModelScope failed across
//!   the board with `403 Forbidden` (`download
//!   DeepCoder-14B-Preview-Q4_K_M.gguf failed (all sources tried): HTTP 403
//!   Forbidden`), while the same machine downloaded fine from modelscope.cn
//!   in a browser. Cause: `/models/<repo>/resolve/<rev>/<file>` 302s to the
//!   object-storage CDN `cdn-lfs-cn-1.modelscope.cn`, whose fronting WAF
//!   (responses carry an `acw_tc` cookie) answers UA-less streaming
//!   requests with a direct 403; ModelScope's own JSON API
//!   (`/api/v1/...`) does not check the UA, so market search and file
//!   listing kept working while every file download died.
//! - Likewise, the GitHub REST API and HuggingFace Hub terms of use require
//!   an identifiable UA (GitHub 403s UA-less requests outright).
//!
//! Hence: **every outbound client talking to third-party sites / object
//! storage / APIs must carry a UA**. New outbound clients must start from
//! [`client_builder`] (already carries the default UA), never bare
//! `reqwest::Client::new()`; a custom identity (e.g. MCP Registry or Skill
//! Market wanting a finer product tag) must still include the version in
//! `.user_agent(...)`.
//!
//! Note the UA survives only **cross-host redirects** — reqwest strips only
//! `Authorization` / `Cookie` / `Proxy-Authorization`, so along the resolve →
//! CDN two-hop chain the UA reaches the hop that actually streams the file
//! (which is exactly why the fix works).

/// Default identity for outbound requests: `AIO-Desktop/<package version>`.
///
/// The version updates automatically with the package, letting upstreams
/// trace anomalous traffic by version; LLM gateways (e.g. OpenCode Go) also
/// use it to recognize a non-generic-SDK client.
pub fn user_agent() -> String {
    format!("AIO-Desktop/{}", env!("CARGO_PKG_VERSION"))
}

/// Bootstrap builder for outbound clients (already carries the default
/// [`user_agent`]).
///
/// Callers append timeouts/proxy/pool options as needed, then `.build()`.
pub fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().user_agent(user_agent())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The UA must carry the product name and version (upstream WAFs only
    /// require "a UA", but troubleshooting needs the version).
    #[test]
    fn user_agent_identifies_product_and_version() {
        let ua = user_agent();
        assert!(ua.starts_with("AIO-Desktop/"), "unexpected UA: {ua}");
        assert!(
            ua.ends_with(env!("CARGO_PKG_VERSION")),
            "UA must carry the crate version: {ua}"
        );
        assert!(!ua.contains(' '), "UA must not contain spaces: {ua}");
    }

    /// Regression guard: a client bootstrapped from `client_builder()` must
    /// actually send the UA.
    ///
    /// Direct regression test for the 2026-10 ModelScope 403 — the downloader
    /// then used a bare `Client::builder()` with no UA header and was
    /// blocked by the object-storage CDN. A minimal local HTTP server
    /// captures request headers; no internet needed.
    #[test]
    fn client_builder_sends_user_agent_header() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("绑定本地端口失败");
        let addr = listener.local_addr().expect("读取本地端口失败");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("接受连接失败");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).expect("读取请求失败");
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            head
        });

        let client = client_builder().build().expect("构建客户端失败");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("构建运行时失败");
        rt.block_on(async {
            let resp = client
                .get(format!("http://{addr}/probe"))
                .send()
                .await
                .expect("请求失败");
            assert_eq!(resp.status(), 200);
            let _ = resp.bytes().await;
        });

        let head = server.join().expect("服务器线程失败").to_lowercase();
        let expected = format!("user-agent: {}", user_agent().to_lowercase());
        assert!(
            head.contains(&expected),
            "请求缺少 {expected}；实际请求头：{head}"
        );
    }
}
