# Plan 003: Normalize session-approved read paths on record and lookup

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat cafd8dd..HEAD -- src-tauri/src/commands/export.rs src-tauri/src/commands/attachment.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `cafd8dd`, 2026-12-20

## Why this matters

Plan 025 introduced a user-gesture gate for attachment reads: the backend
file dialog records selected paths in a session-approved read set, and
attachment commands reject any path not in that set. The recording side stores
the raw dialog path, while the lookup side canonicalizes the incoming path
before the exact-string lookup.

On Windows, `std::fs::canonicalize` returns a `\\?\` extended-length path
while the native dialog returns a normal drive path. The exact lookup
therefore misses, and every dialog-picked attachment (paperclip, image
picker, Ctrl+U, `process_file_content`) is rejected as unauthorized. Symlinked
paths on Unix have the same class of mismatch. The fix normalizes both sides
through one helper: canonicalize when possible, then strip the Windows
extended prefix with the existing helper.

## Current state

Relevant files:

- `src-tauri/src/commands/export.rs`:
  - `approve_read_path` and `is_approved_read_path` at lines 51–63 use an
    exact `HashSet<String>` match:
    ```rust
    pub(crate) fn approve_read_path(path: &str) {
        approved_read_paths()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string());
    }

    pub(crate) fn is_approved_read_path(path: &str) -> bool {
        approved_read_paths()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(path)
    }
    ```
  - `pick_open_path` at lines 190–210 records the raw native dialog path with
    `approve_read_path(&s);` (same in `pick_open_paths` around lines
    229–248).
  - `record_dropped_paths` and `approve_dropped_path` at lines 81–125 already
    canonicalize dropped paths, and `approve_dropped_path` records the
    claimed path through `approve_read_path`.
  - Existing tests live in `src-tauri/src/commands/export.rs` starting around
    line 323 (`dropped_path_is_claimable_exactly_once`, etc.).
- `src-tauri/src/commands/attachment.rs`:
  - `store_chat_attachment` at lines 42–50 and `process_file_content` at lines
    298–306 canonicalize the incoming `path`, then call
    `is_approved_read_path(&canonical)`. Do **not** change these commands in
    this plan; the shared normalization helper fixes the mismatch.
- Existing repository helper:
  `crate::utils::file_tools::strip_windows_extended_prefix`
  (`src-tauri/src/utils/file_tools.rs:1370–1382`) strips `\\?\` on Windows.
  The same normalization convention is used by `core/file_locks.rs` keys.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Targeted export tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export` | all pass, exit 0 |
| Attachment command compile/tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::attachment` | all pass, exit 0 |
| Format check | `cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` | exit 0 |
| Clippy | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0, no warnings |

## Scope

**In scope** (the only files you should modify):

- `src-tauri/src/commands/export.rs` (helper + unit test)

**Out of scope** (do NOT touch, even though they look related):

- `src-tauri/src/commands/attachment.rs` — its canonicalization is correct;
  it relies on the normalized lookup helper.
- Save-path approval (`approve_save_path` / `is_approved_save_path`): the
  save dialog returns the same path string used later by the frontend, and
  changing save-path semantics is a separate concern.
- Drop-path recording/claiming logic — it already canonicalizes; keep its
  queue/claim semantics unchanged.
- Any change to the user-gesture gate itself (do not weaken it or add a
  fallback that accepts arbitrary paths).
- Do not add a new dependency (do not add `dunce` or similar).

## Git workflow

- Branch: `dev-fix-attachment-approval-path` from the current `HEAD`.
- Commit as one fix, e.g.
  `fix(attachments): normalize approved read paths before lookup`.
- Commit messages are English-first; an optional Chinese translation may
  follow the English body.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add one canonical approval key helper and use it on both sides

In `src-tauri/src/commands/export.rs`, near the approved-read set, add:

```rust
/// Canonical spelling used by the session-approved read set.
///
/// The native dialog returns a normal drive path while attachment commands
/// canonicalize before the lookup (and Windows canonicalize adds a `\\?\`
/// prefix). Recording and checking through this helper makes both sides
/// spelling-invariant without weakening the exact-path gesture gate.
fn approved_read_key(path: &str) -> String {
    let canonical = std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string());
    crate::utils::file_tools::strip_windows_extended_prefix(&canonical)
}

pub(crate) fn approve_read_path(path: &str) {
    approved_read_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(approved_read_key(path));
}

pub(crate) fn is_approved_read_path(path: &str) -> bool {
    approved_read_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&approved_read_key(path))
}
```

Keep helper private to `export.rs`. Do not change `record_dropped_paths` or
`approve_dropped_path`; they call `approve_read_path`, which now normalizes
the claimed path, and the attachment commands call
`is_approved_read_path`, which now normalizes the canonicalized incoming
path.

**Verify**: add the regression test in the Test plan to `export.rs::tests`,
then run
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export`
→ all existing drop tests plus the new test pass.

### Step 2: Format and lint

**Verify**:
`cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` → exit 0.
`cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`
→ exit 0, no warnings.

## Test plan

Add a deterministic test to `src-tauri/src/commands/export.rs::tests`:

```rust
#[test]
fn approved_read_path_matches_raw_and_canonical_spellings() {
    let dir = std::env::temp_dir().join(format!(
        "aio-approval-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("picked.txt");
    std::fs::write(&file, "x").expect("file");

    let raw = file.to_string_lossy().into_owned();
    let canonical = std::fs::canonicalize(&file)
        .expect("canonicalize")
        .to_string_lossy()
        .into_owned();

    approve_read_path(&raw);
    assert!(
        is_approved_read_path(&raw),
        "the dialog-shaped spelling must remain approved"
    );
    assert!(
        is_approved_read_path(&canonical),
        "the canonicalized spelling used by attachment commands must match"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
```

This test fails on Windows before the fix because `raw` and `canonical`
differ by the `\\?\` prefix, and passes on all platforms after the fix.
Keep the existing `dropped_path_is_claimable_exactly_once` and
`unknown_path_is_not_claimable` tests untouched.

Run:
`cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export`
→ all tests pass (at least the three named tests plus any existing ones).

## Done criteria

ALL must hold:

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export` exits 0; the new approval-spelling test passes.
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::attachment` exits 0.
- [ ] `approve_read_path` and `is_approved_read_path` both use `approved_read_key`; no exact raw/canonical mismatch remains.
- [ ] `cargo +stable fmt --check --manifest-path src-tauri/Cargo.toml` exits 0.
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0.
- [ ] No files outside the in-scope list are modified (`git status --short`).
- [ ] `plans/README.md` status row for plan 003 updated.

## STOP conditions

Stop and report back (do not improvise) if:

- The code at the locations in "Current state" does not match the excerpts
  (the codebase has drifted since this plan was written).
- `strip_windows_extended_prefix` is not accessible from `commands/export.rs`
  or the helper's behavior differs from the excerpt; report instead of
  duplicating a new normalization convention.
- A test demonstrates that normalizing the read key allows a path that was
  never approved (for example, two different files collapsing to one key).
  Do not bypass the gesture gate; report the collision.
- A step's verification fails twice after a reasonable fix attempt.
- The fix appears to require touching an out-of-scope file.

## Maintenance notes

- Every new command that reads a user-picked file must use
  `is_approved_read_path` with the same normalized key convention. If another
  session-approval set is added, give it one equivalent key-normalization
  helper rather than comparing raw strings.
- Reviewers should check that the change preserves the plan-025 guarantee:
  only a path recorded through the backend dialog or an observed drop can
  match, and the match remains per-path (no directory-prefix broadening).
- Save-path approval intentionally still uses exact dialog strings; if a
  future command canonicalizes save paths before lookup, apply the same
  normalization there with its own tests.
