# Plan 003: Close the apps-domain IPC trust gaps (app_id joins, import/export paths, ai/image URL, hash check, read_artifact)

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/commands/apps src-tauri/src/commands/llm/tool_specs.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M (five S-sized fixes, one subsystem)
- **Risk**: LOW-MED
- **Depends on**: none
- **Category**: security
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

The micro-app platform (`commands/apps/`) has five spots where a frontend
string crosses the IPC boundary and reaches a filesystem or network sink
without the validation the rest of the codebase treats as mandatory
("a path string crossing the IPC boundary is NOT proof of user intent" —
the doctrine stated in `src-tauri/src/commands/export.rs:15-21`). The worst
is the uninstall path: a raw `app_id` is joined into a directory and
recursively deleted. None of these require an exploit chain beyond a
compromised webview (XSS or a poisoned npm dependency), which is exactly the
threat the repo's own `path_safety` module documents
(`src-tauri/src/core/path_safety.rs:1-14`).

All five fixes reuse validators/approval machinery that already exists in
the same module tree — this is wiring, not design.

## Current state

Files and roles:

- `src-tauri/src/commands/apps/mod.rs` — app install/remove/bridge
  commands.
- `src-tauri/src/commands/apps/store.rs` — per-app storage (apps.db
  wrapper).
- `src-tauri/src/commands/apps/manifest.rs` — manifest parsing; contains
  the id validator we need:

```rust
// src-tauri/src/commands/apps/manifest.rs:332 — is_valid_app_id
// (used at install time and in protocol.rs:128; NOT consulted on remove/store paths)
```

Read it first; note its exact signature (`pub fn is_valid_app_id(id: &str) -> bool`).

- `src-tauri/src/commands/apps/registry.rs` — signed registry parsing.
- `src-tauri/src/commands/apps/bridge.rs` — the sandbox bridge
  (`dispatch`, per-method handlers).
- `src-tauri/src/commands/llm/tool_specs.rs` — the `read_artifact` agent
  tool.
- `src-tauri/src/commands/export.rs` — the session-approved path registry
  (`is_approved_read_path`, the dialog-approval pattern to reuse).

The five defects:

**S1 — unvalidated `app_id` join before recursive delete** (`mod.rs:639`,
`store.rs:565`):

```rust
// src-tauri/src/commands/apps/mod.rs:624-643
pub async fn apps_remove(/* ... */, app_id: String) -> Result<(), String> {
    // ... DB deletes ...
    state.store.purge_app(&app_id)?;
    let dir = state.apps_root().join(&app_id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}
```

```rust
// src-tauri/src/commands/apps/store.rs:562-574
pub(crate) fn purge_app(&self, app_id: &str) -> Result<(), String> {
    // ... DB deletes ...
    let dir = self.root.join(app_id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    // ...
}
```

A traversal-shaped `app_id` (`../../..`) escapes the apps root before
`remove_dir_all`. `files_dir`/`bundle_dir` (`store.rs:385`, `mod.rs:80`)
also join unvalidated (lower severity — backstopped by row lookups — but
fix them in the same pass for uniformity).

**S2 — `apps_import_file`/`apps_export_file` take bare IPC paths**
(`mod.rs:764-800`):

```rust
// src-tauri/src/commands/apps/mod.rs:764-787
pub async fn apps_import_file(/* ... */, source_path: String, /* ... */) -> Result<store::AppFileEntry, String> {
    ensure_enabled(&db_state, &app_id)?;
    require_grant(&db_state, &app_id, "import.file")?;
    state.store.import_file(&app_id, std::path::Path::new(&source_path), /* ... */)
}
```

`import_file` (`store.rs:496`) reads any readable file; `export_file`
(`store.rs:541`) writes any absolute path. The normal UI flow goes through
native dialogs (`src/features/apps/AppHost.tsx:98-117`) — only the backend
gate is missing. Contrast `save_binary_file` (`export.rs:166-175`), which
enforces session-approved dialog paths, and `memory_import_file`
(`src-tauri/src/commands/memory.rs:374`), which refuses unapproved paths.

**S3 — bridge `ai/image` fetches provider-returned URL unvalidated**
(`bridge.rs:471-484`):

```rust
// src-tauri/src/commands/apps/bridge.rs:471-484
} else if let Some(url) = item.get("url").and_then(Value::as_str) {
    match client.get(url).send().await {
```

Contrast `src-tauri/src/utils/generated_images.rs:236,255`, which does
per-hop `validate_http_url` for the identical "provider returns a URL"
case. The bytes land in the app's file storage, app-readable.

**S4 — tautological artifact-hash check** (`registry.rs:569-570`):

```rust
// src-tauri/src/commands/apps/registry.rs:565-572
if !entry
    .artifact
    .sha256
    .eq_ignore_ascii_case(&entry.artifact.sha256)   // compares value with itself — always false
    || entry.artifact.sha256.len() != 64
{
```

Integrity is still enforced at prepare time (the actual digest comparison
at `registry.rs:846`), so no unverified code installs — but the first gate
is dead code on a security boundary and 64-char non-hex digests pass.

**S5 — `read_artifact` joins model-controlled `artifact_id` unvalidated**
(`tool_specs.rs:98`):

```rust
// src-tauri/src/commands/llm/tool_specs.rs:96-99
let path = dir.join(format!("{}.txt", artifact_id));
```

The write side (`commands/llm/handoff.rs:133`) generates UUID ids, so it is
safe; the read side accepts whatever the model sends (prompt injection
surface). Fix with `core::path_safety::safe_join` or a charset check.

Repo conventions that apply:

- User-facing errors via `crate::ierr!(zh, en)` — bilingual macro (see any
  command in `commands/apps/mod.rs` for examples).
- Rust tests are inline `#[cfg(test)]` modules; `registry.rs` already has
  tests (`malformed_artifact_hash_is_rejected` at ~1046).
- `#[tauri::command(async)]` for I/O commands (already the case here).

## Commands you will need

| Purpose           | Command                                                                    | Expected on success |
| ----------------- | -------------------------------------------------------------------------- | ------------------- |
| Apps-module tests | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml apps::`           | pass                |
| Registry tests    | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml registry`         | pass                |
| Full Rust tests   | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                  | pass                |
| Clippy            | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Format            | `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml`           | no diff             |

## Scope

**In scope**:

- `src-tauri/src/commands/apps/mod.rs`
- `src-tauri/src/commands/apps/store.rs`
- `src-tauri/src/commands/apps/registry.rs`
- `src-tauri/src/commands/apps/bridge.rs`
- `src-tauri/src/commands/llm/tool_specs.rs`
- (Read-only reference: `src-tauri/src/commands/apps/manifest.rs`,
  `src-tauri/src/commands/export.rs`, `src-tauri/src/core/path_safety.rs`,
  `src/features/apps/AppHost.tsx` — do NOT modify these except where a step
  explicitly says so.)

**Out of scope**:

- `src-tauri/src/commands/export.rs` — the approval registry is reused, not
  extended. If a new registration helper is needed there, STOP and report.
- The micro-app SDK/examples (`packages/`, `examples/`).
- The bridge's other capabilities (storage, ai.chat) — audited clean.

## Git workflow

- Branch: `dev-fix-apps-ipc-trust` from `dev`.
- One commit per fix (S1..S5) or one commit if landing together; Conventional
  Commits. Example: `fix(apps): validate app ids before filesystem joins`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1 (S1): Validate `app_id` at every filesystem join

1. Read `is_valid_app_id` in `manifest.rs:332` (exact signature and charset
   rule).
2. In `apps_remove` (`mod.rs:624`), add as the FIRST statement:

```rust
if !manifest::is_valid_app_id(&app_id) {
    return Err(crate::ierr!(
        "非法的应用 ID",
        "Illegal app id"
    ));
}
```

(Match the actual `ierr!` call shape used elsewhere in this file — some
take format args.) 3. In `store.rs`, add the same guard inside `purge_app`, `files_dir`, and
`bundle_dir` (defense in depth: the store layer must not depend on
command-layer discipline). `manifest::is_valid_app_id` is in a sibling
module — check the import path (`crate::commands::apps::manifest`). 4. Add one test in `store.rs`'s test module (create if absent — check first;
the file may have none): a traversal-shaped id (`../evil`) passed to
`purge_app` returns `Err` without touching the filesystem, and
`files_dir` likewise rejects it.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml apps::`
→ pass including the new test.

### Step 2 (S2): Gate import/export on dialog-approved paths

1. Read `src-tauri/src/commands/export.rs` — find `is_approved_read_path`
   and the session-approved registry (how dialogs record paths). Also read
   how `memory_import_file` (`memory.rs:374`) uses it.
2. In `apps_import_file` (`mod.rs:764`), after the grant check, add:

```rust
if !crate::commands::export::is_approved_read_path(&source_path) {
    return Err(crate::ierr!(
        "导入路径未经过系统对话框确认，已拒绝读取",
        "Import path was not confirmed through the system open dialog; read refused"
    ));
}
```

(This mirrors `memory.rs` verbatim — check its visibility; if
`is_approved_read_path` is private to `export.rs`, make it `pub(crate)`
— that ONE change to export.rs is allowed.) 3. For `apps_export_file` (`mod.rs:781`), reuse the save-side pattern:
read how `save_binary_file` (`export.rs:166-175`) validates
save-dialog paths (there is an approved-for-write registry or equivalent
— find it) and apply the same check to `target_path`. 4. Read `src/features/apps/AppHost.tsx:98-117` to confirm the UI flow uses
the tauri dialog plugin (so approval recording already happens). If the
frontend uses a DIFFERENT dialog mechanism that does NOT feed the
approval registry, STOP and report — the fix needs a frontend-side
recording step and that changes scope.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml apps::`
→ pass. Add a unit test asserting `apps_import_file`-equivalent store-level
behavior is out of reach (command-layer test needs Tauri state) — instead
add a test on `is_approved_read_path` if not already covered (check
`export.rs`'s test module first).

### Step 3 (S3): Validate the provider-returned image URL

In `bridge.rs`, in the `ai/image` handler (~471-484), before
`client.get(url)`:

```rust
if crate::utils::url_validation::validate_http_url(
    url,
    &crate::utils::url_validation::HttpUrlOptions::default(),
).is_err() {
    return BridgeResponse::err("invalid_params", "the image URL is not allowed");
}
```

Check `HttpUrlOptions::default()` semantics first
(`src-tauri/src/utils/url_validation.rs:39-68`): default = HTTPS-only,
no localhost, no bare IPs. Provider image URLs are normally
HTTPS; if the codebase's own `generated_images.rs:255` uses a different
options preset for the same case, mirror THAT preset instead.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml apps::`
→ pass.

### Step 4 (S4): Fix the tautological hash check

In `registry.rs:565-572`, replace the self-comparison with a hex check:

```rust
let sha_ok = entry.artifact.sha256.len() == 64
    && entry.artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit());
if !sha_ok {
    // ... existing error return
}
```

Extend the existing test `malformed_artifact_hash_is_rejected`
(`registry.rs` ~1046): add a case with a 64-char NON-hex digest (e.g.
64 `z` characters) and assert rejection.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml registry`
→ pass including the extended case.

### Step 5 (S5): Validate `artifact_id` in `read_artifact`

In `src-tauri/src/commands/llm/tool_specs.rs` (~90-110), replace the bare
join:

```rust
let path = crate::core::path_safety::safe_join(&dir, artifact_id)
    .map_err(|e| e)?;
```

Check `safe_join`'s contract first (`core/path_safety.rs:70-104`): it
validates RELATIVE path segments (rejects `..`, absolute, reserved chars)
and returns the joined path. But note we want `"{id}.txt"` — either join
with the id then append the extension, or validate the id charset directly.
Simplest correct shape: keep `format!("{}.txt", artifact_id)` OUT of the
validated part — pass `artifact_id` through `safe_join` and then
`.set_extension("txt")`, OR validate `artifact_id` matches a simple charset
(`[A-Za-z0-9-]`, since the write side generates UUIDs) and reject
otherwise. Choose the `safe_join` route if it composes cleanly; charset
check is acceptable if not. Write the error via `ierr!` bilingual.

Add a test in the same file's test module (or adjacent — check where
tool_specs tests live): traversal-shaped (`../../x`) and absolute (`C:\x`,
`/etc/x`) ids are rejected with an error, not a filesystem read.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml tool_specs`
→ pass (or run the full suite if the module filter matches nothing).

### Step 6: Full gate

**Verify**:

- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` → no diff
- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass
- `npm run check:apps` → pass (the bundle gate; nothing should change)

## Test plan

- S1: store-level rejection test for traversal ids (new).
- S2: `is_approved_read_path` coverage if missing (check existing tests in
  export.rs first).
- S4: extend `malformed_artifact_hash_is_rejected` with the 64-char
  non-hex case.
- S5: rejection test for traversal/absolute artifact ids (new).
- S3: no unit test (network call site); the validation call is the same
  helper other tests already cover.
- All tests inline `#[cfg(test)]`, matching each file's existing module.

## Done criteria

ALL must hold:

- [ ] `grep -n "is_valid_app_id" src-tauri/src/commands/apps/mod.rs src-tauri/src/commands/apps/store.rs` returns matches at the remove/purge/files_dir/bundle_dir sites
- [ ] `grep -n "is_approved_read_path" src-tauri/src/commands/apps/mod.rs` returns a match in `apps_import_file`
- [ ] `grep -n "eq_ignore_ascii_case(&entry.artifact.sha256)" src-tauri/src/commands/apps/registry.rs` returns NO match
- [ ] `grep -n "safe_join\|is_ascii_alphanumeric\|charset" src-tauri/src/commands/llm/tool_specs.rs` returns a match in the read_artifact path
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` exits 0
- [ ] `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `git status` shows only in-scope files (plus the allowed `pub(crate)` visibility tweak in export.rs if needed)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- `is_valid_app_id` does not exist at `manifest.rs:332` or its semantics
  differ (e.g. it validates against installed rows, not charset).
- The AppHost frontend does not use the dialog flow that feeds
  `is_approved_read_path` (S2 then needs frontend changes — out of scope).
- `apps_import_file`/`apps_export_file` are called from anywhere OTHER
  than AppHost (grep the frontend for `appsImportFile`/`appsExportFile`
  via `src/core/api/` wrappers) — additional callers need the same gate.
- Making `is_approved_read_path` visible to `apps/` requires more than a
  `pub(crate)` change.
- The drift check shows any in-scope file changed since `6e99d9e`.

## Maintenance notes

- S1's store-layer guards make the command-layer check redundant defense —
  keep both; the store is reachable from future host surfaces.
- S2 deliberately reuses the export.rs registry rather than inventing an
  apps-specific one; if micro-apps later need programmatic (non-dialog)
  import, that requires a NEW consent surface, not a bypass of this gate.
- S4's fix makes the registry's first gate meaningful; the prepare-time
  digest comparison remains the actual integrity enforcement.
- Reviewer focus: no new user-visible strings outside `ierr!`; no changes
  to bridge capability semantics (only validation added).
