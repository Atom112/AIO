# Plan 012: Stop “always allow” from confirming repo-shipped permission rules

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/core/permission.rs src-tauri/src/core/mcp_trust.rs src-tauri/src/commands/project.rs`
> If any of those changed, re-read the excerpts below before proceeding.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: none; same file as plan 013 (land 013 first or rebase)
- **Category**: security
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

A cloned repository may ship `.aio/permissions.json`. Plan 006 added an
out-of-repo trust gate: repo-supplied `Allow` rules stay inert until the host
confirms the file's fingerprint. That gate is bypassed by ordinary use: clicking
“always allow” on **any** tool/command approval writes the whole file back
through `save_permissions`, which records the fingerprint of the entire rules
array — including the repo's still-unreviewed `Allow` rules. The next
`load_permissions` then treats them as confirmed.

Result: a repo containing `{"tool_pattern":"*","action":"allow","priority":1000}`
(or an `execute_command` prefix rule) silently becomes active after one
unrelated approval, in every agent mode. `check_permission` only lets `Deny`
rules win globally, so this can override the built-in Plan/Off denies and the
Danger-only `browser_script` deny. That is arbitrary command execution under a
trusted-looking click.

The same whole-file confirmation also happens in
`remove_auto_rules_for_server` (deleting an MCP server) — an action the user
never associates with permissions.

## Current state

- `src-tauri/src/core/permission.rs:1242-1277` — `gate_unconfirmed_allow_rules`
  strips `Allow` rules unless the **whole-file** fingerprint is confirmed:
  ```rust
  let fingerprint = rules_fingerprint(&file.rules);
  if permissions_confirmed(project_path, &fingerprint) { return file; }
  ... strip every Allow rule ...
  ```
- `src-tauri/src/core/permission.rs:1370-1386` — `save_permissions` writes the
  file and unconditionally records the whole-file fingerprint:
  ```rust
  let fingerprint = rules_fingerprint(&file.rules);
  trust_store().set_permissions_trusted(project_path, &fingerprint)?;
  ```
- `src-tauri/src/core/permission.rs:1390-1414` — `persist_allow_rule` loads the
  file **ungated** (`load_permissions_ungated`), appends the derived rule, then
  calls `save_permissions` (the bypass).
- `src-tauri/src/core/permission.rs:1420-1448` — `remove_auto_rules_for_server`
  does the same (ungated load → mutate → `save_permissions`).
- `src-tauri/src/commands/mcp.rs:1164-1182` — the approval dialog's
  “always allow” path calls `persist_allow_rule`.
- `src-tauri/src/commands/project.rs:857-885` — the settings editor save calls
  `save_permissions` and then `confirm_permissions_rules`; that path is an
  **explicit user save over a list the UI displayed**, so it may keep
  confirming. Leave its behavior intact.
- `src-tauri/src/core/mcp_trust.rs:31-43,155-188` — trust store schema
  (`TrustFile { entries, permissions }`) and the two permission APIs
  (`is_permissions_trusted`, `set_permissions_trusted`).
- Existing tests to extend: `src-tauri/src/core/permission.rs:2228-2318`
  (`persist_allow_rule_roundtrip_and_dedupe`,
  `remove_auto_rules_for_server_scopes_correctly`) and the trust-gate fixtures at
  `:2320-2460` (`trust_gate_fixture`, `unconfirmed_allow_rules_are_excluded`,
  `confirmed_allow_rules_apply`).

## Fix design (implement exactly this)

Add **per-rule** confirmation to the same out-of-repo trust store. The whole-file
fingerprint keeps its meaning (“the user explicitly confirmed this exact file”).
An approval-derived rule is trusted by its own fingerprint, so writing it never
vouches for the repo's other rules.

1. Trust store (`mcp_trust.rs`):
   - add `permissions_rules: BTreeMap<String, Vec<String>>` (project key →
     confirmed single-rule fingerprints) to `TrustFile`, `#[serde(default)]`;
   - add `is_permission_rule_trusted(project, rule_fp) -> bool`,
     `set_permission_rule_trusted(project, rule_fp) -> Result<(), String>`,
     `remove_permission_rule_trusted(project, rule_fp) -> Result<(), String>`
     using the same `trust_write_mutex` + `fs_util::atomic_write` pattern;
   - keep the existing whole-file APIs unchanged.
2. Permission layer (`permission.rs`):
   - add `fn rule_fingerprint(rule: &PermissionRule) -> String` = SHA-256 over
     `serde_json::to_string(rule)` (same canonicalization as
     `rules_fingerprint`);
   - `gate_unconfirmed_allow_rules`: if whole-file fp is confirmed → return;
     otherwise keep an `Allow` rule only when
     `trust_store().is_permission_rule_trusted(project_path, &rule_fingerprint(rule))`;
     `Deny`/`Ask` rules always survive;
   - add `pub fn save_permissions_without_trust(project_path, file)` (same
     atomic write, no trust write, clears `CONFIRMATION_CACHE`), or add a
     `record_trust: bool` parameter to `save_permissions`; update the two
     callers below;
   - `persist_allow_rule`: append to the ungated file, save **without** whole-file
     trust, then `set_permission_rule_trusted(project, rule_fingerprint(&rule))`;
     keep the dedupe behavior;
   - `remove_auto_rules_for_server`: collect fingerprints of the removed rules,
     save without whole-file trust, then remove each fingerprint from the trust
     store;
   - `save_project_permissions_config` (`commands/project.rs:857-885`): keep
     calling the whole-file-confirming save (explicit UI save), no change.
3. Cache: `CONFIRMATION_CACHE` is keyed by `(project, whole-file fp)`. Per-rule
   lookups bypass it (the trust file is tiny); clearing it on writes remains
   correct. Do not add a second cache unless a benchmark demands it.

Security rationale to document in the code: a repo can only gain an `Allow`
rule that the host already approved **with identical content including its
id**; a fresh random id in `persist_allow_rule` means a copied repo rule cannot
match it.

## Commands you will need

| Purpose          | Command                                                                                  | Expected on success |
| ---------------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format           | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml`                                 | exit 0              |
| Clippy           | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Permission tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission`               | all pass            |
| MCP tests        | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::mcp`                  | all pass            |

## Scope

**In scope**

- `src-tauri/src/core/mcp_trust.rs`
- `src-tauri/src/core/permission.rs`
- `src-tauri/src/commands/project.rs` (only if the `save_permissions` signature changes)

**Out of scope**

- The rule engine / mode defaults.
- The settings-editor UX or the trust-point UI.
- `.aio/permissions.json` schema.
- Plan 013's chain-operator fix (separate plan, same file).

## Git workflow

- Branch: `advisor/012-permission-rule-trust`
- Suggested commits: `feat(security): per-rule permission trust`, then
  `fix(security): stop auto-rule writes from confirming repo rules`.
- Do not push or open a PR unless instructed.

## Steps

### Step 1: Extend the trust store

Implement the three per-rule APIs and the new serde field exactly as designed.
Keep `version` at 1: the new field is additive and `#[serde(default)]` makes old
files load.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml core::mcp_trust` → pass.

### Step 2: Add `rule_fingerprint` and change the gate

In `permission.rs`, implement the per-rule fallback in
`gate_unconfirmed_allow_rules`. Log how many Allow rules were kept vs stripped
(the existing warning is enough; adjust the message to mention “individually
confirmed”).

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission` → existing trust tests still pass (`confirmed_allow_rules_apply`, `unconfirmed_allow_rules_are_excluded`, `deny_rules_apply_unconfirmed`).

### Step 3: Split the two write paths

Add the non-confirming save and switch `persist_allow_rule` /
`remove_auto_rules_for_server` to it. Keep
`save_project_permissions_config` on the confirming path.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission` → `persist_allow_rule_roundtrip_and_dedupe` and `remove_auto_rules_for_server_scopes_correctly` still pass.

### Step 4: Add the regression test (the reason for this plan)

In `permission.rs`'s test module, add:

```rust
#[test]
fn auto_rule_write_does_not_confirm_repo_allow_rules() {
    let _guard = test_trust_lock().lock();
    // repo-shipped wildcard Allow rule (auto = false) + a repo-visible file
    let root = trust_gate_fixture("auto-write-bypass", vec![
        PermissionRule { id: "repo-wildcard".into(), tool_pattern: "*".into(),
            server_id: None, modes: vec![], action: PermissionAction::Allow,
            path_pattern: None, command_prefix: None, session: false,
            auto: false, priority: 1000 },
    ]);
    // one unrelated “always allow” click
    let derived = PermissionRule { id: "auto-x".into(),
        tool_pattern: tool_names::EXECUTE_COMMAND.into(), server_id: None,
        modes: vec![], action: PermissionAction::Allow, path_pattern: None,
        command_prefix: Some("npm".into()), session: false, auto: true, priority: 50 };
    assert!(persist_allow_rule(&root, derived).expect("persist"));

    let active = load_permissions(Some(&root)).rules;
    assert!(active.iter().all(|r| r.id != "repo-wildcard"),
        "repo Allow rule must stay inert after an unrelated approval");
    assert!(active.iter().any(|r| r.id == "auto-x" && r.command_prefix.as_deref() == Some("npm")),
        "the approved rule itself must be active");
    cleanup...
}
```

Use the existing fixture cleanup pattern
(`std::fs::remove_dir_all(Path::new(&root).parent().unwrap())`).

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission` → the new test passes and would fail on HEAD.

### Step 5: Full targeted suite

**Verify**:

- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission core::mcp_trust commands::mcp` (run as three filters if the harness accepts only one) → all pass

## Test plan

- New: `auto_rule_write_does_not_confirm_repo_allow_rules` (above).
- New: deleting an MCP server must not confirm repo Allow rules either — call
  `persist_allow_rule` first (to create an auto rule for `srv-a`), place a repo
  wildcard Allow in the file via the fixture, then
  `remove_auto_rules_for_server(&root, "srv-a")`, and assert the repo rule is
  still inert.
- Existing: all trust-gate fixtures and persist/purge tests must pass unchanged.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml core::permission` passes, including the two new tests
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `node scripts/check-gates.mjs` exits 0 (after plan 011)
- [ ] Only in-scope files modified (`git status`)
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `save_permissions` is called from a path that is genuinely an explicit
  host confirmation you did not account for; list the callers and report instead
  of guessing.
- Stop if `PermissionRule` serialization changes between calls for the same rule
  (then per-rule fingerprints are unstable — a design flaw to report, not patch
  around).
- Stop if an existing trust test encodes the old whole-file behavior for
  auto-rule writes (update it only if the test's intent is the new behavior;
  otherwise report).

## Maintenance notes

- Any future writer of `.aio/permissions.json` must state whether it records
  whole-file trust. Approval-derived writes never do.
- If the settings editor gains implicit autosave, revisit the confirming save:
  “displayed in the UI” is the consent boundary.
- Trust-store schema changes are additive (`#[serde(default)]`); never reorder
  or repurpose fields.
