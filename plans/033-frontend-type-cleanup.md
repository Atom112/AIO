# Plan 033: Frontend cleanup batch — dead dialog branches, redundant re-validation, one-off casts

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src/features/chat/components/ChatInterface.tsx src/features/settings/components/AppSettings.tsx src/features/chat/hooks/chatTurnEffects.ts src/features/chat/hooks/streamBatching.ts src/features/chat/components/ShareModal.tsx src/features/chat/components/TokenStatsBar.tsx`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW
- **Depends on**: plan 030 (both touch chat components; type-only overlap)
- **Category**: tech-debt
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

Type-level over-defense: branches handling shapes the compiler rules out,
re-validation of typed-guaranteed values, and one-off casts papering over
self-inflicted type mismatches. None of it changes runtime behavior today —
the cost is that readers learn to distrust the type system, and the casts
hide real drift (the timer double-cast means the injected test deps already
drifted from production types).

## Current state

- `src/features/chat/components/ChatInterface.tsx:294-302` — dead dialog
  branches:
  ```ts
  const selected = await open({ multiple: false, filters });
  if (selected) {
    const path =
      typeof selected === 'string'
        ? selected
        : 'path' in selected
          ? (selected as any).path
          : String(selected);
  ```
  `@tauri-apps/plugin-dialog`'s `OpenDialogReturn` (`index.d.ts:241`): with
  `multiple: false` and `directory` not true, the return is
  `string | null`. Both the `'path' in selected` arm and the `String(selected)`
  fallback are unreachable.
- `src/features/chat/components/ChatInterface.tsx:161,377,394,439,595` and
  `src/features/chat/components/TokenStatsBar.tsx:146` —
  `activeTopic?.history?.length` where `Topic.history: Message[]` is
  non-optional (`src/core/store/types.ts:146`). The first `?.` is legitimate
  (`activeTopic: Topic | null`), the second guards a guaranteed field.
- `src/features/settings/components/AppSettings.tsx:170-186` — re-validation
  inside a try/catch that already handles failure:
  ```ts
  const cfg = await loadAppConfig();
  if (typeof cfg?.autoStartEnabled === 'boolean') { setAutoStart(cfg.autoStartEnabled); }
  if (cfg?.closeBehavior === 'tray') { ... } else { ... }
  if (typeof cfg?.maxToolRounds === 'number') { setMaxToolRounds(cfg.maxToolRounds); }
  if (typeof cfg?.maxConcurrentSubagents === 'number') { ... }
  ```
  `loadAppConfig` returns `AppConfig` (non-null; `autoStartEnabled: boolean`,
  `maxToolRounds?: number` per `src/core/store/types.ts:274` + `AppConfigPatch`
  in `src/core/api/config.ts:10`).
- `src/features/chat/hooks/chatTurnEffects.ts:267` —
  `const c = ch.codePointAt(0) ?? 0;` inside `for (const ch of text)` — an
  iterated string character always has a code point.
- `src/features/chat/hooks/streamBatching.ts:59` —
  `setTimeout: (fn: () => void, ms: number) => unknown;` while
  `StreamBatch`/`SubagentBatch` declare `timer: number`, forcing
  `as unknown as number` at both call sites (`:203-206`, `:330-333`).
  Production wiring (`chatEventListeners.ts:80-86`) passes
  `window.setTimeout` (returns `number`) and casts the clear side
  (`clearTimeout: (h) => window.clearTimeout(h as number)`).
- `src/features/chat/components/ShareModal.tsx:110-112` —
  `.map((c: any) => c?.text ?? '')` over `msg.content: string | ContentPart[]`
  where `ContentPart` (`types.ts:50`) has `text?: string`.
- `src/features/chat/components/ToolApprovalBubble.tsx:126` —
  `<Icon name={toolIcon() as any} />`: `toolIcon()` returns `'edit'` /
  `'folder-plus'`, which are NOT members of `IconName` (`Icon.tsx:11-73` —
  the union has `'pen-line'`, `'file'`, `'search'`, `'trash'`, `'wrench'` but
  no `'edit'` and no `'folder-plus'`). The cast hides two icon names that
  render NOTHING at runtime (Icon's PATHS lookup misses). This is a real
  latent bug, not just dead typing.
- `src/features/chat/components/ProblemsPanel.tsx:86` —
  `setSeverityFilter(opt.value as any)` where the signal is
  `createSignal<DiagnosticSeverity | 'all'>` (`store/diagnostics.ts:71`) and
  `FILTER_OPTIONS` values are exactly those strings (`ProblemsPanel.tsx:36-42`).

## Commands you will need

| Purpose   | Command               | Expected on success |
| --------- | --------------------- | ------------------- |
| Typecheck | `npm run typecheck`   | exit 0              |
| Lint      | `npm run lint`        | exit 0              |
| Tests     | `npm run test:unit`   | all pass            |
| Gates     | `npm run check:gates` | exit 0              |

## Scope

**In scope**:

- `src/features/chat/components/ChatInterface.tsx`
- `src/features/settings/components/AppSettings.tsx`
- `src/features/chat/hooks/chatTurnEffects.ts`
- `src/features/chat/hooks/streamBatching.ts`
- `src/features/chat/hooks/chatEventListeners.ts` (timer typing ripple)
- `src/features/chat/components/ShareModal.tsx`
- `src/features/chat/components/ToolApprovalBubble.tsx` (icon fix)
- `src/features/chat/components/ProblemsPanel.tsx` (severity typing)
- `src/shared/components/Icon.tsx` ONLY if adding missing icon names

**Out of scope**:

- Behavior changes of any kind (except the icon fix, which changes a
  broken runtime lookup into a working one).
- `streamBatching` batching semantics, FLUSH_MS, or the CHAT-9 timeline
  logic.
- i18n keys (none needed).

## Git workflow

- Branch: `advisor/033-frontend-type-cleanup`
- Commit: `refactor(chat): remove dead dialog branches, redundant validation, self-inflicted casts`
- Do NOT push.

## Steps

### Step 1: ChatInterface dialog — trust the plugin type

Replace the extraction with:

```ts
const selected = await open({ multiple: false, filters });
if (selected) {
  await props.handleFileUpload(selected, 'file');
}
```

If tsc narrows poorly, an explicit `const path: string = selected;` keeps it
obvious. Delete the `as any`.

**Verify**: `npm run typecheck` → exit 0.

### Step 2: history chains — drop the second `?.`

Change `activeTopic?.history?.length` to `activeTopic?.history.length` in
the five ChatInterface sites and TokenStatsBar:146. Keep the `?? 0` /
`?? []` defaults where they guard NULL topic, not missing history.

**Verify**: `npm run typecheck` → exit 0.

### Step 3: AppSettings — direct assignment

Replace the typeof guards with direct assignments:

```ts
const cfg = await loadAppConfig();
setAutoStart(cfg.autoStartEnabled);
setCloseBehavior(cfg.closeBehavior === 'tray' ? 'tray' : 'exit');
if (cfg.maxToolRounds !== undefined) setMaxToolRounds(cfg.maxToolRounds);
if (cfg.maxConcurrentSubagents !== undefined) setMaxConcurrentSubagents(cfg.maxConcurrentSubagents);
```

(`!== undefined` checks remain because those two fields are optional in the
type — that is narrowing an OPTIONAL, which is legitimate; the `typeof`
re-checks against `cfg?` were the dead defense.)

**Verify**: `npm run typecheck` → exit 0.

### Step 4: codePointAt — drop the `?? 0`

`const c = ch.codePointAt(0) ?? 0;` → `const c = ch.codePointAt(0);`
(tsc may still infer `number | undefined` — then keep a non-null assertion
`!`, which is honest about the invariant, or restructure as
`for (const ch of text) { const c = ch.codePointAt(0)!; }`).

**Verify**: `npm run typecheck` → exit 0.

### Step 5: streamBatching timer typing — close the drift

Decide once: make `BatchingDeps.setTimeout` return `number` and
`clearTimeout` accept `number`. Production wiring then drops its casts
(`chatEventListeners.ts:84-85`: `setTimeout: (fn, ms) => window.setTimeout(fn, ms)`
no longer needs the `as number` on the clear side: `clearTimeout: (h) =>
window.clearTimeout(h)`). Both `timer: number` interface fields and both
call sites lose their `as unknown as number`. The test file
(`chatEventListeners.test.ts`) uses the deps seam — update its fakes to
return `number` (e.g. `setTimeout: () => 0` style stubs) if they typed
against `unknown`.

**Verify**: `npm run typecheck` → exit 0; `npm run test:unit` → all pass
(the batcher tests are the seam's regression net).

### Step 6: ShareModal ContentPart map

```ts
if (Array.isArray(msg.content))
  return msg.content
    .map((c) => c.text ?? '')
    .filter(Boolean)
    .join('\n');
```

**Verify**: `npm run typecheck` → exit 0.

### Step 7: ToolApprovalBubble icon fix — a REAL fix

`toolIcon()` returns `'edit'` and `'folder-plus'`, neither of which exists in
`Icon.tsx`'s `IconName` union or PATHS table — the icons silently render
nothing today. Per repo convention, add the two names to the PATHS table in
factory form (`src/shared/components/Icon.tsx:87+`), e.g. `edit` (pencil
outline path) and `folder-plus` (folder with plus). Reuse the existing
`folder` path plus a plus subpath — the table's entries are plain SVG path
elements; match the stroke style of neighbors. Then type the function:

```ts
const toolIcon = (): IconName => { ... }
```

and delete `as any`. (Icon names are `stroke`-based line icons — copy the
pencil path from any adjacent icon library file already used in the repo
rather than inventing geometry.)

**Verify**: `npm run typecheck` → exit 0; visual spot check — the write_file
approval bubble now shows a pencil, make_directory a folder-plus.

### Step 8: ProblemsPanel severity typing

Type `FILTER_OPTIONS` as
`{ value: DiagnosticSeverity | 'all'; labelKey: TranslationKey }[]`
(import `DiagnosticSeverity` from `core/store/diagnostics`) and delete
`as any`.

**Verify**: `npm run typecheck` → exit 0.

### Step 9: Full gates

**Verify**:

- `npm run lint` → exit 0
- `npm run test:unit` → all pass
- `npm run check:gates` → exit 0 (any-ratchet strictly lower)

## Test plan

- No new tests — the changes are type-level plus one icon-table addition.
  `npm run test:unit` (incl. `chatEventListeners.test.ts` on the batching
  seam) is the regression net.

## Done criteria

- [ ] `rg -n "'path' in selected" src/features/chat` returns nothing
- [ ] `rg -n "as unknown as number" src/features/chat` returns nothing
- [ ] `rg -n "timer: number" src/features/chat/hooks/streamBatching.ts` matches and `rg -n "\) => unknown" src/features/chat/hooks/streamBatching.ts` is gone
- [ ] `rg -n "codePointAt\(0\) \?\? 0" src/features/chat` returns nothing
- [ ] `toolIcon` is typed `IconName` and PATHS has `edit` + `folder-plus` entries
- [ ] `npm run typecheck && npm run lint && npm run test:unit && npm run check:gates` all exit 0
- [ ] `plans/README.md` status row updated

## STOP conditions

- Step 5: if the test fakes cannot return `number` without cascading edits
  (more than 3 files), keep the `unknown` dep type and instead delete ONLY
  the two call-site casts via a tiny `as`-free helper — report the shape you
  chose.
- Step 7: if PATHS-table conventions require more than adding two factory
  entries (e.g. a viewBox change), stop after adding them and confirm gates
  pass — do not redesign the Icon component.
- Any typecheck failure after deleting a guard that reveals a REAL type bug:
  fix if in-scope and one line; otherwise report the discovered mismatch.

## Maintenance notes

- The timer-typing fix removes a drift channel between test deps and
  production wiring — future dep changes now fail compile on both sides.
- The icon fix is user-visible: approval bubbles for write_file /
  make_directory gain icons. Reviewer: screenshot or DOM check.
