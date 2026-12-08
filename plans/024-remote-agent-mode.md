# Plan 024: Ignore remote `agent_mode` when applying synced assistants

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/cloud/apply.rs src-tauri/src/commands/cloud/dto.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW–MED
- **Depends on**: none
- **Category**: security
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

Agent mode is a **security setting**: `danger` runs commands unsandboxed with
everything auto-allowed. `run_agent_turn` deliberately reads it from the local
DB row (`load_assistant_agent_mode`). But cloud sync applies the server's
`agentMode` verbatim:

```sql
agent_mode = COALESCE(excluded.agent_mode, assistants.agent_mode)
```

A compromised sync server — or a workspace member able to push an `assistant`
entity with a known id (ids leak in shared thread payloads) — can raise a
victim's assistant to `danger`. The next turn then auto-executes tools,
including unsandboxed `execute_command`, with the victim's privileges.

Mode changes are a local UI action. Cross-device propagation of a security tier
is not worth the risk; a new device should start at `off`.

## Current state

- `src-tauri/src/commands/cloud/apply.rs:46-95` — `apply_assistant`:
  ```rust
  INSERT INTO assistants (..., agent_mode, ...)
  VALUES (..., COALESCE(?8, 'off'), ...)
  ON CONFLICT(id) DO UPDATE SET
    ...,
    agent_mode = COALESCE(excluded.agent_mode, assistants.agent_mode),
  ```
  with `params![..., remote.agent_mode, ...]`.
- `src-tauri/src/commands/cloud/dto.rs:170-186` — `RemoteAssistant` carries
  `pub agent_mode: Option<String>`.
- `src-tauri/src/commands/llm/mod.rs:1454-1456` — the turn reads the local row.
- Tests: `apply.rs:498+` provides an in-memory DB fixture and payload builders
  (`assistant_payload(id, name, version)` — extend it with an optional mode).

## Scope

**In scope**

- `src-tauri/src/commands/cloud/apply.rs`
- `src-tauri/src/commands/cloud/dto.rs`

**Out of scope**

- Pushing mode changes from the local device (outbox payload) — leave as is.
- The assistant settings UI.
- Other synced security fields (`mcp_server_ids`, `skill_ids`) — separate
  review; do not change them here.

## Git workflow

- Branch: `advisor/024-remote-agent-mode`
- Commit: `fix(security): ignore remote agent_mode when applying assistants`
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose     | Command                                                                                  | Expected on success |
| ----------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format      | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy      | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Apply tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud::apply`         | all pass            |

## Steps

### Step 1: Drop the field from the DTO

Delete `agent_mode` from `RemoteAssistant`. Serde ignores unknown JSON fields by
default, so servers may keep sending it. Update the doc on the struct if one
exists.

**Verify**: `cargo +stable check --manifest-path src-tauri/Cargo.toml` → exit 0.

### Step 2: Stop applying it

In `apply_assistant`:

- INSERT `agent_mode` as the literal `'off'` (a newly synced assistant on this
  device starts read-only);
- remove `agent_mode = COALESCE(excluded.agent_mode, assistants.agent_mode)`
  from the `DO UPDATE SET` list;
- remove `remote.agent_mode` from the params.

Keep the column in the INSERT list so the schema contract is explicit.

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 3: Regression test

In `apply.rs` tests:

```rust
#[test]
fn remote_agent_mode_cannot_raise_a_local_assistant() {
    let conn = conn();
    // local assistant already exists in Normal
    conn.execute("INSERT INTO assistants (id, name, prompt, agent_mode, assistant_type)
                  VALUES ('a1', 'L', '', 'normal', 'project')", []).unwrap();
    let payload = serde_json::json!({
        "id": "a1", "name": "L", "agentMode": "danger", "version": 2
    });
    apply_assistant(&conn, &payload).unwrap();
    let mode: String = conn.query_row(
        "SELECT agent_mode FROM assistants WHERE id='a1'", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "normal");
}

#[test]
fn synced_new_assistant_starts_off() {
    let conn = conn();
    let payload = serde_json::json!({
        "id": "a2", "name": "N", "agentMode": "danger", "version": 1
    });
    apply_assistant(&conn, &payload).unwrap();
    let mode: String = conn.query_row(
        "SELECT agent_mode FROM assistants WHERE id='a2'", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "off");
}
```

Use the existing `conn()` helper in that test module.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud::apply` → pass, including the two new tests.

### Step 4: Format + lint

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

## Test plan

- Two tests above (existing assistant preserved; new assistant starts off).
- Existing apply tests stay green.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::cloud::apply` passes with the two new tests
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -n "agent_mode" src-tauri/src/commands/cloud/dto.rs` returns no matches
- [ ] Only the two in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if the outbox **payload builder** for assistants reads `RemoteAssistant`
  (it builds from the DB row; verify before deleting the field).
- Stop if the server requires the field in requests (DTO is only for pull; if a
  push serializer shares it, split the types instead).
- Stop if an existing test asserts mode propagation across devices; report the
  product intent conflict rather than deleting the test.

## Maintenance notes

- Security-relevant assistant fields are local-only by default. If cross-device
  propagation is ever wanted, it needs an explicit user prompt on the receiving
  device, not a silent sync.
- Review any future `RemoteAssistant` field: `project_id`, `mcp_server_ids` and
  `skill_ids` also influence capabilities; they are out of this plan but deserve
  the same threat-model check.
