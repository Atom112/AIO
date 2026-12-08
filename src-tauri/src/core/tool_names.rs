//! Built-in agent tool name constants (P3 magic strings: single source).
//!
//! Tool names previously lived as string literals scattered across 14 modules
//! (the subagent profile table / permission built-in rules / dispatch and
//! comparison in mod and turn_runner / write classification in file_locks and
//! diff / mcp approval classification …) — renaming any tool meant chasing
//! strings across the repo. This table is the single source: one change takes
//! effect everywhere. **MCP server custom tool names are not here** (they come
//! from the server at runtime); glob patterns (`"delete_*"`/`"*_file"`) are
//! pattern literals, not tool names, and are not covered.

/// Read a file's content from the project root.
pub const READ_FILE: &str = "read_file";
/// Create or overwrite a file.
pub const WRITE_FILE: &str = "write_file";
/// Partial edit of an existing file (expects old/new hash anchors).
pub const REPLACE_IN_FILE: &str = "replace_in_file";
/// Delete a file.
pub const DELETE_FILE: &str = "delete_file";
/// Grep-like content search in the project.
pub const SEARCH_CONTENT: &str = "search_content";
/// List a directory's entries.
pub const LIST_DIRECTORY: &str = "list_directory";
/// Create a directory (mkdir -p).
pub const MAKE_DIRECTORY: &str = "make_directory";
/// Execute a shell command inside the sandbox.
pub const EXECUTE_COMMAND: &str = "execute_command";
/// Fetch a web page (SSRF-guarded, HTTPS-only).
pub const WEB_FETCH: &str = "web_fetch";
/// Search the web.
pub const WEB_SEARCH: &str = "web_search";
/// The reasoning/thinking tool.
pub const THINK: &str = "think";
/// Project structure map tool.
pub const PROJECT_MAP: &str = "project_map";
/// Remember a fact into project memory.
pub const REMEMBER: &str = "remember";
/// Recall facts from project memory.
pub const RECALL: &str = "recall";
/// Semantic memory search.
pub const SEARCH_MEMORY: &str = "search_memory";
/// Delegate a task to a subagent.
pub const DELEGATE_TASK: &str = "delegate_task";
/// Batch-parallel delegation variant.
pub const DELEGATE_TASKS: &str = "delegate_tasks";
/// Wait/poll a background subagent's result.
pub const GET_SUBAGENT_RESULT: &str = "get_subagent_result";
/// Create the agent task board.
pub const CREATE_TASKS: &str = "create_tasks";
/// Update one task-board entry.
pub const UPDATE_TASK: &str = "update_task";
/// Ask the user a clarifying question.
pub const ASK_USER: &str = "ask_user";
/// Capture desktop state (window list + accessibility tree refs [+ screenshot]).
pub const COMPUTER_SNAPSHOT: &str = "computer_snapshot";
/// Perform a real mouse/keyboard/window action on the desktop.
pub const COMPUTER_ACTION: &str = "computer_action";
/// Open/close the isolated browser session of the current project.
pub const BROWSER_SESSION: &str = "browser_session";
/// Snapshot the page (tabs + `@eN` refs + visible text).
pub const BROWSER_SNAPSHOT: &str = "browser_snapshot";
/// Drive the page (navigate/click/type/scroll/tabs).
pub const BROWSER_ACTION: &str = "browser_action";
/// Read the console or network buffers of a tab.
pub const BROWSER_READ: &str = "browser_read";
/// Run arbitrary page JavaScript (Danger mode only).
pub const BROWSER_SCRIPT: &str = "browser_script";
/// Capture the page as a PNG (optional vision description).
pub const BROWSER_SCREENSHOT: &str = "browser_screenshot";
/// Every browser-control tool name (main agent only).
pub const BROWSER_TOOLS: [&str; 6] = [
    BROWSER_SESSION,
    BROWSER_SNAPSHOT,
    BROWSER_ACTION,
    BROWSER_READ,
    BROWSER_SCRIPT,
    BROWSER_SCREENSHOT,
];
