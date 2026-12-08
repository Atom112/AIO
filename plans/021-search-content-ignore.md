# Plan 021: Give `search_content` a VCS/dependency ignore list

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/utils/file_tools.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: LOW
- **Depends on**: none
- **Category**: perf / correctness
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`search_content` builds `t.join("**/*")` and runs `glob::glob` from the project
root with no ignore list. It then reads up to 10 000 files × 1 MB. On a normal
JS/Rust repo it walks `.git/objects` (extensionless files pass `is_binary`),
`node_modules`, `target`, `dist` and `.aio`; the 10 000-file budget is often
consumed before `src/` is reached. Every agent grep pays seconds of I/O and can
return “no matches” because the budget was spent on dependencies.

## Current state

`src-tauri/src/utils/file_tools.rs:1000-1045`:

```rust
let g = if t.is_dir() { t.join("**/*") } else { t.clone() };
if let Ok(paths) = glob::glob(&g.to_string_lossy()) {
    for p in paths.flatten() {
        if scanned >= MAX_S { break; }
        if !p.is_file() || is_binary(&p) { continue; }
        scanned += 1;                       // only non-binary files count
        let bytes = { /* read up to SEARCH_SCAN_FILE_CAP = 1 MB */ };
        ...
    }
}
```

- `MAX_S = 10_000` (`file_tools.rs:20`), `SEARCH_SCAN_FILE_CAP = 1_000_000`
  (`:28`), `is_binary` (`:324-334`) only filters known binary extensions.
- No `node_modules|target|.git|ignore` handling exists in the file.

## Scope

**In scope**

- `src-tauri/src/utils/file_tools.rs`

**Out of scope**

- Adding the `ignore` crate or parsing `.gitignore` (a separate enhancement; it
  changes semantics more broadly).
- `list_directory`, `glob`, `read_file`, or the project map.
- Changing `MAX_S` / `SEARCH_SCAN_FILE_CAP`.

## Git workflow

- Branch: `advisor/021-search-content-ignore`
- Commit: `perf(tools): skip VCS and dependency trees in search_content`
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose         | Command                                                                                  | Expected on success |
| --------------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format          | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy          | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| File-tool tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::file_tools`              | all pass            |

## Steps

### Step 1: Add the ignore set

Near the search constants:

```rust
/// Directories that never contain first-party source in the supported project
/// shapes. Skipping them before the per-file read keeps the 10k budget for
/// source; this is a traversal filter, not a security boundary (a path that is
/// explicitly named as `path` is still searched).
const SEARCH_IGNORED_DIRS: &[&str] = &[
    ".git", ".hg", ".svn",
    "node_modules", "target", "dist", "build", "out",
    ".aio", ".next", ".nuxt", ".svelte-kit", ".turbo", ".cache",
    "coverage", "__pycache__", ".venv", "venv",
];
```

Skip a file when **any** component below the search root is in the set:

```rust
fn search_path_ignored(root: &std::path::Path, p: &std::path::Path) -> bool {
    p.strip_prefix(root).ok().is_some_and(|rel| {
        rel.components().any(|c| {
            c.as_os_str().to_str()
                .is_some_and(|s| SEARCH_IGNORED_DIRS.contains(&s))
        })
    })
}
```

Use it **before** `scanned += 1` (and before opening the file). When the caller
passes an explicit single file path, `t == p` and `strip_prefix` yields an empty
relative path, so the file is never skipped — the explicit path is a user
choice, not a traversal hit.

### Step 2: Wire it into the loop

```rust
let root = if t.is_dir() { t.as_path() } else { t.parent().unwrap_or(&t) };
...
for p in paths.flatten() {
    if scanned >= MAX_S { break; }
    if search_path_ignored(root, &p) { continue; }
    if !p.is_file() || is_binary(&p) { continue; }
    ...
}
```

Do not sort or collect the glob results; skipping the ignored trees is enough
because the budget now goes to first-party files.

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 3: Tests

`file_tools.rs` has a test module (grep `#[cfg(test)]`). Add a temp-dir test
(no project root needed beyond `safe_path` constraints — check how existing
tests construct a root; if `search_content` requires a sandbox root, reuse that
fixture):

1. create `project/src/a.rs` with `needle`, `project/node_modules/x.js` with
   `needle`, `project/.git/objects/ab/cdef` with `needle`, `project/target/t.txt`
   with `needle`;
2. call the search for `needle`;
3. assert exactly one match, from `src/a.rs`;
4. create `project/.git` as a _file_ (worktree gitfile) and assert the search
   still runs (the component filter must handle a non-directory `.git`).

If `search_content` is a private helper requiring `ToolResult`, test
`search_path_ignored` directly plus one integration call through the public
tool path used by other tests.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::file_tools` → pass, including the new test.

### Step 4: Format + full targeted suite

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::file_tools` → pass

## Test plan

- Ignore-list test (source match only; `.git`/`node_modules`/`target` skipped).
- `.git` as a file (worktree) is not skipped incorrectly.
- Existing `file_tools` tests stay green.

## Done criteria

- [ ] New test passes and would fail on HEAD (it finds dependency matches first
      or consumes the budget)
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::file_tools` passes
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] Only `utils/file_tools.rs` modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `search_content` is used for dependency inspection by a product
  feature (e.g. searching `node_modules` deliberately); the ignore list must be
  opt-in per caller then — report the caller.
- Stop if the glob walk itself (not the file reads) is the measured bottleneck;
  a traversal filter still helps correctness (budget) but the perf claim would
  be wrong — report.
- Stop if tests cannot construct a project root without an `AppHandle`.

## Maintenance notes

- This is a static list. If `.gitignore` support is wanted, use the `ignore`
  crate at the walk level and delete the manual list; do not mix the two.
- Explicitly named paths are always searched; the ignore list only applies to
  recursive traversal.
- Keep the list conservative: adding a directory that can hold first-party code
  (e.g. `vendor` for Go, `packages` in monorepos) silently hides results.
