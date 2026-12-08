# Plan 019: Fetch MCP tool lists concurrently before each agent turn

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in "STOP conditions" occurs, stop and report.
>
> **Drift check (run first)**: `git diff --stat 7078aa5..HEAD -- src-tauri/src/commands/mcp.rs src-tauri/src/commands/llm/turn_runner.rs`
> Re-read the excerpts on any change.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: perf
- **Planned at**: commit `7078aa5`, 2026-12-08

## Why this matters

Every agent turn calls `list_mcp_tools_for_assistant_inner` before the first
round. It loops the connected servers **sequentially** and awaits each
`tools/list`. Four HTTP MCP servers at ~150 ms each add ~600 ms of dead time
before the first token, and one unresponsive server (up to 60 s timeout) delays
every server after it. The servers are already owned `Arc`s and the manager
lock is released before the loop, so there is nothing preventing a fan-out.

## Current state

`src-tauri/src/commands/mcp.rs:660-712`:

```rust
let mut jobs: Vec<(McpServerConfig, Arc<dyn McpServerPlugin>,
                   Arc<crate::plugins::mcp::connection::McpConnection>)> = Vec::new();
// ... fill jobs ...
for (cfg, plugin, conn) in jobs {
    if let Ok(server_tools) = plugin.list_tools(&conn).await {
        let filtered = if cfg.enabled_tools.is_empty() { server_tools }
            else { server_tools.into_iter()
                .filter(|t| cfg.enabled_tools.contains(&t.function.name)).collect() };
        for t in &filtered { tool_server_map.insert(t.function.name.clone(), cfg.id.clone()); }
        tools.extend(filtered);
    }
}
```

Call sites: `commands/llm/turn_runner.rs:214-229` (every agent turn) and
`commands/llm/subagents.rs:1214` (subagent turns). The `McpServerPlugin` trait
is `Send + Sync` (`plugins/mcp/mod.rs:30-41`); `McpConnection` is shared via
`Arc`.

## Scope

**In scope**

- `src-tauri/src/commands/mcp.rs` (the inner function + test module)

**Out of scope**

- Caching tool lists across turns (a separate product/perf decision).
- MCP transports, connection lifecycle, manager locks.
- Tool renaming/conflict resolution in `build_main_tool_set`.

## Git workflow

- Branch: `advisor/019-mcp-tool-discovery-parallel`
- Commit: `perf(mcp): fetch tool lists concurrently`
- Do not push or open a PR unless instructed.

## Commands you will need

| Purpose   | Command                                                                                  | Expected on success |
| --------- | ---------------------------------------------------------------------------------------- | ------------------- |
| Format    | `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check`                      | exit 0              |
| Clippy    | `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0              |
| MCP tests | `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::mcp`                  | all pass            |

## Steps

### Step 1: Fan out with an order-preserving join

Add `use futures_util::future::join_all;` and replace the loop:

```rust
// Fan out: each server's tools/list is independent and already owns its
// Arc handles. join_all preserves input order, so tool ordering (and the
// tool_server_map insertion order) stays deterministic.
let fetched = join_all(jobs.into_iter().map(|(cfg, plugin, conn)| async move {
    let result = plugin.list_tools(&conn).await;
    (cfg, result)
}))
.await;

let mut tools = Vec::new();
let mut tool_server_map: HashMap<String, String> = HashMap::new();
for (cfg, result) in fetched {
    let Ok(server_tools) = result else { continue; }; // identical skip-on-error semantics
    let filtered: Vec<ToolSpec> = if cfg.enabled_tools.is_empty() {
        server_tools
    } else {
        server_tools.into_iter()
            .filter(|t| cfg.enabled_tools.contains(&t.function.name))
            .collect()
    };
    for t in &filtered {
        tool_server_map.insert(t.function.name.clone(), cfg.id.clone());
    }
    tools.extend(filtered);
}
```

Do not add per-server timeouts here; `list_tools` already uses the transport's
own timeout (`plugins/mcp/stdio.rs:237`, `plugins/mcp/http.rs:348`).

**Verify**: `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0.

### Step 2: Add a behavior test

In the `commands::mcp` test module (`:1425+`), add a fake plugin and a no-op
transport (the transport pattern already exists in
`plugins/mcp/connection.rs:234-243`):

```rust
struct FakePlugin { delay_ms: u64, names: Vec<&'static str> }

#[async_trait::async_trait]
impl crate::plugins::mcp::McpServerPlugin for FakePlugin {
    fn identifier(&self) -> &'static str { "fake" }
    async fn start(&self, _: tauri::AppHandle, _: &McpServerConfig)
        -> crate::plugins::mcp::McpResult<McpConnection> { unimplemented!() }
    async fn initialize(&self, _: &McpConnection)
        -> crate::plugins::mcp::McpResult<McpServerInfo> { unimplemented!() }
    async fn list_tools(&self, _: &McpConnection)
        -> crate::plugins::mcp::McpResult<Vec<ToolSpec>> {
        tokio::time::sleep(std::time::Duration::from_millis(self.delay_ms)).await;
        Ok(self.names.iter().map(|n| ToolSpec { kind: "function".into(),
            function: ToolFunctionSpec { name: (*n).into(), description: String::new(),
                parameters: serde_json::json!({"type":"object"}) } }).collect())
    }
    async fn call_tool(&self, _: &McpConnection, _: &str, _: serde_json::Value,
        _: std::time::Duration) -> crate::plugins::mcp::McpResult<ToolResult> { unimplemented!() }
    async fn stop(&self, _: McpConnection) -> crate::plugins::mcp::McpResult<()> { Ok(()) }
}

struct NoopTransport;
#[async_trait::async_trait]
impl crate::plugins::mcp::connection::McpTransport for NoopTransport {
    async fn send(&self, _: &str) -> crate::plugins::mcp::McpResult<()> { Ok(()) }
    async fn close(&self) -> crate::plugins::mcp::McpResult<()> { Ok(()) }
}
```

The `McpServerPlugin` trait is declared with `#[async_trait]`
(`plugins/mcp/mod.rs:29`), so both impls carry the attribute. Build connections
with `McpConnection::new("s1", "fake", Box::new(NoopTransport))`.

To test the join without an `AppHandle`, extract the fetch+merge stage into:

```rust
async fn fetch_and_merge_tools(
    jobs: Vec<(McpServerConfig, Arc<dyn McpServerPlugin>, Arc<McpConnection>)>,
) -> AssistantTools;
```

`list_mcp_tools_for_assistant_inner` keeps the collection (needs `AppHandle`)
and calls this helper. The test constructs two jobs with delays 200 ms and
20 ms and asserts:

- total wall time < 300 ms (proves concurrency);
- tool order is the input order (slow server first), and the
  `tool_server_map` maps each name to its server id.

If constructing `McpServerConfig` is verbose, build it with
`serde_json::from_value(json!({ "id": "s1", "name": "s1", "transport": { "type": "stdio", "command": "x" } }))`
after checking the required fields in `core/models/config.rs`.

**Verify**: `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::mcp` → pass, including the new test.

### Step 3: Format + lint

**Verify**:

- `cargo +stable fmt --manifest-path src-tauri/Cargo.toml -- --check` → exit 0
- `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0

## Test plan

- One concurrency + ordering test as above.
- Existing `commands::mcp` tests stay green.

## Done criteria

- [ ] `cargo +stable test --manifest-path src-tauri/Cargo.toml commands::mcp` passes, including the ordering/concurrency test
- [ ] `cargo +stable clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `grep -n "for (cfg, plugin, conn) in jobs" src-tauri/src/commands/mcp.rs` returns no matches
- [ ] Only `commands/mcp.rs` modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- Stop if `McpServerPlugin` is not `Send + Sync` in the current code (the
  `join_all` futures would not satisfy the compiler).
- Stop if `McpConnection` is not `Sync` for the transport that borrows it; report
  which transport and why.
- Stop if tool ordering is intentionally non-deterministic somewhere downstream
  (e.g. `build_main_tool_set` sorts anyway) — then the ordering assertion may be
  simplified, but report before changing tests.

## Maintenance notes

- This is fan-out, not caching: tool lists are still fetched every turn. A cache
  needs invalidation on MCP server tool changes (`notifications/tools/list_changed`)
  and is a separate design.
- `join_all` propagates no panics; a panic inside one future aborts the turn as
  before (the future is polled in the same task).
- Keep deterministic merge order: tool name conflicts are resolved downstream by
  input order.
