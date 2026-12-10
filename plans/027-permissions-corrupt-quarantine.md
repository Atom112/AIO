# Plan 027: Quarantine a corrupt permissions.json before approval writes overwrite it

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src-tauri/src/core/permission.rs src-tauri/src/commands/provider_config.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none (same file as plans 012/013 — land those first if in flight)
- **Category**: bug
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

`load_permissions_ungated` is the reader used by the approval-dialog write
paths (`persist_allow_rule`, `remove_auto_rules_for_server`). When
`.aio/permissions.json` fails to PARSE (e.g. a hand-edited syntax error), it
silently returns an empty `PermissionsFile` — no log, unlike the gated reader
40 lines up which warns on the same failure. The writer then pushes its one
derived rule into the empty struct and `save_permissions` atomically overwrites
the whole file. Net effect: one hand-edit mistake + one "always allow" click
destroys the user's entire hand-authored rules file, with no warning and no
backup. The repo already established the fix pattern for exactly this class of
bug: `provider_config.rs` quarantines a corrupt file as `.corrupt.bak` (PROV-7).

## Current state

- `src-tauri/src/core/permission.rs` — permission model: load/save of the
  per-project `.aio/permissions.json` plus rule evaluation. Relevant regions:
  - `load_permissions` (gated, line ~1118): on parse failure logs
    `tracing::warn!("[permissions] 解析 {} 失败，已回退到空配置：{}")` and returns default.
  - `load_permissions_ungated` (line 1321) — the silent twin:
    ```rust
    match std::fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str::<PermissionsFile>(&content).unwrap_or_default(),
        Err(_) => PermissionsFile::default(),
    }
    ```
    Called by `persist_allow_rule` (~1392) and `remove_auto_rules_for_server`
    (~1423) before a full-file `save_permissions` (~1370, atomic write).
  - `save_permissions` serializes + `crate::core::fs_util::atomic_write`, then
    records the trust fingerprint.
- `src-tauri/src/commands/provider_config.rs:187-199` — the quarantine exemplar
  to copy:
  ```rust
  // Parse failure: quarantine as .corrupt.bak instead of deleting —
  // a crash mid-write (pre-atomic-write files) must not turn into
  // "all provider configs gone" (PROV-7).
  let bak = p.with_extension("corrupt.bak");
  match fs::rename(&p, &bak) {
      Ok(()) => tracing::warn!("provider-configs.json 解析失败，已备份为 {}", bak.display()),
      Err(e) => tracing::warn!("provider-configs.json 解析失败，备份失败: {e}"),
  }
  ```
- Tests live in `permission.rs` under `mod tests` (~line 1443). The existing
  fixture pattern (see `remove_auto_rules_for_server_scopes_correctly`,
  ~line 2274): `test_trust_lock()` guard + `test_set_trust_store_dir(temp dir)`
  + a fresh temp project dir + a `mk` rule-closure builder. Copy that shape.
- Comment convention: English-only, reference findings as `SEC-*`-style tags;
  `PROV-7` is the precedent tag here — introduce `PERM-*` for the new comment.

## Commands you will need

| Purpose   | Command                                                                                   | Expected on success |
| --------- | ------------------------------------------------------------------------------------------ | ------------------ |
| Format    | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                        | exit 0             |
| Clippy    | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`   | exit 0             |
| Perm test | `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission`                 | all pass           |

## Scope

**In scope** (the only files you should modify):

- `src-tauri/src/core/permission.rs`

**Out of scope** (do NOT touch):

- `src-tauri/src/commands/provider_config.rs` — exemplar only.
- `save_permissions` trust-store write-back and `gate_unconfirmed_allow_rules`
  semantics — plan 012/013 territory.
- `core/mcp_trust.rs` fingerprint semantics.

## Git workflow

- Branch: `advisor/027-permissions-corrupt-quarantine`
- Commit: `fix(permissions): quarantine corrupt permissions.json before approval writes`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Warn on ungated parse failure

In `load_permissions_ungated`, make the parse failure branch log the same warn
as the gated reader (message: `[permissions] 解析 {path} 失败（ Ungated reader，批准写入前）：{e}` — or plain English; keep one language, English-only
comment policy applies to comments; log strings already use Chinese in this
file, match the gated reader's existing Chinese text but add `ungated` context
so the two sites are distinguishable in logs).

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: Quarantine before overwrite in `save_permissions`

At the top of `save_permissions` (before serialization), when the target file
exists but does not parse as `PermissionsFile`, rename it to
`permissions.corrupt.bak` (use `path.with_extension("corrupt.bak")` exactly like
provider_config) and `tracing::warn!`. If the rename itself fails, log and
continue (the user's write must not be blocked by quarantine failure — same
degradation as PROV-7). Add one comment line naming the invariant:
approval writes must never be the mechanism that erases an unreadable rules
file.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: Regression test

In the existing `mod tests` of `permission.rs`, add one test using the existing
fixture pattern (`test_trust_lock` + `test_set_trust_store_dir` + temp project
dir + `mk` closure):

```rust
/// A corrupt permissions.json must be quarantined as .corrupt.bak, not
/// silently replaced by the next approval-derived write.
#[test]
fn corrupt_permissions_file_is_quarantined_not_erased() {
    let _guard = test_trust_lock().lock();
    let _ = test_set_trust_store_dir(
        std::env::temp_dir().join(format!("aio-perm-trust-store-{}", std::process::id())),
    );
    let dir = std::env::temp_dir().join(format!("aio-perm-corrupt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".aio")).unwrap();
    std::fs::write(dir.join(".aio").join("permissions.json"), "{not json").unwrap();
    let root = dir.to_string_lossy().into_owned();
    // The rule-builder shape used by remove_auto_rules_for_server_scopes_correctly
    let rule = /* mk(...) equivalent, auto: true, action: Allow */;
    persist_allow_rule(&root, rule).expect("write must succeed");
    assert!(dir.join(".aio").join("permissions.corrupt.bak").exists());
    let bak = std::fs::read_to_string(dir.join(".aio").join("permissions.corrupt.bak")).unwrap();
    assert_eq!(bak, "{not json");
}
```

Copy the `mk` closure verbatim from
`remove_auto_rules_for_server_scopes_correctly` rather than inventing a new
rule builder.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission` → all pass, including the new test.

### Step 4: Format + lint

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

## Test plan

- One new test (`corrupt_permissions_file_is_quarantined_not_erased`) covering:
  corrupt file + approval write ⇒ `.corrupt.bak` exists with the original bytes.
- All existing permission tests stay green (they exercise the happy path of
  `persist_allow_rule` / `remove_auto_rules_for_server`).

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission` passes with the new test
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -n "unwrap_or_default()" src-tauri/src/core/permission.rs | grep -v "rules_fingerprint"` returns no `load_permissions_ungated` line (the silent parse path is gone)
- [ ] Only `src-tauri/src/core/permission.rs` modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

- The excerpts above don't match live code (drift).
- `save_permissions` is called from anywhere that passes a path where renaming
  is unsafe (it is only called with project `.aio` paths today — verify with
  `rg "save_permissions\(" src-tauri/src`).
- A test asserts that a corrupt file is replaced without a backup — report
  rather than deleting.

## Maintenance notes

- If plan 012 (trust-gate refactor of the same file) lands first, rebase this
  on it; the quarantine logic is independent of the gating logic.
- Reviewer: confirm the quarantine happens BEFORE `atomic_write`, and that a
  failed rename does not block the save.
