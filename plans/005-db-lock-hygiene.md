# Plan 005: Stop holding the global DB mutex across bulk work — branch_topic transaction + harness adopt lock scope

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/commands/config.rs src-tauri/src/commands/harness.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S (two contained fixes)
- **Risk**: LOW
- **Depends on**: none
- **Category**: perf / bug
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

The whole app shares ONE SQLite connection behind ONE global
`parking_lot::Mutex` (`src-tauri/src/core/state.rs:362`,
`src-tauri/src/lib.rs:131`). Two commands violate the repo's own stated
discipline for that lock:

1. **`branch_topic`** (`commands/config.rs:1172`) holds the lock for the
   whole command while looping per-message `INSERT`s in AUTOCOMMIT mode —
   500 messages = 500 individually-committed INSERTs (500 fsyncs), all while
   every other DB user (agent checkpoint writes, usage inserts, topic
   loads) blocks. A crash mid-branch also leaves a half-populated topic:
   the missing transaction is a correctness bug, not just a perf one.
2. **`harness_adopt_agent_session`** (`commands/harness.rs:165-181`) takes
   the lock BEFORE calling `native_sessions::import_history(...)` — a
   synchronous multi-file directory walk + JSON parse of a CLI transcript —
   and holds it across the whole import. The repo's own LOOP-7 comment
   (`commands/llm/checkpoints.rs:44-50`) states the invariant: serializing
   multi-MB work under `DbState` "blocked every other database user".

Both fixes are small: wrap the branch inserts in one transaction (the
pattern already exists 900 lines earlier in the same file), and narrow the
adopt lock to the actual DB writes.

## Current state

Files and roles:

- `src-tauri/src/commands/config.rs` — assistant/topic config commands.
  The transaction precedent to copy is in the SAME file:

```rust
// src-tauri/src/commands/config.rs:270-278 — the pattern to reuse
/// Wraps the writes in one SQLite transaction (batched writes): avoids per-row
/// autocommit fsync, which gets expensive as history grows.
// (in persist_assistant:)
conn.execute_batch("BEGIN IMMEDIATE")
    // ... body ...
    conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
```

Also `upsert_topic_messages` at `config.rs:544-575` uses
`BEGIN IMMEDIATE` on the blocking pool — read both before editing.

The defect — `branch_topic` (`config.rs:1172-1341`):

```rust
// src-tauri/src/commands/config.rs:1172-1180
pub async fn branch_topic(
    state: tauri::State<'_, DbState>,
    source_topic_id: String,
    source_message_id: String,
) -> Result<Topic, String> {
    let conn = state.0.lock();
    // ... assistant lookup, message SELECT ...
    // then ~1315-1341: a per-message INSERT loop with NO BEGIN/COMMIT anywhere
    // in the function body (verified by grep — no BEGIN in branch_topic)
```

Read the whole function (1172-1341) before editing: it clones topic row,
copies messages up to the branch point, and likely enqueues cloud-outbox
rows via helpers.

- `src-tauri/src/commands/harness.rs` — harness workbench commands.

```rust
// src-tauri/src/commands/harness.rs:165-181 — the defect
let mut conn = state.0.lock();
if let Some(existing) = store::find_session_by_harness_id(&conn, &tool_id, &agent_session_id)? {
    return Ok(existing);
}
let row = store::create_session(&conn, &tool_id, &workspace_path, &title)?;
store::set_session_harness_id(&conn, &row.id, &agent_session_id)?;
if native {
    // ...
    if let Ok(messages) = crate::plugins::harness::native_sessions::import_history(
        &tool_id,
        &agent_session_id,
        &workspace_path,
    ) {   // ← synchronous dir walk + file reads + JSON parse, ALL under the lock
        if !messages.is_empty() {
            store::replace_messages(&mut conn, &row.id, &messages)?;
        }
    }
}
```

`import_history` lives in
`src-tauri/src/plugins/harness/native_sessions.rs` (start ~line 384; it
walks session files on disk). It does NOT need the DB.

Repo conventions that apply:

- Blocking DB work on async commands goes through
  `tokio::task::spawn_blocking` when the command is async (see
  `harness_detect_tools` at `harness.rs:20-28` with its M-11 comment, and
  `upsert_topic_messages` at `config.rs:544`). NOTE: `branch_topic` takes
  `State<'_, DbState>` (not `AppHandle`) — check whether converting it to
  the AppHandle + spawn_blocking shape is a small change or requires
  touching callers; the minimal fix (transaction) does NOT require the
  spawn_blocking conversion. Do the minimal fix.
- `BEGIN IMMEDIATE` via `execute_batch` — exact pattern at
  `config.rs:271-278` and `config.rs:553`.
- Comments explain why, English-first.

## Commands you will need

| Purpose              | Command                                                                    | Expected on success |
| -------------------- | -------------------------------------------------------------------------- | ------------------- |
| Config command tests | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml config::`         | pass                |
| Harness tests        | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml harness`          | pass                |
| Full Rust suite      | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                  | all pass            |
| Clippy               | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Format               | `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml`           | no diff             |

## Scope

**In scope**:

- `src-tauri/src/commands/config.rs` (branch_topic only)
- `src-tauri/src/commands/harness.rs` (harness_adopt_agent_session only)

**Out of scope**:

- Any connection-pool/read-write-split work (a separate, larger finding —
  this plan is the two contained violations only).
- `commands/llm/**` lock scopes (LOOP-7 already handled those).
- `native_sessions.rs` (read-only; its signature stays).
- Frontend.

## Git workflow

- Branch: `dev-fix-db-lock-scope` from `dev`.
- Two commits (one per fix). Conventional Commits. Examples:
  `perf(config): wrap branch_topic message copy in one transaction`
  `fix(harness): narrow db lock around transcript import`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Wrap `branch_topic`'s writes in one transaction

1. Read `branch_topic` (`config.rs:1172-1341`) fully. Identify every
   mutating statement after the initial SELECTs: the new-topic INSERT, the
   per-message INSERT loop, and any cloud-outbox enqueue helper calls
   (grep `enqueue` within the function).
2. Insert `conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;`
   immediately BEFORE the first mutation, and
   `conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;` after the
   last one. On any `?` error path in between, the connection is dropped —
   rusqlite rolls back an open transaction on drop, but the pattern the
   repo uses elsewhere is fine with relying on drop (check how
   `persist_assistant` at 270-278 handles its error paths and mirror it).
3. Do NOT move the initial read-only SELECTs outside the lock — keep the
   change minimal (they are cheap; the fsync storm was the problem).
4. Add a comment citing why (one or two lines, e.g. "batched writes: the
   per-message autocommit loop held the global DB mutex through one fsync
   per message and a crash mid-branch left a half-populated topic").

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml config::`
→ pass. If branch-specific tests exist (grep `branch` in the file's test
module), they must stay green.

### Step 2: Narrow the adopt-session lock scope

1. Read `harness_adopt_agent_session` (`harness.rs:142-200` or wherever it
   starts — find `pub async fn harness_adopt_agent_session`).
2. Compute `messages` BEFORE acquiring the lock:

```rust
// Native resume reads the CLI's own transcript files (walk + parse, no DB) —
// do it BEFORE taking the global DbState lock (LOOP-7 discipline).
let imported = if native {
    crate::plugins::harness::native_sessions::import_history(
        &tool_id, &agent_session_id, &workspace_path,
    ).unwrap_or_default()
} else {
    Vec::new()
};
let mut conn = state.0.lock();
if let Some(existing) = store::find_session_by_harness_id(&conn, &tool_id, &agent_session_id)? {
    return Ok(existing);
}
let row = store::create_session(&conn, &tool_id, &workspace_path, &title)?;
store::set_session_harness_id(&conn, &row.id, &agent_session_id)?;
if !imported.is_empty() {
    store::replace_messages(&mut conn, &row.id, &imported)?;
}
```

Adapt to the actual variable names/types (`import_history` returns
`Result<Vec<Message>, _>`; the current code uses
`if let Ok(messages) = ...` — keep the same error-swallowing semantics:
failed import = empty history, topic still works; that is the documented
behavior in the existing comment, preserve it).
Note the early-return for `existing` now happens AFTER the import —
that wastes work in the existing-session case but is harmless (import
is read-only). If you can cheaply hoist the `find_session_by_harness_id`
check before the import too (read-only query, brief lock), do so —
but do not restructure beyond that. 3. `harness_adopt_agent_session` is an `async fn` doing sync I/O — that is
pre-existing behavior; do NOT convert to spawn_blocking in this plan
(out of scope; the lock-scope fix is the load-bearing change).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml harness`
→ pass.

### Step 3: Full gate

**Verify**:

- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` → no diff
- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass

## Test plan

- No new tests required (behavior-preserving; the transaction adds crash
  atomicity that the existing suites don't observe). If a branch_topic test
  exists, it must stay green.
- Optional cheap test if the config.rs test module has DB fixtures: branch
  a topic, assert message count — skip if fixtures don't exist (do not
  build new DB test infrastructure in this plan).

## Done criteria

ALL must hold:

- [ ] `grep -n "BEGIN IMMEDIATE" src-tauri/src/commands/config.rs` returns a match inside the `branch_topic` function body (between its `pub async fn` line and its closing brace)
- [ ] `grep -n "import_history" src-tauri/src/commands/harness.rs` shows the call BEFORE the `state.0.lock()` line in `harness_adopt_agent_session`
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` exits 0
- [ ] `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `git status` shows only the two in-scope files
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- `branch_topic` contains mutating logic you cannot confidently bound
  between one BEGIN/COMMIT (e.g. interleaved reads that must see partial
  state — there should be none, but read before assuming).
- The function signatures or state access differ from the excerpts (drift).
- Fixing the adopt lock requires changing `native_sessions::import_history`'s
  signature (out of scope).
- Any existing test regresses.

## Maintenance notes

- These are the last two known single-command violations of the LOOP-7
  lock discipline; future audit category: any NEW `State<'_, DbState>`
  command that loops inserts or does file I/O under the lock — the
  reviewer should grep for `.0.lock()` followed by loops.
- The connection-pool / read-write-split finding (PERF-08 in the audit)
  would supersede the mutex entirely if it ever lands; this plan does not
  depend on that decision.
- Crash-atomicity note for the PR: after this change, a mid-branch crash
  leaves the source topic untouched and no orphan branch topic.
