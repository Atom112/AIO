# Plan 034: One error convention for `load_app_config` — decide once, apply everywhere

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src-tauri/src/core/config.rs src-tauri/src/commands/llm/ src-tauri/src/commands/memory.rs src-tauri/src/commands/local_model_download.rs src-tauri/src/core/model_registry.rs src-tauri/src/services/memory/ src-tauri/src/plugins/llm.rs src-tauri/src/commands/apps/bridge.rs`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: LOW
- **Depends on**: none (mechanical; no file overlap with 027/028/032 in the
  same regions — `services/memory/mod.rs` overlaps 028 only at the import
  level)
- **Category**: tech-debt
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

`load_app_config(app)` currently returns `Err` only when the app-config dir
is unresolvable (the no-file case returns `Ok(default)`), so every
`unwrap_or_default()` swallow is dead defense TODAY. But the convention is
decided anew at 16 call sites: 13 blanket-default, 3 propagate. If the
loader ever gains a real error mode (config cache poison, keychain outage
already `?`s internally), 13 sites will silently reset the user's sandbox /
memory / model settings while 3 surface the error. This plan makes the
choice once, in one named helper, so the policy is greppable and auditable.

## Current state

- Loader: `src-tauri/src/core/config.rs:377-405` —
  `load_app_config(app) -> Result<AppConfig, String>`: cache hit, else
  `load_app_config_uncached` (file read + schema migration + keychain
  resolution). Missing file → `Ok(AppConfig::default())`.
- Blanket-default sites (13, all `load_app_config(app).unwrap_or_default()`
  or `.unwrap_or_default()` chains):
  - `src-tauri/src/commands/llm/mod.rs:645`, `:858` (sandbox config)
  - `src-tauri/src/commands/llm/turn_runner.rs:158`
  - `src-tauri/src/commands/llm/subagents.rs:1242`
  - `src-tauri/src/commands/llm/sandbox_expand.rs:198`
  - `src-tauri/src/commands/memory.rs:50` (`load_cfg` helper)
  - `src-tauri/src/commands/local_model_download.rs:104`
  - `src-tauri/src/core/model_registry.rs:276`, `:295`
  - `src-tauri/src/services/memory/consolidate.rs:285`
  - `src-tauri/src/services/memory/extract.rs:77`
  - `src-tauri/src/services/memory/llm.rs:18`
  - `src-tauri/src/services/memory/mod.rs:53`, `:82` (migration reads)
  - `src-tauri/src/services/memory/retrieve.rs:88-104` (`.unwrap_or_default()`
    on the config portion)
  - `src-tauri/src/services/memory/tools.rs:294`, `:532`
    (`.map(...).unwrap_or(...)` — same family)
  - `src-tauri/src/plugins/llm.rs:18` area (`services/memory/llm.rs` is the
    actual site — verify with the grep in Done criteria)
  - `src-tauri/src/commands/apps/bridge.rs:344`
- Propagating sites (3): `commands/config.rs:54` (`?`), `commands/config.rs:1148`
  / `:1158` (`?`), `services/memory/code.rs:92` (match arm Err fallback —
  inspect before changing), `commands/llm/btw.rs:131`
  (`.map(...).unwrap_or(false)`), `commands/local_model_download.rs:817`
  (`?` in `local_models_set_dir`).
- Comment convention: the `H-3` block above `load_app_config` documents the
  cache; extend that doc block with the new policy note.

## Commands you will need

| Purpose    | Command                                                                                   | Expected on success |
| ---------- | ------------------------------------------------------------------------------------------ | ------------------- |
| Format     | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                        | exit 0              |
| Clippy     | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`   | exit 0              |
| Rust tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml`                                  | all pass            |

## Scope

**In scope**:

- `src-tauri/src/core/config.rs` (new helper + doc note)
- The 16 call-site files listed above.

**Out of scope**:

- `load_app_config`'s error semantics themselves (do not change when it
  returns Err).
- `save_app_config`, `patch_app_config`, the config cache (H-3).
- The three propagating sites' behavior — they keep propagating; only their
  comment (if any) may be aligned.

## Git workflow

- Branch: `advisor/034-config-error-convention`
- Commit: `refactor(config): single named fallback for load_app_config`
- Do NOT push.

## Steps

### Step 1: Add the named helper with the policy comment

In `core/config.rs`, directly below `load_app_config`:

```rust
/// Load the app config for read paths that must not fail (tool execution,
/// memory pipeline, directory resolution). Policy (decided once, audit
/// here): the loader returns Err only when the app-config dir is
/// unresolvable — an environment that is broken anyway — so these readers
/// fall back to defaults and warn. If load_app_config ever gains a real
/// error mode (cache poison, keychain outage), revisit EVERY caller of this
/// helper; write paths continue to propagate with `?`.
pub fn load_app_config_or_default(app: &AppHandle) -> AppConfig {
    match load_app_config(app) {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::warn!("[config] 读取 app config 失败，使用默认值: {e}");
            AppConfig::default()
        }
    }
}
```

The warn is new signal at zero behavior cost (the Err path is
near-impossible today; when it fires, it was invisible before).

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: Migrate the 13 blanket sites

Mechanically replace
`crate::core::config::load_app_config(app).unwrap_or_default()` with
`crate::core::config::load_app_config_or_default(app)` at every blanket site
listed in Current state. For the chained variants
(`load_app_config(app).map(|c| c.field).unwrap_or(x)`), only migrate when the
fallback value equals the field's default in `AppConfig::default()` — if a
site uses a NON-default fallback (e.g. `btw.rs:131`
`.map(|cfg| cfg.memory_enabled).unwrap_or(false)` — check whether
`memory_enabled` defaults to true), KEEP it as-is and note it in the commit
message (that site encodes fail-closed intent, which the helper would erase).

Check each of these before migrating; expected results:
- `btw.rs:131` — if `memory_enabled` defaults to `true` and the site uses
  `false`, it is deliberate fail-closed: leave unchanged with its existing
  comment.
- `tools.rs:294`/`:532` — same test for `memory_dedup_threshold` (0.92) and
  `memory_query_rewrite` (false).
- `retrieve.rs:88-104` and `memory/mod.rs:53`/`:82` — these are legacy
  migration reads; migrating to the helper is correct (empty embedding cfg
  then normalizes).

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: Grep audit

Run `rg -n "load_app_config\(.*unwrap_or_default|load_app_config\(app\)\s*$" src-tauri/src` (multiline awareness not needed — run
`rg -n "unwrap_or_default" src-tauri/src | rg "config"` too). Every remaining
`.unwrap_or_default` on the config loader must be either gone or justified by
a fail-closed comment.

**Verify**: the greps return only the three intentional fail-closed sites
(if any) with comments.

### Step 4: Format, clippy, tests

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml` → all pass

## Test plan

- No new tests — pure naming/logging refactor; the existing suite (config
  round-trip tests live in `config.rs`'s test module) is the net.

## Done criteria

- [ ] `rg -n "load_app_config" src-tauri/src | rg "unwrap_or_default"` returns ≤3 matches, each with a fail-closed comment
- [ ] `load_app_config_or_default` exists in `core/config.rs` with the policy doc comment
- [ ] All three Step-4 commands exit 0
- [ ] `plans/README.md` status row updated

## STOP conditions

- A blanket site turns out to be on a WRITE path (persisting the defaulted
  config back) — defaulting + persisting would erase user settings; convert
  that site to `?` and report it.
- Step 2's per-site default-value verification finds a site where the
  fallback differs from `AppConfig::default()` AND the difference is not
  obviously fail-closed intent — report the site rather than guessing.
- `AppConfig`'s `Default` impl has side effects (it does not — plain field
  defaults — but verify `impl Default for AppConfig` before assuming).

## Maintenance notes

- The helper is now the audit point: reviewer of any future config-error
  change starts at its doc comment.
- Write paths (`local_models_set_dir`, `commands/config.rs` saves) keep `?` —
  that split (read = default+warn, write = propagate) is the convention.
