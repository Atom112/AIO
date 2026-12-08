# Plan 016: Route generated-image fetches through the pinned SSRF policy

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/utils/generated_images.rs src-tauri/src/utils/web_tools.rs src-tauri/src/utils/ssrf.rs src-tauri/src/utils/mod.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: none
- **Category**: security
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`utils/generated_images.rs` fetches image URLs that come from **model output**
(`![alt](url)` in assistant markdown, or an `image_url` block) and persists the
bytes under the attachment directory. It re-implements the redirect loop from
`web_tools.rs` but with the weaker `HttpUrlOptions::local_engine()` policy
(localhost explicitly allowed) and **no DNS pinning**. `web_tools` uses
`is_safe_url` + `resolve_validated_addr` + `http_client_no_redirect_pinned` for
the same loop; `utils/ssrf.rs` exists precisely to close the
check-then-connect (DNS rebinding) gap.

Consequence: a prompt-injected model can make the app GET
`http://127.0.0.1:<port>/…` or a hostname resolving to a private/metadata
address, take the `Content-Type` at face value, and persist the response as an
image attachment. Two egress policies coexist, and every future caller copies
the weaker one.

## Current state

- `src-tauri/src/utils/generated_images.rs:225-303` — `fetch_image`:
  - data URIs handled first (`decode_data_uri`);
  - `reqwest::Client::builder()...redirect(Policy::none())`;
  - `for _hop in 0..=5u32` → `url_validation::validate_http_url(&current, &HttpUrlOptions::local_engine())`
    → `client.get(&current).send()` → manual `Location` join.
- `src-tauri/src/utils/web_tools.rs:478-600` — canonical loop: per-hop
  `is_safe_url`, `resolve_validated_addr`, pinned one-shot client.
- `src-tauri/src/utils/ssrf.rs:1-30,156-260` — `ConnectPolicy`
  (`PublicOnly` / `AllowLocalNoMetadata`), `ResolveOutcome`, `resolve_pinned`.
- `src-tauri/src/utils/web_tools.rs:92-104` — `http_client_no_redirect_pinned`.
- `src-tauri/src/commands/llm/streaming.rs:608-620` — caller
  (`process_images` gated); `src-tauri/src/commands/image_gen.rs:143` — second
  caller (`/images/generations` result URL).
- `src-tauri/src/utils/generated_images.rs:1-18` — module doc says “downloaded
  after per-hop SSRF validation”; the claim is false today.

## Design (implement exactly this)

Extract one bounded redirect-following helper and use it from both modules.

New `src-tauri/src/utils/http_fetch.rs`:

```rust
//! Bounded, policy-checked HTTP fetching for URLs that cross a trust boundary.
//! Static URL checks (`url_validation`) plus runtime DNS pinning (`ssrf`) are
//! applied on every redirect hop; the response body is capped by the caller.

pub struct FetchLimits { pub max_bytes: usize, pub timeout: std::time::Duration }
pub enum FetchPolicy { ModelControlled, UserConfigured } // maps to ssrf::ConnectPolicy

/// GET `url`, following at most 5 redirects. Returns (content_type, bytes).
pub async fn fetch_bytes(url: &str, policy: FetchPolicy, limits: FetchLimits)
    -> Result<(String, Vec<u8>), String>;
```

Implementation rules:

- per hop: `validate_http_url` with `HttpUrlOptions { allow_http: true, allow_localhost: false }`
  for `ModelControlled` and `HttpUrlOptions::local_engine()` for `UserConfigured`;
  then `ssrf::resolve_pinned(&parsed, policy)`:
  - `ResolveOutcome::Rejected(msg)` → `Err(msg)`;
  - `Pinned { host, addr }` → pinned one-shot client with `redirect(none)`;
  - `LiteralOk` / `DnsUnavailable` → plain `redirect(none)` client;
- `Location` resolution identical to the current `resolve_redirect` (move it
  here; delete both copies from `web_tools.rs` and `generated_images.rs`);
- non-success status → `Err(format!("HTTP {}", status))`;
- read the body **incrementally** and stop at `max_bytes` (use
  `resp.bytes()` only after checking `Content-Length` when present; otherwise
  `reqwest::Response::chunk` and abort past the cap) — do not allocate more than
  the cap;
- default `content_type` = `application/octet-stream` (caller decides safety).

Then:

- `generated_images::fetch_image` calls
  `http_fetch::fetch_bytes(url, FetchPolicy::ModelControlled, FetchLimits { max_bytes: MAX_IMAGE_BYTES, timeout: 30s })`
  and keeps the existing `is_safe_raster_mime` check on the returned type
  before persisting.
- `web_tools::execute_web_fetch` keeps its byte cap and error wording; switch it
  to the shared helper with `ModelControlled` (same `PublicOnly` semantics).
  Keep `web_search` untouched.
- Declare `pub mod http_fetch;` in `utils/mod.rs`.

**Product decision encoded:** local image URLs are not a supported feature; a
model-written `http://127.0.0.1` image is refused. If a user reports local
image endpoints, add an explicit provider/model setting later — do not relax
this silently.

## Commands you will need

| Purpose     | Command                                                                                  | Expected on success |
| ----------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format      | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml`                                 | exit 0              |
| Clippy      | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Image tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::generated_images`        | all pass            |
| Web tests   | `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::web_tools`               | all pass            |

## Scope

**In scope**

- `src-tauri/src/utils/http_fetch.rs` (create)
- `src-tauri/src/utils/mod.rs`
- `src-tauri/src/utils/generated_images.rs`
- `src-tauri/src/utils/web_tools.rs`

**Out of scope**

- `web_search` fetch logic.
- Provider/API URL validation (`url_validation` itself).
- Attachment upload/download (plan 015) and browser tooling.
- Any UI setting.

## Git workflow

- Branch: `advisor/016-image-fetch-ssrf`
- Commits: `refactor(net): extract policy-checked fetch helper`, then
  `fix(security): pin generated-image egress to public addresses`.
- Do not push or open a PR unless instructed.

## Steps

### Step 1: Create the shared helper

Implement `http_fetch.rs` as specified. Add focused unit tests that do not
need the network:

```rust
#[tokio::test]
async fn model_controlled_rejects_loopback_before_connecting() {
    let err = fetch_bytes("http://127.0.0.1:9/x.png", FetchPolicy::ModelControlled,
        FetchLimits { max_bytes: 1024, timeout: Duration::from_secs(1) })
        .await
        .unwrap_err();
    assert!(err.to_lowercase().contains("loopback") || err.contains("内网") || err.contains("私"));
}
```

Also assert `http://169.254.169.254/latest/meta-data` is rejected under
`UserConfigured` (metadata is never legitimate).

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::http_fetch` → pass.

### Step 2: Switch `generated_images`

Replace the manual client/loop with one `fetch_bytes` call. Keep:

- data-URI branch;
- `is_safe_raster_mime` check;
- `MAX_IMAGE_BYTES` cap (pass it as `max_bytes`).

Delete `resolve_redirect` and the now-unused reqwest imports.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::generated_images` → existing tests pass (data-URI tests unaffected).

### Step 3: Switch `web_tools`

Replace `execute_web_fetch`'s loop with the helper; preserve its `ToolResult`
error strings where they are user-visible (`请求超时`, `无法连接`, etc.) by
mapping the helper's error, or keep the timeout/connect classification inside
`web_tools` if the helper cannot express it. Delete `resolve_redirect` from
`web_tools` and the now-unused pinned-client helper if it moved.

**Verify**:

- `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::web_tools` → pass
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

### Step 4: Grep for leftovers

```bash
grep -rn "resolve_redirect\|HttpUrlOptions::local_engine" src-tauri/src/utils
```

Expected: `local_engine` only in allowed user-configured callers (MCP/provider
validation), no `resolve_redirect` copies left in the two modules.

## Test plan

- New `utils::http_fetch` tests: loopback rejection (ModelControlled), metadata
  rejection (UserConfigured), invalid scheme rejection, redirect Location
  resolution (pure function).
- Existing generated-image data-URI tests remain.
- No live-network test.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::http_fetch utils::generated_images utils::web_tools` (three filters) all pass
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -rn "resolve_redirect" src-tauri/src/utils` returns no matches
- [ ] `grep -n "local_engine" src-tauri/src/utils/generated_images.rs` returns no matches
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `web_tools`' visible error wording is asserted by an existing test and
  the shared helper cannot preserve it — report which messages are load-bearing.
- Stop if reqwest 0.13's streaming API cannot enforce the byte cap without
  buffering (then cap via `Content-Length` + `take`, and document the residual
  case).
- Stop if any caller of `save_generated_images` intentionally passes localhost
  URLs (search git history/comments; do not assume).

## Maintenance notes

- Every new outbound fetcher must take a `FetchPolicy`; adding a raw
  `reqwest::Client` in a tool module is a review red flag.
- `ModelControlled` means “public unicast only”; local engines that need
  localhost must go through a user-configured endpoint, not a model-written URL.
- Redirect hops are capped at 5; changing the cap changes the documented
  behavior in `web_tools`.
