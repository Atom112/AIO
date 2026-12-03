# Plan 002: Surface ask_user expiry, fix stale send targets, and the chat-frontend correctness batch

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/commands/llm/tasks.rs src-tauri/src/core/events.rs src/core/api/events.ts src/features/chat/ChatPage.tsx src/features/chat/hooks/chatEventListeners.ts src/features/chat/components/ChatInterface.tsx src/features/chat/utils/topicActions.ts src/core/store/collab.ts src/Layout.tsx src/core/i18n/locales`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M (six S-sized fixes)
- **Risk**: LOW-MED
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

Six small, high-confidence correctness bugs in the chat frontend, all
user-visible, all independently verifiable:

1. **(F1) Dead ask_user bubbles block the question queue forever.** The
   backend times out pending questions after 10 minutes but emits no event;
   the frontend renders only `pendingQuestions[0]` and clears the queue
   nowhere except per-request resolution. After a timeout (or a stop), the
   dead bubble sits at the queue head and hides every later question.
2. **(F2) A send that spans the vision-analysis await can land in the wrong
   topic while answering from another.** `asstId`/`topicId` are captured
   before the multi-second vision LLM call and then used for persistence and
   stream keying, while message assembly re-reads the (possibly switched)
   current topic.
3. **(F3) Scroll-triggered "load earlier" silently dies** when the sentinel
   div remounts (topic toggles), because the IntersectionObserver is bound
   once in `onMount`.
4. **(F4) Every chat-persistence failure is swallowed** (`console.error`
   only); users lose turns on crash with zero indication.
5. **(F5) Rapid topic switches can show the wrong collab room** — stale
   async results applied unconditionally.
6. **(F6) The global stream listeners have no double-registration guard** —
   every sibling installer has one; an HMR remount or future error boundary
   re-registers all 18 listeners and double-applies every chunk.

## Current state

Files and their roles (all paths repo-relative; frontend under `src/`,
backend under `src-tauri/src/`):

- `src-tauri/src/commands/llm/tasks.rs` — the `ask_user` tool. The 10-minute
  safety-valve timeout removes the pending request and returns WITHOUT
  emitting any event:

```rust
// src-tauri/src/commands/llm/tasks.rs:515-527 (timeout arm)
Err(_) => {
    pending.remove(&request_id);
    // ← no event emitted here; the approval path emits `tool-approval-expired`
```

Read the full `select!` (lines ~505-560) first; also note the
`respond_agent_question` command (~577-580) returns
"Question request does not exist or has expired" for dead ids.

- `src-tauri/src/core/events.rs` + `src/core/api/events.ts` — the two-sided
  event-name registry (kebab-case, guarded by
  `src/core/api/events.test.ts`). `toolApprovalExpired` exists; no
  question-expired event does. Registering an event on both sides is a
  hard repo rule (AGENTS.md "Event contract").

- `src/features/chat/hooks/chatEventListeners.ts` (~1127 lines) — the 18
  global stream listeners, registered from `src/Layout.tsx:115` in `onMount`
  with no guard:

```typescript
// src/Layout.tsx:115
registerChatStreamListeners();
```

```typescript
// src/features/chat/hooks/chatEventListeners.ts:876-899 — question listener
// only appends to pendingQuestions; no removal path
```

Contrast the guarded sibling installers:

```typescript
// src/core/store/chat.ts:97-100
let mcpListenersInstalled = false;
// ...
if (mcpListenersInstalled) return;
mcpListenersInstalled = true;
```

(Same pattern in `src/core/store/cloud.ts:138-150` and
`src/core/store/collab.ts:526-529`.)

The `llmCompression` handler (~line 786-792) currently does a
full-assistant save (`saveSingleAssistantToBackend(assistant_id)`) — the
exact UI-thread deep-clone pattern the repo's own H-2 note documents as
the cause of the Windows "not responding" freeze
(`src/core/store/chat.ts:349-357`). It only mutates topic-level fields
(`summary`, `contextTrimCount`), so the topic-core save is sufficient.
**Fix this too** (call it F7): replace with
`saveTopicCoreToBackend(assistant_id, topic_id)`.

- `src/features/chat/ChatPage.tsx` — the send path. Ids captured at ~570,
  vision await, re-read guard only for message assembly:

```typescript
// src/features/chat/ChatPage.tsx:570-585
const asstId = currentAssistantId();
const topicId = currentTopicId();
if (!asstId || !topicId) return;
// ... await resolveOutgoingContent(...)   ← multi-second vision call
// Re-read after the vision await: the user may have switched topic/assistant meanwhile
const currentAsst = currentAssistant();
const currentTopic = activeTopic();
if (!currentAsst || !currentTopic) return;
```

Then ~619 `await appendMessage(topicId, ...)` (OLD topic), ~624-661 store
append with stale ids, ~683 `callLlmStream(..., asstId, topicId, ...)`.

- `src/features/chat/components/ChatInterface.tsx` — observer bound once
  (~491-496), sentinel inside `<Show when={props.activeTopic}>` (~581-584):

```tsx
// src/features/chat/components/ChatInterface.tsx:491-496
if (topSentinelRef) io.observe(topSentinelRef);
onCleanup(() => io.disconnect());
```

```tsx
// src/features/chat/components/ChatInterface.tsx:581-584
<Show when={props.activeTopic}>
  {/* Load-earlier sentinel: always mounted so the IntersectionObserver keeps a
      stable target; the button is only shown when older pages exist */}
  <div ref={topSentinelRef} />
```

(The comment says "always mounted" — but the `Show` makes it conditional.
The intent was always-mounted; honor the comment, not the bug.)

- `src/features/chat/utils/topicActions.ts:49-56` — `handleStopGeneration`
  clears `setPendingApprovals([])` only; never `setPendingQuestions`.

- `src/core/store/collab.ts:104-131` — `refreshCollabRoom` sets
  `trackedTopicId = threadId` BEFORE the await and applies results
  unconditionally after:

```typescript
// src/core/store/collab.ts:104-131
export async function refreshCollabRoom(threadId: string | null): Promise<void> {
  trackedTopicId = threadId;
  stopPendingPoll();
  // ...
  const room = await cloudCollabRoom(threadId);
  setCollabRoom(room);            // ← unconditional; no epoch check
```

The repo already has the correct pattern — `devicePollGeneration` in
`src/core/store/cloud.ts:218-227`. Reuse the idea.

- `src/core/store/chat.ts:336-346` — the swallowing catches:
  `saveSingleAssistantToBackend` (~340-346), `saveTopicCoreToBackend`
  (~361-367), `persistMessagesIncrementally` (~386-389, `.catch(console.error)`).

Repo conventions that apply:

- **i18n is mandatory**: every user-facing string via `t()` from
  `core/i18n`; keys must exist in BOTH `src/core/i18n/locales/zh-CN.json`
  and `en-US.json` with identical `{{placeholders}}`
  (`npm run check:i18n` enforces parity).
- **Event contract**: new backend→frontend event names are kebab-case,
  registered in BOTH `src-tauri/src/core/events.rs` AND
  `src/core/api/events.ts`; payload type goes in
  `src/core/api/streamPayloads.ts` with a comment naming the backend struct
  (`src/core/api/events.test.ts` guards the two-sided parity).
- SolidJS: `createSignal` for local state; functional store updates
  (`setDatas('assistants', a => a.id === id, ...)`); no `any` in new code.
- Error surfaces: toasts exist in the chat UI (`showToast(...)` — grep its
  import sites in ChatPage.tsx for the pattern).

## Commands you will need

| Purpose               | Command                                                                    | Expected on success |
| --------------------- | -------------------------------------------------------------------------- | ------------------- |
| Typecheck             | `npm run typecheck`                                                        | exit 0              |
| Lint                  | `npm run lint`                                                             | exit 0              |
| Frontend unit tests   | `npm run test:unit`                                                        | all pass            |
| i18n parity           | `npm run check:i18n`                                                       | exit 0              |
| Event-parity test     | `npx vitest run src/core/api/events.test.ts`                               | pass                |
| Rust tests (tasks.rs) | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml ask_user`         | pass                |
| Rust clippy           | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |

## Scope

**In scope**:

- `src-tauri/src/commands/llm/tasks.rs` (emit expiry event)
- `src-tauri/src/core/events.rs`, `src/core/api/events.ts`,
  `src/core/api/streamPayloads.ts` (register `agent-question-expired`)
- `src/features/chat/hooks/chatEventListeners.ts` (question-expired
  listener, compression save swap, registration guard)
- `src/features/chat/ChatPage.tsx` (stale-id guard)
- `src/features/chat/components/ChatInterface.tsx` (sentinel re-bind)
- `src/features/chat/utils/topicActions.ts` (clear pendingQuestions on stop)
- `src/core/store/collab.ts` (epoch guard)
- `src/core/store/chat.ts` (surface persistence failures — a signal + toast
  hook, minimal)
- `src/core/i18n/locales/zh-CN.json`, `en-US.json` (new keys, if any)
- Tests: extend `src/core/api/events.test.ts` only if its table needs the
  new event (it should pick it up automatically — verify); new/updated tests
  colocated where the repo puts them (`src/**/*.test.ts`).

**Out of scope**:

- `src-tauri/src/core/state.rs` (`PendingAgentQuestions` mechanics stay).
- Any change to ask_user timeout DURATION (10 min stays).
- The persisted-messages write-serialization race (separate plan).
- `src/features/harness/**` (harness has its own listeners).

## Git workflow

- Branch: `dev-fix-chat-frontend-batch` from `dev`.
- Commit per fix (F1..F7) or one commit if they land together; Conventional
  Commits, English subject, imperative, ≤72 chars. Example:
  `fix(chat): clear dead ask-user bubbles on expiry and stop`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1 (F1): Emit `agent-question-expired` on the timeout and stop paths

1. In `src-tauri/src/core/events.rs`, add the constant next to the existing
   approval-expired one (read the file first; follow its naming/style):
   `pub const AGENT_QUESTION_EXPIRED: &str = "agent-question-expired";`
   (match the exact constant style used there).
2. In `src-tauri/src/commands/llm/tasks.rs`, in the timeout arm (~520) AND
   the token-cancelled arm (~516), emit the event before returning, with the
   `request_id` payload. Look at how `tool-approval-expired` is emitted
   (grep `tool_approval_expired` / `TOOL_APPROVAL_EXPIRED` in
   `src-tauri/src/commands/mcp.rs` or the approval module) and copy the
   emitter pattern (window/app handle, payload struct, `serde(rename_all =
"camelCase")`).
3. In `src/core/api/events.ts`, add the matching constant
   (`agentQuestionExpired: 'agent-question-expired'` — follow the file's
   existing shape).
4. In `src/core/api/streamPayloads.ts`, add the payload type (requestId:
   string) with a comment naming the backend struct.
5. In `chatEventListeners.ts`, add a listener for it that removes the
   matching entry from `pendingQuestions` (mirror how approvals do it —
   find the `toolApprovalExpired` listener in the same file).
6. In `topicActions.ts` `handleStopGeneration`, add
   `setPendingQuestions([]);` next to `setPendingApprovals([]);`
   (import from the store barrel like the approvals setter).

**Verify**: `npx vitest run src/core/api/events.test.ts` → pass (the
two-sided test should auto-cover the new event; if it fails, the names
don't match on both sides — fix before proceeding).
**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml ask_user`
→ pass.

### Step 2 (F2): Guard the send path against topic/assistant switch

In `src/features/chat/ChatPage.tsx`, after the re-read (~583-585), compare
ids and bail out — the user's input is still in the composer at that point
(nothing lost):

```typescript
const currentAsst = currentAssistant();
const currentTopic = activeTopic();
if (!currentAsst || !currentTopic) return;
// The user switched topic/assistant during the vision await: sending now would
// persist the reply into the old topic while assembling from the new history.
// Bail — the composer still holds the input (it is cleared only after the send
// commits), so nothing is lost.
if (currentAsst.id !== asstId || currentTopic.id !== topicId) return;
```

Check first where the input is actually cleared (grep `setUserInput('')` /
input reset in the send flow) and confirm the comment's claim; if input is
cleared earlier, instead re-target `asstId`/`topicId` to the re-read values
and use the new pair consistently for `appendMessage`, store append, and
`callLlmStream`. State which variant you implemented in the commit body.

**Verify**: `npm run typecheck` → exit 0.

### Step 3 (F3): Re-bind the observer when the sentinel (re)mounts

In `src/features/chat/components/ChatInterface.tsx`, replace the
one-shot `io.observe(topSentinelRef)` in `onMount` with a
`createEffect` keyed on the element:

```tsx
createEffect(() => {
  const el = topSentinelRef;
  if (el) io.observe(el);
  onCleanup(() => io.disconnect()); // disconnect detaches el only; observer stays usable
});
```

Keep the outer observer creation in `onMount` (one observer for the
component lifetime). Read SolidJS semantics before choosing: the simplest
correct variant is `onCleanup(() => io.unobserve(el))` inside the effect —
pick whichever compiles cleanly with one observer and per-element
observe/unobserve. Alternative accepted shape: hoist the sentinel `<div>`
OUT of the `<Show when={props.activeTopic}>` so it is always mounted
(honoring the existing comment) — then the current one-shot bind is
correct. Choose ONE; note the choice in the commit.

**Verify**: `npm run typecheck && npm run lint` → exit 0.

### Step 4 (F4): Surface persistence failures

In `src/core/store/chat.ts`, add a module-level signal (follow the file's
existing signal exports):

```typescript
const [persistenceError, setPersistenceError] = createSignal<string | null>(null);
export { persistenceError, setPersistenceError };
```

In the three swallowing catches (`saveSingleAssistantToBackend`,
`saveTopicCoreToBackend`, `persistMessagesIncrementally`), call
`setPersistenceError(message)` alongside the existing `console.error` (keep
the console log). In ONE consumer — the chat status area — render it
briefly. Find the minimal existing surface: `ChatInterface.tsx` already
renders transient statuses (`showToast` usages in ChatPage.tsx show the
pattern); simplest compliant option is a `createEffect` in ChatPage that
shows a toast when `persistenceError()` turns non-null and then clears it.
All strings via `t()` — add keys (e.g. `chat.persistFailed`) to BOTH locale
files with identical placeholders (none needed).

**Verify**: `npm run check:i18n` → exit 0; `npm run test:unit` → pass.

### Step 5 (F5): Epoch-guard `refreshCollabRoom`

In `src/core/store/collab.ts`, after EVERY await inside
`refreshCollabRoom` (the `cloudCollabRoom` call and the
`refreshCollabParticipants` call), bail if the tracked id moved on:

```typescript
const room = await cloudCollabRoom(threadId);
if (trackedTopicId !== threadId) return; // a newer switch superseded this fetch
```

Apply the same check inside `startPendingPoll`'s callback if it also
applies state (read it first; guard only the paths that call
`setCollabRoom`/`setCollabStatus`/`setCollabParticipants`).

**Verify**: `npm run typecheck` → exit 0.

### Step 6 (F6 + F7): Registration guard + compression save swap

1. In `src/features/chat/hooks/chatEventListeners.ts`, add the module-level
   guard mirroring `chat.ts:97`:

```typescript
let streamListenersInstalled = false;

export function registerChatStreamListeners(): Promise<UnlistenFn>[] {
  if (streamListenersInstalled) return [];
  streamListenersInstalled = true;
  // ...existing body
}
```

2. In the `llmCompression` handler (~786-792), replace
   `saveSingleAssistantToBackend(assistant_id)` with
   `saveTopicCoreToBackend(assistant_id, topic_id)` (both are exported from
   the store barrel — check imports at the top of the file).

**Verify**: `npm run test:unit` → pass (no listener-count assertions exist
that could break, but the suite must stay green).

### Step 7: Full gate

**Verify**:

- `npm run typecheck && npm run lint` → exit 0
- `npm run test:unit` → all pass
- `npm run check:i18n` → exit 0
- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass

## Test plan

- F1: extend `src/core/api/events.test.ts` coverage implicitly (parity
  test). If the repo has a task/test module for ask_user, add a Rust test
  asserting the timeout emits the event (mock window emitter is NOT
  available — if no test seam exists, skip the Rust test and note it).
- F2/F3/F5/F6: logic-level vitest only if a pure function can be extracted
  (e.g. the epoch guard) — otherwise rely on typecheck + manual verification
  notes in the PR body. Do NOT write component-render tests (repo has none —
  vitest config is node-environment only).
- F4: unit-test the signal setter/clearer if trivially extractable;
  otherwise the i18n parity check + typecheck is the gate.

## Done criteria

ALL must hold:

- [ ] `grep -n "agent-question-expired" src-tauri/src/core/events.rs src/core/api/events.ts` returns matches in BOTH files
- [ ] `grep -n "setPendingQuestions(\[\])" src/features/chat/utils/topicActions.ts` returns a match
- [ ] `grep -n "streamListenersInstalled" src/features/chat/hooks/chatEventListeners.ts` returns matches
- [ ] `grep -n "saveSingleAssistantToBackend(assistant_id)" src/features/chat/hooks/chatEventListeners.ts` returns NO match in the llmCompression handler (other call sites may legitimately remain)
- [ ] `npm run typecheck && npm run lint && npm run test:unit && npm run check:i18n` all exit 0
- [ ] `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `git status` shows only in-scope files
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- The event parity test fails after registering the event on both sides
  (naming or registry shape differs from this plan's assumption).
- The input-clearing location in ChatPage makes the F2 "bail" variant lose
  user input (then implement the re-target variant — but if BOTH variants
  look wrong, stop).
- `pendingQuestions` is not a plain signal array with a `setPendingQuestions`
  setter (store shape differs — re-read `src/core/store/chat.ts` first).
- Any in-scope file drifted (drift check at top).

## Maintenance notes

- F1's event follows the approval-expired precedent; if ask_user ever gets
  a configurable timeout, the event should carry the reason.
- F2 chose bail-over-retarget if the composer indeed still holds input;
  revisit if the send flow starts clearing input earlier.
- F4's signal is deliberately minimal (last error, not a queue); if usage
  stats later want persistence-failure counts, extend the signal into a
  counter instead of adding a second mechanism.
- Reviewer focus: the i18n keys and the two-sided event registration —
  those are the gate-enforced contracts.
