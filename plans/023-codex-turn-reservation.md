# Plan 023: Reserve the Codex turn slot before spawning

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/plugins/harness/codex.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED
- **Depends on**: none
- **Category**: correctness
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

The Codex harness driver marks `prompt_running = true` only **after** spawning
the process and writing the prompt to stdin; the child handle is stored at the
same late point. During that window (process spawn + stdin write, potentially
hundreds of ms), pressing Stop finds no child and does nothing, so the turn runs
to completion. A second prompt sees `prompt_running == false` and starts a
second concurrent codex process on the same session; both share `turn_child`,
so cleanup can await the wrong child and one process leaks.

The Claude driver already reserves the slot before spawning; Codex should match
it.

## Current state

`src-tauri/src/plugins/harness/codex.rs`:

- `:121-137` — `Prompt` handler:
  ```rust
  if self.prompt_running.load(Ordering::SeqCst) { emit error; continue; }
  let d = self.clone();
  tokio::spawn(async move { d.run_turn(text).await; });
  ```
- `:134-171` — `CancelTurn` takes `turn_child`; `None` → no-op.
- `:245-294` — inside `run_turn`: spawn child → take stdin/stdout → write the
  prompt → `self.prompt_running.store(true)` → `*self.turn_child.lock() = Some(child)`.
- `:360-380` — end of `run_turn`: take/await child, `prompt_running = false`,
  `close_turn(...)`.
- Fields: `prompt_running: AtomicBool` (`:56`), `turn_child: Arc<tokio::sync::Mutex<Option<Child>>>` (`:58`).
- Early returns before the reservation: spawn failure, stdin missing, stdout
  missing, stdin write failure — each emits an error and returns without
  clearing anything (there is nothing to clear today).

## Scope

**In scope**

- `src-tauri/src/plugins/harness/codex.rs`

**Out of scope**

- Other harness drivers (claude/codex ACP/opencode).
- The harness manager's command channel.
- Changing the codex CLI invocation or event mapping.

## Git workflow

- Branch: `advisor/023-codex-turn-reservation`
- Commit: `fix(harness): reserve the codex turn before spawning`
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose       | Command                                                                                  | Expected on success |
| ------------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format        | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy        | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Harness tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness`               | all pass            |

## Steps

### Step 1: Reserve in the command handler

```rust
HarnessCommand::Prompt { text } => {
    // Reserve atomically: a second Prompt during spawn/stdin-write is rejected,
    // and a Stop during that window is remembered via `cancel_requested`.
    if self.prompt_running.swap(true, Ordering::SeqCst) {
        self.ctx.emit_event(HarnessEvent::Error { message: "...".into() });
        continue;
    }
    self.cancel_requested.store(false, Ordering::SeqCst);
    let d = self.clone();
    tokio::spawn(async move { d.run_turn(text).await; });
}
```

Add `cancel_requested: AtomicBool` to the struct (initialize `false`).

### Step 2: Make Stop work before the child exists

In `CancelTurn`:

```rust
HarnessCommand::CancelTurn => {
    let child = self.turn_child.lock().await.take();
    if let Some(mut child) = child { /* existing kill-tree code */ }
    else { self.cancel_requested.store(true, Ordering::SeqCst); }
}
```

### Step 3: Register the child before writing stdin

In `run_turn`, after `spawn_harness_child_env(...)` succeeds and stdin/stdout
have been taken (so the child can be stored without borrowing it), do:

```rust
*self.turn_child.lock().await = Some(child);
if self.cancel_requested.swap(false, Ordering::SeqCst) {
    // Stop arrived during spawn: kill now and fall through to the normal
    // reap path so TurnEnded is emitted exactly once.
    let mut slot = self.turn_child.lock().await;
    if let Some(mut c) = slot.take() { let _ = c.kill().await; }
}
self.ctx.emit_event(HarnessEvent::TurnStarted);
self.ctx.emit_state("running", None);
```

Then write the prompt. Remove the old late `prompt_running.store(true)` and
`*self.turn_child.lock() = Some(child)` lines.

Implementation note: `stdin`/`stdout` are taken from `child` before storing it;
keep the write using the local `stdin`.

### Step 4: Release the reservation on every exit path

Every early return after the reservation must clear it. Add:

```rust
fn release_turn(&self) {
    self.prompt_running.store(false, Ordering::SeqCst);
    self.cancel_requested.store(false, Ordering::SeqCst);
}
```

Call it before each `return` in `run_turn` (spawn failure, stdin/stdout missing,
stdin write failure) and at the normal end (replacing the existing
`prompt_running.store(false, ...)`). For the early paths, also ensure no child
is left in `turn_child` (the spawn-failure path has none; the stdin/stdout
paths kill the child first as today).

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 5: Add tests for the state machine

The driver's tests are in the same file (grep `#[cfg(test)]`; the frame mapper
tests live there). Extract the reservation decisions into a small pure helper if
needed, or test the `AtomicBool`/`cancel_requested` transitions directly:

```rust
#[test]
fn second_prompt_is_rejected_while_reserved() {
    let running = AtomicBool::new(true);
    assert!(running.swap(true, Ordering::SeqCst), "second reserve must fail");
}

#[test]
fn cancel_before_child_is_remembered() {
    let cancel = AtomicBool::new(false);
    cancel.store(true, Ordering::SeqCst);
    assert!(cancel.swap(false, Ordering::SeqCst));
}
```

If these feel tautological, instead extract a tiny
`fn reserve_turn(running: &AtomicBool) -> bool { !running.swap(true, SeqCst) }`
and test it, plus a `release_turn` test. Do not add a test that only asserts
the atomics exist.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness::codex` → pass.

### Step 6: Format + full harness tests

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness` → pass

## Test plan

- Reservation/cancel helper tests (above).
- Existing codex frame-mapper tests stay green.
- Manual (report only if run): start a Codex turn, press Stop immediately
  (before the first event), confirm a cancelled `TurnEnded` and no second
  process; send two prompts quickly and confirm the second is rejected.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness` passes
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -n "prompt_running.store(true" src-tauri/src/plugins/harness/codex.rs` returns no matches (the flag is set by `swap` in the handler)
- [ ] Only `plugins/harness/codex.rs` modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `run_turn` can be reached from a second call site that does not
  reserve first (grep `run_turn(`).
- Stop if the child must be stored only after `TurnStarted` for the manager's
  state machine (read the manager; if so, reorder and report).
- Stop if `cancel_requested` interacts with the session-wide
  `ctx.token.cancelled()`; explain both cancellation paths before changing.

## Maintenance notes

- Every harness driver must follow the same contract: reserve before spawn,
  register the child immediately, release on all exits, emit `TurnEnded` once.
  `claude.rs:747` is the reference for reservation.
- A future “steer” command (codex exec resume) will need its own slot semantics;
  do not reuse `cancel_requested` for it.
