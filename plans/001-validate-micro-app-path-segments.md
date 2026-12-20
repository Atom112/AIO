# Plan 001: Validate micro-app ids and versions before filesystem joins

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat cafd8dd..HEAD -- src-tauri/src/commands/apps/manifest.rs src-tauri/src/commands/apps/mod.rs src-tauri/src/commands/apps/registry.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: MED
- **Depends on**: none
- **Category**: security
- **Planned at**: commit `cafd8dd`, 2026-12-20

## Why this matters

Micro-app ids and versions become directory names beneath the app-data
`apps/` and `staging/` roots, and the install/commit paths call
`remove_dir_all` on those directories. Today `is_valid_version` validates only
the numeric core (`1.2.3`) and silently ignores `-` / `+` suffixes, so a
version such as `1.0.0-../../..` or `1.0.0/..` passes. Registry entry ids are
also used before independent validation. A malicious local app, registry
document, or renderer-supplied commit request can therefore delete or write
directories outside the intended app root.

The fix is a strict, path-safe version grammar plus validation of every
id/version pair before it reaches `Path::join`, `remove_dir_all`, or
`extract_artifact`.

## Current state

Relevant files:

- `src-tauri/src/commands/apps/manifest.rs` — manifest parsing and
  validation; contains `is_valid_version` at lines 351–361. It checks only the
  part before `-`/`+`:
  ```rust
  pub(crate) fn is_valid_version(version: &str) -> bool {
      let core = version.split(['-', '+']).next().unwrap_or("");
      let parts: Vec<&str> = core.split('.').collect();
      parts.len() == 3
          && parts
              .iter()
              .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
  }
  ```
  `AppManifest::validate` calls this check at lines 157–163.

- `src-tauri/src/commands/apps/mod.rs` — `AppsState::bundle_dir` at lines
  83–95 validates only `app_id`, not `version`, before joining:
  ```rust
  fn bundle_dir(&self, app_id: &str, version: &str) -> Result<PathBuf, String> {
      if !manifest::is_valid_app_id(app_id) { ... }
      Ok(self.apps_root().join(app_id).join(version))
  }
  ```
  `install_from_dir` calls this at line 398, builds a staging sibling from
  `manifest.version` at lines 402–406, then `remove_dir_all(&dest)` at
  line 418. `apps_registry_commit` (lines 782–794) passes renderer-supplied
  `app_id` and `version` to `registry::commit_install`.

- `src-tauri/src/commands/apps/registry.rs` — `parse_registry` at lines
  564–574 validates `entry.manifest` with `AppManifest::parse`, but never
  validates `entry.id` / `entry.version` independently. `prepare_app` at
  lines 852–874 joins `staging_root` with `entry.id` and `entry.version`
  before reading the staged manifest. `commit_install` at lines 940–1020
  joins `staging_root` with the command-supplied `app_id` / `version` before
  validating them.

- Existing tests: `manifest.rs` has `#[cfg(test)] mod tests` beginning near
  line 394; `registry.rs` has registry parse tests around lines 1080–1200;
  `mod.rs` has an `AppsState` construction pattern in
  `app_url_is_platform_correct` near line 1288.

- Repository convention: validate path arguments at the boundary with
  `crate::core::path_safety::safe_join`; it rejects absolute paths, `..`,
  drive prefixes, reserved characters, trailing dots/spaces, and reserved
  device names. See the module docs in `src-tauri/src/core/path_safety.rs`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Targeted Rust tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps` | all pass, exit 0 |
| Format check | `cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` | exit 0 |
| Clippy | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0, no warnings |

## Scope

**In scope** (the only files you should modify):

- `src-tauri/src/commands/apps/manifest.rs`
- `src-tauri/src/commands/apps/mod.rs`
- `src-tauri/src/commands/apps/registry.rs`

**Out of scope** (do NOT touch, even though they look related):

- Micro-app storage, bridge, protocol, or registry signing code.
- `src-tauri/src/core/path_safety.rs` — reuse its existing API; do not loosen
  or extend its rules unless a concrete test failure proves it necessary.
- Frontend app-store UI and i18n strings — the existing bilingual `ierr!`
  messages are enough; do not add UI copy.
- Any change to the accepted manifest schema, bundle extensions, or
  capabilities.
- Do not add a new dependency (no `semver` crate).

## Git workflow

- Branch: `dev-fix-micro-app-path-segments` from the current `HEAD`.
- Commit per logical unit (or one commit for this small fix). Use
  Conventional Commits, e.g.
  `fix(security): validate micro-app version path segments`.
- Commit messages are English-first; an optional Chinese translation may
  follow the English body.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Replace `is_valid_version` with a path-safe semver-like validator

In `src-tauri/src/commands/apps/manifest.rs`, replace `is_valid_version` so
that the entire string is constrained, not just the numeric core. Use this
shape (you may factor a private `valid_semver_identifiers` helper):

```rust
/// `1.2.3`, optionally with `-pre` and/or `+build` semver suffixes.
/// Only path-safe ASCII is accepted: ids/versions become directory names.
pub(crate) fn is_valid_version(version: &str) -> bool {
    if version.is_empty() || version.len() > 64 {
        return false;
    }
    if !version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return false;
    }
    // Reject `..` outright; path separators are already excluded above.
    if version.contains("..") {
        return false;
    }
    let without_build = match version.split_once('+') {
        Some((core, build)) => {
            if build.contains('+') || !valid_semver_identifiers(build) {
                return false;
            }
            core
        }
        None => version,
    };
    let core = match without_build.split_once('-') {
        Some((core, pre)) => {
            if !valid_semver_identifiers(pre) {
                return false;
            }
            core
        }
        None => without_build,
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn valid_semver_identifiers(value: &str) -> bool {
    !value.is_empty()
        && value.split('.').all(|identifier| {
            !identifier.is_empty()
                && identifier
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}
```

This keeps existing versions (`0.1.0`, `1.2.3-beta.1`, `2.0.0+build.5`,
`1.0.0-rc.1+build.7`) and rejects separators, `..`, empty suffix identifiers,
and non-ASCII/control characters. Do not special-case any input.

**Verify**: add the unit test described in the Test plan to
`manifest.rs::tests`, then run
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps::manifest`
→ all tests pass, including the new version-validation test.

### Step 2: Validate both path segments in `AppsState::bundle_dir`

In `src-tauri/src/commands/apps/mod.rs`, update `bundle_dir` to validate the
version in addition to the id and to build the path through `safe_join`
(defense in depth even after Step 3):

```rust
fn bundle_dir(&self, app_id: &str, version: &str) -> Result<PathBuf, String> {
    if !manifest::is_valid_app_id(app_id) {
        return Err(crate::ierr!("非法的应用 ID: {}", "Illegal app id: {}", app_id));
    }
    if !manifest::is_valid_version(version) {
        return Err(crate::ierr!(
            "非法的应用版本: {}",
            "Illegal app version: {}",
            version
        ));
    }
    let app_dir = crate::core::path_safety::safe_join(&self.apps_root(), app_id)?;
    crate::core::path_safety::safe_join(&app_dir, version)
}
```

Add a unit test in `mod.rs::tests` that constructs an `AppsState` with a temp
`data_dir` (copy the pattern from `app_url_is_platform_correct`) and asserts
`bundle_dir("io.aio.fixture", "0.1.0")` succeeds while
`bundle_dir("io.aio.fixture", "1.0.0-../../escape")` and
`bundle_dir("../escape", "0.1.0")` fail.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps`
→ all pass.

### Step 3: Validate registry entries before any staging path join

In `src-tauri/src/commands/apps/registry.rs`:

1. In `parse_registry`'s loop over `payload.apps` (around lines 564–574),
   after `AppManifest::parse(...)`, reject entries whose id/version are
   invalid or disagree with the embedded manifest:
   ```rust
   let manifest =
       manifest::AppManifest::parse(&serde_json::to_string(&entry.manifest).unwrap_or_default())?;
   if !manifest::is_valid_app_id(&entry.id)
       || !manifest::is_valid_version(&entry.version)
       || entry.id != manifest.id
       || entry.version != manifest.version
   {
       return Err(crate::ierr!(
           "注册表条目与微应用清单不一致: {}@{}",
           "Registry entry does not match its manifest: {}@{}",
           entry.id,
           entry.version
       ));
   }
   ```
2. At the top of `prepare_app` (before `resolve_artifact`, `remove_dir_all`,
   or any staging join), validate:
   ```rust
   if !manifest::is_valid_app_id(&entry.id) || !manifest::is_valid_version(&entry.version) {
       return Err(crate::ierr!(
           "注册表条目的应用 ID 或版本号非法: {}@{}",
           "Registry entry has an illegal app id or version: {}@{}",
           entry.id,
           entry.version
       ));
   }
   ```
   Then build `app_staging` and `staged` with
   `crate::core::path_safety::safe_join(&conn_paths.staging, &entry.id)?`
   and `safe_join(&app_staging, &entry.version)?`. Keep the sidecar path under
   the validated `app_staging`.
3. At the very top of `commit_install` (around line 940, before
   `staging_root.join(app_id)`), validate the command-supplied
   `app_id`/`version` with the same two checks and use `safe_join` for
   `staging_root.join(app_id)` and `app_id`/`version` staging paths. The
   existing manifest equality check remains in place.

Do not weaken the existing archive-entry checks (`extract_artifact`) or
manifest equality checks.

**Verify**: add the registry parse regression test described below, then run
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps::registry`
→ all pass, including both traversal cases rejected.

### Step 4: Format and lint

**Verify**:
`cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` → exit 0.
`cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`
→ exit 0, no warnings.

## Test plan

Add these deterministic unit tests (no Tauri app runtime, no network):

1. `manifest.rs::tests::version_validation_accepts_semver_and_rejects_path_segments`
   - Accept: `0.1.0`, `1.2.3-beta.1`, `2.0.0+build.5`, `1.0.0-rc.1+build.7`.
   - Reject: empty string, `1.0`, `1.0.0.0`, `1.0.0-../../x`,
     `1.0.0/../x`, `1.0.0+build/../../x`, `1.0.0-`, `1.0.0+`,
     `1.0.0-a..b`, `1.0.0:evil`, `1.0.0-β`.
   - Model after the existing `bundle_paths_and_extensions_are_checked` test
     in the same file.
2. `mod.rs::tests::bundle_dir_rejects_traversal_segments`
   - Construct `AppsState` with a temp `data_dir` (the helper already used in
     `app_url_is_platform_correct`), assert valid coordinates succeed and
     traversal id/version fail.
   - Clean up the temp directory with `remove_dir_all`.
3. `registry.rs::tests::parse_registry_rejects_entry_path_segments`
   - Build a local unsigned registry envelope using the existing
     `envelope(&payload, None)` helper with `remote=false`.
   - Case A: `entry.id = "../escape"` while its `manifest.id` remains
     `"io.a.bad"`; assert `parse_registry` errors.
   - Case B: `entry.version = "1.0.0-../../escape"` while its
     `manifest.version` is `"0.1.0"`; assert `parse_registry` errors.
   - Also assert a normal payload still parses.

Run all three with:
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps`
→ all pass.

## Done criteria

ALL must hold:

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::apps` exits 0; the three new tests exist and pass.
- [ ] `cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` exits 0.
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0.
- [ ] `is_valid_version` rejects `/`, `\`, `..`, and invalid suffix characters for the whole input; `bundle_dir`, `parse_registry`, `prepare_app`, and `commit_install` validate before filesystem joins.
- [ ] No files outside the in-scope list are modified (`git status --short`).
- [ ] `plans/README.md` status row for plan 001 updated.

## STOP conditions

Stop and report back (do not improvise) if:

- The code at the locations in "Current state" does not match the excerpts
  (the codebase has drifted since this plan was written).
- An existing valid app/registry fixture uses a version that the strict
  validator rejects and you cannot distinguish it from a traversal case.
  Do not loosen validation to make fixtures pass; report the fixture.
- `safe_join` rejects an otherwise valid semver version or app id; report the
  exact input and reason instead of bypassing `safe_join`.
- A step's verification fails twice after a reasonable fix attempt.
- The fix appears to require touching an out-of-scope file.

## Maintenance notes

- Future changes to the micro-app bundle layout or registry schema must keep
  every path segment validated before `Path::join`; a new field used as a
  filename must be added to this validation boundary.
- Reviewers should verify that `apps_registry_commit` cannot reach
  `remove_dir_all` with unvalidated `version`, because that command accepts
  both values over IPC.
- `is_valid_version` is intentionally stricter than arbitrary semver
  (length ≤ 64 and path-safe ASCII only). If the app store later needs
  Unicode or very long build metadata, extend the validator deliberately and
  add tests for every new character class.
