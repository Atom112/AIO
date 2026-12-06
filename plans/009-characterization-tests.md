# Plan 009: Characterization tests for the agent turn loop, the chat stream-event reducer, and cloud apply

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/commands/llm src/features/chat/hooks/chatEventListeners.ts src-tauri/src/commands/cloud`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1 (prerequisite for plan 010)
- **Effort**: L
- **Risk**: LOW (tests only — with one small refactor extraction in the
  frontend, noted below)
- **Depends on**: none
- **Category**: tests
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

The three highest-risk orchestration layers in the app have zero executed
coverage:

1. **The agent turn loop** (`commands/llm/turn_runner.rs`, 1307 lines) —
   the feature the app exists for. Its test module covers only
   `resolve_subagent_concurrency` (2 tests). Round sequencing, cancellation,
   tool-result backfill, checkpoint emission: untested. Round-trip bugs are
   caught 18 layers away in the FRONTEND (after persistence) if at all.
2. **The chat stream-event reducer** (`chatEventListeners.ts`, 1127 lines,
   18 global listeners) — the CHAT-7/CHAT-9 batching logic (per-stream
   batch maps, flush-time message re-resolution after compaction trim,
   produce-based in-place mutation) is inline and unexported; zero test
   file. The harness sibling DID export its reducer
   (`harnessEventListeners.ts:335-336`, "for unit tests") and has tests —
   the pattern exists in-repo.
3. **Cloud apply/conflict** (`commands/cloud/apply.rs` + client) — the
   sync engine that mutates shared conversation state; zero tests (only
   collab.rs wire-contract tests and outbox tests exist).

These tests are the prerequisite for plan 010 (delegation/cancellation
bug fixes in the same files): without them, those fixes regress silently.

**Characterization, not specification**: the tests pin CURRENT behavior,
including behaviors that may be accidental. That is deliberate — the point
is a safety net, not an endorsement. Where current behavior is ambiguous,
test what the code does and mark the test `// CHARACTERIZATION:` with one
line noting the observed shape.

## Current state

Files and roles:

- `src-tauri/src/commands/llm/turn_runner.rs` — `AgentTurnRunner::run()`
  (line ~101): the per-round loop. Phases per round: stream LLM response
  (phase 1), dispatch tools — parallel read-only via `FuturesUnordered`,
  serial mutating (phase 2, ~940-1040), backfill `role:tool` messages in
  index order (phase 3, ~1038-1070), context-budget compression (~1075-1107),
  per-round checkpoint save (~1108-1136). Epilogue: handoff doc on
  incomplete, finalize_checkpoints, StreamManager remove_own (~1200-1230).
  Existing tests: `mod tests` at ~1287-1318 (concurrency knob only).
- `src-tauri/src/commands/llm/mod.rs` — `run_agent_turn_inner` (~1596-1630)
  wraps the runner in `AssertUnwindSafe(...).catch_unwind()` (LOOP-6) and
  registers with StreamManager. Tests ~1163-1205 (resume seeding only).
- `src-tauri/src/commands/llm/tool_dispatch.rs` — `is_parallel_safe`,
  `classify_outcome`, `ToolFailureBreaker` (pure-ish helpers — read them;
  they may be directly testable without extraction).
- `src-tauri/src/commands/cloud/collab.rs:795-810` — `spawn_stub`: a
  local-HTTP stub-server helper with tokio, proven by 3 existing tests.
  THIS IS THE KEY TOOL for the loop test.
- `src/features/chat/hooks/chatEventListeners.ts` — 18 listeners in
  `registerChatStreamListeners()` (line 62); the batching core:
  `StreamBatch` interface + `streamBatches` Map + `FLUSH_MS = 80` +
  `pushToBatch`/`flushStreamBatch` (~62-194) + `appendTimelineStep`
  (~91-115). All inline closures — NOT exported.
- `src/features/harness/hooks/harnessEventListeners.ts:335-336` — the
  export-for-tests precedent:

```typescript
// harnessEventListeners.ts — exports handleHarnessEvent explicitly for unit tests
```

with `harnessEventListeners.test.ts` colocated (reducer-level vitest).

- `src-tauri/src/commands/cloud/apply.rs` (~18KB) — op application +
  conflict resolution. `outbox.rs` has 4 tests; apply.rs/client.rs/mod.rs
  have none.

Repo conventions that apply:

- Rust: inline `#[cfg(test)]`; async tests `#[tokio::test]`; the repo
  already uses `#[tokio::test(start_paused = true)]` (state.rs:261) and
  the re-exec-test-binary-as-fixture pattern (sandbox.rs:746-794).
- Frontend: vitest, node environment, colocated `*.test.ts`, NO component
  rendering (vitest.config.ts comment says so) — reducer-level tests with
  injected mocks only (see `harnessEventListeners.test.ts` for the shape
  and the tauri-mocking approach used by e.g.
  `src/features/chat/utils/sendMessagePrep.test.ts`).
- Tests must be deterministic: no real network (stub servers only), no
  real timers where avoidable.

## Commands you will need

| Purpose        | Command                                                                         | Expected on success |
| -------------- | ------------------------------------------------------------------------------- | ------------------- |
| Loop tests     | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml turn_runner`           | new tests pass      |
| Cloud tests    | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml cloud::`               | new tests pass      |
| Frontend tests | `npx vitest run src/features/chat/hooks/chatEventListeners.test.ts`             | new tests pass      |
| Full suites    | `npm run test:unit` / `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` | all pass            |
| Clippy         | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`      | exit 0              |

## Scope

**In scope**:

- `src-tauri/src/commands/llm/turn_runner.rs` (test module only — UNLESS
  Step 1's seam extraction is required, then the minimal extraction)
- `src/features/chat/hooks/chatEventListeners.ts` (extract + export the
  reducer; listeners stay registered in Layout)
- `src/features/chat/hooks/chatEventListeners.test.ts` (create)
- `src-tauri/src/commands/cloud/apply.rs` (test module)
- New test-only helper files under `src-tauri/src/commands/cloud/` or
  `commands/llm/` if cleaner (e.g. a `#[cfg(test)]` stub module)

**Out of scope**:

- Any behavior change in the audited modules (if a test reveals a bug,
  write the test to pin CURRENT behavior, mark it `// CHARACTERIZATION
(known defect): ...`, and list it in the report — do not fix here).
- `subagents.rs` internals (covered indirectly via loop tests only).
- The harness event listeners (already tested).
- Frontend rendering tests.

## Git workflow

- Branch: `dev-test-characterization` from `dev`.
- One commit per area (loop / reducer / cloud). Conventional Commits:
  `test(llm): characterize the agent turn loop with a stub provider`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Stub-provider loop test for `turn_runner`

1. Read `spawn_stub` in `src-tauri/src/commands/cloud/collab.rs:795-810`
   and its 3 uses (~801-1000) — copy the helper (or extract it into a
   `#[cfg(test)]` shared module if collab's is private; prefer a copy in
   the new test module over touching collab.rs).
2. Read how the loop consumes the provider SSE stream:
   `super::client::streaming_http_client_pinned` (imported at
   turn_runner.rs:27) — find the exact request/response shapes the loop
   expects (grep the stream-event parsing — likely in
   `plugins/provider/openai_compat.rs` or `plugins/llm.rs`). The stub must
   serve OpenAI-compatible SSE chunks: content deltas, a `finish_reason`,
   then on the second round a `tool_calls` response, then a final plain
   response. Copy the exact JSON shapes from the provider plugin's tests
   (they exist — grep `tool_calls` in `plugins/provider/*_test*` or the
   inline test modules).
3. Constructing `AgentTurnRunner` directly needs a `Window`/`AppHandle` —
   READ the struct (turn_runner.rs:56-96) and how
   `run_agent_turn_inner` builds it. If a real `AppHandle` is unavailable
   in tests, the alternative seam is `run_agent_turn_inner` with a
   mocked-app harness — check whether the repo has ANY test constructing
   `tauri::AppHandle` (grep `tauri::test` / `mock_app`). If NONE exists
   and the loop cannot run without one, STOP and report — the fallback is
   extracting the provider-round core behind a seam, which is a design
   decision for the maintainer.
4. Write the characterization tests (in turn_runner.rs's test module or a
   sibling `#[cfg(test)] mod turn_runner_tests`):
   - **T1 happy path, 2 rounds**: round 1 returns text + one tool call
     (`read_file` on a temp file), round 2 returns final text. Assert:
     messages_for_api sequence (user → assistant-with-tool_calls →
     role:tool → assistant-final), checkpoint rows written per round,
     usage rows, done event emitted once.
   - **T2 cancel mid-round-2**: cancel the token after round 1's tool
     call dispatched. Assert: epilogue runs, checkpoint finalized
     (terminal status), partial content preserved (resume seed
     semantics), no panic.
   - **T3 breaker**: tool returns error N times (ToolFailureBreaker
     threshold — read `classify_outcome`/`ToolFailureBreaker` first for
     the actual limit). Assert the loop stops dispatching and reports.
   - **T4 round cap**: provider always returns tool calls; assert the
     loop terminates at the round cap (find the cap constant).
     Each assertion on observable outputs only (DB rows, emitted events via
     a captured sink, returned/finalized state) — never on internals you
     must re-implement.
5. Events: `window.emit` needs the Window — if using a mock app, events
   land in the mock's listener registry (tauri's test harness supports
   this if it exists in the repo's tauri version). Otherwise assert via
   DB side effects only and skip event assertions.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml turn_runner`
→ all new tests pass.

### Step 2: Extract and test the stream-event reducer

1. In `chatEventListeners.ts`, extract the batching core into an exported
   function WITHOUT changing its behavior. Target shape (adapt to the
   real closure structure):

```typescript
export interface StreamBatchState { /* the current StreamBatch fields */ }
export function createStreamBatchState(): StreamBatchState { /* the Map + timer plumbing */ }
export function applyStreamEvent(
  state: StreamBatchState,
  event: { event: string; payload: unknown },
  deps: { setDatas: /* the setter */; t: typeof t; now: () => number },
): void { /* the listener bodies, minus the listen() wrappers */ }
```

The listeners in `registerChatStreamListeners` become thin wrappers
calling `applyStreamEvent`. Keep the SAME 80ms flush (timers injectable
via deps for tests — pass `setTimeout` or a fake).
IMPORTANT: this is a mechanical extraction; if the closures capture too
much state to extract cleanly in <150 lines of diff, extract ONLY the
pure parts (batch map ops, the message re-resolution at flush) and test
those — a partial extraction that preserves behavior beats a big
rewrite. State clearly what was extracted. 2. Create `chatEventListeners.test.ts` modeled on
`src/features/harness/hooks/harnessEventListeners.test.ts` (read it
first for the mock-store approach). Tests:

- **R1** interleaved streams keep separate batches (CHAT-7): two
  streams' chunks alternate; each batch appends only its own
  messageId's content.
- **R2** flush re-resolves the message id after a compaction trim
  (CHAT-7 note): batch targets a message that has moved index; flush
  still finds it by id (and drops safely if gone).
- **R3** reasoning + content share one flush (CHAT-9): both accumulate
  and land in one setDatas call.
- **R4** `llm-tool-result` persists only the hit message id.
- **R5** subagent done flushes pending delta batches first (the H-1
  behavior).
  Mock `setDatas` with a plain recorder; use vi.useFakeTimers() to drive
  the 80ms flush deterministically.

**Verify**: `npx vitest run src/features/chat/hooks/chatEventListeners.test.ts`
→ all pass; `npm run test:unit` → all pass (no regression from the
extraction); `npm run typecheck` → exit 0.

### Step 3: Characterize cloud `apply.rs`

1. Read `apply.rs` fully + `outbox.rs`'s 4 tests (fixture approach:
   in-memory or temp-file SQLite). Read `collab.rs`'s stub usage for the
   client-shape tests.
2. Tests in `apply.rs`'s (new) `#[cfg(test)]` module, using the same
   temp-DB fixture approach as outbox's tests:
   - **A1** op sequence add→edit→delete applies in order; final state
     matches; outbox tombstone/ordering invariants hold.
   - **A2** conflict branch: same entity edited on two devices (version
     mismatch) — pin whatever the current resolution is (last-writer-wins
     with base_version CAS, or rejection) — CHARACTERIZATION marker on
     the ambiguous parts.
   - **A3** reorder + edit of the same thread in one batch.
   - **A4** idempotent replay: applying the same batch twice does not
     duplicate (server cursor semantics — read how the cursor guards).
3. If apply.rs functions require an `AppHandle`, apply the same decision
   rule as Step 1.3 (find the seam or STOP for that part).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml cloud::`
→ all pass.

### Step 4: Full gate

**Verify**: `npm run verify` → all pass. Clippy clean on any extraction.

## Test plan

- The tests ARE the deliverable: T1-T4 (loop), R1-R5 (reducer), A1-A4
  (apply). All deterministic (stub server, fake timers, temp DBs).
- Known defects discovered during characterization get pinned with
  `// CHARACTERIZATION (known defect)` markers and listed in the report —
  they become inputs to plan 010.

## Done criteria

ALL must hold:

- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml turn_runner` runs ≥3 new tests, all passing
- [ ] `src/features/chat/hooks/chatEventListeners.test.ts` exists with ≥4 tests passing
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml cloud::` runs ≥3 new apply tests, all passing
- [ ] `npm run verify` exits 0
- [ ] No behavior change in the audited modules (the only non-test diff is the Step 2 extraction — behavior-preserving)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- No `tauri::AppHandle` test seam exists in the repo's tauri version and
  the loop cannot be driven without one (report what you found — the fix
  direction is a seam extraction that needs maintainer sign-off).
- The Step 2 extraction cannot preserve behavior in a small diff (then
  extract only the pure parts and report what remains untested).
- The stub cannot reproduce the provider's SSE shape for tool_calls (find
  the provider's own tests first; if none exist, copy the shape from the
  provider plugin's parser code and note the source).
- An apply.rs behavior turns out to be nondeterministic (ordering by
  timestamp, etc.) — pin it with generous assertions and flag it.

## Maintenance notes

- These tests are plan 010's safety net: delegation/cancellation fixes
  MUST keep T1-T4 green (or update them deliberately with rationale when
  fixing the pinned defect).
- The `applyStreamEvent` extraction becomes the reducer contract — future
  listeners should be added as events it handles, not new inline closures.
- CHARACTERIZATION markers: grep them in 6 months — anything still marked
  is either fixed (delete marker, tighten test) or endorsed (promote to a
  plain comment).
