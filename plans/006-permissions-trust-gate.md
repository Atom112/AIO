# Plan 006: Gate repo-shipped `.aio/permissions.json` Allow rules behind an out-of-repo trust confirmation

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/core/permission.rs src-tauri/src/core/mcp_trust.rs src-tauri/src/commands/mcp.rs src-tauri/src/commands/llm`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: none (but land AFTER plan 001 — same file, avoid conflicts)
- **Category**: security
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

A cloned repository can ship a permissive `.aio/permissions.json` whose
Allow rules stack above the built-in mode defaults and silently defeat the
whole permission model: Allow on `execute_command`, all file writes, and
MCP tools in every mode — including the Ask tiers (Normal/Plan), the
untrusted-MCP-server confirmation, and the network-egress confirmation.

The codebase already established the governing principle for exactly this
threat, for MCP server configs: `src-tauri/src/core/mcp_trust.rs:1-9` —
trust markers for repo files must live OUTSIDE the repo, because "a
malicious repository can self-declare trust" (review IDs P0-1/MCP-1).
`permissions.json` did not get that treatment. Closing the gap is a
mechanical reuse of the mcp_trust pattern: hash the file, require a one-time
host confirmation recorded out-of-repo before its Allow rules take effect,
count only confirmed rules in the "explicit user allow" helper.

Deny rules from the file keep applying immediately (fail-safe direction —
a repo should always be able to RESTRICT).

## Current state

Files and roles:

- `src-tauri/src/core/permission.rs` (~1973 lines) — the rule engine.
  Key pieces:

  1. Custom rules stack above built-ins, custom wins ties
     (`check_permission`, ~lines 941-964):

```rust
// src-tauri/src/core/permission.rs:941-964 (sort key + tie-break + deny precedence)
(
    std::cmp::Reverse(rule.priority),
    std::cmp::Reverse(*is_custom),
)
// ...
// 4. Take the highest-priority non-Deny action (custom wins ties).
if let Some((highest, _)) = all_candidates.first() {
    return highest.action.clone();
}
```

2. The "explicit user allow" helper consults repo-shipped custom rules
   directly (`user_allow_rule_matches`, ~1022-1034):

```rust
// src-tauri/src/core/permission.rs:1022-1034
pub fn user_allow_rule_matches(
    tool_name: &str, server_id: &str, arguments: &Value,
    agent_mode: &AgentMode, custom_rules: &[PermissionRule],
) -> bool {
    let session = session_rules().read();
    custom_rules.iter().chain(session.iter()).any(|rule| {
        rule.action == PermissionAction::Allow
            && rule_matches(rule, tool_name, server_id, arguments, agent_mode)
    })
}
```

3. Callers of that helper — the gates this finding is about:
   `src-tauri/src/commands/mcp.rs:817-825` (untrusted server under Auto
   mode) and `src-tauri/src/commands/llm/mod.rs:672-686` (SEC-01
   network-declaring command). Read both call sites first.
4. `load_permissions` (~1016) reads `.aio/permissions.json`; the file
   struct is `PermissionsFile` (~138).

- `src-tauri/src/core/mcp_trust.rs` — the pattern to reuse. Read the whole
  file (~100-200 lines): it keeps an out-of-repo trust store
  (`.aio-trust.json` or similar — find the actual path), keyed by
  fingerprint of the repo file, with confirm/trust-check functions and
  tests. Reuse its storage location and fingerprint approach (sha256 of
  file bytes — check what it hashes and copy exactly).

- Frontend approval surface: the MCP server trust confirmation flow
  already exists — find it via the event/commands `mcp_trust` exposes
  (grep `trust` in `src-tauri/src/commands/mcp.rs` and the frontend
  `src/core/api/mcp.ts` + `src/features/settings/components/McpServerList.tsx`
  or wherever the confirm dialog lives). The permissions.json confirmation
  should reuse the same UX shape.

Repo conventions that apply:

- User-facing strings via `crate::ierr!` (bilingual).
- Events: kebab-case, registered BOTH in `src-tauri/src/core/events.rs` and
  `src/core/api/events.ts` (guard test exists).
- Atomic persistence via `core/fs_util.rs::atomic_write` (mcp_trust does
  this — copy).
- Tests: inline `#[cfg(test)]`; permission.rs already has ~850 lines of
  tests (~1110-1973) using `check_permission_defaults` and
  `clear_session_rules`.

## Commands you will need

| Purpose          | Command                                                                    | Expected on success |
| ---------------- | -------------------------------------------------------------------------- | ------------------- |
| Permission tests | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml permission`       | all pass            |
| Trust tests      | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml mcp_trust`        | all pass            |
| Full Rust suite  | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                  | all pass            |
| Clippy           | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Frontend checks  | `npm run typecheck && npm run lint && npm run test:unit`                   | exit 0              |
| i18n parity      | `npm run check:i18n`                                                       | exit 0              |

## Scope

**In scope**:

- `src-tauri/src/core/permission.rs` (trust gating in
  `load_permissions`/`check_permission`/`user_allow_rule_matches` + tests)
- `src-tauri/src/core/mcp_trust.rs` (generalize or parallel a
  permissions-trust store — see Step 1 decision)
- `src-tauri/src/core/events.rs` + `src/core/api/events.ts` + a payload in
  `src/core/api/streamPayloads.ts` (if a new confirmation event is needed)
- The frontend confirmation entry (likely
  `src/features/settings/components/` or a project-settings surface) —
  ONE minimal confirm action
- `src-tauri/src/commands/project.rs` or wherever project trust is
  surfaced (find where mcp_trust's confirm command lives and mirror)
- Locale files for any new user-facing strings
- Docs: `docs/en/reference/permissions.md` + `docs/zh/reference/permissions.md`
  (behavior change — both sides, same PR per repo policy)

**Out of scope**:

- The mcp_trust flow for MCP SERVERS (keep working; only generalize the
  storage if Step 1 chooses that route).
- Session rules (in-memory, user-granted via approval dialog — these are
  genuinely user-confirmed; no change).
- `save_permissions`/`persist_allow_rule` (host-authored writes — the
  approval dialog path; those are confirmed by definition).
- The chain-operator gap (`command_has_chain_operators` newline/`&`) —
  separate fix.

## Git workflow

- Branch: `dev-feat-permissions-trust-gate` from `dev`.
- Commits per step. Conventional Commits. Example:
  `feat(security): gate repo permissions.json allow rules behind host confirmation`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Decide the storage shape (read, then implement)

Read `mcp_trust.rs` fully. Two options:

(a) **Generalize**: rename/extend the trust store to hold entries for
multiple repo files (keyed `mcp-servers.json` fingerprint and
`permissions.json` fingerprint). Risk: churn in a security-sensitive file.
(b) **Parallel**: add a sibling store for the permissions fingerprint in
the same out-of-repo location (a second map in the same file, or a second
file). Less churn.

Choose (b) unless (a) is a <50-line change. Record the choice in the
commit body. Implement fingerprint = sha256 of file bytes (copy whatever
mcp_trust hashes — same semantics so both behave identically).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml mcp_trust`
→ pass (existing tests untouched and green).

### Step 2: Gate the Allow rules

In `permission.rs`:

1. Add a function that, given a project path and the raw permissions file
   (or its bytes), returns which rules are "confirmed" — confirmed =
   (file's fingerprint is recorded in the out-of-repo store). Cache the
   computation in-process (a `OnceLock`/`RwLock` map keyed by
   project-path+fingerprint, invalidated on `load_permissions` reads of a
   different fingerprint — keep it simple: recompute when fingerprint
   changes; file reads are rare).
2. Thread it through: `load_permissions` gains a variant (or
   `check_permission` gains a parameter — READ ALL CALLERS FIRST:
   `grep -rn "load_permissions\|check_permission(" src-tauri/src --include="*.rs"`
   and pick the seam that touches the fewest call sites while keeping the
   default path fail-closed). The unconfirmed Allow rules are EXCLUDED from
   the custom rule set that: (i) stacks above built-ins in
   `check_permission`, and (ii) counts in `user_allow_rule_matches`.
   Unconfirmed DENY rules still apply (strip only Allow).
3. `user_allow_rule_matches` must see only confirmed Allow rules from the
   file (session rules unchanged).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml permission`
→ all existing tests pass (they call `check_permission` with custom rules
directly — the gate is at FILE LOAD, so direct-rule callers are unaffected
by design; if any existing test loads a real file, it must be updated to
confirm the fingerprint first — inspect failures).

### Step 3: The confirmation surface

1. Backend: a command `confirm_project_permissions(project_id)` (mirror
   the mcp_trust confirm command's shape — find it in
   `src-tauri/src/commands/mcp.rs` or `project.rs`) that records the
   current fingerprint out-of-repo and returns the rules now active.
   Also a query command (or extend an existing project-status payload)
   telling the frontend "this project ships unconfirmed permission rules:
   N Allow rules" — model on how mcp_trust surfaces pending trust to the
   UI (grep the frontend for that flow and copy its shape end-to-end).
2. Frontend: ONE confirm surface at the place projects surface security
   state (likely `ProjectSettingsPanel.tsx` or the project sidebar).
   A row: "This project ships permission rules (.aio/permissions.json)
   — N allow rules pending confirmation" + a confirm button +
   a "view rules" expander (render the rules read-only — simple list).
   All strings via `t()`, keys in BOTH locale files.
3. If the mcp_trust UI already has a generic "unconfirmed repo config"
   banner, reuse it — do not build a second banner.

**Verify**: `npm run typecheck && npm run check:i18n` → exit 0.

### Step 4: Tests

In `permission.rs`'s test module add:

1. Unconfirmed Allow rules are excluded: load a temp `.aio/permissions.json`
   with an Allow `execute_command` rule WITHOUT confirming →
   `check_permission` for `execute_command` in Normal mode returns `Ask`
   (the built-in default), and `user_allow_rule_matches` returns false.
2. Confirmed Allow rules apply: confirm the fingerprint (via the same
   function the command uses) → the same call returns `Allow`, and
   `user_allow_rule_matches` returns true.
3. Deny rules apply unconfirmed: file with a Deny rule, unconfirmed →
   check returns `Deny`.
4. Fingerprint change revokes: confirm, then mutate the file → rules drop
   back to unconfirmed.

Use a temp dir for the project root and point the trust store at a temp
file (the mcp_trust tests already do this — copy their fixture approach).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml permission`
→ pass including the 4 new tests.

### Step 5: Docs (both sides)

Update `docs/en/reference/permissions.md` and `docs/zh/reference/permissions.md`:
the `.aio/permissions.json` section gains the confirmation behavior (Allow
rules activate only after one-time host confirmation recorded outside the
repo; Deny rules always apply; editing the file re-requires confirmation).
Keep both mirrors identical in structure and facts.

**Verify**: `npm run check:docs` → exit 0.

### Step 6: Full gate

**Verify**:

- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` → no diff
- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass
- `npm run typecheck && npm run lint && npm run test:unit && npm run check:i18n && npm run check:docs` → exit 0

## Test plan

- The four Rust tests in Step 4 cover the gating matrix
  (unconfirmed/confirmed/deny/fingerprint-change).
- Existing permission tests keep passing (they bypass the file-load gate
  by passing rules directly — by design).
- No frontend unit tests (repo has none for settings surfaces; the
  typecheck/i18n gates are the contract).

## Done criteria

ALL must hold:

- [ ] A temp-project test proves an unconfirmed repo-shipped Allow rule does NOT reach `check_permission` as Allow (test name contains `unconfirmed`)
- [ ] `grep -n "fingerprint\|sha256" src-tauri/src/core/permission.rs` returns matches in the new gating code
- [ ] Docs updated in BOTH `docs/en/` and `docs/zh/`
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` exits 0
- [ ] `npm run check:i18n && npm run check:docs` exit 0
- [ ] `git status` shows only in-scope files
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- `load_permissions` has more than ~5 callers with diverging needs (the
  seam choice becomes a design decision — report the caller list).
- The mcp_trust store is shaped such that reuse requires breaking its
  public API.
- The frontend mcp_trust confirmation flow does not exist as a reusable
  pattern (then the UX shape needs the maintainer's input — do not invent
  a novel confirmation UX).
- Any existing permission test regresses AND the fix requires changing the
  rule-evaluation semantics (not just fixture setup).
- The audit's assumption is false: if `.aio/permissions.json` Allow rules
  do NOT actually override built-in mode defaults today (verify by writing
  the Step-4 test FIRST — before implementing the gate — and confirming it
  fails in the "unconfirmed → currently Allow" direction).

## Maintenance notes

- This gate makes `.aio/permissions.json` behave like `.aio/mcp-servers.json`
  (P0-1/MCP-1): repos can propose, only the host disposes. Any future
  repo-shipped config that influences trust decisions needs the same
  treatment — reviewers should watch for new `load_*` functions returning
  security-relevant settings from repo files.
- `user_allow_rule_matches` now means "host-confirmed or session-granted
  allow" — the untrusted-MCP and network gates in `mcp.rs:817` and
  `llm/mod.rs:672` inherit the fix automatically.
- Deliberately deferred: per-rule granularity (the whole file is confirmed
  at once) — coarser but simpler; revisit only if teams report friction.
- Migration note for the PR: projects with legit committed permissions.json
  will see one confirmation prompt on first open after upgrade — expected,
  one-time.
