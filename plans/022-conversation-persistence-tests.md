# Plan 022: Characterization tests for conversation persistence and load

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/config.rs src-tauri/src/commands/cloud/outbox.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: LOW
- **Depends on**: plan 020 (recommended: land 020 first so the loader is a pure
  `&Connection` function). If 020 is not landed, Step 1 extracts the seam itself.
- **Category**: tests
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`src-tauri/src/commands/config.rs` (1442 lines) is the only writer and reader of
the user's conversation database, and it has **zero tests**. It handles:

- full saves with topic/message deletion and cloud tombstones,
- incremental message saves (`upsert_topic_messages`),
- attachment cleanup and `contains`-based diffing,
- `load_assistants`, also used after every cloud snapshot resync.

A regression here silently loses or resurrects conversations, deletes
attachment files, or queues wrong tombstones. The 34 frontend tests and all
existing Rust tests never touch it. This plan adds characterization tests
before anyone refactors the file further (plan 020 touches it).

## Current state

- `src-tauri/src/commands/config.rs:100` — `load_assistants(state: State<DbState>)`.
- `:284-379` — `persist_assistant_inner(conn: &Connection, assistant: &Assistant)`:
  deletes topics absent from the payload (queues one `thread` tombstone, deletes
  checkpoints, cleans attachments), then upserts topics/messages.
- `:426-468` — `upsert_message_row(conn, topic_id, msg)`: the only message
  writer; an absent `msg.id` is replaced with a fresh UUID (so re-saving the
  same in-memory `Message` without an id duplicates it).
- `:511-560` — `save_assistant` / `upsert_topic_messages` commands (thin).
- DB fixture pattern to copy: `src-tauri/src/commands/cloud/apply.rs:498-510`:
  ```rust
  let conn = Connection::open_in_memory().expect("open in-memory db");
  crate::core::db::create_base_schema(&conn).expect("base schema");
  crate::core::migrate::run_migrations(&conn, crate::core::db::CHAT_DB_MIGRATIONS)
      .expect("migrations");
  ```
- `Assistant` / `Topic` / `Message` shapes: `core/models/chat.rs:170-380`.
  Build fixtures with `serde_json::from_value::<Assistant>(json!(...))` to avoid
  listing every field; check that `Assistant` has `Deserialize`.
- `cloud::outbox::enqueue_tombstone` / `pending_count` /
  `local_version` are in `commands/cloud/outbox.rs`.

## Scope

**In scope**

- `src-tauri/src/commands/config.rs` (extract a pure loader + add tests)

**Out of scope**

- Fixing any behavior the tests reveal; record it and report instead (this plan
  is characterization only).
- Frontend tests.
- Cloud sync protocol changes.
- Plan 020's query batching (do that first if not already landed).

## Git workflow

- Branch: `advisor/022-persistence-tests`
- Commit: `test(config): characterize conversation persistence and load`
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose      | Command                                                                                  | Expected on success |
| ------------ | ---------------------------------------------------------------------------------------- | ------------------- |
| Format       | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy       | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Config tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config`               | all pass            |

## Steps

### Step 1: Extract a testable loader

Add:

```rust
fn load_assistants_from_conn(conn: &Connection) -> Result<Vec<Assistant>, String> { ... }
```

and make `load_assistants` call it inside the state lock:

```rust
pub async fn load_assistants(state: tauri::State<'_, DbState>) -> Result<Vec<Assistant>, String> {
    let conn = state.0.lock();
    load_assistants_from_conn(&conn)
}
```

If plan 020 already did this, skip. Do not change behavior.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: Add the test module

At the bottom of `config.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn conn() -> Connection { /* apply.rs fixture */ }

    fn assistant_fixture(id: &str) -> Assistant {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "T", "prompt": "",
            "mcpServerIds": [], "skillIds": [],
            "agentMode": "off", "assistantType": "project",
            "topics": [{
                "id": "topic-1", "name": "One",
                "history": [
                    {"id": "m1", "role": "user", "content": "hello"},
                    {"id": "m2", "role": "assistant", "content": "hi",
                     "reasoning": "r", "agentSteps": [{"id": "s1", "kind": "thinking"}]},
                    {"id": "m3", "role": "user", "content": "again"}
                ]
            }]
        })).expect("fixture")
    }
    ...
}
```

Verify the exact required JSON fields by compiling; add defaults rather than
guessing (the models use `#[serde(default)]` widely).

### Step 3: Write the characterization cases

1. `persist_then_load_roundtrips`:
   - `persist_assistant_inner(&conn, &a)`;
   - `load_assistants_from_conn(&conn)`;
   - assert one assistant, one topic, three messages in order; message
     `content`, `reasoning`, `agent_steps`, `display_text` survive.
2. `removing_a_topic_queues_one_tombstone_and_cleans_rows`:
   - persist two topics, then persist the same assistant with topic 1 only;
   - assert `topics` has one row, its messages are gone, and exactly one
     `cloud_outbox` row with `entity_type='thread'`, `op='delete'` for the
     removed topic; checkpoints for that topic are gone.
3. `removing_a_message_deletes_the_row`:
   - persist 3 messages, persist again with message 2 removed;
   - assert the row is gone (message deletion uses `contains` diffing), while
     the other two remain.
4. `message_without_id_is_inserted_and_duplicates_on_resave`:
   - call `upsert_message_row` with a `Message { id: None, .. }` twice;
   - assert two rows (documents the current behavior);
   - then call with an explicit id twice and assert one row (upsert).
     This is characterization: if the first half is considered a bug, report it,
     do not change it here.
5. `attachment_cleanup_on_topic_delete`:
   - insert an attachment + `message_attachments` link, persist without the
     topic, assert the attachment row/file cleanup path ran (see
     `cleanup_attachment_ids`; the file may not exist in the fixture — assert
     the DB row is removed).

Keep each test isolated with its own `conn()`.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config` → all new tests pass.

### Step 4: Full targeted checks

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config` → pass

## Test plan

The five cases above; use `commands/cloud/apply.rs` tests as the structural
pattern (in-memory DB, real migrations, direct function calls, no AppHandle).

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config` passes with ≥5 new tests
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] No production behavior changed (the only production diff is the
      `load_assistants_from_conn` extraction)
- [ ] Only `commands/config.rs` modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `persist_assistant_inner` requires an `AppHandle` for a path you
  cannot fake (it takes `&Connection` today; if that changed, report).
- Stop if the fixture reveals a behavior that contradicts the comments
  (e.g. a tombstone is queued twice) — record it as a finding, do not “fix” it
  in a test-only plan.
- Stop if migrations need a temp-file DB (in-memory should work; if not, report
  the failing migration).

## Maintenance notes

- These are characterization tests: when behavior intentionally changes, update
  the assertion in the same PR and say why.
- Plan 020's grouped loader must keep test 1 green; if it changes topic order,
  update test 1 to the documented order and add a comment.
- Add a test here before any future change to `persist_assistant_inner` or
  `upsert_message_row`; the file is the data-loss surface.
