# Plan 004: Emit each tool result exactly once when a round is cancelled

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat cafd8dd..HEAD -- src-tauri/src/commands/llm/turn_runner.rs src-tauri/src/commands/llm/round_artifacts.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S–M
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `cafd8dd`, 2026-12-20

## Why this matters

The main agent round has three tool-result paths:

1. sequential tools emit and backfill their `role:"tool"` message immediately
   (phase 1);
2. parallel read-only tools / delegations emit and backfill on completion
   (phase 2);
3. a small set of pre-computed results (`exec_results`) are emitted in index
   order (phase 3).

The B3 cancellation backfill loops over every index whose `exec_results` slot
is `None` and appends a `[cancelled]` result. But phase 1 and phase 2 never
populate `exec_results`, so a Stop arriving after any immediate result already
emitted **duplicates** that tool call's response in `messages_for_api` and
emits a second `LLM_TOOL_RESULT` event. A later save persists the duplicate
sequence and the provider rejects duplicate tool responses on resume/next
round. Conversely, a pre-computed result that was stored but not yet emitted
when cancellation broke phase 3 is skipped by the `is_none()` check and leaves
an assistant tool_call without a role:tool response.

The fix tracks whether each round index has been emitted and uses that state
for both phase 3 and the cancellation backfill, so every tool call gets
exactly one response in all interrupt windows.

## Current state

Relevant files:

- `src-tauri/src/commands/llm/turn_runner.rs`:
  - Local `ToolExecResult` and `exec_results` vector at lines 628–640:
    ```rust
    #[derive(Default, Clone)]
    struct ToolExecResult {
        content_text: String,
        result_value: serde_json::Value,
        is_error: bool,
    }
    let mut exec_results: Vec<Option<ToolExecResult>> =
        vec![None; round_result.tool_calls.len()];
    ```
  - Sequential immediate results (around lines 1000–1040) and parallel
    immediate results (lines 1070–1110) emit `LLM_TOOL_RESULT` and call
    `round_artifacts::push_tool_message` immediately, without writing
    `exec_results`.
  - Phase 3 at lines 1111–1140 emits only `exec_results[i].take()` values.
  - B3 backfill at lines 1144–1180:
    ```rust
    if was_cancelled {
        for (i, tc) in round_result.tool_calls.iter().enumerate() {
            if exec_results[i].is_none() {
                // emit + push placeholder "[cancelled]", set exec_results[i]
            }
        }
    }
    ```
  - `exec_results` is also used for circuit-breaker blocked tools (lines
    656–666) and background-delegation acknowledgements (lines 779–790),
    which are stored and emitted in phase 3.
- `src-tauri/src/commands/llm/round_artifacts.rs` — shared agent-loop artifact
  helpers (`push_tool_message`, `tool_result_display`) with a `#[cfg(test)]`
  module starting near line 281. `ToolExecResult` can live here so the
  tracking state is unit-testable without a Tauri `AppHandle`.

- Repository conventions:
  - Shared loop artifact construction belongs in `round_artifacts.rs` (see
    the module header and existing tests).
  - Tests must not require `AppHandle`/`Window` (known Windows lib-test loader
    issue); test pure state transitions in `round_artifacts.rs`.
  - Comments are English-only and explain why.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Targeted round-artifact tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::round_artifacts` | all pass, exit 0 |
| Turn-runner compile/tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::turn_runner` | all pass, exit 0 |
| Format check | `cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` | exit 0 |
| Clippy | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0, no warnings |

## Scope

**In scope** (the only files you should modify):

- `src-tauri/src/commands/llm/round_artifacts.rs`
- `src-tauri/src/commands/llm/turn_runner.rs`

**Out of scope** (do NOT touch, even though they look related):

- `src-tauri/src/commands/llm/subagents.rs` — its loop has no B3 backfill
  path; do not refactor it here.
- Checkpoint persistence, provider request formatting, tool execution
  semantics, circuit-breaker thresholds, or event payload shapes.
- Frontend stream batching/replacement logic.
- Do not change `round_artifacts::push_tool_message` or
  `tool_result_display` behavior.

## Git workflow

- Branch: `dev-fix-cancel-tool-backfill` from the current `HEAD`.
- Commit as one fix, e.g.
  `fix(agent): emit each tool result once on cancelled rounds`.
- Commit messages are English-first; an optional Chinese translation may
  follow the English body.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Move `ToolExecResult` to `round_artifacts.rs` and add a per-round tracker

In `src-tauri/src/commands/llm/round_artifacts.rs`, define (reusing the
fields currently local to `turn_runner.rs`):

```rust
#[derive(Clone)]
pub(crate) struct ToolExecResult {
    pub content_text: String,
    pub result_value: serde_json::Value,
    pub is_error: bool,
}

impl ToolExecResult {
    fn cancelled() -> Self {
        Self {
            content_text: "[cancelled]".to_string(),
            result_value: serde_json::json!({"status": "cancelled"}),
            is_error: true,
        }
    }
}

/// Per-round ledger: stores pre-computed results and records which tool-call
/// indices have already emitted a `role:"tool"` message/event.
pub(crate) struct ToolResultState {
    results: Vec<Option<ToolExecResult>>,
    emitted: Vec<bool>,
}

impl ToolResultState {
    pub(crate) fn new(count: usize) -> Self {
        Self {
            results: vec![None; count],
            emitted: vec![false; count],
        }
    }

    pub(crate) fn store(&mut self, index: usize, result: ToolExecResult) {
        self.results[index] = Some(result);
    }

    /// Mark an immediately-emitted result (phase 1 or phase 2) as handled.
    pub(crate) fn mark_emitted(&mut self, index: usize) {
        self.emitted[index] = true;
    }

    /// Take a stored result for normal phase-3 emission, but never emit an
    /// index that was already emitted immediately.
    pub(crate) fn take_for_emit(&mut self, index: usize) -> Option<ToolExecResult> {
        if self.emitted[index] {
            return None;
        }
        let result = self.results[index].take()?;
        self.emitted[index] = true;
        Some(result)
    }

    /// Backfill an index that did not emit before cancellation: use the
    /// stored result when present, otherwise a cancelled placeholder. Returns
    /// None when the index was already emitted.
    pub(crate) fn take_for_backfill(&mut self, index: usize) -> Option<ToolExecResult> {
        if self.emitted[index] {
            return None;
        }
        let result = self.results[index].take().unwrap_or_else(ToolExecResult::cancelled);
        self.emitted[index] = true;
        Some(result)
    }

    #[cfg(test)]
    pub(crate) fn is_emitted(&self, index: usize) -> bool {
        self.emitted[index]
    }
}
```

Keep `ToolExecResult` fields `pub(crate)` because `turn_runner.rs` constructs
them. Avoid adding `Default` unless needed.

**Verify**: add the unit tests from the Test plan immediately, then run
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::round_artifacts`
→ all existing round-artifact tests plus the new tests pass.

### Step 2: Replace the local vector in `turn_runner.rs` with the tracker

In `src-tauri/src/commands/llm/turn_runner.rs`:

1. Delete the local `ToolExecResult` definition and `exec_results` vector
   (lines 628–640). Import the shared type with
   `use super::round_artifacts::ToolExecResult;` (or fully qualify it at each
   use) and create:
   ```rust
   let mut tool_results = super::round_artifacts::ToolResultState::new(
       round_result.tool_calls.len(),
   );
   ```
2. Replace every `exec_results[i] = Some(ToolExecResult { ... })` with
   `tool_results.store(i, ToolExecResult { ... })` (circuit-breaker blocked
   result and background-delegation acknowledgement).
3. At every immediate emit + `push_tool_message` site (phase 1 sequential
   results and phase 2 parallel results), call
   `tool_results.mark_emitted(i);` after the push. Be careful to use the same
   `i` used to emit that result.
4. Phase 3: replace `if let Some(result) = exec_results[i].take()` with:
   ```rust
   if let Some(result) = tool_results.take_for_emit(i) {
       // existing emit + push_tool_message
   }
   ```
   This emits stored results in index order and skips any index already
   emitted immediately.
5. B3 backfill: replace the `if exec_results[i].is_none()` loop with:
   ```rust
   if was_cancelled {
       for (i, tc) in round_result.tool_calls.iter().enumerate() {
           let Some(result) = tool_results.take_for_backfill(i) else {
               continue;
           };
           let _ = window.emit(
               ev::LLM_TOOL_RESULT,
               ToolResultPayload {
                   assistant_id: assistant_id_c.clone(),
                   topic_id: topic_id_c.clone(),
                   tool_call_id: tc.id.clone(),
                   name: tc.name.clone(),
                   content: result.content_text.clone(),
                   result: result.result_value.clone(),
                   is_error: result.is_error,
                   file_changes: None,
                   full_content: Some(result.content_text.clone()),
               },
           );
           super::round_artifacts::push_tool_message(
               &mut messages_for_api,
               &tc.id,
               &tc.name,
               &truncate_tool_result(&result.content_text),
           );
       }
   }
   ```
   Notice the placeholder path is only used when `take_for_backfill` finds no
   stored result; an already-completed circuit-breaker/background result that
   was not emitted before cancellation is preserved with its real content.
6. If any other immediate emit site exists in this round (search for
   `LLM_TOOL_RESULT` within `turn_runner.rs`), mark that index emitted too.
   Do not mark an index before its event/push actually runs.

**Verify**:
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::round_artifacts`
→ pass.
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::turn_runner`
→ existing tests pass (including the two concurrency tests).

### Step 3: Format and lint

**Verify**:
`cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` → exit 0.
`cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`
→ exit 0, no warnings.

## Test plan

In `src-tauri/src/commands/llm/round_artifacts.rs::tests`, add pure unit tests
modeling the cancellation sequence:

```rust
#[test]
fn cancellation_backfill_skips_already_emitted_results() {
    let mut state = ToolResultState::new(3);
    // Index 0 emitted immediately in phase 1; index 1 emitted immediately in phase 2.
    state.mark_emitted(0);
    state.mark_emitted(1);
    // Index 2 was never started when cancellation broke the round.
    assert!(state.take_for_backfill(0).is_none());
    assert!(state.take_for_backfill(1).is_none());
    let backfilled = state.take_for_backfill(2).expect("placeholder for unemitted index");
    assert_eq!(backfilled.content_text, "[cancelled]");
    assert!(state.is_emitted(2));
    // Exactly-once: a second call is a no-op.
    assert!(state.take_for_backfill(2).is_none());
}

#[test]
fn cancellation_backfill_preserves_a_stored_unemitted_result() {
    let mut state = ToolResultState::new(1);
    state.store(
        0,
        ToolExecResult {
            content_text: "disabled by circuit breaker".to_string(),
            result_value: serde_json::json!({"error": "disabled"}),
            is_error: true,
        },
    );
    // Cancellation arrived before phase 3 emitted the stored result.
    let result = state.take_for_backfill(0).expect("stored result");
    assert_eq!(result.content_text, "disabled by circuit breaker");
    assert!(result.is_error);
    assert!(state.take_for_backfill(0).is_none());
}

#[test]
fn phase_three_emit_and_backfill_never_double_emit() {
    let mut state = ToolResultState::new(2);
    state.store(0, ToolExecResult {
        content_text: "first".to_string(),
        result_value: serde_json::json!([]),
        is_error: false,
    });
    state.store(1, ToolExecResult {
        content_text: "second".to_string(),
        result_value: serde_json::json!([]),
        is_error: false,
    });
    assert_eq!(state.take_for_emit(0).expect("first").content_text, "first");
    // Simulate phase-3 break before index 1.
    assert!(state.take_for_backfill(0).is_none());
    assert_eq!(state.take_for_backfill(1).expect("second").content_text, "second");
}
```

Model these after the existing tests in `round_artifacts.rs`. They verify the
exact failure modes from "Why this matters" without a Tauri runtime.

Run:
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::round_artifacts`
→ all pass, including these three new tests.

## Done criteria

ALL must hold:

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::round_artifacts` exits 0; the three new tests exist and pass.
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::llm::turn_runner` exits 0.
- [ ] Every immediate `LLM_TOOL_RESULT` emit + `push_tool_message` site marks its index emitted; phase 3 and B3 backfill both use `ToolResultState` and an index cannot emit twice.
- [ ] A stored-but-unemitted result is emitted by backfill with its real content; only indices with no result get `[cancelled]`.
- [ ] `cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` exits 0.
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0.
- [ ] No files outside the in-scope list are modified (`git status --short`).
- [ ] `plans/README.md` status row for plan 004 updated.

## STOP conditions

Stop and report back (do not improvise) if:

- The code at the locations in "Current state" does not match the excerpts
  (the codebase has drifted since this plan was written).
- There is an additional tool-result emit path in `turn_runner.rs` that
  cannot be mapped cleanly to an index; report it instead of guessing.
- An existing test expects duplicate/partial tool backfill behavior that
  contradicts the exact-once invariant; report the test instead of weakening
  the invariant.
- A step's verification fails twice after a reasonable fix attempt.
- The fix appears to require touching an out-of-scope file.

## Maintenance notes

- Any new tool-result emission path in the main loop must mark its index in
  `ToolResultState` immediately after emitting/pushing. Missing that mark is
  exactly the bug this plan fixes.
- The invariant is: at the end of a round, every `tool_call` index has exactly
  one `role:"tool"` message and one `LLM_TOOL_RESULT` event, even when the
  cancellation fires between any two phases.
- Reviewers should scrutinize the placement of `mark_emitted`: it must happen
  after the event/push completes, and `take_for_*` must never return an index
  twice.
