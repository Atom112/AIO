# Plan 036: Log swallowed write cleanups and classify the collab/cloud blanket catches

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 4c1f1c2..HEAD -- src-tauri/src/commands/mcp.rs src-tauri/src/commands/project.rs src/core/store/collab.ts src/core/store/cloud.ts src/features/harness/components/HarnessConfigControls.tsx src/features/chat/components/CollabRoomList.tsx`
> On any change, compare the "Current state" excerpts against the live code.

## Status

- **Priority**: P3
- **Effort**: M
- **Risk**: MED (F4 needs per-site judgment — surfacing the wrong site
  toast-spams on sign-out)
- **Depends on**: none
- **Category**: bug / tech-debt
- **Planned at**: commit `4c1f1c2`, 2026-12-10

## Why this matters

Best-effort is fine; invisible best-effort is not.

1. Backend: MCP server removal deletes keyring secrets with four
   consecutive `let _ =` and zero logging — orphaned secrets persist forever
   with no trace for a future "why is this stale keyring entry here"
   investigation. Same file, 12 lines later, the trust-store removal failure
   gets a `tracing::warn!` — the convention exists. The cross-store name
   reconciliation in `project.rs` has the same shape, and its
   `update_project` site is a one-shot user command whose failure currently
   presents as "rename didn't work" with no diagnostic.
2. Frontend: ~15 event-stream calls in collab/cloud layers end with
   `.catch(() => undefined)`. For stop/cancel teardown that is legitimate
   best-effort — but `publishCollabTurn` and `cloudCollabStartEvents`
   failures drop state-critical frames with no signal anywhere: guests'
   view stalls mid-stream while the host UI shows normal progress, and the
   room banner can show `live` while the frame stream was never established.

## Current state

- `src-tauri/src/commands/mcp.rs:305-313` — inside `remove_mcp_server`:
  ```rust
  for (target, values) in transport_secret_bearers(&cfg.transport) {
      for (key, value) in values {
          let legacy = secure_store::accounts::mcp_server_env(&id, key);
          let _ = secure_store::delete(&app, &legacy);
          let account = format!("mcp-server-{}-{}-{}", id, target, key);
          let _ = secure_store::delete(&app, &account);
          for named in mcp::keyring_accounts_in(value) {
              let _ = secure_store::delete(&app, &named);
          }
      }
  }
  // ... 12 lines later, the convention exemplar:
  if let Err(e) = mcp::trust_store(&app).remove_trust(pp, &id) {
      tracing::warn!("[mcp-trust] 删除 server 信任标记失败: {e}");
  }
  ```
  Same pattern at `mcp.rs:~200-212` (orphan-cleanup helper, which DOES log
  an info line before its `let _ =` delete).
- `src-tauri/src/commands/project.rs:349-353` (inside `list_projects`) and
  `:389-392` (inside `update_project`) — both:
  ```rust
  let _ = conn.execute(
      "UPDATE assistants SET name = ?1 WHERE project_id = ?2",
      rusqlite::params![project.name, project.id],
  );
  ```
- `src/core/store/collab.ts` — signal channels that already exist:
  `setCollabGuestError` (`:74`, used at `:139,232,243,265,276`).
  State-critical swallows:
  - `:374` — `await cloudCollabPublish(target, kind, payload).catch(() => undefined);`
    in `publishCollabTurn`.
  - `:135` — `await cloudCollabStartEvents(room.id).catch(() => undefined);`
    in `refreshCollabRoom` (after approval).
  - `:175` and `:193` — same call in `startPendingPoll`'s approval
    transition and (check exact line) the poll loop.
  Legitimate best-effort (leave silent, but comment):
  `resetCollabState`'s `cloudCollabStopEvents().catch(() => undefined)`.
- `src/core/store/cloud.ts` — `setCloudLastError` exists (`:74`).
  - `:171` — `await cloudStartEvents().catch(() => undefined);` (session
    restore) and `:290` (sign-in path) — state-critical: without the event
    stream, announcements/invitations never arrive.
  - `:176`, `:304`, `:539`, `:777`, `:784`, `:829-830` — stop/cancel teardown
    (best-effort, correct to keep silent).
- `src/features/harness/components/HarnessConfigControls.tsx:180` and
  `src/features/chat/components/CollabRoomList.tsx:50` — same
  `.catch(() => undefined)`; classify per the table in Step 3.
- Repo precedent for a justified silent catch WITH a comment:
  `src/core/store/chat.ts:210` (MCP start — "surfaced via
  mcp-server-status").

## Commands you will need

| Purpose    | Command                                                                                   | Expected on success |
| ---------- | ------------------------------------------------------------------------------------------ | ------------------- |
| Format     | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                        | exit 0              |
| Clippy     | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings`   | exit 0              |
| Rust tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml`                                  | all pass            |
| Typecheck  | `npm run typecheck`                                                                        | exit 0              |
| Lint/tests | `npm run lint && npm run test:unit`                                                        | exit 0, all pass    |

## Scope

**In scope**:

- `src-tauri/src/commands/mcp.rs`
- `src-tauri/src/commands/project.rs`
- `src/core/store/collab.ts`
- `src/core/store/cloud.ts`
- `src/features/harness/components/HarnessConfigControls.tsx`
- `src/features/chat/components/CollabRoomList.tsx`

**Out of scope**:

- Any retry logic, reconnection logic, or new user-facing i18n keys.
- The backend event/SSE layer itself.
- `apps/registry.rs` and other backend `let _ =` best-effort writes (cache
  writes with the error already surfaced elsewhere) — not in this plan.

## Git workflow

- Branch: `advisor/036-swallow-visibility`
- Commit: `fix(mcp,project): log best-effort cleanup failures; classify collab/cloud blanket catches`
- Do NOT push.

## Steps

### Step 1: mcp.rs — log every keyring delete failure

Replace each `let _ = secure_store::delete(&app, &x);` in the
`remove_mcp_server` loop with:

```rust
if let Err(e) = secure_store::delete(&app, &x) {
    tracing::warn!("[mcp] 清理 keyring 密钥 {} 失败: {e}", x);
}
```

(matching the `[mcp-trust]` line 12 lines below). Do the same in the orphan
-cleanup helper at `~:209`. Keep the best-effort SEMANTICS — the server
removal must not fail because a secret cleanup failed.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: project.rs — propagate in update_project, warn in list_projects

- `update_project` (`:389-392`): replace `let _ =` with
  `.map_err(|e| e.to_string())?;` — a user-initiated command must fail
  loudly. The caller (`commands/project.rs` command wrapper) already returns
  `Result`, so this composes.
- `list_projects` (`:349-353`): keep best-effort (the loop self-heals next
  call) but add `if let Err(e) = ... { tracing::warn!("[project] 名称回写失败: {e}"); }`.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0; `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::project` (if a test module exists) → pass.

### Step 3: collab/cloud — classify each `.catch(() => undefined)`

For each site, apply exactly one of three treatments (the classification is
the plan; do not improvise new categories):

| Sites | Treatment |
| --- | --- |
| `collab.ts:374` (publish frame) | Log + signal: `.catch((e) => { console.error('[collab] frame publish failed', e); })` — keep going (the host's local turn is unaffected), but leave a diagnostic. Do NOT setCollabGuestError (host is not the guest). |
| `collab.ts:135,175,193` (startEvents as guest) | `.catch((e) => { setCollabGuestError(errorText(e)); })` — a guest without the frame stream has a broken feature; the banner error channel exists for exactly this. |
| `cloud.ts:171,290` (startEvents on session/sign-in) | `.catch((e) => { console.error('[cloud] event stream start failed', e); })` — sign-in succeeded, stream failed; the poll loop retries, so a toast would spam. Log only. |
| All stop/cancel sites (`cloud.ts:176,304,539,777,784,829-830`, `collab.ts` resetCollabState, `HarnessConfigControls.tsx:180`, `CollabRoomList.tsx:50` — verify each is teardown) | Keep silent; add the one-line comment `/* teardown is idempotent best-effort; failures here have no user surface */` (match the chat.ts:210 precedent style). If any of these sites turns out NOT to be teardown, move it to the appropriate row and note it in the commit. |

**Verify**: `npm run typecheck` → exit 0; `rg -n "catch\(\(\) => undefined\)" src/core/store src/features/chat/components/CollabRoomList.tsx src/features/harness/components/HarnessConfigControls.tsx` returns only commented teardown sites.

### Step 4: Full verification

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml` → all pass
- `npm run lint && npm run test:unit` → exit 0, all pass

## Test plan

- Backend: existing mcp/project tests must stay green (no behavior change —
  only added logging and one `?` on a path whose failure previously
  succeeded silently; if a test asserted the silent path, it pinned the bug —
  update it to expect the error).
- Frontend: `npm run test:unit` (collab-adjacent tests:
  `collabPolicy.test.ts`, `cloudAnnouncements.test.ts`) must stay green.

## Done criteria

- [ ] `rg -n "let _ = secure_store::delete" src-tauri/src/commands/mcp.rs` returns nothing
- [ ] `rg -n "let _ = conn.execute" src-tauri/src/commands/project.rs` returns nothing
- [ ] Every remaining `.catch(() => undefined)` in scope carries the teardown comment
- [ ] All Step-4 commands exit 0
- [ ] `plans/README.md` status row updated

## STOP conditions

- `update_project`'s `?` breaks an existing test that relies on the UPDATE
  being best-effort — inspect `rg -n "update_project" src-tauri/src/commands/project.rs` tests before changing.
- A "teardown" site actually gates a subsequent success path (read each
  call's next 5 lines; e.g. if a stop must succeed before a sign-out
  completes, it is not best-effort) — reclassify per the table.
- `setCollabGuestError` on startEvents failure double-reports with an
  existing stream-close handler (check how the stream's own `onerror` is
  wired in collab.ts before adding the catch signal; if the stream close
  already sets the banner, log-only is the right treatment there — note it).

## Maintenance notes

- The three-treatment table (signal / log-only / silent-with-comment) is now
  the repo's vocabulary for blanket catches; future sites should name which
  row they are in their comment.
- Reviewer: the only behavioral change is update_project propagating a DB
  error and the guest banner surfacing a failed stream start — both are the
  point of the plan.
