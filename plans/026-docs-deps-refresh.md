# Plan 026: Docs/dependency refresh (Tauri version, capability table, vLLM note, serde_yaml, crates mirror)

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- README.md README.zh-CN.md AGENTS.md docs/en/development/micro-apps.md docs/zh/development/micro-apps.md src-tauri/Cargo.toml src-tauri/Cargo.lock .cargo/config.toml .github/workflows/ci.yml src-tauri/src/plugins/harness/toolconf.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P3
- **Effort**: S–M
- **Risk**: LOW (docs) / MED (registry replacement removal)
- **Depends on**: none
- **Category**: docs / deps
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

Four small drifts with concrete cost:

1. **Tauri version docs are wrong.** `README.md`, `README.zh-CN.md` and
   `AGENTS.md` say Tauri 2.11; `Cargo.toml` requires `tauri = "2.12"` and its
   own comment says the crate minor MUST match `@tauri-apps/api` (2.12.3).
   `AGENTS.md` is the single source of truth for coding agents.
2. **Micro-app capability table is stale.** It marks
   `storage.file`, `vector.self`, `import.file`, `export.file`, `ui.notify`,
   `ui.openLink`, `ui.theme`, `ai.image` as “not implemented yet”, but the
   bridge implements them (`commands/apps/bridge.rs:80-292`) and the same doc
   later documents them as implemented.
3. **README says vLLM is not exposed** while the settings UI iterates
   `LOCAL_ENGINE_PROVIDERS` and renders the vLLM card
   (`src/features/settings/components/ProviderList.tsx:431`).
4. **`serde_yaml 0.9.34+deprecated`** parses and rewrites the user's CLI-agent
   config files (`plugins/harness/toolconf.rs`). Upstream is archived; the
   module's safety promise (“every write is validated by re-parsing”) rests on a
   dead parser. Separately, `.cargo/config.toml` silently replaces crates.io
   with `rsproxy` for every local build on all platforms, while CI deletes it —
   dev and CI resolve from different registries.

## Current state

- `README.md:9` badge `Tauri-2.11`; `README.md:77` `| Desktop | Tauri 2.11 |`;
  `README.zh-CN.md:10,78` identical; `AGENTS.md:25` `2.11.x`.
- `src-tauri/Cargo.toml:27` `tauri = { version = "2.12", ... }`;
  `package.json` `@tauri-apps/api: ~2.12.3`.
- `docs/en/development/micro-apps.md:44-59` capability table; the section
  “Implemented methods beyond ai/chat and storage/kv” (`:100+`) contradicts it.
  Chinese mirror `docs/zh/development/micro-apps.md` has the same table.
- `README.md:52-54` vLLM note; `src/core/utils/models.ts:78-90` defines the
  vLLM provider; `ProviderList.tsx:431` renders all local engines.
- `src-tauri/Cargo.toml:40` `serde_yaml = "0.9"`; `Cargo.lock:5705-5708`
  `0.9.34+deprecated`; call sites only in `plugins/harness/toolconf.rs`
  (`:243,650-651,801-831,913-918,1319-1330`).
- `.cargo/config.toml:1-7` rsproxy replacement; `.github/workflows/ci.yml`
  step “Use official crates registry on CI runners” runs
  `rm -f .cargo/config.toml`.

## Scope

**In scope**

- `README.md`, `README.zh-CN.md`, `AGENTS.md`
- `docs/en/development/micro-apps.md`, `docs/zh/development/micro-apps.md`
- `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`
- `src-tauri/src/plugins/harness/toolconf.rs` (imports only)
- `.cargo/config.toml`
- `.github/workflows/ci.yml` (remove the now-unneeded deletion step)
- `docs/en/development/getting-started.md`, `docs/zh/development/getting-started.md`
  (document the opt-in mirror)

**Out of scope**

- Any code behavior change beyond the YAML crate swap.
- Other dependency bumps.
- `docs/zh/README` mirrors of README (there is no separate tech-stack table;
  check before editing).

## Git workflow

- Branch: `advisor/026-docs-deps-refresh`
- Commits (separate): `docs: sync Tauri version, capability table and vLLM note`,
  `chore(deps): replace deprecated serde_yaml`, `chore(build): stop overriding
crates.io globally`.
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose        | Command                                                                                      | Expected on success |
| -------------- | -------------------------------------------------------------------------------------------- | ------------------- |
| Docs links     | `npm run check:docs`                                                                         | exit 0              |
| i18n parity    | `npm run check:i18n`                                                                         | exit 0              |
| Harness tests  | `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness`                   | all pass            |
| Clippy         | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`     | exit 0              |
| Cargo metadata | `cargo +stable metadata --manifest-path src-tauri/Cargo.toml --format-version 1 > /dev/null` | exit 0              |

## Steps

### Step 1: Tauri version

Update all four rows to `2.12` / `2.12.x`. In `AGENTS.md`, the table row is
`| Desktop Framework | Tauri | 2.11.x |` → `2.12.x`. Also fix the badge text.
Add a note in `AGENTS.md` that the minor must match `@tauri-apps/api`
(the existing Cargo.toml comment is the source).

**Verify**: `npm run check:docs` → exit 0.

### Step 2: Micro-app capability table

Rewrite the table so implemented methods are listed as implemented:
`ai.chat`, `storage.kv`, `storage.file`, `vector.self`, `import.file`,
`export.file`, `ui.notify`, `ui.openLink`, `ui.theme`, `ai.embed`, `ai.image`.
Keep:

- `network.allow` must stay empty; `net.fetch` is refused in v1 (no proxy).
- capabilities outside the manifest list fail install.
- the bridge authorizes against granted capabilities, not the manifest.

Mirror the edit in `docs/zh/development/micro-apps.md` with the same rows.

**Verify**: `npm run check:docs` → exit 0; diff the two files to confirm the
tables match.

### Step 3: vLLM README note

Replace the `[!NOTE]` that says the settings UI only exposes llama.cpp with a
short accurate note: vLLM is registered and exposed alongside llama.cpp and
Ollama; it requires a user-installed Python/vLLM environment (no bundled
download). Do the same in `README.zh-CN.md`.

**Verify**: `grep -n "only exposes llama.cpp\|仅暴露 llama.cpp" README.md README.zh-CN.md` → no matches.

### Step 4: Replace `serde_yaml`

- `Cargo.toml`: `serde_yaml = "0.9"` → `serde_yaml_ng = "0.10"` (maintained
  drop-in fork; same `Value/Mapping/from_str/to_string` API).
- `toolconf.rs`: replace every `serde_yaml::` with `serde_yaml_ng::` (imports
  and paths). No logic change.
- `Cargo.lock`: regenerate via the build (`cargo +stable check`) — do not hand-
  edit the lockfile.

**Verify**:

- `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness::toolconf` → pass
- `grep -rn "serde_yaml" src-tauri/src src-tauri/Cargo.toml` → only
  `serde_yaml_ng` matches
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

Existing toolconf tests must prove structured YAML writes still parse back
(the module already validates every write by re-parsing).

### Step 5: Remove the global crates mirror

1. Delete `.cargo/config.toml` (or replace it with a comment-only file that
   explains the opt-in; deleting is cleaner).
2. Remove the CI step “Use official crates registry on CI runners” (it only
   existed to undo the file).
3. In `docs/en/development/getting-started.md` and the zh mirror, add a short
   troubleshooting snippet: if `cargo` fails TLS negotiation with Schannel on
   Windows, add the `[source.crates-io] replace-with = "rsproxy"` block to the
   **user-level** `~/.cargo/config.toml`, not the repo.

**Verify**:

- `cargo +stable metadata --manifest-path src-tauri/Cargo.toml --format-version 1 > /dev/null`
  → exit 0 (fetches from crates.io)
- `git diff --stat` shows `.cargo/config.toml` deleted and the CI step removed.

**If the metadata command fails because this machine cannot reach crates.io**:
revert only Step 5 (restore the file and CI step), commit the rest, and report
the environment blocker — do not leave the repo unbuildable for local
contributors.

### Step 6: Full checks

**Verify**:

- `npm run check:docs` → exit 0
- `npm run check:i18n` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness` → pass
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

## Test plan

- Docs: `check:docs` link checker + a manual read of both micro-app tables.
- Deps: existing `toolconf` tests (YAML round-trip) + `cargo metadata` for the
  registry change.
- No new tests required; the YAML swap is covered by existing round-trip tests.

## Done criteria

- [ ] `npm run check:docs` exits 0
- [ ] `npm run check:i18n` exits 0
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml plugins::harness` passes
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -rn "2.11" README.md README.zh-CN.md AGENTS.md` returns no Tauri-version matches
- [ ] `grep -rn "serde_yaml" src-tauri/Cargo.toml src-tauri/src` returns no match for the bare old crate
- [ ] `.cargo/config.toml` is gone (or the STOP/rollback path was taken and reported)
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `serde_yaml_ng` does not expose the same API surface used by
  `toolconf.rs` (test compile; if not, try `serde_norway` and report the choice).
- Stop if removing the repo-level crates mirror breaks the local build and the
  user-level opt-in cannot be verified — take the rollback path above.
- Stop if the zh docs mirror intentionally diverges (read it before editing).
- Stop if a README claim is actually correct because a feature is gated at
  runtime (verify `ProviderList` rendering before deleting the vLLM note).

## Maintenance notes

- Version rows in `AGENTS.md`/README are restatements of the manifests; a future
  bump must touch both or the docs rot again. A `check:docs` assertion comparing
  `Cargo.toml`'s tauri minor to the table would prevent recurrence.
- `serde_yaml_ng` is a fork; watch its release cadence at dependency-review
  time. If it stalls, `serde_norway` is the fallback.
- Never reintroduce a repo-level registry replacement: it silently changes the
  supply chain for every contributor.
