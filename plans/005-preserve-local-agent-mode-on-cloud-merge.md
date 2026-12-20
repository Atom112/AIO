# Plan 005: Preserve the local agent mode when merging pulled cloud assistants

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat cafd8dd..HEAD -- src/core/store/cloudMerge.ts src/core/store/cloudMerge.test.ts`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: security
- **Planned at**: commit `cafd8dd`, 2026-12-20

## Why this matters

Plan 024 made `agent_mode` local-only on the backend: a pulled cloud
assistant must not raise the local assistant to `danger` (unsandboxed
auto-execution). `src-tauri/src/commands/cloud/apply.rs` implements that rule
for SQLite by keeping the existing local mode and defaulting new assistants to
`off`.

The renderer-side merge has not followed the rule. `upsertAssistant` in
`src/core/store/cloudMerge.ts` copies `asAgentMode(payload.agentMode)` from
the server payload into the live Solid store. A later full-assistant save
(topic rename, model/MCP/skill change, branch/delete topic) persists that
mode back to SQLite, where tool permissions read it. This plan closes the
renderer half of the plan-024 guarantee.

## Current state

Relevant files:

- `src/core/store/cloudMerge.ts`:
  - imports `asAgentMode` at line 7;
  - `upsertAssistant` at lines 62–84 (excerpt):
    ```ts
    function upsertAssistant(payload: Record<string, unknown>): void {
      const id = asString(payload.id);
      if (!id) return;
      const name = asString(payload.name) ?? 'Assistant';
      const core = {
        name,
        prompt: asString(payload.prompt) ?? '',
        modelId: asString(payload.modelId),
        mcpServerIds: asStringList(payload.mcpServerIds),
        skillIds: asStringList(payload.skillIds),
        projectId: asString(payload.projectId),
        agentMode: asAgentMode(payload.agentMode),
        assistantType: asAssistantType(payload.assistantType),
      };
      setDatas('assistants', (list) => {
        const index = list.findIndex((assistant) => assistant.id === id);
        if (index < 0) {
          const created: Assistant = { id, ...core, name, topics: [] };
          return [...list, created];
        }
        const next = list.slice();
        next[index] = { ...next[index], ...core, name };
        return next;
      });
    }
    ```
  - `mergeRemoteChanges` is exported and called by `src/core/store/cloud.ts:508`
    after each pull.
- Backend reference (out of scope, do not edit): `src-tauri/src/commands/cloud/apply.rs:63–84`
  documents and enforces that a new synced assistant starts at `'off'` and an
  existing local row keeps its `agent_mode`.
- `src/core/store/cloudMerge.test.ts` currently tests only
  `mergeDisplayFiles`; its top-level mocks (`@tauri-apps/api/core`, `../i18n`)
  are the established pattern for store tests. `src/core/store/cloudMergeHelpers.test.ts`
  shows the mocking pattern for this module family.
- `src/core/assistant` type: `Assistant` is defined in `src/core/store/types.ts:207`
  and `agentMode?: AgentMode` at line 215 (`'off' | 'normal' | 'auto' | 'danger' | 'plan'`).

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Targeted tests | `npm run test:unit -- src/core/store/cloudMerge.test.ts` | all pass, exit 0 |
| Typecheck | `npm run typecheck` | exit 0 |
| Lint (targeted) | `npx eslint src/core/store/cloudMerge.ts src/core/store/cloudMerge.test.ts --max-warnings 0` | exit 0 |
| Architecture gates | `npm run check:gates` | exit 0 |

## Scope

**In scope** (the only files you should modify):

- `src/core/store/cloudMerge.ts`
- `src/core/store/cloudMerge.test.ts`

**Out of scope** (do NOT touch, even though they look related):

- `src-tauri/src/commands/cloud/apply.rs` — the backend already enforces
  plan 024; do not change it.
- `src/core/store/cloudMergeHelpers.ts` — `asAgentMode` remains tested and may
  be used elsewhere; do not delete the helper.
- `src/core/store/cloud.ts` — the pull loop is correct.
- Backend `RemoteAssistant` DTO or cloud server payloads.
- Any UI mode selector or permission rule code.
- Do not add a new dependency.

## Git workflow

- Branch: `dev-fix-cloud-merge-agent-mode` from the current `HEAD`.
- Commit as one fix, e.g.
  `fix(cloud): ignore remote agentMode in renderer merge`.
- Commit messages are English-first; an optional Chinese translation may
  follow the English body.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Stop copying remote `agentMode` in `upsertAssistant`

In `src/core/store/cloudMerge.ts`:

1. Remove `asAgentMode` from the import list from `./cloudMergeHelpers`.
2. Remove `agentMode: asAgentMode(payload.agentMode),` from the `core` object.
3. Keep the existing-assistant merge spreading local fields before `...core`
   so the local `agentMode` is untouched:
   ```ts
   next[index] = { ...next[index], ...core, name };
   ```
4. For a newly created assistant, explicitly set the backend's default
   `off`:
   ```ts
   const created: Assistant = { id, ...core, name, agentMode: 'off', topics: [] };
   ```
   Do not set it to `undefined` or derive it from the payload.

**Verify**: add the tests described in the Test plan, then run
`npm run test:unit -- src/core/store/cloudMerge.test.ts` → all tests pass.

### Step 2: Typecheck, lint, and gates

**Verify**:
`npm run typecheck` → exit 0.
`npx eslint src/core/store/cloudMerge.ts src/core/store/cloudMerge.test.ts --max-warnings 0`
→ exit 0.
`npm run check:gates` → exit 0.

## Test plan

Extend `src/core/store/cloudMerge.test.ts` (keep the existing
`mergeDisplayFiles` describe block unchanged). Import the merge function and
store:

```ts
const { mergeDisplayFiles, mergeRemoteChanges } = await import('./cloudMerge');
const { datas, setDatas } = await import('./chat');
```

Add tests under a new `describe('mergeRemoteChanges agentMode (plan 024)', ...)`:

1. **Existing assistant keeps its local mode**:
   - Seed `setDatas('assistants', [{ id: 'a1', name: 'Local', agentMode: 'plan', topics: [] }])` (use a complete minimal `Assistant` shape accepted by the store/typechecker; add `prompt: ''` if required).
   - Call:
     ```ts
     mergeRemoteChanges([
       {
         id: 'a1',
         type: 'assistant.upsert',
         payload: {
           id: 'a1',
           name: 'Remote Rename',
           agentMode: 'danger',
           assistantType: 'chat',
           version: 2,
         },
       },
     ]);
     ```
   - Assert `datas.assistants.find((a) => a.id === 'a1')?.agentMode === 'plan'`
     and that the non-mode fields (e.g. `name`) did update to
     `'Remote Rename'`.
2. **New synced assistant starts at `off`**:
   - Reset `setDatas('assistants', [])` (or remove only the test assistant).
   - Merge a new `assistant.upsert` payload with `id: 'a2'`,
     `agentMode: 'danger'`, and a name.
   - Assert the created assistant has `agentMode === 'off'` and is present in
     `datas.assistants`.
3. **Existing assistant without a remote `agentMode` keeps its local mode**:
   - Seed `agentMode: 'normal'`, merge an assistant payload that omits
     `agentMode`, and assert it is still `'normal'`.

Use `beforeEach` (or explicit resets) to avoid cross-test state; the store
is a module singleton. Do not mock the store functions under test.

Run:
`npm run test:unit -- src/core/store/cloudMerge.test.ts`
→ all tests (existing + new) pass.

## Done criteria

ALL must hold:

- [ ] `npm run test:unit -- src/core/store/cloudMerge.test.ts` exits 0; the three new agent-mode tests exist and pass.
- [ ] `npm run typecheck` exits 0.
- [ ] `npx eslint src/core/store/cloudMerge.ts src/core/store/cloudMerge.test.ts --max-warnings 0` exits 0.
- [ ] `npm run check:gates` exits 0.
- [ ] `upsertAssistant` never reads `payload.agentMode`; existing assistants retain their local mode and new assistants get `'off'`.
- [ ] No files outside the in-scope list are modified (`git status --short`).
- [ ] `plans/README.md` status row for plan 005 updated.

## STOP conditions

Stop and report back (do not improvise) if:

- The code at the locations in "Current state" does not match the excerpts
  (the codebase has drifted since this plan was written).
- The test environment cannot import `datas`/`setDatas` without a Tauri
  runtime or another unmocked browser API; report the failing module instead
  of mocking away the behavior under test.
- A product requirement says a newly synced assistant should inherit a
  server-provided mode; that contradicts plan 024 and must be decided by the
  maintainer, not changed here.
- A step's verification fails twice after a reasonable fix attempt.
- The fix appears to require touching an out-of-scope file.

## Maintenance notes

- The backend `apply_assistant` and renderer `upsertAssistant` are two merge
  paths for the same server feed; keep them aligned on local-only fields. Any
  new local-only field needs to be excluded in both places and covered by
  tests on both sides.
- `asAgentMode` remains in `cloudMergeHelpers.ts` for payload narrowing and
  tests, but must not be used for remote assistant mode assignment.
- Reviewers should verify the existing-assistant spread order: `...core`
  must not contain `agentMode`, or it would overwrite the preserved local
  value.
