# Plan 025: Require a user gesture for attachment file reads

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/attachment.rs src-tauri/src/commands/export.rs src-tauri/src/lib.rs src/features/chat/components/ChatInterface.tsx src/features/chat/hooks/chatEventListeners.ts src/core/api/dialog.ts`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED
- **Depends on**: none
- **Category**: security
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`process_file_content(path)` and `store_chat_attachment(path)` accept any
absolute path from the renderer, read it, extract text, and (for the latter)
copy it into app storage. `validate_safe_path` only checks “absolute, no `..`,
resolvable” plus an extension whitelist. The repo already treats IPC paths as
untrusted (`path_safety`, the export dialog's session-approved save/read sets,
`memory_import_file`). A compromised renderer can read `.json`/`.toml`/`.yaml`/
`.md`/source files up to 30 MB and exfiltrate them via `call_llm_stream`'s
frontend-supplied endpoint (or any other channel).

## Current state

- `src-tauri/src/commands/attachment.rs:31-120` — `store_chat_attachment`
  spawns a blocking task, calls `validate_attachment_path`, reads the file,
  copies it.
- `src-tauri/src/commands/attachment.rs:263-269` — `process_file_content`
  delegates to `utils::file_parser::process_file_content(path)`.
- `src-tauri/src/commands/export.rs:24-70` — session-approved read/save path
  sets: `approve_read_path`, `is_approved_read_path`, `approve_save_path`,
  `is_approved_save_path`; `pick_open_path` registers its result.
- `src/features/chat/components/ChatInterface.tsx:286-299` (Ctrl+U picker),
  `:1035-1040` (paperclip, multiple), `:1059-1067` (image, multiple) still use
  the JS `open()` from `@tauri-apps/plugin-dialog`, whose result is **not**
  registered in the backend approval set.
- `src/features/chat/hooks/chatEventListeners.ts:806-810` — `tauri://drag-drop`
  listener calls `handleFileUpload(p, 'file')`.
- `src-tauri/src/lib.rs:488-510` — existing `on_window_event` handler (close /
  destroyed); extend it for `WindowEvent::DragDrop`.
- Tauri 2 API: `tauri::WindowEvent::DragDrop(tauri::DragDropEvent)`; the drop
  variant is `DragDropEvent::Drop { paths, position }` (see Tauri 2 window
  events docs). If the compiler disagrees, STOP — do not fake the approval.

## Design (implement exactly this)

Two trustworthy gesture channels:

1. **Native dialogs** — move the three chat pickers to backend commands that
   register the chosen paths in the existing approved-read set. Add a
   multi-select command for the two “multiple” sites.
2. **OS drag-and-drop** — the backend window event records dropped paths in a
   short-lived queue; the attachment command waits briefly for the exact path
   (covers JS/IPC ordering) and then registers it as approved. A renderer that
   fabricates a path can never produce the OS event.

## Scope

**In scope**

- `src-tauri/src/commands/attachment.rs`
- `src-tauri/src/commands/export.rs`
- `src-tauri/src/lib.rs`
- `src/features/chat/components/ChatInterface.tsx`
- `src/features/chat/hooks/chatEventListeners.ts` (only if deferral is added)
- `src/core/api/dialog.ts`
- `src/core/api/attachment.ts` (only if the error surface changes)

**Out of scope**

- `store_chat_attachment`'s copy/extract logic.
- The attachment whitelist (`file_parser.rs`).
- App import/export paths (plan 003-S2, separate/blocked).
- Memory import/export dialogs.

## Git workflow

- Branch: `advisor/025-attachment-ipc-approval`
- Commits: `feat(ipc): multi-select backend file picker`, then
  `fix(security): require a user gesture for attachment reads`.
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose      | Command                                                                                  | Expected on success     |
| ------------ | ---------------------------------------------------------------------------------------- | ----------------------- |
| Format       | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0                  |
| Clippy       | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0                  |
| Export tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export`               | all pass                |
| Typecheck    | `npm run typecheck`                                                                      | exit 0                  |
| Gates        | `node scripts/check-gates.mjs`                                                           | exit 0 (after plan 011) |

## Steps

### Step 1: Add the drag-drop approval queue

In `commands/export.rs` (same approval domain):

```rust
/// Paths observed by the OS drag-drop event, with receipt time. The JS drop
/// listener and the IPC command race by design; a 2 s window lets the command
/// claim the path the OS actually dropped.
fn dropped_paths() -> &'static Mutex<Vec<(String, std::time::Instant)>> { ... }
const DROP_APPROVAL_TTL: std::time::Duration = std::time::Duration::from_secs(60);

pub(crate) fn record_dropped_paths(paths: &[std::path::PathBuf]) {
    // canonicalize when possible; prune entries older than DROP_APPROVAL_TTL
}

/// Polls for an OS-observed drop of exactly `path` (canonical form), for up to
/// `timeout`; on success records it in the approved-read set and returns true.
pub(crate) async fn approve_dropped_path(path: &str, timeout: std::time::Duration) -> bool {
    // loop { check queue; tokio::time::sleep(25ms) } until deadline
}
```

Canonicalize both sides (`std::fs::canonicalize`, fall back to the input
string). On match, remove the queue entry and call `approve_read_path`.

### Step 2: Wire the backend window event

In `src-tauri/src/lib.rs`'s existing `.on_window_event(...)`:

```rust
if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
    commands::export::record_dropped_paths(&paths);
}
```

Only for the `main` window? No — record for any window; the attachment command
is the consumer. Do not emit a new frontend event; the existing JS listener
still drives the UI.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 3: Gate the two attachment commands

In `store_chat_attachment`, after `validate_attachment_path` produces the
canonical source:

```rust
let source_str = source.to_string_lossy().into_owned();
if !crate::commands::export::is_approved_read_path(&source_str)
    && !crate::commands::export::approve_dropped_path(&source_str, std::time::Duration::from_secs(2)).await
{
    return Err(crate::ierr!(
        "附件必须通过文件选择器或拖放添加（未授权的路径）",
        "Attachments must be added through the file picker or drag-and-drop (unauthorized path)"));
}
```

The blocking task cannot `.await`; do the approval **before**
`spawn_blocking` (canonicalize there with `std::fs::canonicalize`). For
`process_file_content`, canonicalize the input and apply the same check
(no drop wait needed? keep the same 2 s wait for consistency).

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 4: Backend multi-select picker

In `commands/export.rs`:

```rust
#[tauri::command(async)]
pub async fn pick_open_paths(
    app: tauri::AppHandle,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Vec<String>, String> {
    // mirror pick_open_path with blocking_pick_files(); approve every path
}
```

Register it in `lib.rs`. Add `pickOpenPaths(filter?)` to
`src/core/api/dialog.ts`.

### Step 5: Migrate the three pickers

In `ChatInterface.tsx`:

- Ctrl+U: `pickOpenPath({ name: t('common.allFiles'), extensions: ['*'] })`.
- paperclip: `pickOpenPaths()`.
- image: `pickOpenPaths({ name: 'Images', extensions: ['png','jpg','jpeg','webp'] })`.

Import from `core/api/dialog` and delete the `@tauri-apps/plugin-dialog` import
if unused. Keep the exact upload calls.

**Verify**: `npm run typecheck` → exit 0; `npm run check:gates` → exit 0.

### Step 6: Tests

- Unit tests for the queue in `export.rs`:
  - `record_dropped_paths(&[p])` then `approve_dropped_path(p, 50ms)` → true;
  - unknown path with 50ms timeout → false;
  - a recorded entry older than TTL is pruned (manipulate the timestamp
    directly in the test via a helper, or expose a `#[cfg(test)]` prune-now fn).
- Do not test the Tauri window wiring.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export` → pass.

## Test plan

- Queue tests above.
- Manual (required, report actual result): pick a file via Ctrl+U and the
  paperclip (multiple), drop a file from Explorer/Finder, upload an image; then
  from devtools call
  `invoke('store_chat_attachment', { path: 'C:/Windows/win.ini' })` and confirm
  it is rejected. If drag-and-drop breaks, STOP and report — do not fall back to
  an ungated path.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::export` passes
- [ ] `npm run typecheck` exits 0
- [ ] `node scripts/check-gates.mjs` exits 0
- [ ] `grep -rn "from '@tauri-apps/plugin-dialog'" src/features/chat/components/ChatInterface.tsx` returns no matches (or the import is still used for a non-attachment dialog — report)
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `tauri::WindowEvent::DragDrop` does not exist/compile in this Tauri
  version (report the compiler error; the design needs a different trusted
  signal).
- Stop if drag-and-drop must keep working on a platform where the backend window
  event does not fire while the JS event does.
- Stop if `pick_save_path`/`pick_open_path` paths are not canonicalized the same
  way as attachment paths (mismatch makes the gate reject a legitimate dialog
  pick — fix the common normalization, not the check).
- Stop if the `@tauri-apps/plugin-dialog` `open()` is used elsewhere for
  non-attachment flows you cannot migrate (report the remaining call sites).

## Maintenance notes

- Any new command that reads a renderer-supplied path must require
  `is_approved_read_path` (or the drop queue). This is the IPC trust boundary
  documented in `commands/export.rs`.
- The TTL + 2 s wait tradeoff: longer TTL weakens the gesture binding; shorter
  breaks slow IPC. Keep both constants named and tested.
- Dragging a directory is not supported by the attachment whitelist; the gate
  rejects it before reading.
