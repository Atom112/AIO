# Plan 030: Remove the `as any` casts over the core `Assistant`/`Message` store types

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src/features/chat/components/ModelSelector.tsx src/features/chat/components/AgentModeSelector.tsx src/features/chat/components/ProjectSettingsPanel.tsx src/features/chat/ChatPage.tsx src/features/chat/components/MessageBubble.tsx`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none (plan 029 touches `ProjectSettingsPanel.tsx` too but a
  different function — land either order, rebase if both in flight)
- **Category**: tech-debt
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

`Assistant` and `Message` are the most-edited shapes in the app. Six+ sites
cast them to `any` (or hand-re-declare the shape), so renames and union
tightening typecheck green while these sites silently keep reading stale field
names. The worst offender re-declares the entire Assistant shape inline — a
second source of truth that drifts. All the readers involved already accept
`Assistant | undefined | null`, so the casts are gratuitous, not load-bearing.

## Current state

- `src/core/store/types.ts:203-215` — the single source of truth:
  ```ts
  export interface Assistant {
    id: string;
    name: string;
    prompt: string;
    modelId?: string;
    mcpServerIds?: string[];
    skillIds?: string[];
    projectId?: string;
    agentMode?: AgentMode;
    assistantType?: 'chat' | 'project';
    topics: Topic[];
  }
  ```
- Cast sites (all verified at `4c1f1c2`):
  - `src/features/chat/components/ModelSelector.tsx:27`:
    ```ts
    const currentAssistant = () => datas.assistants.find((a) => a.id === currentAssistantId()) as any;
    ```
    consumed only by `resolveAssistantModel` (`src/core/store/chat.ts:575`)
    whose signature is `(asst: Assistant | undefined | null)`.
  - `src/features/chat/components/AgentModeSelector.tsx:104`:
    ```ts
    const asst = () => datas.assistants.find((a) => a.id === currentAssistantId()) as any;
    const currentMode = (): AgentMode => asst()?.agentMode || 'off';
    ```
  - `src/features/chat/components/ProjectSettingsPanel.tsx:376-386` — inline
    re-declaration:
    ```ts
    const asst = () =>
      datas.assistants.find((a: any) => a.id === props.assistantId) as
        | { id: string; name: string; prompt: string; modelId?: string;
            mcpServerIds?: string[]; skillIds?: string[];
            agentMode?: string; }
        | undefined;
    ```
  - `src/features/chat/ChatPage.tsx:667` — `agentSteps: [] as any[]` where
    `Message.agentSteps?: AgentStep[]` is already typed.
  - `src/features/chat/components/MessageBubble.tsx:459` and `:547` —
    `(h) => h.filter((m: any) => m.id !== reply.id)` inside the typed
    `history: Message[]` store field.
- Repo convention (AGENTS.md): "Avoid `any` in new code"; there is an `any`
  ratchet in `check:gates` — this plan shrinks it.

## Commands you will need

| Purpose   | Command               | Expected on success |
| --------- | --------------------- | ------------------- |
| Typecheck | `npm run typecheck`    | exit 0              |
| Lint      | `npm run lint`        | exit 0              |
| Tests     | `npm run test:unit`   | all pass            |
| Gates     | `npm run check:gates` | exit 0              |

## Scope

**In scope**:

- `src/features/chat/components/ModelSelector.tsx`
- `src/features/chat/components/AgentModeSelector.tsx`
- `src/features/chat/components/ProjectSettingsPanel.tsx` (the `asst` helper only)
- `src/features/chat/ChatPage.tsx` (the one literal)
- `src/features/chat/components/MessageBubble.tsx` (the two filter callbacks)

**Out of scope**:

- Any other `as any` in these files (e.g. `ProjectSettingsPanel.tsx:442` —
  that is plan 029's; `ToolApprovalBubble.tsx:126` icon cast — plan 031).
- Store shape changes; behavior changes of any kind.

## Git workflow

- Branch: `advisor/030-assistant-any-casts`
- Commit: `refactor(chat): drop as-any casts over Assistant/Message store types`
- Do NOT push.

## Steps

### Step 1: ModelSelector

Change to:

```ts
const currentAssistant = () => datas.assistants.find((a) => a.id === currentAssistantId());
```

`resolveAssistantModel` accepts `Assistant | undefined | null`; `activeModel()`
already handles null (`?? null`-style fallback inside `resolveAssistantModel`).

**Verify**: `npm run typecheck` → exit 0.

### Step 2: AgentModeSelector

```ts
const asst = () => datas.assistants.find((a) => a.id === currentAssistantId());
```

`currentMode()` reads `asst()?.agentMode` — identical behavior with types on.

**Verify**: `npm run typecheck` → exit 0.

### Step 3: ProjectSettingsPanel `asst` helper

Replace the whole inline-typed helper with the imported store type (the file
already imports types from `core/store` — check its import block and add
`Assistant` if missing):

```ts
const asst = () => datas.assistants.find((a) => a.id === props.assistantId);
```

The helper's consumers read `asst()?.modelId`, `asst()?.prompt`,
`asst()?.mcpServerIds`, `asst()?.skillIds`, `asst()?.agentMode` — all typed
optional fields on `Assistant`. If a consumer previously relied on the
hand-declared shape (e.g. passed `asst()` where the wider shape was expected
and now gets `AgentMode` instead of `string`), fix the consumer minimally —
e.g. `asst()?.agentMode` already yields `AgentMode | undefined`, which is what
`AgentModeSelector`-style consumers want.

**Verify**: `npm run typecheck` → exit 0; no inline `as {` shape remains near
the helper.

### Step 4: ChatPage agentSteps literal

`agentSteps: [] as any[]` → `agentSteps: []` (the surrounding object literal
is typed as a `Message`-compatible store insert).

**Verify**: `npm run typecheck` → exit 0.

### Step 5: MessageBubble filters

`(h) => h.filter((m: any) => m.id !== reply.id)` →
`(h) => h.filter((m) => m.id !== reply.id)` (both occurrences, `:459` and the
second delete handler around `:547`). Note: these two handlers also swallow
delete errors locally — that behavior change belongs to plan 032, do NOT
change it here.

**Verify**:

- `npm run typecheck` → exit 0
- `npm run lint` → exit 0
- `npm run test:unit` → all pass
- `npm run check:gates` → exit 0 (ratchet count drops)

## Test plan

- No new tests: pure type-level refactor with zero runtime change. The
  existing suite (`npm run test:unit`) is the regression net; tsc is the real
  verification.

## Done criteria

- [ ] `rg -n "as any" src/features/chat/components/ModelSelector.tsx src/features/chat/components/AgentModeSelector.tsx` returns nothing
- [ ] `rg -n "agentSteps: \[\] as any" src/features/chat/ChatPage.tsx` returns nothing
- [ ] `rg -n "\(m: any\)" src/features/chat/components/MessageBubble.tsx` returns nothing
- [ ] The inline Assistant re-declaration in ProjectSettingsPanel is gone
- [ ] `npm run typecheck && npm run lint && npm run test:unit && npm run check:gates` all exit 0
- [ ] `plans/README.md` status row updated

## STOP conditions

- Typecheck after removing a cast reveals a REAL mismatch (e.g. a consumer
  genuinely reading a field that does not exist on `Assistant`) — that is a
  latent bug the cast was hiding. Fix it if it is within the in-scope file
  and one line; otherwise STOP and report the discovered mismatch.
- `ProjectSettingsPanel`'s `asst()` consumers depend on `agentMode` being
  `string | undefined` (not `AgentMode`) in a way that needs more than a
  trivial narrowing — report the exact consumer.

## Maintenance notes

- The `any` ratchet in `check-gates.mjs` should now be strictly lower; if the
  gate counts `any`s, confirm the number went down and the gate still passes.
- Reviewer: every hunk should be a cast deletion or type import; any
  behavior-adjacent edit in the diff is scope creep.
