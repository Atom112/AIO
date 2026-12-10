# Plan 031: Surface user-action failures in MemoryPanel, ToolApprovalBubble, MessageBubble, ProblemsPanel

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src/features/chat/components/MemoryPanel.tsx src/features/chat/components/ToolApprovalBubble.tsx src/features/chat/components/MessageBubble.tsx src/features/chat/components/ProblemsPanel.tsx src/core/i18n/locales/en-US.json src/core/i18n/locales/zh-CN.json`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P1
- **Effort**: S–M
- **Risk**: LOW
- **Depends on**: plan 030 (both touch `MessageBubble.tsx`; 030 is
  type-only, land it first so this diff is behavior-only)
- **Category**: bug
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

Direct user actions currently fail with zero feedback or — worse — with the
UI proceeding as if they succeeded:

1. MemoryPanel: eight mutations (edit/pin/archive/delete/reindex/…) swallow
   errors with `catch { // Ignore }`; a failed delete looks identical to
   success.
2. ToolApprovalBubble: if `respondToolApproval` throws, `finally` still
   removes the bubble — the user believes they approved while the backend
   never received the decision and the agent turn stalls.
3. MessageBubble: message delete fails → console.error only → local store
   removes the message anyway → reload resurrects it (state divergence).
4. ProblemsPanel: `openFileInEditor` catch is literally commented "Fail
   silently" — the click does nothing with no signal.

The repo's own rule (AGENTS.md): no silent swallowing; error messages are
exempt from UI-copy restraint. Each file already contains the correct
pattern to copy.

## Current state

- `src/features/chat/components/MemoryPanel.tsx` — the eight swallowed
  catches at `:166` (consolidate), `:187` (extractGraph), `:334` (editFact),
  `:343` (togglePin), `:353` (archiveFact), `:364` (deleteFact),
  `:380` (toggleVersions), `:399` (reindex). Exemplar in the same file
  (`doCodeIndex`, `:226-236`):
  ```ts
  } catch {
    setNotice(t('project.memoryPanel.codeIndexFail'));
  } finally {
  ```
  The panel renders `notice()` at `:912-913`. The load-path catches
  (`loadStats`/`loadList`, commented "DB not created yet") are legitimately
  expected-empty — leave them.
- `src/features/chat/components/ToolApprovalBubble.tsx:34-72` — three
  handlers (`handleApprove`, `handleAlwaysAllow`, `handleReject`) all:
  ```ts
  try {
    await respondToolApproval(...);
    props.onDecision?.(...);
  } catch (e) {
    console.error('Failed to send approval result:', e);
  } finally {
    props.onResolved(props.approval.approvalId);
  }
  ```
  `onResolved` (wired in `ChatPage.tsx:1096`) removes the bubble from
  `pendingApprovals`. `AgentQuestionBubble.tsx:66-81` has the identical
  pattern (`handleSubmit`/`handleSkip`) — fix it the same way in this plan.
- `src/features/chat/components/MessageBubble.tsx:455-473` and `:529-547` —
  both delete handlers:
  ```ts
  try {
    await deleteTopicMessage(tId, msg.id!);
  } catch (e) {
    console.error('Failed to delete message:', e);
  }
  setDatas(... filter removes from history regardless ...);
  ```
- `src/features/chat/components/ProblemsPanel.tsx:38-44`:
  ```ts
  async function openFileInEditor(filePath: string) {
    try {
      await openProjectDirectory(filePath);
    } catch {
      // Fail silently
    }
  }
  ```
- i18n: keys must be added to BOTH `src/core/i18n/locales/en-US.json` and
  `zh-CN.json` with identical placeholder sets (`npm run check:i18n`
  enforces). Existing family: `project.memoryPanel.codeIndexFail`
  ("Code indexing failed: check embedding config"),
  `chat.persistFailed` ("Failed to save the conversation; recent messages may
  not be stored.").
- Toast infra: `src/shared/components/Toast.tsx` exposes
  `useToast(defaultMs)` + `showToast(message, ok)`; `ChatPage.tsx:878` is a
  use-site exemplar. `reportError(key, error)` in `src/core/i18n/index.ts:79`
  logs + returns `t(key)`.

## Commands you will need

| Purpose    | Command               | Expected on success |
| ---------- | --------------------- | ------------------- |
| i18n parity| `npm run check:i18n`  | exit 0              |
| Typecheck  | `npm run typecheck`   | exit 0              |
| Lint       | `npm run lint`        | exit 0              |
| Tests      | `npm run test:unit`   | all pass            |
| Gates      | `npm run check:gates` | exit 0              |

## Scope

**In scope**:

- `src/features/chat/components/MemoryPanel.tsx`
- `src/features/chat/components/ToolApprovalBubble.tsx`
- `src/features/chat/components/AgentQuestionBubble.tsx`
- `src/features/chat/components/MessageBubble.tsx`
- `src/features/chat/components/ProblemsPanel.tsx`
- `src/core/i18n/locales/en-US.json`, `src/core/i18n/locales/zh-CN.json`

**Out of scope**:

- `src/core/store/collab.ts` / `cloud.ts` blanket catches — plan 034.
- MemoryPanel load-path catches (`loadStats`, `loadList`, `doCodeStatus`).
- Any backend command changes.

## Git workflow

- Branch: `advisor/031-user-action-error-surface`
- Commit: `fix(chat): surface user-action failures in memory panel, approvals, message delete, problems panel`
- Do NOT push.

## Steps

### Step 1: MemoryPanel — route eight catches through `setNotice`

For each of the eight swallowed catches, follow the in-file `doCodeIndex`
pattern. Add one shared i18n key per action family (do not invent eight
distinct messages where one generic key serves; these are retryable panel
operations):

- `project.memoryPanel.actionFail` — "Operation failed: {action}" /
  "操作失败：{action}"? No — keep it concrete per the panel's existing style
  but collapse to three keys:
  - `project.memoryPanel.editFail`
  - `project.memoryPanel.deleteFail`
  - `project.memoryPanel.opFail` (used by consolidate / extractGraph /
    togglePin / archiveFact / toggleVersions / reindex)

Where the action already refreshes state on success only (`loadList` inside
the try), keep that — the point is the failure becomes visible, not that the
refresh moves.

**Verify**: `npm run check:i18n` → exit 0; `npm run typecheck` → exit 0.

### Step 2: ToolApprovalBubble + AgentQuestionBubble — keep the bubble on failure

In all five handlers (approve / always-allow / reject / submit / skip):

- On success: call `props.onDecision?.(...)` then `props.onResolved(...)`
  (move `onResolved` OUT of `finally` into the success path).
- On failure: keep the bubble and show the error inline. Add a local
  `const [error, setError] = createSignal<string | null>(null);` and render
  it as a small danger-colored line inside the bubble (use the existing
  error-text styling from the file's neighborhood, e.g.
  `text-danger` tokens via CSS variables — no new hardcoded colors). Message:
  reuse one new key `agent.approval.sendFail` ("Failed to deliver the
  decision; try again." / zh: "决定发送失败，请重试。").

The `console.error` stays (it is the only diagnostic channel in a packaged
app) but is no longer the only signal.

**Verify**: `npm run typecheck` → exit 0; `npm run check:i18n` → exit 0.

### Step 3: MessageBubble — skip local removal when the backend delete failed

In both handlers, move the `setDatas(...history filter...)` call inside the
try, after a successful `await deleteTopicMessage(...)`. On catch, show a
toast-style inline feedback. The component has no `useToast` today — the
cheapest correct surface is the existing `console.error` PLUS a
`props.` callback? No: check the file — it has access to
`t()` already (it renders localized text). Use `window.alert`? Forbidden
style. The proportionate fix: keep the message in the list (do nothing on
failure beyond the console.error). Removing-on-failure was the bug; silent
retain on failure is honest (the user sees the delete didn't stick). If an
inline error line is trivial to add near the message, add it with key
`chat.deleteFail`; otherwise document the choice in a one-line comment
("delete failed: keep the message; the local list then matches the backend").

**Verify**: `npm run typecheck` → exit 0.

### Step 4: ProblemsPanel — fail loudly on open

Replace the `// Fail silently` catch with a `useToast` + key
`chat.openFileFail` ("Failed to open the file location." / zh mirror). The
component is small; add `const { showToast } = useToast()` and render
`<ToastBubble>` per the component's own doc (see `ProviderDetailPage.tsx:76`
for the wiring pattern).

**Verify**: `npm run typecheck` → exit 0; `npm run check:i18n` → exit 0.

### Step 5: Full check

**Verify**:

- `npm run check:i18n` → exit 0
- `npm run typecheck` → exit 0
- `npm run lint` → exit 0
- `npm run test:unit` → all pass
- `npm run check:gates` → exit 0

## Test plan

- `npm run test:unit` must stay green (chatEventListeners.test.ts covers the
  stream side; no unit seam exists for these components — the check gates
  are the verification).
- Manual spot-check note for the reviewer: deny network access to the
  backend path is not practical here; reviewing the flow (bubble persists on
  failure path, message persists on delete failure) is sufficient.

## Done criteria

- [ ] `rg -n "// Ignore" src/features/chat/components/MemoryPanel.tsx` returns no mutation-path matches (load-path comments may remain)
- [ ] `rg -n "Fail silently" src/features/chat/components/ProblemsPanel.tsx` returns nothing
- [ ] No `finally` in ToolApprovalBubble/AgentQuestionBubble calls `onResolved` (success-path only)
- [ ] Both delete handlers in MessageBubble only mutate the store after a successful await
- [ ] All five commands in Step 5 exit 0
- [ ] `plans/README.md` status row updated

## STOP conditions

- `onResolved` has additional consumers that rely on it firing unconditionally
  (e.g. a timer/leak guard keyed to bubble removal — inspect
  `ChatPage.tsx:1096` and `chatEventListeners.ts:533` first).
- A single i18n key would force placeholder mismatch between locales —
  placeholders must be identical in both files.
- The `chat.deleteFail` inline surface in MessageBubble turns out to require
  layout changes — then the silent-retain variant (with the one-line
  comment) is the correct scope; note it in the commit message.

## Maintenance notes

- The approval-failure bubble state must reset (setError(null)) when the
  user retries — verify in review.
- AgentQuestionBubble gets the same treatment because it shares the
  onResolved contract; keep the two components' shapes symmetric.
