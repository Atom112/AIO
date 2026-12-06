# Plan 007: Dependency refresh — unused manifest entries, vitest security bump, RUSTSEC-driven cargo update

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock`
> If any of these changed since this plan was written, compare the
> "Current state" facts against the live files (especially: are the three
> unused deps still unused?) before proceeding; on a mismatch, treat it as
> a STOP condition.

## Status

- **Priority**: P2
- **Effort**: S-M
- **Risk**: LOW (dev-only for the npm bump; LOW-MED for cargo update —
  it touches the build graph)
- **Depends on**: none
- **Category**: dependencies
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

Three independent hygiene items found by the audit:

1. **Dead manifest entries**: `cropperjs` and `solid-motionone` are in
   `package.json` `dependencies` with zero imports anywhere in `src/`;
   `auto-launch` is in `src-tauri/Cargo.toml` with zero references (the
   app hand-implements auto-start per platform in
   `src-tauri/src/commands/config.rs:977-1138`). They bloat every install
   and mislead contributors about which mechanisms the app uses.
2. **vitest 5.0.0 ships the `@vitest/mocker` advisories** (GHSA-qxg6-89mg-rqv8
   code injection; GHSA-xp26-3454-mjgp Windows backslash traversal) —
   dev-only exposure, but the fix is a lockfile-level bump to ≥5.0.3.
3. **The Rust lockfile carries 9 RUSTSEC advisories**, the important ones:
   `libsqlite3-sys 0.37` (bundled C SQLite CVE — this is the C library
   compiled into EVERY chat DB), `cookie 0.18.1`, `quinn-udp 0.5.15`,
   `rustls-webpki 0.103.15` + `webpki-roots/webpki-root-certs 1.0.9`
   (distrusted intermediates), `url 2.5.8` (stack overflow in
   `Url::origin()`), and `zip 4.6.1` (only via `tauri-plugin-updater`;
   the app's own zip is 9.0.5). A targeted `cargo update` moves most of
   these within semver-compatible ranges.

## Current state

- `package.json:37` — `"cropperjs": "^1.6.2"` (verified zero imports:
  `grep -rn "cropperjs" src/ index.html` → empty).
- `package.json:46` — `"solid-motionone": "^1.0.4"` (zero imports;
  animations use `solid-transition-group`, see `src/Layout.tsx:13`).
- `src-tauri/Cargo.toml:82` — `auto-launch = "0.6"` (zero `auto_launch`
  references; auto-start is hand-implemented in
  `src-tauri/src/commands/config.rs:977-1138` — Windows `reg` spawn,
  macOS LaunchAgent, Linux `.desktop`).
- `package-lock.json` — vitest 5.0.0 (`node_modules/vitest` entry).
- `src-tauri/Cargo.lock` — contains both `zip 4.6.1` (via
  tauri-plugin-updater only) and `zip 9.0.5` (the app's own minimal-features
  pin — Cargo.toml:51 documents the RUSTSEC rationale); the 9 advisories
  listed above.
- **Environment fact**: the repo ships `.cargo/config.toml` replacing
  crates.io with a CN mirror (rsproxy) for dev machines; CI removes it
  (`.github/workflows/ci.yml:105-114` explains). If `cargo update` stalls
  on this machine, follow the documented removal in
  `docs/en/development/getting-started.md` or set
  `CARGO_REGISTRIES_*` overrides — do NOT delete the config file from the
  repo.

Repo conventions that apply:

- Dependency upgrades are their own commit type: `chore(deps)` per
  CONTRIBUTING.md §3.
- The `zip` crate stays at major 9 with `default-features = false,
features = ["deflate"]` — do not "unify" the two zip majors; the updater
  plugin's copy is its own dependency.
- `@aio/models-data` is a `file:../aio-models-data` sibling — its zod
  advisory (GHSA-mrhx-c7xc-m3w5, no fix available) is OUT OF SCOPE here
  (belongs to the sibling repo).

## Commands you will need

| Purpose            | Command                                                                            | Expected on success                                              |
| ------------------ | ---------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| Install (relock)   | `npm ci` or `npm install`                                                          | exit 0                                                           |
| Full frontend gate | `npm run check:frontend`                                                           | all pass (i18n, docs, gates, prettier, lint, tsc, vitest, build) |
| Cargo update       | `cargo +1.97.1 update --manifest-path src-tauri/Cargo.toml` (targeted: see Step 3) | lockfile updated                                                 |
| Full Rust gate     | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                          | all pass                                                         |
| Clippy             | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`         | exit 0                                                           |
| Audit              | `cargo +1.97.1 audit --file src-tauri/Cargo.lock` (if cargo-audit installed)       | advisory list shrinks                                            |
| npm audit          | `npm audit`                                                                        | critical (cross-spawn, dev-only) resolved or unchanged-dev-only  |

## Scope

**In scope**:

- `package.json`, `package-lock.json` (remove 2 deps, bump vitest)
- `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` (remove auto-launch,
  targeted cargo update)

**Out of scope**:

- Any source file changes (this plan is manifests + lockfiles ONLY — if
  removing a dep breaks the build, the dep wasn't dead → STOP).
- `@aio/models-data` / zod (sibling repo).
- The 12 moderate npm advisories in the eslint chain (dev-only,
  fix-available via unrelated major bumps — noise here).
- Upgrading `zip 4.6.1` inside tauri-plugin-updater (plugin's own dep
  graph; can't be moved without a plugin release).

## Git workflow

- Branch: `dev-chore-deps-refresh` from `dev`.
- Three commits: (1) remove unused deps, (2) vitest bump, (3) cargo update.
  All `chore(deps):` subjects. Example:
  `chore(deps): remove unused cropperjs, solid-motionone, auto-launch`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Remove the three dead entries

1. In `package.json`, delete the `cropperjs` and `solid-motionone` lines
   from `dependencies`.
2. In `src-tauri/Cargo.toml`, delete `auto-launch = "0.6"` (line ~82).
3. `npm install` (relock), then regenerate Cargo.lock:
   `cargo +1.97.1 update --manifest-path src-tauri/Cargo.toml -p auto-launch`
   (or simply build once — removing a dep from the manifest drops it from
   the lock on the next resolve; verify with:
   `grep -c "auto-launch" src-tauri/Cargo.lock` → 0).
4. Sanity: `grep -rn "cropperjs\|solid-motionone" src/ index.html package.json`
   → no matches; `grep -n "auto-launch" src-tauri/Cargo.toml` → no match.

**Verify**: `npm run check:frontend` → all pass (proves nothing imported
them). Then `cargo +1.97.1 check --manifest-path src-tauri/Cargo.toml`
→ compiles (proves no Rust reference).

### Step 2: Bump vitest

1. `npm install -D vitest@^5.0.3` (keeps within major 5; check
   `package.json` devDependencies range updates accordingly).
2. `npm run test:unit` → all pass. If a test breaks due to mocker behavior
   changes, inspect — but 5.0.0 → 5.0.3 is a patch line; breakage is a
   STOP condition.

**Verify**: `npm audit` → the two `@vitest/mocker` advisories no longer
appear; `npm run test:unit` → all pass.

### Step 3: Targeted cargo update for the RUSTSEC set

1. Run `cargo +1.97.1 update --manifest-path src-tauri/Cargo.toml -p libsqlite3-sys -p cookie -p quinn-udp -p rustls-webpki -p webpki-roots -p webpki-root-certs -p url`
   (update only the advisories that have in-range fixes). If
   `libsqlite3-sys` is pinned by the `rusqlite 0.39` requirement and
   cannot move in-range, note it and proceed with the rest — the bundled
   SQLite CVE then needs a rusqlite bump, which is a STOP-and-report, not
   a forced upgrade.
2. Confirm the app's own `zip` stays at 9.x:
   `grep -A1 '^name = "zip"' src-tauri/Cargo.lock` → the 9.0.5 entry
   unchanged (the 4.6.1 entry belongs to tauri-plugin-updater and is out
   of scope).
3. Full test + clippy (rusqlite/libsqlite3-sys updates touch EVERYTHING —
   the whole Rust suite is the real gate here).

**Verify**:

- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass
- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- If available: `cargo audit --file src-tauri/Cargo.lock` → fewer advisories
  (cookie, quinn-udp, rustls-webpki, webpki-roots, url resolved;
  libsqlite3-sys maybe; zip 4.6.1 expected to remain — plugin-owned)

### Step 4: Full repo gate

**Verify**: `npm run verify` → all pass (frontend + Rust). This is the
repo's own definition of done for dependency PRs.

## Test plan

- No new tests — the existing full suite IS the verification (dependency
  changes can only be validated by everything staying green).
- Note in the PR body: which advisories were resolved, which remain and
  why (plugin-owned / sibling-repo / no-fix).

## Done criteria

ALL must hold:

- [ ] `grep -rn "cropperjs\|solid-motionone" package.json src/ index.html` → no matches
- [ ] `grep -n "auto-launch" src-tauri/Cargo.toml src-tauri/Cargo.lock` → no matches
- [ ] `grep -A1 '"node_modules/vitest"' package-lock.json | grep version` shows ≥5.0.3
- [ ] `npm audit` no longer lists @vitest/mocker advisories (GHSA-qxg6-89mg-rqv8, GHSA-xp26-3454-mjgp)
- [ ] The app's own zip entry in Cargo.lock is still 9.x
- [ ] `npm run verify` exits 0 end-to-end
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- Removing any dep breaks compile/tests (the dep was NOT dead — the audit
  was wrong; restore it and report which one).
- `libsqlite3-sys` cannot move to ≥0.39 without bumping `rusqlite` major
  (report; a rusqlite major is its own plan — it re-serializes every DB
  type).
- The vitest patch bump changes test behavior (mocker semantics are not
  supposed to move within 5.0.x).
- `cargo update` wants to move a tauri/plugin crate minor that the
  Cargo.toml alignment comment (lines 23-27) pins against — restrict the
  update further instead of forcing it.
- Network/registrar stalls make `cargo update` unusable on this machine
  after following the documented rsproxy removal (report; do not delete
  `.cargo/config.toml` from the repo).

## Maintenance notes

- The remaining unfixable-in-repo items after this plan: zod via
  @aio/models-data (sibling repo must bump), zip 4.6.1 via
  tauri-plugin-updater (upstream plugin), and whatever libsqlite3-sys
  pin rusqlite holds — list them in the PR so the next audit doesn't
  re-derive.
- A recurring guard was suggested by the audit (check unused manifest deps
  in check-gates.mjs) but deliberately NOT included here — gate changes are
  their own PR per repo policy. Note it as an issue, not a drive-by.
- Watch on the next `cargo +1.97.1 update`: the tauri minor alignment
  rule (Cargo.toml:23-27) — npm/cargo versions must stay in lockstep.
