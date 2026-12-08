# Plan 017: Fix micro-app storage accounting and make reinstall atomic

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/apps/store.rs src-tauri/src/commands/apps/mod.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P1
- **Effort**: S–M
- **Risk**: LOW
- **Depends on**: none
- **Category**: correctness
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

Two independent micro-app data-integrity bugs:

1. **Quota accounting mixes characters and bytes.** `kv_set` reads the previous
   value with SQLite `LENGTH(value)` (characters for TEXT) but adds
   `value.len()` (bytes). Overwriting the same key with CJK text inflates
   `bytes_used` by `2 × (bytes − chars)` per save. A normal autosaving app
   eventually earns a false “app storage is full” and the write is rejected —
   the user loses the latest state. Deletes undercount, so real data can exceed
   the 500 MB ceiling.
2. **Reinstall deletes the working bundle before validation can fail.**
   `install_from_dir` removes the existing `<id>/<version>/` directory, then
   `copy_bundle` enforces the size cap and can fail mid-copy on I/O. A failed
   update leaves a partial bundle while the DB row still points at that version
   — the app is unlaunchable until a fully successful reinstall.

## Current state

- `src-tauri/src/commands/apps/store.rs:155-201` — `kv_set`:
  ```rust
  let previous: i64 = tx.query_row(
      "SELECT LENGTH(value) FROM app_kv WHERE app_id = ?1 AND key = ?2", ...)
      .unwrap_or(0);
  let used: i64 = tx.query_row(
      "SELECT bytes_used FROM app_meta WHERE app_id = ?1", ...).unwrap_or(0);
  let next_used = used - previous + value.len() as i64;
  ```
- `:209-227` — `kv_delete` recomputes `bytes_used` with `SUM(LENGTH(value))`.
- `:411-432` — `bytes_used` sums file sizes + stored `app_meta.bytes_used`.
- `:53-64` — `AppsStore::init` opens `apps.db` and creates `app_meta` /
  `app_kv` / etc. via `execute_batch`.
- `:675-712` — existing test fixture `temp_store()` / `kv_is_namespaced_per_app`.
- `src-tauri/src/commands/apps/mod.rs:364-420` — `install_from_dir`: manifest
  parse → `dest = state.bundle_dir(&manifest.id, &manifest.version)?` →
  `if dest.exists() { remove_dir_all(&dest) }` → `create_dir_all` →
  `copy_bundle(source, &dest, &manifest)?` → DB insert/grants → delete other
  version dirs.
- `src-tauri/src/commands/apps/mod.rs:1040-1080` — `copy_bundle` enforces the
  total size **while writing** and returns `Err` mid-loop on I/O.

## Scope

**In scope**

- `src-tauri/src/commands/apps/store.rs`
- `src-tauri/src/commands/apps/mod.rs`

**Out of scope**

- Bundle validation rules (extensions, symlinks, manifest schema).
- App registry/signature flow.
- Frontend storage UI.
- Quota values (`MAX_APP_BYTES`, `MAX_KV_VALUE_BYTES`).

## Git workflow

- Branch: `advisor/017-microapp-storage-integrity`
- Commits: `fix(apps): count KV quota in bytes`, then
  `fix(apps): stage reinstall before replacing the working bundle`.
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose    | Command                                                                                  | Expected on success |
| ---------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format     | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy     | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Apps tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps`                 | all pass            |

## Steps

### Step 1: Byte-accurate KV accounting

- `kv_set` previous: `SELECT LENGTH(CAST(value AS BLOB)) ...`.
- `kv_delete` recompute:
  `SUM(LENGTH(CAST(value AS BLOB)))`.
- Add a startup self-heal in `AppsStore::init` after the schema
  `execute_batch`:
  ```sql
  UPDATE app_meta
     SET bytes_used = (
       SELECT COALESCE(SUM(LENGTH(CAST(value AS BLOB))), 0)
         FROM app_kv
        WHERE app_kv.app_id = app_meta.app_id
     );
  ```
  Rationale comment: older builds stored character counts; the sweep runs once
  per launch and is O(keys).
- Do not change `bytes_used()`’s file+KV sum.

**Verify**: add a test in `store.rs`:

```rust
#[test]
fn kv_quota_counts_utf8_bytes_not_characters() {
    let (store, dir) = temp_store();
    // "汉字" = 6 bytes, 2 chars
    store.kv_set("io.a.one", "k", "汉字").unwrap();
    let used = store.bytes_used("io.a.one");
    assert_eq!(used, 6);
    // Overwrite with a different 6-byte value: usage must not grow.
    store.kv_set("io.a.one", "k", "日本語").unwrap(); // 9 bytes
    assert_eq!(store.bytes_used("io.a.one"), 9);
    store.kv_set("io.a.one", "k", "abc").unwrap();
    assert_eq!(store.bytes_used("io.a.one"), 3);
    store.kv_delete("io.a.one", "k").unwrap();
    assert_eq!(store.bytes_used("io.a.one"), 0);
    let _ = std::fs::remove_dir_all(dir);
}
```

Adjust the exact expected numbers to the strings you use; the invariant is
`bytes_used == UTF-8 byte length of the stored value`.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps::store` → pass.

### Step 2: Stage reinstall, then swap

Rewrite the copy phase of `install_from_dir`:

```rust
let dest = state.bundle_dir(&manifest.id, &manifest.version)?;
let staging = dest.with_file_name(format!(
    ".staging-{}-{}", manifest.version, uuid::Uuid::new_v4().simple()
));
let copy_result = (|| {
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    copy_bundle(source, &staging, &manifest)
})();
let digest = match copy_result {
    Ok(digest) => digest,
    Err(error) => {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
};
if dest.exists() {
    std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
}
std::fs::rename(&staging, &dest).map_err(|e| {
    let _ = std::fs::remove_dir_all(&staging);
    e.to_string()
})?;
```

- `copy_bundle` keeps writing into `staging` and enforcing size/count.
- Only after the rename do the DB insert/grants run (existing code follows).
- On any DB error after the swap, the previous version is already gone; that is
  the current behavior too — do not attempt rollback beyond staging cleanup.
- Ensure the staging directory lives under the same app bundle root (rename must
  not cross filesystems).

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 3: Test the staging behavior

Add a test (in `apps/mod.rs` tests if a fixture exists; otherwise a focused
unit test for `copy_bundle` + swap helper) that:

- creates a source bundle whose files exceed `MAX_BUNDLE_BYTES` (sparse/looped
  small files) → `copy_bundle` returns `Err`;
- asserts the previously installed `<id>/<version>/` directory is **unchanged**
  and no `.staging-*` directory remains.

If `install_from_dir` needs `tauri::State`, extract the copy+swap into
`fn stage_and_swap(source, dest, manifest) -> Result<String, String>` and test
that directly.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps` → pass.

### Step 4: Full checks

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps` → pass

## Test plan

- `kv_quota_counts_utf8_bytes_not_characters` (new).
- Staging-preserves-old-bundle test (new).
- Existing app store/bundle tests stay green.

## Done criteria

- [ ] New quota test passes and fails on HEAD
- [ ] New staging test passes
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps` passes
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if the `apps.db` schema has a versioned migration system that forbids a
  startup `UPDATE` (then add a proper migration instead — report which file).
- Stop if `bundle_dir` can be on a different volume than the staging directory
  (rename would fail; use `fs_util` or same-parent staging).
- Stop if reinstall is expected to preserve per-version directories
  (`<id>/<version>/` implies one active version; confirm before deleting).

## Maintenance notes

- Quota values are bytes everywhere; any new writer to `app_meta.bytes_used`
  must use `CAST(... AS BLOB)`.
- Install now has two phases (stage → swap); registry install (M1) must reuse
  the same helper rather than re-implementing the copy.
- A future rollback feature can keep the old bundle as `<version>.previous`
  before the swap.
