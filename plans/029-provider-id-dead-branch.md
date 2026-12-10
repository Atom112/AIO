# Plan 029: Wire `provider_id` through `allAvailableModels` and delete the dead fast-path branches

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src/core/store/chat.ts src/core/store/types.ts src/features/chat/components/ProjectSettingsPanel.tsx src/features/settings/components/SubagentModelSettings.tsx`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: MED (changes provider classification for custom/proxy endpoints)
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

`allAvailableModels()` casts each cloud-model literal to
`ActivatedModel & { provider_id: string }` without ever setting
`provider_id`. Two readers defend against the field anyway —
`if ((model as any).provider_id) return (model as any).provider_id;` in two
files. The branch can never fire, so every model falls through to the
URL-host heuristic, which guesses `'openai'` for any custom/proxy/local
endpoint; `findModel(catalog, pid, model_id)` then misses and the model card
loses catalog metadata (context window, pricing, logo). The fix is to carry
the real provider id (the source `ActiveModelEntry` has it as
`provider: cfg.id`) and delete both defensive casts.

## Current state

- `src/core/store/types.ts:284-291` — `ActivatedModel` interface (camelCase
  optional fields, no `provider_id`):
  ```ts
  export interface ActivatedModel {
    api_url: string;
    api_key: string;
    model_id: string;
    owned_by: string;
    local_path?: string;
    engine_type?: string;
  }
  ```
- `src/core/store/models.ts:81-82` — `ActiveModelEntry` carries the real id:
  `provider: cfg.id, providerName: cfg.displayName`.
- `src/core/store/chat.ts:548-568` — the producer:
  ```ts
  const cloud = activeProviderModels().map(
    (m) =>
      ({
        model_id: m.modelId,
        owned_by: m.providerName,
        api_url: m.apiUrl,
        api_key: m.apiKey,
        ...(m.engine_type
          ? { engine_type: m.engine_type, ...(m.local_path ? { local_path: m.local_path } : {}) }
          : {}),
      }) as ActivatedModel & { provider_id: string },
  );
  ```
  (The `provider_id` in the cast is asserted, never assigned.)
- Two consumers with the dead branch:
  - `src/features/chat/components/ProjectSettingsPanel.tsx:442`
    (`getProviderIdFor`, a NOTE-marked branch copy of the other file's function)
  - `src/features/settings/components/SubagentModelSettings.tsx:232`
    (the original, per the NOTE comment)
- Both consumers use `getProviderIdFor(model)` → `findModel(cat, pid, model.model_id)`
  for the model card (`getMeta`), and fall back to a hard-coded host table
  ending in `return 'openai'`.
- `datas.activatedModels` (legacy local-model entries) also flow through
  `allAvailableModels()` (the `local` arm) and never carry `provider_id` —
  those keep the URL heuristic, which correctly resolves local engine URLs.

## Commands you will need

| Purpose    | Command                                       | Expected on success |
| ---------- | ---------------------------------------------- | ------------------- |
| Typecheck  | `npm run typecheck`                            | exit 0              |
| Lint       | `npm run lint`                                | exit 0              |
| Unit tests | `npm run test:unit`                            | all pass            |
| i18n check | `npm run check:i18n`                          | exit 0 (no new keys)|
| Gates      | `npm run check:gates`                         | exit 0              |

## Scope

**In scope**:

- `src/core/store/types.ts` (add the field)
- `src/core/store/chat.ts` (set the field, drop the cast)
- `src/features/chat/components/ProjectSettingsPanel.tsx` (typed read)
- `src/features/settings/components/SubagentModelSettings.tsx` (typed read)

**Out of scope**:

- `src/core/utils/models.ts` `detectProviderByUrl` / `KNOWN_HOSTS` — stays; it
  is the fallback for entries without `provider_id`.
- The two `getProviderIdFor` copies' other differences (`.trim()`,
  deepseek.ai) — the NOTE says "confirm before merging"; do NOT merge the
  functions in this plan, keep the divergence and only fix the shared head.
- Backend `ActivatedModel` (Rust struct) — the field is frontend-only; it is
  not persisted and not part of the IPC payload for turn execution.

## Git workflow

- Branch: `advisor/029-provider-id-dead-branch`
- Commit: `fix(models): carry provider_id through allAvailableModels; drop dead heuristic fast-path`
- Do NOT push.

## Steps

### Step 1: Declare the field

In `src/core/store/types.ts`, add to `ActivatedModel`:

```ts
  /** Owning provider config id (cloud models from providerConfigs); absent for
   * legacy local-model entries — those classify via URL heuristics. */
  provider_id?: string;
```

**Verify**: `npm run typecheck` → exit 0.

### Step 2: Set the field, drop the lie

In `src/core/store/chat.ts`, change the map literal to include
`provider_id: m.provider,` and change the cast to plain `as ActivatedModel`
(or remove the cast entirely if the literal then conforms). Keep the
conditional engine/local_path spread exactly as is.

**Verify**: `npm run typecheck` → exit 0.

### Step 3: Typed reads in both consumers

In both `getProviderIdFor` copies, replace

```ts
if ((model as any).provider_id) return (model as any).provider_id;
```

with

```ts
if (model.provider_id) return model.provider_id;
```

Leave the rest of each function untouched (including the closing
`return 'openai'` fallback — it still serves legacy local entries and
provider-config-less models).

**Verify**: `npm run typecheck` → exit 0; `rg -n "provider_id" src` shows
only the type decl, the producer assignment, and the two typed reads.

### Step 4: Check + tests

**Verify**:

- `npm run lint` → exit 0
- `npm run test:unit` → all pass
- `npm run check:gates` → exit 0

## Test plan

- No new unit test mandated: `allAvailableModels` reads global store signals
  wired to Tauri IPC; there is no existing test seam for it, and creating a
  store-fixture harness is out of proportion for this change. The existing
  suite must stay green (`models.test.ts` covers adjacent model utilities).
- Manual verification note for the reviewer: with a custom-URL provider config
  (non-openai host) enabled, the project settings model list should now show
  catalog metadata for that provider's models.

## Done criteria

- [ ] `rg -n "as ActivatedModel & \{ provider_id" src` returns nothing
- [ ] `rg -n "\(model as any\).provider_id" src` returns nothing
- [ ] `npm run typecheck && npm run lint && npm run test:unit` all exit 0
- [ ] Only the four in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Any consumer relies on `provider_id` being ABSENT to trigger the heuristic
  (search `rg -n "provider_id" src` after step 2 — if a reader different from
  the two above appears, report it).
- The `as ActivatedModel & { provider_id: string }` cast turns out to guard
  a serialization path (it does not today — the value only flows into
  in-memory selectors — but if `git grep` shows the literal being sent over
  IPC, stop).
- Typecheck reveals `ActivatedModel` literals elsewhere that would need the
  field as required rather than optional — keep it optional, never widen.

## Maintenance notes

- The NOTE-marked divergence between the two `getProviderIdFor` copies is now
  purely in the host table; a follow-up consolidation (single helper in
  `core/utils/models.ts` beside `detectProviderByUrl`) remains open and worth
  an issue.
- If catalog metadata lookup for custom providers becomes wrong after this
  change (a provider id that does not exist in the models.dev catalog),
  `findModel` returns null — same behavior as today's `'openai'` misguess, so
  no regression path exists.
