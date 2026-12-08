# Plan 018: Honor `tab_id` for every browser action and enforce navigation policy after clicks

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/utils/browser/action.rs src-tauri/src/utils/browser/mod.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED
- **Depends on**: none
- **Category**: correctness / security
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

`browser_action` accepts a `tab_id` (“Target tab (e.g. t2); defaults to the
active tab”), but only `switch_tab`/`close_tab` use it. `navigate`, `click`,
`type`, `select`, `scroll`, `key`, `wait_for` all execute on whatever tab is
active and return success. A model that passes `tab_id: "t2"` navigates `t1`;
subsequent actions operate on the wrong page under the wrong assumptions.

The read tools (`browser_read`, `browser_script`, `browser_screenshot`) call
`select_tab`, which **changes** the active tab, contradicting the comment that
read-only tools never switch. They do not refresh `handle.view`, so the next
approval is scoped with the stale URL while the action runs on the newly active
tab — a permission-scope mismatch.

Separately, `navigate` enforces the final-URL policy, but `click`/`type`/
`select` can trigger a link click or form submission that navigates anywhere
without the `enforce_final_url` check. The approval prompt shows only
`@eN "label"` + the current origin, never the destination. A prompt-injected
page can route the model to a LAN/localhost origin, and `browser_snapshot` is
auto-allowed in Normal mode — so the internal page is readable after one
plausible click.

## Current state

- `src-tauri/src/utils/browser/action.rs:70-90` — the `tab_id` block:
  ```rust
  if let Some(tab_id) = str_arg(args, "tab_id") {
      if !tab_id.is_empty() {
          let index = ctx.session.tab_by_id(tab_id)?;
          if matches!(action.as_str(), "switch_tab" | "close_tab") {
              ctx.session.active = index;
          }
      }
  }
  ```
- `src-tauri/src/utils/browser/action.rs:140-160` — `navigate` calls
  `goto_and_settle` then `enforce_final_url`, clears the snapshot, refreshes
  view.
- `src-tauri/src/utils/browser/mod.rs:660-760` — dispatch: `browser_snapshot`,
  `browser_action`, `browser_read` (calls `select_tab`), `browser_script`
  (calls `select_tab`), `browser_screenshot` (calls `select_tab`);
  `select_tab` at `:750-757` sets `session.active`.
- `src-tauri/src/utils/browser/mod.rs:300-320` — approval `url` injection
  uses `view.current_url`; `validate_tab_id` at `:820-832`.
- `src-tauri/src/utils/browser/mod.rs:398-470` — `describe_approval` for
  browser tools.
- `src-tauri/src/utils/browser/session.rs:49-73` — `TabInfo { id, title, url, active }`,
  `SessionView { current_url, tabs, active }`.

## Scope

**In scope**

- `src-tauri/src/utils/browser/action.rs`
- `src-tauri/src/utils/browser/mod.rs`

**Out of scope**

- CDP transport/session internals (`session.rs` beyond reading `TabInfo`).
- URL policy rules (`url_policy.rs`).
- Browser settings UI.
- Resolving link `href`s for the approval prompt (see STOP condition; post-click
  enforcement is the required fix).

## Git workflow

- Branch: `advisor/018-browser-tab-targeting`
- Commits: `fix(browser): honor tab_id for every action`, then
  `fix(browser): re-check the URL policy after click-driven navigation`.
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose       | Command                                                                                  | Expected on success |
| ------------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format        | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy        | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| Browser tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::browser`                 | all pass            |

## Steps

### Step 1: Select the target tab for every action

In `action::execute`, replace the conditional block with an unconditional
selection for every action that operates on a tab:

```rust
if let Some(tab_id) = str_arg(args, "tab_id") {
    if !tab_id.is_empty() {
        let index = ctx.session.tab_by_id(tab_id)?;
        // All actions operate on the active tab; select the requested one first.
        // close_tab/switch_tab keep their own semantics but still start here.
        ctx.session.active = index;
    }
}
```

Then verify each handler reads `ctx.page()` (active tab). For `new_tab`,
ignore `tab_id` (no existing tab to select) — document that.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::browser` → existing tests pass.

### Step 2: Keep `view` consistent for read tools

For `browser_read` / `browser_script` / `browser_screenshot` in
`utils/browser/mod.rs`, after `select_tab(session, arguments)?` and the
operation, refresh the cached view:

```rust
*handle.view.write() = session.view().await;
```

and clear `*handle.snapshot.write() = None` when the active tab changed (script
can mutate the DOM; screenshot/read do not, but a tab switch invalidates refs).
Update the comment that currently claims read tools “never switch the active
tab” — they select the requested tab, and the view must follow.

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 3: Scope approvals to the selected tab

In `prepare_arguments` (`utils/browser/mod.rs:300-320`), compute the approval
URL from the selected tab rather than always `view.current_url`:

```rust
let target_url = prepared
    .get("tab_id").and_then(|v| v.as_str())
    .filter(|id| !id.is_empty())
    .and_then(|id| view.tabs.iter().find(|t| t.id == id))
    .and_then(|t| Some(t.url.clone()))
    .or_else(|| view.current_url.clone());
if !navigates && prepared.get("url").and_then(|v| v.as_str()).is_none() {
    if let Some(current) = target_url.as_deref().map(url_policy::redact_url) {
        if !current.is_empty() { prepared["url"] = json!(current); }
    }
}
```

Keep `navigate`'s explicit target as-is.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::browser` → pass; add a pure test for a new helper
`fn approval_url(view: &SessionView, tab_id: Option<&str>) -> Option<String>`
covering: no tab_id → active URL; tab_id → that tab's URL; unknown id →
`None` (validation rejects earlier).

### Step 4: Enforce the policy after click-driven navigation

In `action::execute`, capture the active tab URL before dispatch for actions
that may navigate (`click`, `double_click`, `right_click`, `type`, `select`,
`key`), then after dispatch:

```rust
if matches!(action.as_str(), "click" | "double_click" | "right_click" | "type" | "select" | "key") {
    let page = ctx.page()?;
    let after = page.url().await.ok().flatten().unwrap_or_default();
    if after != before && !after.is_empty() {
        enforce_final_url(ctx, &page).await?; // blanks the page + returns the policy error
        *ctx.handle.snapshot.write() = None;
        ctx.refresh_view().await;
    }
}
```

`before` is captured once before the `match` (`ctx.page()?.url()`). Do not
double-enforce for `navigate`/`back`/`forward`/`reload` (they already call it).

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 5: Approval text

In `describe_approval` for `BROWSER_ACTION`, when the action may navigate
(click/type/select/key), append one line:

```
点击可能触发页面跳转；跳转后的地址会再次经过来源策略校验。
The click may navigate; the resulting URL is re-checked against the origin policy.
```

Use `ierr!` so both locales exist. Do not claim the prompt shows the link
target (it does not).

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::browser` → pass; `cargo +stable clippy ...` → exit 0.

## Test plan

- New pure tests: `approval_url` (3 cases).
- Existing browser tests (snapshot formatting, URL policy, prepare validation)
  stay green.
- Manual (report only if actually run): with a real browser session, open two
  tabs, call `browser_action {action:"navigate", tab_id:"t1", url:"https://example.com"}`
  while t2 is active, then `browser_snapshot` and confirm t1 is the page;
  click a link to `http://127.0.0.1:9/` and confirm the action returns the
  policy error and the page is blanked.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml utils::browser` passes, including new `approval_url` tests
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -n "matches!(action.as_str(), \"switch_tab\" | \"close_tab\")" src-tauri/src/utils/browser/action.rs` returns no matches
- [ ] Only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `tab_by_id` returns an index that can shift between selection and
  dispatch (tabs closed concurrently) — report the concurrency model instead of
  adding locks.
- Stop if post-click `page.url()` is stale for SPA navigations in a way that
  produces false policy errors; capture the tradeoff and report (do not silently
  drop the check).
- Stop if resolving link `href` is declared required for approval; it needs a
  CDP round-trip in a sync path — separate plan.

## Maintenance notes

- Browser tools are main-agent only; subagents never hold them (module doc).
  Keep it that way.
- Any new action must document whether it selects `tab_id` and whether it can
  navigate; the post-dispatch policy check is the invariant.
- Snapshot refs are tab-scoped: switching tabs without clearing the snapshot is
  a bug, which is why read tools now clear it on switch.
