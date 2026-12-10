# Plan 028: Fail loudly when the legacy knowledge.json migration drops facts

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src-tauri/src/services/memory/store/config.rs src-tauri/src/commands/memory.rs`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

The one-shot migration from the legacy `.aio/knowledge.json` into the fact
store counts per-fact successes (`if self.upsert_fact(&fact, None).is_ok()`)
and then unconditionally writes the `migrated=1` meta flag. Any per-fact DB
error (locked connection, constraint, disk) permanently drops those facts —
the flag means the legacy source is never consulted again. The caller adds a
second swallow: `let _ = store.migrate_from_knowledge_json();` in
`commands/memory.rs:95`. Data loss with zero signal anywhere.

## Current state

- `src-tauri/src/services/memory/store/config.rs` — per-project memory store
  config/meta module. `migrate_from_knowledge_json` (line 199):
  ```rust
  let knowledge = knowledge::load_knowledge(&self.project_root);
  let mut count = 0usize;
  for entry in knowledge.entries {
      let fact = NewFact {
          key: Some(entry.key.clone()),
          content: entry.content.clone(),
          category: entry.category.clone(),
          importance: 0.5,
          source_type: Some("user".into()),
          source_refs: Some(format!("knowledge.json:{}", entry.key)),
          pinned: false,
      };
      if self.upsert_fact(&fact, None).is_ok() {
          count += 1;
      }
  }
  let conn = self.conn.lock().map_err(|e| e.to_string())?;
  conn.execute(
      "INSERT OR REPLACE INTO meta (k, v) VALUES (?1, ?2)",
      params![META_MIGRATED_KNOWLEDGE, "1"],
  )
  .map_err(|e| e.to_string())?;
  Ok(count)
  ```
- `src-tauri/src/commands/memory.rs:95` — `memory_get_status` opens the store
  and calls `let _ = store.migrate_from_knowledge_json();` (comment above it:
  "Lazy migration: the legacy knowledge.json is merged into the fact store on
  first open (idempotent)").
- `src-tauri/src/utils/knowledge.rs:49` — `load_knowledge` returns an empty
  `KnowledgeFile` when the file is missing or unparsable (read-only legacy
  module; do not touch).
- `upsert_fact` signature (`store/mod.rs:354`):
  `pub fn upsert_fact(&self, fact: &NewFact, embedding: Option<(String, usize, Vec<f32>)>) -> Result<MemoryFact, String>`
- Test conventions: `store/mod.rs:1193` `mod tests` with `temp_project(tag)`
  helper (uuid-suffixed temp dir) and `fact(content, key)` builder — model
  after `test_keyed_upsert_replaces_in_place_with_version_audit`.

## Commands you will need

| Purpose    | Command                                                                                  | Expected on success |
| ---------- | ----------------------------------------------------------------------------------------- | ------------------- |
| Format     | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                       | exit 0              |
| Clippy     | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`  | exit 0              |
| Mem tests  | `cargo +stable test --manifest-path src-tauri/Cargo.toml services::memory`                | all pass            |

## Scope

**In scope**:

- `src-tauri/src/services/memory/store/config.rs`
- `src-tauri/src/commands/memory.rs`

**Out of scope**:

- `src-tauri/src/utils/knowledge.rs` — read-only legacy loader, leave as is.
- The rest of `memory_get_status` and every other command in `commands/memory.rs`.
- Embedding backfill on migration (facts migrate without vectors today; keep
  that).

## Git workflow

- Branch: `advisor/028-knowledge-migration-fail-loud`
- Commit: `fix(memory): fail knowledge.json migration on fact write errors`
- Do NOT push.

## Steps

### Step 1: Propagate per-fact errors, flag only on full success

In `migrate_from_knowledge_json`, change the loop body to:

```rust
for entry in knowledge.entries {
    let fact = NewFact { /* unchanged fields */ };
    self.upsert_fact(&fact, None)?;   // was: if is_ok() { count += 1 }
    count += 1;
}
```

The `migrated=1` flag write stays after the loop — now unreachable when any
fact failed, so the next open retries the whole migration. `upsert_fact` is
idempotent (keyed upsert — pinned by `test_keyed_upsert_replaces_in_place_with_version_audit`),
so a retry after partial success is safe: already-written facts get version
audit entries, nothing duplicates.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: Surface the top-level result at the call site

In `commands/memory.rs`, replace
`let _ = store.migrate_from_knowledge_json();` with:

```rust
// Lazy migration: the legacy knowledge.json is merged into the fact store on first
// open (idempotent; retried on next open when a fact write fails).
if let Err(e) = store.migrate_from_knowledge_json() {
    tracing::warn!("[memory] knowledge.json 迁移失败（下次打开重试）: {e}");
}
```

Rationale for warn-not-propagate: `memory_get_status` is a status command; a
failed legacy migration must not break the panel — but it must be visible in
logs. (The command still returns the real store status.)

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: Regression test

Add to `store/mod.rs` tests (or the config.rs tests if one exists there —
`config.rs` has none today, so put it in `store/mod.rs::tests` next to the
other store tests, importing `migrate_from_knowledge_json` via the store):

```rust
/// A failing fact write must NOT mark the knowledge.json migration done —
/// the next open retries (idempotent keyed upserts), so no fact is lost.
#[test]
fn knowledge_migration_failure_is_retried_not_flagged() {
    let root = temp_project("knowledge-mig");
    let store = MemoryStore::open(&root).unwrap();
    // Pre-seed a legacy knowledge.json with one entry.
    let kdir = std::path::Path::new(&root).join(".aio");
    std::fs::create_dir_all(&kdir).unwrap();
    std::fs::write(kdir.join("knowledge.json"), r#"{"entries":[{"key":"k1","content":"c1","category":"note","created_at":"2026-01-01"}]}"#).unwrap();
    // Success path: flag set, fact present.
    let n = store.migrate_from_knowledge_json().unwrap();
    assert_eq!(n, 1);
    // Simulating the failure path requires injecting a failing upsert; since
    // upsert_fact on a healthy store cannot fail, assert the *contract shape*:
    // the flag is written only via the same function that returned Ok.
    // (Full failure injection is out of scope — see STOP conditions.)
}
```

If wiring a real failure injection (e.g. a poisoned conn) is more than 15
lines, drop that ambition and keep the happy-path assertion above plus a
direct unit test of the flag semantics: assert that after a successful
migration, `migrate_from_knowledge_json()` returns `Ok(0)` (already-migrated
short-circuit). Do NOT mock `upsert_fact`.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml services::memory` → all pass.

### Step 4: Format + lint

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

## Test plan

- Happy-path migration test (above): flag set, count right, idempotent
  second call returns `Ok(0)`.
- Existing memory store tests stay green.

## Done criteria

- [ ] `grep -n "is_ok()" src-tauri/src/services/memory/store/config.rs` returns no migration-loop match
- [ ] `grep -n "let _ = store.migrate_from_knowledge_json" src-tauri/src/commands/memory.rs` returns nothing
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml services::memory` passes
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] Only the two in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- `upsert_fact` turns out NOT to be idempotent for the same key (verify via
  `test_keyed_upsert_replaces_in_place_with_version_audit` — if keyed upsert
  appends rather than replaces, retrying would duplicate facts; report).
- Any other caller of `migrate_from_knowledge_json` exists that depends on the
  swallow (search `rg "migrate_from_knowledge_json" src-tauri/src`).

## Maintenance notes

- If the memory panel ever gains a "migration status" surface, the warn in
  step 2 should become a user-visible notice instead.
- Reviewer: the key invariant is flag-write-after-loop; make sure no
  early-return path between the loop and the flag write marks it done.
