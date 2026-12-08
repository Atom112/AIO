# Plan 020: Collapse the `load_assistants` N+1 into three queries

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/config.rs src-tauri/src/commands/attachment.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED
- **Depends on**: none (plan 022 depends on this)
- **Category**: perf
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`load_assistants` runs at startup and after every cloud snapshot resync. It
issues **one topics query per assistant** and **one messages query per topic**,
plus one attachment batch per topic: `1 + A + 2T` statements on the single
`DbState` mutex. With 500 topics that is 1000+ round-trips before first paint,
blocking every other DB command.

It also parses every historical `agent_steps_json` blob during that load. Those
payloads are explicitly described as multi-MB (`config.rs:530-532`), so a heavy
agent user pays tens-to-hundreds of MB of JSON parse and persistent heap on
every boot and resync.

This plan fixes the query fan-out (the dominant, low-risk cost) and keeps the
agent-steps payload behavior **unchanged**. Lazy-loading agent steps is
deferred: it interacts with crash-leftover sanitization
(`sanitizeLoadedAssistants` closes running steps at startup) and the existing
cloud payload hydration path (`hydrateMessagePayload`). See "Maintenance notes".

## Current state

`src-tauri/src/commands/config.rs:100-280` (abridged):

```rust
pub async fn load_assistants(state: tauri::State<'_, DbState>) -> Result<Vec<Assistant>, String> {
    let conn = state.0.lock();
    // 1. all assistants
    let mut stmt = conn.prepare("SELECT ... FROM assistants ORDER BY id")?;
    let assistant_iter = stmt.query_map([], |row| { ... })?;
    for asst in assistant_iter {
        // 2. topics for THIS assistant
        let mut t_stmt = conn.prepare("SELECT ... FROM topics WHERE assistant_id = ?")?;
        for topic in t_stmt.query_map([&asst.id], ...)? {
            // 3. messages for THIS topic (includes agent_steps_json at index 12)
            let mut m_stmt = conn.prepare("SELECT ... FROM messages WHERE topic_id = ? ORDER BY timestamp ASC")?;
            ...
            // 4. attachments for THIS topic's messages
            let attachments_map = load_message_attachments_batch(&conn, &msg_ids)?;
        }
    }
}
```

- `src-tauri/src/commands/attachment.rs:211-260` —
  `load_message_attachments_batch` builds `IN (?, ?, ...)` with one placeholder
  per id; SQLite's default variable limit is 999, so it must chunk if called
  with all message ids.
- `src-tauri/src/core/models/chat.rs:359+` — `Assistant` / `Topic` shape.
- Existing tests using the same DB fixture pattern:
  `src-tauri/src/commands/cloud/apply.rs:498-510`.

## Scope

**In scope**

- `src-tauri/src/commands/config.rs`
- `src-tauri/src/commands/attachment.rs` (chunking only)

**Out of scope**

- Lazy `agent_steps` hydration / `Message` schema changes.
- The cloud resync trigger (`store/cloud.ts`).
- Any pagination of topic history.
- Changing serialized field names.

## Git workflow

- Branch: `advisor/020-boot-load-queries`
- Commit: `perf(config): load assistants/topics/messages in three queries`
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose      | Command                                                                                  | Expected on success |
| ------------ | ---------------------------------------------------------------------------------------- | ------------------- |
| Format       | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy       | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Config tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config`               | all pass            |

## Steps

### Step 1: Batch the topics query

After loading assistants into a `HashMap<String, Assistant>` (or keep the
`Vec` plus an id→index map), run one query:

```sql
SELECT id, name, summary, renamed, branched_from_message_id, parent_topic_id,
       context_trim_count, visibility, owner_user_id, assistant_id
  FROM topics
 ORDER BY assistant_id, id
```

Build `HashMap<String /*assistant_id*/, Vec<Topic>>` in one pass. Skip topic
rows whose `assistant_id` is absent from the map (orphans stay ignored, same as
today). Preserve the existing row→`Topic` field mapping exactly.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: Batch the messages query, group by topic

```sql
SELECT id, role, content, model_id, display_files, display_text, reasoning,
       tool_call_id, name, tool_calls_json, input_tokens, output_tokens,
       agent_steps_json, interim_content, agent_start_time, parent_message_id,
       branch_index, images_json, cached_input_tokens, context_tokens, ttft_ms,
       topic_id
  FROM messages
 ORDER BY topic_id, timestamp ASC
```

Build `HashMap<String /*topic_id*/, Vec<Message>>` with the **same** parsing
code currently inside the per-topic closure (move it into a helper
`fn message_from_row(row: &rusqlite::Row) -> rusqlite::Result<Message>` so the
column mapping is written once). Set `topic.history = map.remove(&topic.id).unwrap_or_default()`.

Ordering contract: topics within an assistant currently come from
`SELECT ... WHERE assistant_id = ?` (no ORDER BY) and messages are ordered by
timestamp. The new topics query orders by `assistant_id, id`; if the current
order matters to the UI, preserve it by adding the same implicit rowid order
(`ORDER BY assistant_id, rowid`) — verify by reading the existing query: it has
no ORDER BY, so `rowid` is the natural order. Use `ORDER BY assistant_id, rowid`.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: Batch attachments across all messages

Collect every message id from all grouped messages, then call
`load_message_attachments_batch(&conn, &all_ids)` **once**. First change the
helper to chunk internally:

```rust
pub fn load_message_attachments_batch(conn: &Connection, msg_ids: &[String])
    -> Result<HashMap<String, Vec<FileMeta>>, String>
{
    let mut out = HashMap::new();
    for chunk in msg_ids.chunks(500) {
        // existing IN-query body, merging into `out`
    }
    Ok(out)
}
```

Keep the per-chunk `ORDER BY ma.sort_order` and extend each message's file list
in the same order as today. The existing zip-with-display-files name override
(`config.rs:247-254`) must keep working per message.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::attachment` → existing tests pass (if none, the compile + plan 022 tests cover it).

### Step 4: Prove behavioral equivalence and the query shape

Query-count assertions need a rusqlite trace hook this build does not enable;
do **not** add a counting feature just for this plan. Instead:

1. Add nothing extra here — plan 022's round-trip test compares the loaded
   `Assistant` tree field by field. Land 020 first, then 022, and test 1 is the
   equivalence proof.
2. Structural check (done criteria below): the loader must contain exactly one
   `FROM topics`, one `FROM messages`, and one
   `load_message_attachments_batch` call; no `WHERE assistant_id = ?` or
   `WHERE topic_id = ?` inside `load_assistants`.
3. Optional manual timing (report only, never a gating assertion): in
   `npm run tauri dev`, time the startup `load_assistants` log before/after with
   a 500-topic fixture. Do not ship timing code.

Do not claim a measured speedup in the PR description unless you actually ran
step 3; state the query-count reduction instead.

### Step 5: Full checks

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config` → pass (after plan 022 adds tests; before that, at least compile)

## Test plan

- Plan 022's round-trip test proves the grouped load returns identical data.
- Structural checks below (one topics query, one messages query, one attachment
  batch).
- No new test in this plan; do not add a statement-counting dependency.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::config` passes
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -n "WHERE assistant_id = ?" src-tauri/src/commands/config.rs` no longer appears inside `load_assistants`
- [ ] `grep -n "WHERE topic_id = ?" src-tauri/src/commands/config.rs` no longer appears inside `load_assistants`
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `Assistant` ordering currently depends on a non-rowid query plan
  (compare the old and new order in a fixture; if different, preserve the old
  order explicitly).
- Stop if the attachment batch is relied on to be called per topic for
  memory reasons (it returns all rows anyway — verify before assuming).
- Stop if the chunked `IN` query hits SQLite's parameter limit differently
  (use 500, not 999).
- Stop if a message id can be absent from `attachments_map` but its
  `display_files` must be retained — the current code keeps `display_files`
  when the map has nothing; preserve that branch exactly.

## Maintenance notes

- Lazy `agent_steps` is the next win but is coupled to startup sanitization:
  `sanitizeLoadedAssistants` closes interrupted running steps before persisting.
  A lazy loader must apply the same sanitization for the topic it hydrates, or
  crash-leftover steps will render as running forever.
- Keep the three-query shape: any new per-topic data must be batched, not
  looped.
- `load_message_attachments_batch` is now chunk-safe; use it for any future
  cross-topic loads.
