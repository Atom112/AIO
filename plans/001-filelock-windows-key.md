# Plan 001: Normalize Windows `\\?\` path prefixes in FileLockRegistry keys so SEC-09 command-touch marks reach the gate

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/core/file_locks.rs src-tauri/src/commands/llm/locked_tools.rs src-tauri/src/utils/file_tools.rs src-tauri/src/utils/project_index.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

AIO's multi-agent write coordination (`core/file_locks.rs`) serializes writes
per file and tracks the last writer per path so that after a shell command
rewrites a file, the agent's next edit to it is forced through a hash-anchored
re-read (SEC-09; see the module doc at `src-tauri/src/core/file_locks.rs:1-20`).
On Windows — the app's primary platform — that protection is currently inert
for the command channel: the post-command scanner marks paths in one spelling
(`d:\project\...`, prefix-stripped) while the gate looks them up in another
(`\\?\d:\project\...`, the output of `std::fs::canonicalize`). The marks and
the lookups never collide, so a formatter/build/codegen command that rewrites
project files never forces the next agent write through the cross-writer gate
— the exact silent-lost-update scenario SEC-09 was built to prevent.

## Current state

- `src-tauri/src/core/file_locks.rs` — per-file lock registry + last-writer
  tracking. Keys are produced by `FileLockRegistry::key` (only case-folds
  today; does NOT reconcile the `\\?\` prefix):

```rust
// src-tauri/src/core/file_locks.rs:110-118
pub struct FileLockRegistry {
    locks: DashMap<String, Arc<LockEntry>>,
    /// Canonical path → last successful writer id.
    last_writers: DashMap<String, String>,
}
```

The `key` function itself (around line 126-135 of the same file — read it
before editing) lowercases the path string. That is the single choke point
through which BOTH `locks` and `last_writers` are keyed.

- The two divergent path spellings:

  1. **Marks (unprefixed)**: `mark_command_touched_files` walks from a scan
     root derived from `resolve_project_root` →
     `src-tauri/src/utils/project_index.rs:28-35`, which strips `\\?\`:

```rust
// src-tauri/src/utils/project_index.rs:30-35
pub fn project_path(app: &AppHandle, project_id: &str) -> Result<String, String> {
    let file = load_projects_file(app);
    file.projects
        .get(project_id)
        .map(|p| crate::utils::file_tools::strip_windows_extended_prefix(&p.path))
        .ok_or_else(format!("项目 {project_id} 不存在"))
}
```

     The mark call site (`src-tauri/src/core/file_locks.rs:276`):
     `self.mark_writer(&entry.path().to_string_lossy(), COMMAND_WRITER_ID);`
     — paths walked from the stripped root stay unprefixed.

2. **Gate lookups (prefixed)**: `src-tauri/src/commands/llm/locked_tools.rs:113-120`
looks up `registry.last_writer(&path_s)` where `path_s` comes from
`mutating_tool_target` → `safe_path` in
`src-tauri/src/utils/file_tools.rs:249-294`, which returns
`std::fs::canonicalize` output. On Windows, canonicalize yields the
extended-length prefix `\\?\` — the repo's own helper documents this:

```rust
// src-tauri/src/utils/file_tools.rs:1323-1329
/// Strips the Windows extended-length path prefix `\\?\` (produced by `std::fs::canonicalize`).
/// The prefix is transparent to file operations but confuses the LLM when exposed.
pub fn strip_windows_extended_prefix(path: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        path.strip_prefix("\\\\?\\").unwrap_or(path).to_string()
    }
    #[cfg(not(target_os = "windows"))]
    { path.to_string() }
}
```

- Repo conventions that apply:
  - Comments are English-first; a Chinese translation may follow. Explain
    "why" (this is a Windows-canonicalize vs. walked-path spelling
    reconciliation), not "what".
  - Rust tests are inline `#[cfg(test)]` modules colocated with the code
    (see the existing `mod tests` at `src-tauri/src/core/file_locks.rs:357-692`).
  - The pinned naming for the security fix series: comments cite review IDs
    like `SEC-09`. Reference SEC-09 in the comment you add.

## Commands you will need

| Purpose                      | Command                                                                    | Expected on success                            |
| ---------------------------- | -------------------------------------------------------------------------- | ---------------------------------------------- |
| Run just this module's tests | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml file_locks`       | all pass (baseline: ~20 tests in `file_locks`) |
| Clippy                       | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` | no warnings                                    |
| Format check                 | `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml`           | no diff                                        |
| Full Rust suite              | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                  | all pass                                       |

## Scope

**In scope** (the only files you should modify):

- `src-tauri/src/core/file_locks.rs` (the `key` function + tests)

**Out of scope** (do NOT touch, even though they look related):

- `src-tauri/src/utils/file_tools.rs` — its `strip_windows_extended_prefix`
  is about LLM-facing display; do not change its behavior. Only reference it.
- `src-tauri/src/utils/project_index.rs`, `src-tauri/src/commands/llm/locked_tools.rs` —
  the call sites stay as they are; normalization happens at ONE choke point.
- `src-tauri/src/commands/llm/subagents.rs` — its merge-side marks are
  canonicalized (already prefixed) and unaffected.

## Git workflow

- Branch from `dev`: `dev-fix-filelock-windows-key` (repo convention:
  `dev-<type>-<topic>`, hyphenated — see CONTRIBUTING.md §2).
- One commit at the end. Conventional Commits, English subject, imperative
  mood, ≤72 chars, no trailing period; Chinese translation paragraph
  introduced by `中文：` is welcome. Example from repo history style:
  `fix(agent): fold windows \\?\ prefix in file-lock keys`
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Normalize the prefix inside `FileLockRegistry::key`

Read the current `key` function in `src-tauri/src/core/file_locks.rs`
(inside `impl FileLockRegistry`, before the `acquire` method). Change it so
that the string is stripped of the `\\?\` prefix BEFORE the case fold, on
all platforms (the prefix only exists on Windows; on other platforms the
strip is a no-op — implement it unconditionally like
`strip_windows_extended_prefix` does with its `#[cfg]` blocks, OR call
`crate::utils::file_tools::strip_windows_extended_prefix` directly to reuse
the single implementation — prefer the reuse).

Add one comment line explaining why, citing SEC-09, e.g.:

```rust
// SEC-09: keys must be spelling-invariant — canonicalize() yields `\\?\`-prefixed
// paths on Windows while walked/scan roots are prefix-stripped; fold both forms
// to one key or last-writer marks never meet the gate lookups.
```

Target shape (adapt to the actual current body):

```rust
fn key(path: &str) -> String {
    crate::utils::file_tools::strip_windows_extended_prefix(path).to_lowercase()
}
```

If the existing `key` does more than lowercase (e.g. separator normalization),
keep that behavior and add only the prefix strip.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml file_locks`
→ all existing tests still pass (they use consistent spellings, so nothing
should change for them).

### Step 2: Add the regression test

In the existing `#[cfg(test)] mod tests` of `file_locks.rs`, add one test
that proves both spellings fold to one entry. Model it on the existing
second-writer test (`src-tauri/src/core/file_locks.rs:377-390` uses
`r.acquire("/p/a.txt", ...)`, `r.mark_writer(...)`, `r.last_writer(...)`) —
note the registry construction pattern used there (read the surrounding
test helpers first; tests in this module build the registry via
`FileLockRegistry::new()` or a local `registry()` helper).

IMPORTANT — platform gating (this resolves a known plan ambiguity):
the reused helper `strip_windows_extended_prefix` is cfg-gated — on
non-Windows it is a pass-through, so the two spellings only fold on
Windows. That is CORRECT by design: `\\?\` prefixes only exist in
Windows `canonicalize` output, and on non-Windows a file literally named
`\\?\foo` is a distinct file that must NOT fold. The repo's CI runs
ubuntu + windows + macos (`.github/workflows/ci.yml`), so an ungated
test asserting the fold would BREAK Linux/macOS CI. Therefore: gate the
test `#[cfg(windows)]`. The regression coverage lands exactly where the
bug exists (Windows — the platform where canonicalize emits `\\?\`).

The adapted target for `key` (preserve the existing cfg-gated lowercase
exactly, add only the strip via the cfg-gated helper):

```rust
fn key(path: &str) -> String {
    // SEC-09: keys must be spelling-invariant — canonicalize() yields `\\?\`-prefixed
    // paths on Windows while walked/scan roots are prefix-stripped; fold both forms
    // to one key or last-writer marks never meet the gate lookups.
    let stripped = crate::utils::file_tools::strip_windows_extended_prefix(path);
    #[cfg(windows)]
    {
        stripped.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped
    }
}
```

(Keep the existing doc comment above `key` — the SEC-16 Unicode-fold
rationale — and append the SEC-09 line about the prefix fold.)

Test outline:

```rust
#[cfg(windows)]
#[test]
fn windows_extended_prefix_folds_to_same_key() {
    // SEC-09 regression: canonicalize() spelling (`\\?\d:\p\a.txt`) and the
    // walked-root spelling (`d:\p\a.txt`) must share one last-writer entry.
    let r = FileLockRegistry::new();
    r.mark_writer("d:\\p\\a.txt", COMMAND_WRITER_ID);
    assert_eq!(
        r.last_writer("\\\\?\\d:\\p\\a.txt").as_deref(),
        Some(COMMAND_WRITER_ID),
        "prefixed lookup must find the unprefixed mark"
    );
    // And the reverse direction (mark prefixed, look up plain).
    r.mark_writer("\\\\?\\d:\\p\\b.txt", COMMAND_WRITER_ID);
    assert_eq!(
        r.last_writer("d:\\p\\b.txt").as_deref(),
        Some(COMMAND_WRITER_ID),
        "plain lookup must find the prefixed mark"
    );
}
```

Check the real signatures of `mark_writer` / `last_writer` first (they are
`pub` in the same file) and adapt (`last_writer` returns `Option<String>`
— owned; `.as_deref()` works on it).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml file_locks`
→ all pass including the new test (N+1 total).

### Step 3: Full gate

**Verify**:

- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` → no diff
  (run `cargo +1.97.1 fmt --manifest-path src-tauri/Cargo.toml` to fix if needed)
- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass

## Test plan

- New test: `windows_extended_prefix_folds_to_same_key` (Step 2) covering
  both directions of the spelling fold.
- Existing tests to keep green: the whole `file_locks` module suite
  (acquire/timeout/cross-writer gate semantics — see
  `src-tauri/src/core/file_locks.rs:357-692`).
- No frontend tests involved.

## Done criteria

Machine-checkable. ALL must hold:

- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml file_locks` exits 0 with the new test present (`grep -n "windows_extended_prefix_folds_to_same_key" src-tauri/src/core/file_locks.rs` returns a match)
- [ ] `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` exits 0
- [ ] `git status` shows changes only in `src-tauri/src/core/file_locks.rs`
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back (do not improvise) if:

- The `key` function does not exist or has a fundamentally different shape
  than "lowercase the path" (e.g. it already strips the prefix — then this
  bug needs re-diagnosis).
- `mark_writer`/`last_writer` signatures make the test impossible to write
  as sketched AND you cannot find an equivalent assertion pair after reading
  their definitions.
- Any existing `file_locks` test fails after the change (a test may be
  pinning the old two-spelling behavior — that would be a design signal, not
  a test to delete).
- The drift check shows `file_locks.rs` changed since `6e99d9e`.

## Maintenance notes

- The gate itself (`cross_writer_gate`, `src-tauri/src/core/file_locks.rs:306-344`)
  is NOT touched: once keys fold, its behavior is automatically correct for
  the command channel.
- The timing-margin flakiness of some file_locks tests (real-clock 10ms
  margins) is a separate known issue — do NOT convert them to
  `start_paused` in this plan; that belongs to a test-infra plan.
- Reviewer focus in the PR: the single-choke-point choice (normalizing in
  `key`, not at call sites) — that is deliberate, so both `locks` and
  `last_writers` fold simultaneously.
