# Plan 010: Fix the delegation and cancellation bugs — worktree leak, dangling tool_calls checkpoint, subagent panic guard, ensure_session race

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/commands/llm/turn_runner.rs src-tauri/src/commands/llm/subagents.rs src-tauri/src/plugins/harness/manager.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M-L (four fixes, each touching cancellation-sensitive code)
- **Risk**: MED
- **Depends on**: plans/009-characterization-tests.md (T1-T4 must be green
  before starting; they are this plan's regression net)
- **Category**: bug
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

Four bugs in the delegation/cancellation machinery, ordered by severity:

1. **Worktree leak on stop** (B2): a turn stopped while an awaited
   write-capable delegation is in flight DROPS the delegate future — its
   cleanup only runs on the Ok/Err return paths — leaving a locked git
   worktree + branch on disk forever. The stale sweep skips locked
   siblings, so nothing ever reclaims them. Repeat stops accumulate full
   repository checkouts: unbounded disk growth.
2. **Dangling tool_calls checkpoint** (B3): a crash (or stop) during a
   tool round saves a checkpoint whose assistant `tool_calls` have no
   `role:tool` responses (phase-2 cancel leaves `exec_results[i]` = None,
   phase 3 skips None slots, checkpoint saves regardless). On resume, the
   provider receives an invalid sequence → 400 → the checkpoint/resume
   feature is broken for the most common crash window (long tool
   executions).
3. **Background-subagent panic wedges the id forever** (B6): the
   fire-and-forget spawn has no `catch_unwind` (contrast the main turn's
   LOOP-6 epilogue); a panic leaks the `SubagentHandles` entry and leaves
   the outcome stuck `Running` — `get_subagent_result` times out on every
   future poll, `stop_subagent` no-ops.
4. **`ensure_session` race double-persists a dead session id** (B4):
   check-then-spawn with no single-flight; both handshakes persist their
   harness session id BEFORE the registry race is resolved; last writer
   wins. When the loser's write lands last, resume uses the dead id,
   silently losing the agent-side conversation context (~50% per race
   occurrence).

## Current state

Files and roles:

- `src-tauri/src/commands/llm/turn_runner.rs` — the round loop.

**B2/B3 evidence — the phase-2 cancel + drop** (~993-1001):

```rust
// turn_runner.rs:993-1001 — the select! that drops in-flight futures
tokio::select! {
    _ = token_inner.cancelled() => {
        was_cancelled = true;
        break;                 // ← `unordered` (in-flight delegates) dropped at scope end
    }
    next = unordered.next() => match next { /* ... */ },
}
```

```rust
// turn_runner.rs:1044-1069 — phase 3 skips unresolved slots
if let Some(result) = exec_results[i].take() {
    // ... emit + push_tool_message
}                           // ← None slots: NO role:tool message backfilled
```

```rust
// turn_runner.rs:1108-1136 — checkpoint saves regardless of was_cancelled
// (per-round save_checkpoint_json in spawn_blocking, after phase 3)
```

- `src-tauri/src/commands/llm/subagents.rs` — `execute_single_delegate`
  (~642-829): worktree cleanup ONLY on return paths
  (`spawn_remove_worktree` at ~754 and ~811; worktree created via
  `create_worktree` which ALWAYS takes `git worktree lock` —
  `src-tauri/src/utils/worktree.rs:151-152`). `TaskWorkspace` is a plain
  enum with NO Drop impl. The sweep: `src-tauri/src/utils/worktree.rs:344-356`
  — `Some((_, true)) => continue` (locked siblings are never swept).

**B6 evidence — the unguarded spawn** (turn_runner.rs:665-695):

```rust
// turn_runner.rs:665-675
let jh = tokio::spawn(async move {
    let result = handle_delegate_task(&bg_ctx, &args_val_clone).await;
    // cleanup (handles.0.remove(&sid), record_subagent_outcome) — skipped on panic
```

Contrast the main turn's panic epilogue (`mod.rs:1596-1630`,
`AssertUnwindSafe(body_fut).catch_unwind()` + finalize + registry
cleanup — LOOP-6).

**B4 evidence — the race**:

```rust
// src-tauri/src/plugins/harness/manager.rs:87 + 225-243
if let Some(rt) = self.sessions.get(&key) { /* reuse */ }
// ... full spawn+handshake ...
// Spawn-race guard: if another caller won the insert, drop ours ...
match self.sessions.entry(key.clone()) { /* Occupied → drop loser / Vacant → insert */ }
```

The loser's handshake ALREADY called `ctx.set_harness_session_id(sid)`
(`src-tauri/src/plugins/harness/acp.rs:296`, also claude.rs:548,594,
codex.rs:332), which persists to the DB immediately
(`adapter.rs:129-140`, "Brief lock scope; the chat pipeline uses the
same direct-lock pattern") — BEFORE the registry race resolves.
Last-writer-wins on the stored id.

Repo conventions that apply:

- LOOP-6 is the panic-epilogue precedent (catch_unwind + cleanup +
  finalize). B6 mirrors it.
- Tests: `#[tokio::test]`, `start_paused` where timers matter;
  plan 009's T1-T4 tests are the loop's safety net.
- Comments cite review IDs (LOOP-N, SEC-N); English-first.
- The harness manager has exactly 1 test today (`manager.rs:394` area).

## Commands you will need

| Purpose                    | Command                                                                    | Expected on success        |
| -------------------------- | -------------------------------------------------------------------------- | -------------------------- |
| Loop tests (from plan 009) | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml turn_runner`      | all pass, before AND after |
| Subagent tests             | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml subagent`         | all pass                   |
| Harness manager tests      | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml harness::manager` | all pass                   |
| Full Rust suite            | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                  | all pass                   |
| Clippy                     | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0                     |

## Scope

**In scope**:

- `src-tauri/src/commands/llm/turn_runner.rs` (B2 guard wiring, B3
  backfill, B6 panic wrap)
- `src-tauri/src/commands/llm/subagents.rs` (B2 worktree guard, B6
  outcome recording)
- `src-tauri/src/plugins/harness/manager.rs` (B4 single-flight)
- `src-tauri/src/plugins/harness/adapter.rs` (B4 — ONLY if the persist
  moves out of the driver; see Step 4)
- Tests in the same files.

**Out of scope**:

- The checkpoint format/retention policy (LOOP-2 semantics stay).
- `StreamManager` registration semantics (LOOP-1 — the register-after-spawn
  investigation is deliberately NOT part of this plan).
- The frontend.
- `sweep_stale`'s locked-sibling policy (the fix is to not leak locked
  worktrees, not to sweep them).

## Git workflow

- Branch: `dev-fix-delegation-cancellation` from `dev`.
- One commit per bug (B2, B3, B6, B4). Conventional Commits. Example:
  `fix(agent): clean up worktrees when a stopped turn drops delegates`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 0: Confirm the safety net

Run plan 009's tests. If T1-T4 do not exist (plan 009 not executed), STOP:
this plan must not proceed without them.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml turn_runner`
→ all pass.

### Step 1 (B3): Backfill cancelled tool slots before the checkpoint save

1. Read phase 2/3 fully (turn_runner.rs ~940-1070) and
   `round_artifacts::push_tool_message` (its signature and truncation
   behavior).
2. Immediately BEFORE the per-round checkpoint save (~1108), iterate the
   round's `tool_calls`; for every index whose `exec_results[i]` is still
   `None` (only possible when cancelled mid-dispatch), push a placeholder
   tool message:

```rust
// B3: a cancelled phase-2 leaves exec_results slots None; the checkpoint
// must not persist assistant tool_calls without role:tool responses —
// providers reject that sequence on resume (400). Backfill a terse
// cancelled-marker so the saved sequence stays valid.
for (i, tc) in round_result.tool_calls.iter().enumerate() {
    if exec_results[i].is_none() {
        super::round_artifacts::push_tool_message(
            &mut messages_for_api,
            &tc.id,
            &tc.name,
            "[cancelled]",   // terse, provider-neutral; the resume path sees the turn was interrupted
        );
        exec_results[i] = Some(ToolExecResult { /* placeholder result, is_error: true */ });
    }
}
```

Adapt to the real `ToolExecResult` shape (read its definition). Also
emit the LLM_TOOL_RESULT event for these slots ONLY if the frontend
expects one per tool call (check how a normal serial result emits —
keeping the UI consistent matters; if uncertain, emit with
`is_error: true` and content `[cancelled]`). 3. Guard placement: this runs only when `was_cancelled` (normal rounds
have all slots filled) — assert that in a debug check.

**Verify**: extend T2 (cancel mid-round) from plan 009: after this fix,
the saved checkpoint's message sequence contains a `role:tool` entry for
every tool_call id (assert no dangling ids — reuse the
`verify_tool_messages`-style check from `commands/llm/mod.rs:1184-1205`
if it can be called from the test).

### Step 2 (B2): Cancellation-safe worktree cleanup

1. Read `execute_single_delegate` (subagents.rs 642-829) completely:
   where `TaskWorkspace::Worktree` is created, where cleanup runs on the
   return paths, and where ownership transfers to the merge step
   (`PendingWorkspace` construction / `commit_all` / the keep-on-conflict
   decision).
2. Add a drop guard around the worktree. Shape:

```rust
/// Drop-guard: fires remove_worktree unless disarmed. Covers the dropped-future
/// path (a stopped turn drops in-flight delegates at select! scope end) — the
/// return-path cleanups disarm after running their own removal or transferring
/// ownership to the merge step.
struct WorktreeGuard {
    root: String,          // main checkout root (for remove_worktree)
    path: std::path::PathBuf,
    branch: String,
    armed: bool,
}
impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        if self.armed {
            spawn_remove_worktree(&self.root, &self.path, &self.branch);
        }
    }
}
```

3. Arm it at worktree creation; disarm at: (a) the existing
   `spawn_remove_worktree` call sites (their own removal supersedes),
   (b) the ownership-transfer point into `PendingWorkspace`/merge (the
   merge step now owns cleanup), (c) the documented keep-on-conflict
   decision (read the conflict code — a kept worktree is deliberate;
   disarm there). Every disarm needs a one-line comment saying why.
4. Idempotence: `remove_worktree` on an already-removed worktree must not
   error the guard (read `utils/worktree.rs::remove_worktree` — if it
   errors on missing, make the guard ignore errors — it is best-effort).
5. Test: drop a mid-flight delegate future (build a `TaskWorkspace` in a
   temp git repo — the worktree tests at `worktree.rs:357+` show the
   fixture; simulate the drop by `drop(guard-not-disarmed)`) and assert
   the worktree directory and branch are gone. The drop-future scenario
   itself needs a tokio test that cancels a spawned delegate — if wiring
   the full delegate is too heavy, unit-test the guard directly (armed →
   drop → removed; disarmed → drop → kept) and add an integration
   assertion to T2 where feasible.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml subagent`
→ pass including the guard tests; T1-T4 still pass.

### Step 3 (B6): Panic guard on the background-subagent spawn

1. Read the spawn (turn_runner.rs:665-695) and the LOOP-6 epilogue
   (mod.rs:1596-1630) for the catch_unwind shape.
2. Wrap:

```rust
let jh = tokio::spawn(async move {
    // B6 (LOOP-6 pattern): a panic in the delegation chain must not wedge the
    // subagent id forever — remove the handle and record a Failed outcome.
    let result = std::panic::AssertUnwindSafe(handle_delegate_task(&bg_ctx, &args_val_clone))
        .catch_unwind()
        .await
        .unwrap_or_else(|payload| {
            let msg = panic_message(&payload);  // small helper: downcast &str/String, else "unknown panic"
            tracing::error!("[subagent:{sid}] panicked: {msg}");
            Err(format!("panic: {msg}"))
        });
    // ... existing remove + record_subagent_outcome (unchanged)
});
```

(`futures_util::FutureExt::catch_unwind` — check what the LOOP-6 site
imports and reuse; write the `panic_message` helper once, near the
spawn or in a small util — do not duplicate it if mod.rs already has
one: grep `catch_unwind` first.) 3. Test: a tokio test spawning a task whose body panics through the same
wrapper shape — assert the handle map is empty and the outcome entry
is `Failed` after the join. (Testing through the real
`handle_delegate_task` is too heavy; the wrapper shape is the unit.)

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml turn_runner`
→ pass including the new panic-path test.

### Step 4 (B4): Single-flight session spawn in the harness manager

1. Read `ensure_session` (manager.rs:77-243) fully, plus how the emitter
   task and `set_harness_session_id` interleave.
2. Add per-key single-flight. Preferred shape (minimal diff):

```rust
// B4: two concurrent ensure_session calls (eager connect + fast send) both
// ran full handshakes and both persisted their session id before the registry
// race resolved — last writer could store the loser's dead id, silently losing
// the agent-side context on resume. Serialize spawns per key; the loser reuses
// the winner's runtime instead of double-spawning.
spawn_locks: DashMap<(String, String), Arc<tokio::sync::Mutex<()>>>,
```

In `ensure_session`: get-or-create the per-key mutex, `lock().await` it,
re-check `sessions.get(&key)` (fast path: another caller finished while
we waited → reuse), then run the existing spawn path under the lock. 3. The persist problem: even serialized, the handshake calls
`ctx.set_harness_session_id` during launch — but with single-flight
only ONE handshake runs per key, so the persist is now correct by
construction. The registry-race guard at 225-243 stays (defense in
depth) but should no longer trigger. 4. Timeout: the waiter blocks until the first handshake completes (or
fails) — the handshake already has its own budget (180s per the audit
note); on the winner's error, the waiter must see the SAME error path
(re-check + retry once is acceptable; do not loop). 5. Test: two concurrent `ensure_session` calls on one manager with a fake
driver (the manager test at ~394 has a `fake_runtime` fixture — extend
it): assert only one spawn happened (count spawns via the fake) and
both callers got the same runtime. This requires the spawn path to be
injectable — check how the existing test fakes it; if the driver spawn
is not injectable, test the lock semantics in isolation and mark the
integration gap in the report.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml harness::manager`
→ pass including the new race test.

### Step 5: Full gate

**Verify**:

- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass
  (T1-T4 green — the characterization net held)
- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` → no diff

## Test plan

- B3: extend plan-009's T2 (dangling-ids assertion on the cancelled
  checkpoint).
- B2: WorktreeGuard unit tests (armed/disarmed) + worktree-removed
  assertion; T2 integration if feasible.
- B6: panic-wrapper test (handle removed, outcome Failed).
- B4: concurrent ensure_session single-flight test.
- All existing subagent/harness/loop tests stay green.

## Done criteria

ALL must hold:

- [ ] `grep -n "WorktreeGuard" src-tauri/src/commands/llm/subagents.rs` returns the guard + arm/disarm sites
- [ ] The cancelled-checkpoint test asserts a role:tool message exists for every tool_call id (test present and passing)
- [ ] `grep -n "catch_unwind" src-tauri/src/commands/llm/turn_runner.rs` returns a match in the background-delegate spawn
- [ ] `grep -n "spawn_locks\|per-key" src-tauri/src/plugins/harness/manager.rs` returns the single-flight mechanism
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` exits 0 (incl. plan-009 tests)
- [ ] `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `git status` shows only in-scope files
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- Plan 009's tests are not present/green (this plan is unsafe without
  them).
- The worktree ownership transfer points in `execute_single_delegate`
  are more numerous/ambiguous than the three listed (arming/disarming in
  the wrong place DELETES LIVE WORKTREES — this is the highest-risk step;
  when unsure, disarm LESS and leak LESS often, and report the ambiguity).
- The harness manager's driver spawn cannot be faked for the race test.
- Fixing B3 reveals that the frontend depends on the missing tool-result
  events in a way the placeholder emission breaks (inspect
  `llm-tool-result` consumers in chatEventListeners.ts first).
- The placeholder text causes the RESUME path (seed_accumulated...) to
  misbehave (read the resume seeding in mod.rs:1163-1205 before choosing
  the exact placeholder).

## Maintenance notes

- B2's guard makes the locked-sibling sweep policy safe to revisit later
  (leaks should no longer occur; the sweep's `continue` on locked entries
  can eventually become a warning log — separate change).
- B3's placeholder is now part of the persisted transcript contract —
  document it in the checkpoint resume doc comment if one exists
  (checkpoints.rs module doc).
- B4's single-flight serializes the EAGER connect path — if the UI ever
  wants parallel topic connects, the lock is per-key and safe, but the
  handshake budget (180s) becomes the worst-case UI wait; revisit if that
  surfaces.
- Reviewer focus: every disarm in B2 has a comment; the B3 placeholder is
  emitted with is_error; the B4 waiter cannot double-spawn.
