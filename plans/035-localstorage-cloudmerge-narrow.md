# Plan 035: Consolidate localStorage guards and narrow cloudMerge boundary casts

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src/core/store/layout.ts src/core/utils/cache.ts src/core/store/cloudMerge.ts src/core/store/cloudMergeHelpers.ts src/core/store/theme-palettes.ts`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P3
- **Effort**: M
- **Risk**: LOW
- **Depends on**: none
- **Category**: tech-debt
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

Two consolidation debts:

1. Three parallel localStorage-guard conventions exist while
   `src/core/store/layout.ts:1-6` falsely claims to be "the single entry
   point for all localStorage access" — plus one guard against an impossible
   environment (`typeof localStorage === 'undefined'` in a Tauri webview).
   Every new store re-decides the policy; a key rename or policy change
   must be chased through 12+ files.
2. `cloudMerge` casts arbitrary server strings into `AgentMode` /
   `Message['role']` unions (`as unknown as Assistant` exists precisely
   because the object doesn't typecheck). Out-of-union values then enter the
   store typed as valid, making every downstream narrowing
   (`MODES.find(...) || MODES[0]`) mandatory defense — the root cause of
   downstream `?.`-heavy components.

## Current state

- `src/core/store/layout.ts:21-35` — convention A:
  ```ts
  const safeGet = (key: string): string | null => { try { return localStorage.getItem(key); } catch { return null; } };
  const safeSet = (key: string, value: string): void => { try { localStorage.setItem(key, value); } catch { /* restricted storage */ } };
  ```
  (module-private; only layout keys use it).
- `src/core/utils/cache.ts:34-63` — convention B: `createJsonCache<T>(key,
  validate)` factory with memoized read/write, used by
  `LocalModelMarket.tsx:57`, `McpServerList.tsx:47`, `SkillList.tsx:43`.
- Hand-rolled guards (~10 modules): `src/core/store/harness.ts:90,106,123,140`
  (`loadNativePrefs` etc.), `tabs.ts:35-57` (`loadTabs`), `subagent-view.ts:40`,
  `update.ts:39`, `project.ts:38-45` (`getLastAgentProjectId`), `cloudAnnouncements.ts:12`,
  `chat.ts:313`-area, `theme-palettes.ts:93-100`:
  ```ts
  const loadPersisted = (): PaletteSelections => {
    try {
      if (typeof localStorage === 'undefined') return { ...DEFAULT_PALETTE_IDS };
      const raw = localStorage.getItem(STORAGE_KEY);
      ...
  ```
  The `typeof localStorage === 'undefined'` branch guards a browser-less
  environment that cannot occur (`ui-prefs.ts:7` reads localStorage bare at
  module load).
- `src/core/store/cloudMergeHelpers.ts:15-28` — the boundary narrowing module
  (doc header: "every field is narrowed here once"); has `asString`,
  `asNumber`, `asStringList`, `asRecord`.
- `src/core/store/cloudMerge.ts:59-77` — the cast bypass:
  ```ts
  const core = {
    ...
    agentMode: asString(payload.agentMode),          // string | undefined, not AgentMode
    assistantType: asString(payload.assistantType),  // string | undefined, not 'chat'|'project'
  };
  ...
  const created = { id, ...core, name, topics: [] } as unknown as Assistant;
  ```
  and `cloudMergeHelpers.ts:69`:
  ```ts
  role: (asString(payload.role) as Message['role']) ?? 'assistant',
  ```
- Unions (`src/core/store/types.ts:177`, `:59`):
  `AgentMode = 'off' | 'normal' | 'auto' | 'danger' | 'plan'`;
  `Message['role'] = 'user' | 'assistant' | 'tool' | 'system'`;
  `assistantType: 'chat' | 'project'`.
- Plan 024 (already planned, backend side) STOPS remote `agent_mode` from
  being applied in the DB — the frontend merge narrows the same field
  independently; the two are complementary, no conflict.

## Commands you will need

| Purpose   | Command               | Expected on success |
| --------- | --------------------- | ------------------- |
| Typecheck | `npm run typecheck`   | exit 0              |
| Lint      | `npm run lint`        | exit 0              |
| Tests     | `npm run test:unit`   | all pass            |
| Gates     | `npm run check:gates` | exit 0              |

## Scope

**In scope**:

- `src/core/utils/localStorage.ts` (new, tiny)
- The guard modules listed above (`layout.ts`, `harness.ts`, `tabs.ts`,
  `subagent-view.ts`, `update.ts`, `project.ts`, `cloudAnnouncements.ts`,
  `chat.ts`, `theme-palettes.ts`)
- `src/core/store/cloudMerge.ts`, `src/core/store/cloudMergeHelpers.ts`

**Out of scope**:

- `src/core/utils/cache.ts` (convention B stays — it serves TTL-memoized
  caches with validation, a different job than plain get/set; document the
  split in the new module's header instead of merging them).
- `src/core/i18n/index.ts` sync catch (documented non-Tauri test
  environment).
- Key names / persistence formats — byte-identical storage behavior.

## Git workflow

- Branch: `advisor/035-localstorage-cloudmerge-narrow`
- Commit: `refactor(core): one localStorage guard module; narrow cloud merge boundary unions`
- Do NOT push.

## Steps

### Step 1: Create the single guard module

`src/core/utils/localStorage.ts`:

```ts
// Single localStorage guard for plain (non-TTL) store persistence.
// cache.ts serves validated/memoized JSON caches — a different job; both
// live in core/utils and nothing else may hand-roll a try/catch around
// localStorage.
export const safeGet = (key: string): string | null => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};

export const safeSet = (key: string, value: string): void => {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* restricted storage: session-only behavior */
  }
};
```

**Verify**: `npm run typecheck` → exit 0.

### Step 2: Route the modules through it

- `layout.ts`: delete its private `safeGet`/`safeSet`, import from the new
  module, and fix the header comment to claim only what it is: "persistence
  for chat-layout keys" (drop "the single entry point for all localStorage
  access").
- `theme-palettes.ts`: delete the `typeof localStorage === 'undefined'`
  branch and use the shared guards.
- Each of `harness.ts`, `tabs.ts`, `subagent-view.ts`, `update.ts`,
  `project.ts`, `cloudAnnouncements.ts`, `chat.ts`: replace the hand-rolled
  try/catch around `getItem`/`setItem` with `safeGet`/`safeSet`. JSON.parse
  try/catch stays where it guards corrupted payloads (that is data
  validation, not storage access). Behavior must be byte-identical: same
  keys, same defaults, same parse-fallbacks.

**Verify**: `npm run typecheck` → exit 0; `rg -n "localStorage" src/core/store | rg -v "test"` shows no bare `localStorage.` access outside the new module and `cache.ts` (bare reads at module load in `ui-prefs.ts`/`i18n` are documented exceptions — leave them, note in commit).

### Step 3: cloudMerge — narrow the unions at the boundary

In `cloudMergeHelpers.ts`, add beside `asString`:

```ts
const AGENT_MODES: readonly AgentMode[] = ['off', 'normal', 'auto', 'danger', 'plan'];
const ROLES: readonly Message['role'][] = ['user', 'assistant', 'tool', 'system'];
const ASSISTANT_TYPES: readonly ('chat' | 'project')[] = ['chat', 'project'];

export function asAgentMode(value: unknown): AgentMode | undefined {
  return AGENT_MODES.find((m) => m === value);
}
export function asRole(value: unknown): Message['role'] | undefined {
  return ROLES.find((r) => r === value);
}
export function asAssistantType(value: unknown): 'chat' | 'project' | undefined {
  return ASSISTANT_TYPES.find((t) => t === value);
}
```

Then in `cloudMerge.ts:59-77`: `agentMode: asAgentMode(payload.agentMode)`,
`assistantType: asAssistantType(payload.assistantType)` — and the
`as unknown as Assistant` double-cast becomes a plain object literal that
typechecks (delete the cast). In `cloudMergeHelpers.ts:69`:
`role: asRole(payload.role) ?? 'assistant'` (delete the `as Message['role']`).

Out-of-union server values now land as `undefined` (→ UI default `'off'`,
`'chat'`, `'assistant'`) instead of carrying a fake union member.

**Verify**: `npm run typecheck` → exit 0; `rg -n "as unknown as Assistant" src/core/store/cloudMerge.ts` returns nothing.

### Step 4: Full gates

**Verify**:

- `npm run lint` → exit 0
- `npm run test:unit` → all pass (theme-palettes.test.ts, ui-prefs.test.ts
  exercise the persistence seam — they must stay green unchanged, proving
  byte-identical behavior)
- `npm run check:gates` → exit 0

## Test plan

- Existing tests are the regression net (they cover theme-palettes and
  ui-prefs persistence end-to-end with localStorage fakes).
- If a cheap unit test for `asAgentMode`/`asRole` is trivial to add to an
  existing test file (`cloudMergeHelpers` has no test file — add
  `src/core/store/cloudMergeHelpers.test.ts` with three cases each: valid
  value passes, invalid → undefined, undefined → undefined), add it;
  otherwise note its absence in the commit.

## Done criteria

- [ ] `src/core/utils/localStorage.ts` exists and is imported by every previously-hand-rolled module
- [ ] `rg -n "typeof localStorage === 'undefined'" src` returns nothing
- [ ] `rg -n "as unknown as Assistant" src` returns nothing
- [ ] `layout.ts` header no longer claims repo-wide single-entry-point
- [ ] All four Step-4 commands exit 0
- [ ] `plans/README.md` status row updated

## STOP conditions

- Any hand-rolled guard has EXTRA semantics beyond storage access (e.g.
  JSON.parse with a distinct corrupted-payload fallback that `safeGet` would
  change) — keep that module's parse layer, migrate only the access layer.
- The double-cast removal reveals the literal genuinely does not conform
  (e.g. `topics: []` vs required `Topic[]` is fine — empty array conforms —
  but a missing required field that cannot be defaulted): report the exact
  field.
- Plan 024 lands first and changes `cloudMerge.ts` shape — rebase and
  re-read the excerpts.

## Maintenance notes

- Future stores must import `safeGet`/`safeSet` (plain) or `createJsonCache`
  (validated TTL) — the two-module split is the convention now; check-gates
  could later enforce "no bare localStorage outside core/utils" as a ratchet.
- The union narrowers make the cloud boundary the single place invalid enum
  values die; downstream `MODES.find(...) || MODES[0]` fallbacks can then be
  revisited (separate cleanup, do not do it here).
