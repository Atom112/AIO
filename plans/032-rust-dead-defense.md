# Plan 032: Rust cleanup batch — infallible serde fallbacks, dead fallbacks, dead discard

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src-tauri/src/core/permission.rs src-tauri/src/core/mcp_trust.rs src-tauri/src/core/config.rs src-tauri/src/commands/local_model_market.rs src-tauri/src/plugins/harness/acp.rs src-tauri/src/commands/memory.rs`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none (permission.rs overlaps plan 027; land 027 first, or
  confirm this plan's permission.rs hunk is only the `rules_fingerprint` line)
- **Category**: tech-debt
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

Three classes of dead defense in the backend, each violating the repo's own
rule ("no defensive code for states that cannot occur"):

1. `serde_json::to_string(...)` over derived Serialize types containing only
   String/bool/i32/Vec/BTreeMap fields CANNOT fail, yet three sites defend
   with `.unwrap_or_default()` — and the "impossible" fallback is the WRONG
   constant: two different broken configs would hash the empty string to the
   same trust fingerprint (collision direction), and `config.rs:439` would
   write an empty file over config.json.
2. Provably unreachable `unwrap_or_default()` after the guard above already
   returned.
3. A lint-suppression statement (`let _ = (done, failed);`) instead of the
   obvious expression.

## Current state

- **A. Infallible serde, wrong fallback** (verified: all serialized types are
  plain derived structs, no maps with non-string keys, no custom Serialize):
  - `src-tauri/src/core/permission.rs:1158` — `rules_fingerprint`:
    ```rust
    let canonical = serde_json::to_string(rules).unwrap_or_default();
    ```
    `rules: &[PermissionRule]` — fields are String/bool/i32/Option/Vec only.
  - `src-tauri/src/core/mcp_trust.rs:52` — `config_fingerprint`:
    `serde_json::to_string(&cfg.transport).unwrap_or_default()` over
    `McpTransport` (String/Vec/BTreeMap).
  - `src-tauri/src/core/config.rs:439` — legacy-migration write-back:
    ```rust
    crate::core::fs_util::atomic_write(
        path,
        serde_json::to_string_pretty(&disk).unwrap_or_default().as_bytes(),
    )
    ```
    where the error branch above already logs. Note: the MAIN save path
    (`save_app_config`, `config.rs:317`) already propagates with `map_err` —
    only the migration write-back site has the fallback.
- **B. Dead fallbacks after early-return guards**:
  - `src-tauri/src/commands/local_model_market.rs:414-419` — in
    `local_model_market_list`, the `"modelscope"` and `"huggingface"` arms:
    ```rust
    "modelscope" => { let m = ms_models.clone().unwrap_or_default(); (m, None, ms_models) }
    "huggingface" => { let h = hf_models.clone().unwrap_or_default(); (h, hf_models, None) }
    ```
    Dead because: for `"modelscope"`, `want_ms = true`, and the earlier guard
    `if failed_sources.len() == queried { return Err(...) }` fires when
    `ms.is_none()` (single queried source failed) — so at match time
    `ms_models` is always `Some`. Symmetric for `"huggingface"`. The `_` (auto)
    arm genuinely needs its defaults (partial failure allowed) and stays.
  - `src-tauri/src/plugins/harness/acp.rs:451` — `load_session`:
    ```rust
    *self.replay_buffer.lock() = Some(Vec::new());
    let result = self.session_lifecycle(...).await;
    let replay = self.replay_buffer.lock().take();
    match result { Ok(resp) => Ok((resp, replay.unwrap_or_default())), Err(e) => Err(e) }
    ```
    Dead because the buffer was just installed with `Some(...)`. (Caveat:
    another code path clearing the buffer concurrently would make it
    reachable — see STOP conditions.)
- **C. Dead discard**:
  - `src-tauri/src/commands/memory.rs:656-658` — in `memory_reindex`:
    ```rust
    let (done, failed) = reindex_result?;
    let _ = (done, failed);
    ```
    The values are already serialized into the event payload emitted above.
    Replace with `reindex_result?;`.

## Commands you will need

| Purpose    | Command                                                                                   | Expected on success |
| ---------- | ------------------------------------------------------------------------------------------ | ------------------- |
| Format     | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                        | exit 0              |
| Clippy     | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`   | exit 0              |
| Rust tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml`                                  | all pass            |

## Scope

**In scope**:

- `src-tauri/src/core/permission.rs` (the one fingerprint line)
- `src-tauri/src/core/mcp_trust.rs` (the one fingerprint line)
- `src-tauri/src/core/config.rs` (the migration write-back)
- `src-tauri/src/commands/local_model_market.rs` (the two match arms)
- `src-tauri/src/plugins/harness/acp.rs` (the replay take)
- `src-tauri/src/commands/memory.rs` (the discard)

**Out of scope**:

- `load_app_config(...).unwrap_or_default()` sites — plan 033.
- `utils/diff.rs` clone-triple — cosmetic, fold into any future diff.rs
  change; not worth a solo hunk here.
- The `_ => {}` arms anywhere — all vetted as wire-format forward-compat.

## Git workflow

- Branch: `advisor/032-rust-dead-defense`
- Commit: `refactor(core): replace infallible-serde fallbacks and dead Options with expect/direct flow`
- Do NOT push.

## Steps

### Step 1: Fingerprints — expect with invariant comment

In both fingerprint functions replace `.unwrap_or_default()` with
`.expect("serde cannot fail: plain derived Serialize")` — one short comment
line at each site noting the invariant (fields are String/bool/i32/Vec; if a
map with non-string keys is ever introduced, this becomes a real error path).

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: config.rs migration write-back — propagate

Replace the `unwrap_or_default().as_bytes()` with a match that logs the
serialization error and skips the write (the surrounding code is already
best-effort with `tracing::error!` on write failure — mirror that):

```rust
match serde_json::to_string_pretty(&disk) {
    Ok(json) => { if let Err(e) = crate::core::fs_util::atomic_write(path, json.as_bytes()) { tracing::error!("迁移写回 config.json 失败: {e}"); } }
    Err(e) => tracing::error!("序列化迁移 config.json 失败: {e}"),
}
```

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: market — restructure the single-source arms

For the `"modelscope"` arm: `let m = ms_models.unwrap_or_default();` is still
an Option dance; prefer consuming directly. Restructure to:

```rust
"modelscope" => {
    let m = ms_models.unwrap_or_default(); // None already rejected above (failed==queried)
    (m, None, None)
}
```

Wait — the original also returns `ms_models` (Some) in the third slot; after
unwrapping, pass `Some(m.clone())`? Re-read the response struct
(`MarketListResponse { models, hf_models, ms_models, .. }`): the single-source
arms return the source list both as `models` and as its own field. Preserve
the response shape EXACTLY — the frontend renders both fields. Safest
restructure that keeps behavior identical:

```rust
"modelscope" => match ms_models {
    Some(m) => (m.clone(), None, Some(m)),
    None => unreachable!("single selected source failed: guard returned Err above"),
},
```

…but `unreachable!()` is a panic path in a command; the repo prefers no
panics in user-facing paths. Use instead: keep `unwrap_or_default()` but add
the one-line WHY comment ("the failed_sources==queried guard above already
rejected the None case; default only satisfies the type checker"). That is
the honest minimal change — the finding's cost was the unexplained Option,
and the comment kills the investigation. Do the same for `"huggingface"`.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::local_model_market` (or the module's tests) → all pass.

### Step 4: acp.rs — consume the take

`Ok(resp) => Ok((resp, replay.unwrap_or_default()))` — the buffer was
installed as `Some(Vec::new())` at the top and only this function's `take()`
removes it. Verify no other writer resets it to `None` (see STOP). Then:

```rust
let replay = self.replay_buffer.lock().take().unwrap_or_default();
// The buffer was installed above; take() is the only remover, so this is
// infallible — default only satisfies the type checker.
```

Alternatively hoist the `take()` into the match arms. Keep the comment
either way.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 5: memory.rs — delete the discard

Replace the two lines with `reindex_result?;`.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 6: Format, clippy, tests

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml` → all pass

## Test plan

- No new tests: pure dead-code/invariant-comment changes; the existing suite
  covers the market guard (`local_model_market` tests) and acp session load
  (live-tool tests are `#[ignore]`d opt-in — fine).
- The fingerprint functions have no direct tests; behavior is byte-identical
  on the success path.

## Done criteria

- [ ] `rg -n "to_string\(rules\).unwrap_or_default" src-tauri/src` returns nothing
- [ ] `rg -n "let _ = \(done, failed\)" src-tauri/src` returns nothing
- [ ] Both fingerprint sites use expect with a comment naming the invariant
- [ ] All three Step-6 commands exit 0
- [ ] Only the six in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- For acp.rs: if `rg -n "replay_buffer" src-tauri/src/plugins/harness` shows
  ANY other writer setting it to `None` concurrently (a cancellation path
  clearing the buffer while `session/load` is in flight would make the
  fallback reachable), keep `unwrap_or_default()` and add the comment only.
- For permission.rs: if plan 027 is in flight on the same branch, merge
  cleanly or wait — do not force-push over it.
- For local_model_market: if the frontend sends `"modelscope"` with
  `want_ms=false` possible (it cannot — `want_ms = source != "huggingface"`
  — but verify the enum of sources once more), STOP.

## Maintenance notes

- The two `expect`s document a load-bearing invariant: if anyone adds a
  map-with-non-string-keys field to `PermissionRule`/`McpTransport`, the
  comment tells them this becomes a real error path.
- Reviewer: confirm no behavioral change anywhere except the (impossible)
  error arms.
