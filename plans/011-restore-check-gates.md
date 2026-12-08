# Plan 011: Restore a green `check:gates` baseline (split `shell_tools.rs`, allowlist the raw restricted-token spawn)

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- scripts/check-gates.mjs src-tauri/src/utils/shell_tools.rs src-tauri/src/utils/mod.rs src-tauri/src/utils/sandbox/win_restricted_token.rs`
> If any of those files changed, re-read the "Current state" excerpts before
> proceeding; a mismatch is a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S–M
- **Risk**: LOW
- **Depends on**: none (every other plan's done criteria assume this lands)
- **Category**: dx
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`npm run verify` and the CI frontend job cannot pass right now. Two independent
`check:gates` failures exist on clean HEAD: a `.rs` file-size overflow and a
console-window false positive. Because the gate script exits non-zero, every
other ratchet (layering, `any`, rgba, native `<select>`, command dispatch,
console windows) also loses enforcement pressure: contributors learn to ignore
the gate, or the cap gets silently raised.

The first failure is real growth: `src-tauri/src/utils/shell_tools.rs` is
2913 lines against a 2770 cap. The house precedent for this exact situation is
already in the file: the Windows console-output codec was moved into
`utils/shell_codec.rs` when the file first outgrew the gate, with a re-export
so call sites and tests keep working. This plan repeats that pattern for the
dangerous-command detection block (~730 lines).

The second failure is a gate bug: `win_restricted_token.rs` is a legitimate
hand-rolled `CreateProcessW` path that sets `CREATE_NO_WINDOW` and
`STARTF_USESHOWWINDOW`/`SW_HIDE` itself — exactly what AGENTS.md permits for raw
`CreateProcessW` paths — but the gate's allowlist was never updated for the new
file.

## Current state

- `scripts/check-gates.mjs:190-204` — size ratchet:
  ```js
  const SIZE_LIMITS = [
    { dir: 'src/features', ext: ['.tsx'], max: 2060 },
    { dir: 'src/core', ext: ['.ts'], max: 900 },
    { dir: 'src/shared', ext: ['.tsx'], max: 900 },
    { dir: 'src-tauri/src', ext: ['.rs'], max: 2770 },
  ];
  ```
  The maintenance comment above it is stale (it names `llm/mod.rs` 2763 and
  `ChatInterface.tsx` 2058 as current maxima).
- `scripts/check-gates.mjs:284-289` — console-window allowlist:
  ```js
  const CONSOLE_FLAG_ALLOWLIST = new Set([
    'src-tauri/src/utils/exec_resolve.rs',
    'src-tauri/src/utils/sandbox/win_appcontainer.rs',
  ]);
  ```
- `src-tauri/src/utils/shell_tools.rs` — 2913 lines. The dangerous-command
  block starts at the marker `// ====== Dangerous-command detection ======`
  (line 50) and ends immediately before `// ====== Tool definitions ======`
  (line 783). It contains `DangerCategory`, `DangerInfo`,
  `tokenize_command`, the two `#[cfg]` variants of `extract_inner_command`,
  `sandbox_command_dirs`, `is_rm_command`, `extract_url_from_tokens`, and
  `check_dangerous_command`.
- `src-tauri/src/utils/shell_tools.rs:155` — `sandbox_command_dirs` is
  `#[cfg(windows)]` and called from `execute_command_in_appcontainer`
  (line ~1600). It must remain reachable from `shell_tools`.
- `src-tauri/src/utils/shell_tools.rs:1808-1809` — `#[cfg(test)] mod tests`
  references `check_dangerous_command` and `DangerCategory` through
  `use super::*;`.
- `src-tauri/src/utils/mod.rs:19-38` — module list; `shell_codec` is the
  precedent:
  ```rust
  pub mod shell_codec;
  pub mod shell_tools;
  ```
- `src-tauri/src/utils/sandbox/win_restricted_token.rs:211` defines
  `const CREATE_NO_WINDOW: u32 = 0x0800_0000;`; the spawn at `:560-582` sets
  `dw_flags: STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW`, `w_show_window: SW_HIDE`,
  and `CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW`. This
  is a raw `CreateProcessW` path; the gate's `Command::new` rule does not apply.
- Run the gate yourself first to confirm:
  `node scripts/check-gates.mjs` currently prints exactly:
  ```
  [file-size] src-tauri/src/utils/shell_tools.rs: 2913 行 > 上限 2770
  [console-window] src-tauri/src/utils/sandbox/win_restricted_token.rs: L211 裸 CREATE_NO_WINDOW 字面量
  ```
  (line counts may differ by ±1 if the file drifted; the two items must match).

Conventions to match:

- Module move precedent: `utils/shell_codec.rs` + the re-export comment at
  `shell_tools.rs:43-47`.
- Rust module docs are English-only; comments explain why, not what
  (AGENTS.md "Code Comments").
- The gate script and repo policy forbid loosening thresholds: do **not**
  raise `max: 2770`.

## Commands you will need

| Purpose        | Command                                                                                  | Expected on success                                |
| -------------- | ---------------------------------------------------------------------------------------- | -------------------------------------------------- |
| Gate           | `node scripts/check-gates.mjs`                                                           | exit 0; prints `gates passed: ... file-size=0 ...` |
| Format         | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0                                             |
| Clippy         | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0                                             |
| Targeted tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::shell`                   | all pass                                           |

## Scope

**In scope**

- `src-tauri/src/utils/shell_tools.rs`
- `src-tauri/src/utils/shell_danger.rs` (create)
- `src-tauri/src/utils/mod.rs`
- `scripts/check-gates.mjs` (allowlist entry only; no threshold changes)

**Out of scope**

- Splitting the 1100-line test module out of `shell_tools.rs`.
- Splitting `llm/mod.rs` or any other file.
- Changing dangerous-command detection semantics.
- Any `SIZE_LIMITS` threshold change.

## Git workflow

- Branch: `advisor/011-restore-check-gates`
- Conventional commits, e.g.
  `refactor(shell): move dangerous-command detection into utils::shell_danger`
  then `fix(gates): allowlist the raw restricted-token spawn path`.
- Do not push or open a PR unless the operator instructed it.

## Steps

### Step 1: Create `utils/shell_danger.rs` with the moved block

Create the file with a short English module doc explaining the boundary
("Lexical dangerous-command detection: defense-in-depth warning layer; the OS
sandbox is the enforcement layer — see `utils::sandbox`"), then move the code
from `shell_tools.rs` **verbatim**:

- lines from `// ====== Dangerous-command detection ======` through the end of
  `check_dangerous_command` (the `None` + closing `}` immediately before
  `// ====== Tool definitions ======`),
- change `#[cfg(windows)] fn sandbox_command_dirs` to
  `#[cfg(windows)] pub(crate) fn sandbox_command_dirs`,
- keep every other helper private (`fn`), do not rename anything.

Only `std` + the fully-qualified
`crate::utils::exec_resolve::resolve_executable` are referenced by the moved
code, so no `use` lines should be required. Do not "improve" the logic.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0
(the new file is not compiled until Step 2 declares it; rely on Step 2's check
for this file's syntax).

### Step 2: Declare the module

In `src-tauri/src/utils/mod.rs`, add `pub mod shell_danger;` next to
`shell_codec`/`shell_tools` (alphabetical).

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: Replace the block in `shell_tools.rs` with re-exports

Delete the moved block and leave, in its place:

```rust
// ====== Dangerous-command detection (moved to utils::shell_danger) ======
// Re-exported so every historical call site and the test module keep working.
pub use crate::utils::shell_danger::{check_dangerous_command, DangerCategory, DangerInfo};
#[cfg(windows)]
pub(crate) use crate::utils::shell_danger::sandbox_command_dirs;
```

The `// ====== Tool definitions ======` marker must stay immediately after
this block.

**Verify**:

- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::shell` → all pass
- `wc -l src-tauri/src/utils/shell_tools.rs` → under 2770

### Step 4: Fix the console-window gate false positive

In `scripts/check-gates.mjs`, add the raw path to `CONSOLE_FLAG_ALLOWLIST` with
a one-line justification comment:

```js
// Hand-rolled CreateProcessW (restricted-token sandbox): sets
// CREATE_NO_WINDOW + STARTF_USESHOWWINDOW/SW_HIDE on the STARTUPINFO itself
// (see the spawn block around L560-582); there is no Command::new here.
'src-tauri/src/utils/sandbox/win_restricted_token.rs',
```

Do not change the gate regex or the `Command::new` checks.

**Verify**: `node scripts/check-gates.mjs` → exit 0 and the summary line reports
`file-size=0 ... console-window=0`.

### Step 5: Refresh the stale size-ratchet comment

Recompute the current maxima with:

```bash
git ls-files 'src-tauri/src/**/*.rs' | xargs wc -l | sort -rn | head -3
git ls-files 'src/features/**/*.tsx' | xargs wc -l | sort -rn | head -3
```

Update the comment above `SIZE_LIMITS` so it names the actual largest file and
line count for each tier (`.tsx`, `.ts`, `src-tauri` `.rs`). Do not change any
`max` value.

**Verify**: `node scripts/check-gates.mjs` → exit 0.

## Test plan

No new tests. The existing `utils::shell_tools` tests exercise
`check_dangerous_command` and therefore prove the re-export wiring. The test
module is ~1100 lines and must keep compiling unchanged.

If the move accidentally changes visibility, the compiler will fail at the
`execute_command_in_appcontainer` call site — fix visibility, not the caller.

## Done criteria

- [ ] `node scripts/check-gates.mjs` exits 0 (`file-size=0`, `console-window=0`)
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::shell` passes
- [ ] `wc -l src-tauri/src/utils/shell_tools.rs` < 2770; `wc -l src-tauri/src/utils/shell_danger.rs` < 2770
- [ ] `git status` lists only the four in-scope files
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop and report if the moved block references anything other than `std` and
  `crate::utils::exec_resolve` (the "verbatim move" assumption is false).
- Stop if `SIZE_LIMITS` would need a threshold change to pass — that is a
  maintainer decision, not an executor workaround.
- Stop if `sandbox_command_dirs` is used from a third module (the plan assumes
  only `shell_tools`).
- Stop if the gate emits a **third** failure beyond the two listed here.

## Maintenance notes

- Future growth of `shell_tools.rs` should move execution/platform code next
  (tool spec + `execute_command*`), not re-expand the deprecated block.
- If dangerous-command detection gains new dependencies (URL policy, sandbox
  hints), keep them out of `shell_tools`; the point of the split is a small,
  testable lexical module.
- The console-window allowlist is intentionally narrow: adding a file there is a
  security review item, not a routine gate fix.
