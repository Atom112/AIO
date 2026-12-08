# Plan 015: Make cloud attachment sync fail-soft and bind previews across id spaces

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/cloud/attachments.rs src-tauri/src/commands/cloud/outbox.rs src-tauri/src/core/models/chat.rs src-tauri/src/commands/attachment.rs src/core/store/cloud.ts src/core/store/cloudMerge.ts src/core/store/cloudMergeHelpers.ts src/core/store/types.ts`
> Re-read the excerpts on any change.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: none (plan 014 touches `cloud/mod.rs`; no file overlap)
- **Category**: correctness
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

Cloud sync has three independent attachment defects:

1. **Head-of-line upload failure** — `upload_pending` returns on the first
   failing attachment and never records the failure. A deleted/moved local file
   or a checksum mismatch fails identically forever, so no later attachment
   uploads and every message referencing any queued attachment is permanently
   “not ready”. `cloud_outbox.attempts/last_error` exist but are never written.
2. **Preview id mismatch** — outgoing message payloads carry the server
   `cloud_id`, while local `displayFiles` carry the local attachment id.
   `mergeDisplayFiles`/`patchDisplayFile` match by id, so a downloaded file
   never binds to the message (image stays broken) and an echoed local message
   loses its `storagePath` mid-session.
3. **Download abort** — `hydrateAttachments` uses `catch { return; }` inside the
   ref loop; one dead ref permanently blocks every later attachment in the page.

## Current state

- `src-tauri/src/commands/cloud/attachments.rs:88-119` — upload loop:
  ```rust
  for candidate in candidates {
      match upload_one(...).await {
          Ok(cloud_id) => { mark_uploaded(...); uploaded += 1; }
          Err(error) => return (uploaded, Some(error)),
      }
  }
  ```
- `src-tauri/src/commands/cloud/attachments.rs:19-31` — `pending_uploads` selects
  `attachments` joined to `cloud_outbox` where `entity_type='attachment' AND
a.cloud_id IS NULL`, ordered by priority/enqueued_at, `LIMIT 3`.
- `src-tauri/src/core/db.rs:350-358` — `cloud_outbox` has
  `attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT`.
- `src-tauri/src/commands/cloud/outbox.rs:630-653` — `queued_batch` rebuilds
  message payloads; `message_payload` returns `Ok(None)` when any attachment
  has no `cloud_id` (`message_attachment_refs`, `:230-260`), so the row is
  `continue`d forever.
- `src-tauri/src/commands/cloud/outbox.rs:255-270` — refs use
  `cloud_id` as the payload `id`.
- `src/core/store/cloudMergeHelpers.ts:29-44` — `attachmentRefs` reads
  `sha256`; `:50-72` — `messageFromPayload` builds `displayFiles` from
  `ref.id` (cloud id).
- `src/core/store/cloudMerge.ts:142-155` — `mergeDisplayFiles` matches
  `candidate.id === file.id`.
- `src/core/store/cloud.ts:555-586` — `hydrateAttachments`; `:601-624` —
  `patchDisplayFile(threadId, messageId, attachmentId, storagePath)`.
- `src/core/store/types.ts:113-120` — `AttachmentMeta` (id/name/mime/size/storagePath).
  `:130-135` — `StoredAttachment`.
- `src-tauri/src/core/models/chat.rs:133-154` — Rust `FileMeta` /
  `StoredAttachment`.
- `src-tauri/src/commands/attachment.rs:211-260` —
  `load_message_attachments_batch` builds `FileMeta` from the attachments table.

## Scope

**In scope**

- `src-tauri/src/commands/cloud/attachments.rs`
- `src-tauri/src/commands/cloud/outbox.rs`
- `src-tauri/src/core/models/chat.rs`
- `src-tauri/src/commands/attachment.rs`
- `src/core/store/types.ts`
- `src/core/store/cloud.ts`
- `src/core/store/cloudMerge.ts`
- `src/core/store/cloudMergeHelpers.ts`

**Out of scope**

- The sync protocol / server DTOs (`dto.rs`).
- Retry policy for non-attachment outbox rows.
- The settings UI copy for sync errors (log + existing status only).

## Git workflow

- Branch: `advisor/015-cloud-attachment-sync`
- Commits: (1) `fix(cloud): stop one bad attachment from blocking uploads`,
  (2) `fix(cloud): bind downloaded attachments across local/cloud id spaces`,
  (3) `fix(cloud): continue after a failed attachment download`.
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose       | Command                                                                                  | Expected on success |
| ------------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format        | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy        | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Cloud tests   | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud`                | all pass            |
| TS store test | `npx vitest run src/core/store/cloudMerge.test.ts`                                       | all pass            |
| Typecheck     | `npm run typecheck`                                                                      | exit 0              |

## Steps

### Step 1: Bound upload retries and keep draining

In `attachments.rs`:

```rust
pub(crate) const MAX_UPLOAD_ATTEMPTS: i64 = 5;

pub(crate) fn mark_upload_failed(conn: &Connection, local_id: &str, error: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE cloud_outbox SET attempts = attempts + 1, last_error = ?2
         WHERE entity_type = 'attachment' AND entity_id = ?1",
        params![local_id, error],
    ).map_err(|e| e.to_string())?;
    Ok(())
}
```

- `pending_uploads` adds `AND o.attempts < ?2` (bind `MAX_UPLOAD_ATTEMPTS`).
- `upload_pending` iterates **all** candidates; on `Err`:
  `mark_upload_failed(&conn, &candidate.attachment_id, &error.message)`, keep
  the first error for the return value, `continue`.
- Log `tracing::warn!` when an attachment reaches the cap (include file name +
  last error).

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud` → existing tests pass.

### Step 2: Let messages sync without exhausted attachments

In `outbox.rs`:

- Share `MAX_UPLOAD_ATTEMPTS` (`use super::attachments::MAX_UPLOAD_ATTEMPTS;`).
- `message_attachment_refs` joins `cloud_outbox` attempts. For each attachment:
  - `cloud_id` present → include;
  - `cloud_id` NULL and `attempts >= MAX_UPLOAD_ATTEMPTS` → **skip** the ref
    (the message syncs without that file; the local row is untouched);
  - `cloud_id` NULL and under the cap → `return Ok(None)` (not ready yet).
- Keep the existing `ORDER BY ma.sort_order`.

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 3: Carry `sha256` through attachment metadata

- Rust `FileMeta` (`core/models/chat.rs`) adds
  `#[serde(default, skip_serializing_if = "Option::is_none")] pub sha256: Option<String>;`.
  `StoredAttachment` adds `pub sha256: String;`.
- `commands/attachment.rs`: `store_chat_attachment` returns the computed
  `sha256`; `load_message_attachments_batch` selects `a.sha256` and fills it.
- TS: `AttachmentMeta` adds `sha256?: string;`; `StoredAttachment` adds
  `sha256: string;`.
- `sendMessagePrep.ts` attaches `sha256: f.sha256` to `displayFiles`.
- `cloudMergeHelpers.ts:messageFromPayload` sets `sha256: ref.sha256` in
  `displayFiles`.

**Verify**: `npm run typecheck` → exit 0; `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 4: Match previews by id OR sha256

- `mergeDisplayFiles`: match `candidate.id === file.id || (file.sha256 && candidate.sha256 === file.sha256)`.
- `patchDisplayFile(threadId, messageId, attachment: { id: string; sha256?: string }, storagePath)`:
  match `file.id === attachment.id || (attachment.sha256 && file.sha256 === attachment.sha256)`.
- `hasLocalCopy`: same id-or-sha match.
- `hydrateAttachments` call site passes the ref object; change
  `catch { return; }` to `catch { continue; }` and count/log one warning per
  ref (module-level `Set` to avoid log spam).

**Verify**: `npm run typecheck` → exit 0.

### Step 5: Tests

- Rust: add a unit test in `attachments.rs` (or wherever the module test
  fixture lives) that:
  1. inserts a message + attachment + outbox row with a nonexistent
     `storage_path`;
  2. calls `upload_pending` (it will fail locally without network — assert it
     returns `uploaded == 0` and the outbox row has `attempts == 1`);
  3. calls it until `attempts == MAX_UPLOAD_ATTEMPTS`, then asserts
     `pending_uploads` no longer returns the row;
  4. asserts `message_attachment_refs` now returns a payload **without** that
     ref (message becomes ready) while a second, valid attachment is included.
     If `upload_pending` requires an `AppHandle`/HTTP client, extract the
     candidate-selection + failure-marking into a testable helper and test that
     instead (do not mock a Tauri app handle).
- TS: add a `cloudMerge.test.ts` (new) covering
  `mergeDisplayFiles` id-vs-sha preservation and `patchDisplayFile` matching by
  sha256. Follow `src/core/store/diff-tabs.test.ts` for store test setup.

**Verify**: `npx vitest run src/core/store/cloudMerge.test.ts` → pass; `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud` → pass.

## Test plan

- New Rust test: retry cap drains the queue.
- New TS test: id/sha mapping + storagePath preservation.
- Existing cloud apply/outbox tests must stay green.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud` passes
- [ ] `npx vitest run src/core/store/cloudMerge.test.ts` passes
- [ ] `npm run typecheck` exits 0
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if the attachments table has no `sha256` column (the plan assumes
  `core/db.rs:69-78`; verify first).
- Stop if changing `StoredAttachment` breaks a non-TS consumer you cannot
  update (grep all constructors).
- Stop if `message_attachment_refs` is also used for a non-sync purpose where
  dropping exhausted refs would change local history (it should only build
  outbound payloads).
- Stop if an existing test asserts that a failing upload aborts the batch.

## Maintenance notes

- Retry exhaustion is per attachment; a future “retry now” UI must reset
  `attempts` and re-enqueue the attachment.
- `sha256` is now part of the attachment identity contract; any new producer of
  `displayFiles` must fill it or preview binding silently degrades to id
  matching.
- If the server ever reuses `cloud_id` across workspaces, the merge match must
  also compare workspace id.
