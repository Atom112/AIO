# Chat and Agent

## Assistants, Topics, and Projects

- Assistants store a name, system prompt, preferred model, and enabled MCPs/Skills.
- Topics store messages, auto-generated titles, summaries, token data, Agent steps, and message branching relationships.
- Projects bind to a local directory and create a project assistant along with `.aio/` configuration.

A project is not a copy of the directory. The Agent's file, Shell, Git, LSP, and built-in file tools operate directly on the bound directory; before switching projects or Git branches, verify that you have no unsaved changes.

### Creating a Project

Use the "+" button at the bottom of the left sidebar to open the `ProjectCreateModal`, which contains a name input and a directory browser. The path is validated on input to ensure the directory is usable. The modal has enter/exit animations.

Creating a project initializes its `.aio/` directory (`skills.json`, `mcp-servers.json`) and, when the directory is not already inside a git repository, runs `git init` so the project starts with version control. An enclosing repository is reused instead of creating a nested one. `.aio/` is added to the repository's `.gitignore`, and a machine without `git` still creates the project.

### Editing a Project

The `ProjectSettingsModal` supports changing the project name, binding a preferred model, and enabling/disabling MCP Servers and Skills. Once changes are confirmed, the corresponding configuration files in the project's `.aio/` directory are updated accordingly.

## Conversation Controls

The chat input area provides the following controls:

- **Model**: Select a remote or local model for the current assistant.
- **Reasoning Intensity**: Off, Low, Medium, High (slider control). For models that accept a native reasoning parameter (detected via the model catalog's reasoning capability flag), the level is sent as a real request parameter — `reasoning_effort` on OpenAI-compatible endpoints, a converted `thinking` budget on Anthropic endpoints; unsupported models fall back to injected prompts. When the Provider returns native `reasoning_content`, it is displayed separately. On the official DeepSeek API the mapping is special: **"Off" explicitly disables thinking** (DeepSeek thinking is ON at high effort by default and cannot be turned off by simply omitting the parameter); "Medium" is sent as Low on DeepSeek's real effort ladder (low/high/max); subagent rounds disable thinking by default (executor role, not high-effort reasoning). In tool-carrying DeepSeek conversations each round's `reasoning_content` rides the messages back per DeepSeek's documented contract (the model's cross-round working memory).
- **Web Search**: Allows the Agent to use `web_search` and `web_fetch`. Normal chat only receives a web search prompt and does not automatically get project tools.
- **Agent Mode**: Switch between Read-only, Workspace edit, Full permission, Machine full trust, and Plan.
- **@ File references**: In a project conversation, type `@` to list workspace files; fuzzy search and the arrow keys narrow the list, and selecting a file inserts its relative path (e.g. `@src/main.ts`) so the Agent can read it when needed. Hidden root entries and dependency/build directories such as `node_modules`, `target`, `dist`, and `build` are not listed.

`Ctrl+Shift+R` cycles through reasoning intensity levels, `Ctrl+Shift+S` toggles web search, and `Esc` stops the current generation. Settings are persisted in the local WebView.

When the model catalog provides context window information, the interface shows several token statistics components:

- **SessionStats**: Total session input tokens, output tokens, tool call count, and context window usage percentage.
- **TokenBar**: Context window progress bar with color coding (green -> yellow -> red), showing used tokens / max tokens in real time.
- **TokenStatsBar**: Summary bar showing total tokens, request count, estimated cost, cache hit rate, and time to first token (TTFT — taken from the most recent request; hover for the full breakdown).

When usage reaches approximately 75% and there are more than 10 messages, AIO summarizes older messages while keeping the most recent messages within a token budget (about 20k tokens, at least one full turn); the new summary fully replaces the old one to avoid bloat. You can also use `/compact` to compress manually. Compaction runs per topic in the background: switching topics or continuing the conversation does not cancel it, and the result is written back to the original topic when ready.

Components are located in `src/features/chat/components/` (`SessionStats.tsx`, `TokenBar.tsx`, `TokenStatsBar.tsx`).

## Messages and Topics

- **Edit**: Editing a user message deletes it and the immediately following assistant reply, places the original text back in the input box, and re-sends it on confirmation.
- **Delete**: Deleting a single message also updates the corresponding record in SQLite.
- **New topic**: Clicking "+" opens the new-topic welcome view without adding an empty row to the left sidebar. The topic is created only on the first real send, with a provisional title taken from the first message.
- **Close all tabs**: Closing the last tab clears the project/topic context and shows a bare welcome screen — no composer and no starter cards, so the app never silently falls back to a particular project or topic. Picking a topic/project or creating a new topic restores a context.
- **Reorder tabs**: Drag any tab in the main tab strip (topic, subagent, diff or a settings page) to change its position, including across kinds; the order survives app restarts, and new settings tabs open at the end of the strip.
- **Branch**: Create a new topic from a specific message; the original topic remains unchanged.
- **Auto-title**: The final title is generated by the model after the first round of replies; if the request fails, the locally truncated first-message title is kept.
- **Stop**: Terminates the current stream and Agent loop. Already produced text, steps, and file changes are retained. Stopping is two-phase: a cooperative cancel signal first (a running command is killed together with its whole process tree), then a force-terminate if the task has not responded within about 2 seconds — the stop path then performs the terminal bookkeeping itself, so stop always works, with no app restart needed.
- **Disconnects and recovery**: a stream with no data for 120 seconds is declared broken and errors out; a checkpoint is written at the end of every tool round, so after a crash or unexpected exit the turn can resume from the latest round; after an interface refresh (e.g. a WebView reload), a startup reconciliation re-discovers turns still running in the backend, keeping the stop button and thinking state functional. The in-flight assistant message is persisted incrementally as each tool result lands — even if the app dies mid-turn, finished steps and generated text stay in the transcript; on cold start, leftover "calling/running" states are marked interrupted and empty placeholders are dropped. When a turn is resumed from a checkpoint, the text generated before the crash is merged with the post-resume text into the same message.
- **Search**: the search box at the top of the topic sidebar searches chat history within the current scope (a project, or plain chat as its own single scope) — one scope never surfaces another scope's records. Matches appear in a list under the search box showing the topic name and a context snippet; clicking a match jumps to the message and highlights it (the paged rendering window expands automatically when the target sits outside it).

### Sidebar Collapse

The left sidebar supports collapsing to expand the message area:

- **Left Sidebar** (`ProjectSidebar`): Collapses to a 48px icon bar. Hovering reveals the project list and conversation entries. Toggle with the collapse button or the `Ctrl+B` shortcut. The `isCollapsed` property controls the collapsed state.

## Agent Modes

| Mode               | Reading and Analysis                         | Write File / Git Changes                                            | Shell and Other Tools                                       |
| ------------------ | -------------------------------------------- | ------------------------------------------------------------------- | ----------------------------------------------------------- |
| Read-only          | File reads, search, Git history, web queries | Denied                                                              | Denied; without a project selected this is pure chat        |
| Workspace edit     | Allowed by default                           | Writes, edits, directory creation run directly; deletions still ask | Commands, `git add`/`git commit`, etc. require confirmation |
| Full permission    | Allowed by default                           | Allowed by default                                                  | Commands run directly; sandbox denials auto-expand          |
| Machine full trust | Allowed by default                           | Allowed by default                                                  | Commands run OUTSIDE the sandbox with full user privileges  |
| Plan               | Read, search, Git status/Diff/Log allowed    | Writing, directory creation, deletion, and Git changes denied       | Web tools allowed; other MCP tools evaluated per rules      |

### Full-Permission Mode

Entering full-permission mode first shows a risk confirmation: in this mode commands (including network-declaring ones) no longer ask per command, and sandbox denials auto-remediate under a narrowed policy without the ask-once throttling — "interpreter/toolchain invisible" denials grant the session first, and a grant that lands and succeeds is remembered permanently; **access-denied denials (write targets, `.git` protection) never leave the sandbox**; the sole exception is a NOT-FOUND denial whose grant failed to land, which retries once outside the sandbox only with `sandboxUnsandboxedFallback` explicitly enabled (default off) and is annotated in the result. The whole flow runs unattended. `.git` stays read-only inside the sandbox (`sandboxProtectGit`; Git writes go through the builtin `git_*` tools), and tools from untrusted MCP servers still ask per call (project servers are trusted via the project-open confirmation — trusted ones no longer prompt; mark global servers trusted in MCP settings; or click "Always allow" in the approval bubble to write the tool rule into the project's `.aio/permissions.json` — no more prompts, restarts included). `deny` and custom `ask` rules in `.aio/permissions.json` still take precedence, and file paths remain constrained to the project root directory.

![Agent File Diff and Approval](../../assets/screenshots/agent-diff-approval.webp)

### Machine-Full-Trust Mode

One tier above full permission: the same full autonomy, plus commands **entirely outside the OS sandbox**, running natively with full user privileges — no path restrictions, no network restrictions, no `.git` protection; the global sandbox configuration (`sandboxWindows`/`sandboxProtectGit`, etc.) does not apply in this tier. It exists for scenarios where the boundary is carried by the environment itself: disposable test machines, containers, VMs (the counterpart of Codex's `--dangerously-bypass-approvals-and-sandbox` / DSH's danger-full-access).

Entering shows a **dedicated red risk warning** (confirmed once per session) stating that commands take effect on the entire machine. Do not use this tier on a daily development machine — full-permission mode already covers zero-confirmation needs with the sandbox carrying the boundary; machine-full-trust removes the app-layer fence, and only makes sense when the outer environment is disposable.

## Agent Built-in Tools

Agent mode provides several built-in tools. In addition to file, Git, and search tools, it also supports a command execution tool:

### execute_command

- **Purpose**: Execute system commands in the project directory, returning stdout, stderr, and the exit code.
- **Shell**: Windows defaults to **PowerShell** (pwsh 7, falling back to `powershell.exe` 5.1), switchable to `cmd` via the `shellWindows` config; the exit code propagates via `exit $LASTEXITCODE` and the command text travels via `-EncodedCommand` (base64) to avoid quote-escaping issues; Linux/macOS use `sh`.
- **Permission Model**: Requires approval in `Workspace edit` mode, auto-allowed in `Full permission`/`Machine full trust` mode, denied in `Read-only`/`Plan` mode.
- **Security**: Child processes are isolated via a Windows Job Object sandbox (`src-tauri/src/utils/sandbox.rs`); dangerous command detection (`shell_tools::check_dangerous_command`) catches destructive, installation, and network operations.
- **Dangerous Command Categories**:
  - Destructive: `rm`/`del`/`format`;
  - Installation: `curl`/`wget`/`pip`/`npm`;
  - Network: `ssh`/`nc`, etc.
- **Subagent Permissions**: Different roles have different allowances for `execute_command` -- `general`/`debugger`/`tester` are allowed, others are denied.

> See the full tool list in [Agent Tools Reference](agent-tools.md), including parameter descriptions, return values, and default permissions for each tool.

## Agent Process and File Changes

Agent replies display steps including reasoning, tool calls, subagents, and elapsed time. Steps, tool results, and final text are written to the message record and persist after app restart; overly long results are truncated in the UI to avoid bloating the message area.

The "Background Tasks" pull-up menu on the right of the Agent status bar (left of the subagent menu) tracks the app's own background async jobs live: automatic memory extraction and consolidation (fired asynchronously after each turn, scheduled daily in the background), index rebuilds, code indexing, embedding / local GGUF model downloads, and commands still running after 5 seconds (builds, tests and other shell scripts the app is waiting on, including ones launched by subagents — they show the command text and elapsed time, and stop together with their turn, so no separate control is needed). Each entry shows the kind, the owning project / model / command text, and a progress bar or elapsed time — download progress stays visible after leaving the settings page, and entries vanish automatically once their job settles. The jobs themselves are still controlled from their own surfaces (the project memory panel and the model settings pages).

Before file tool execution, a unified Diff can be shown in the approval bubble. After execution, a summary below the reply shows added/deleted lines per file. The file bubbles stay in the conversation; clicking a file row opens the full Diff as its own tab in the main tab strip — diff tabs sit at the same level as conversation and settings tabs, labelled with the file name, and can be switched and closed among them. Closing the active diff tab returns to the conversation.

In Git projects, you can revert changes for individual files or the entire batch. Revert works by restoring the target files to `HEAD`:

> [!CAUTION]
> Revert discards any uncommitted changes in the same file that were not part of the Agent's modification. Check `git status` and Diff before reverting; non-Git projects do not show the full revert option.

When a tool fails, the app configuration enables automatic retries by default: up to 2 retries with a 500 ms interval. Permission denials, user cancellations, and errors that should not be retried are not treated as successful results.

### DiffView Component

`DiffView` (`src/shared/components/DiffView.tsx`) parses Diff content with unified formatting and color-coded hunk headers. In the conversation, file bubbles keep only the summary row; clicking one opens the full Diff as a peer tab in the main tab strip (`detailMode="tab"`), while approval bubbles still expand/collapse inline. It shows added/deleted line counts per file and includes a file-level revert button.

Diff-tab state lives in `src/core/store/diff-tabs.ts` (session-only; cleared when the assistant/topic switches); the tab strip is `ChatTabs`, the tab content is `DiffTabView`, and Diff rendering lives in `DiffLines`.

## Git and LSP

- Git branches can be viewed, refreshed, and switched at the top of the project view.
- The Agent can use status, Diff, log, stage, and commit tools; approval depends on the mode and permission rules.
- LSP automatically detects available language servers based on project files and displays diagnostics in the problems panel.

The `ProblemsPanel` displays diagnostics grouped by severity (Error / Warning / Info / Hint), with color-coded icons per group. Supports filtering by severity and grouping by file. Clicking a diagnostic entry navigates to the corresponding file and line number. Panel visibility is controlled by the `problemsPanelVisible` state signal.

- LSP startup failures do not block normal file reading, searching, or Git operations.

## Project Memory (RAG)

Project-level memory (semantic RAG) is enabled in the project settings dialog (replacing the old global "Cross-Session Memory" toggle). Once enabled, the Agent gains:

- `remember` / `update_memory` / `forget_memory`: add, update, and delete facts;
- `recall` / `search_memory`: semantic + keyword hybrid search;
- `search_code`: code-level search (read-only for subagents).

Facts are stored in `.aio/memory/memory.sqlite` and relevant facts are auto-injected into later conversations. A legacy `.aio/knowledge.json` is auto-migrated the first time memory is opened. See [App Settings and Shortcuts](app-settings-and-shortcuts.md#project-memory-rag) for details.

## Subagents

AIO includes built-in roles for exploration, implementation, general tasks, architecture, diagnosis, review, documentation, testing, and requirements analysis. Each role has its own system prompt and tool allow/deny list, and cannot create further subagents.

Clicking a subagent card in the timeline (or an entry in the "Subagents" pull-up menu on the status bar) opens a peer tab in the tab strip, titled "topic name-Subagent n" (n is the subagent's ordinal within the topic); clicking the same subagent again never duplicates the tab. Subagent tabs are fully independent: switching topics or projects never closes them — they disappear only when you close them manually or their topic/subagent data is deleted; clicking a tab switches back to its own topic and shows that subagent's conversation. Tabs survive app restarts (up to 12).

The main Agent has two delegation methods:

- `delegate_task`: Runs a single sub-task;
- `delegate_tasks`: Submits 1-10 mutually independent sub-tasks at once, running in parallel.

Batch delegation produces only one approval in non-auto modes. The current effective concurrency limit is 5; tasks exceeding this limit queue up. The backend type reserves `maxConcurrentSubagents`, but the settings page and disk configuration do not yet support persistent modification.

In "Settings -> Subagent Settings", you can:

- Set cloud model overrides for built-in or custom roles;
- Create, modify, and delete custom roles;
- Restrict which tools a role can use.

When no override is set, subagents inherit the main Agent's model. Local models are only accessible through inheritance and do not appear in the subagent cloud model override list.

## Attachments

The chat input supports:

- **Images**: PNG, JPG, JPEG, WebP; single file under 10 MiB;
- **Documents**: PDF, DOCX, PPTX; single file under 30 MiB;
- **Text**: TXT, MD, JSON, CSV, LOG, XML, YAML, YML, INI, TSV; single file under 5 MiB.

Images are converted to data URIs; PDF, Office, and text files have their content extracted. Attachments are deduplicated by SHA-256 and stored in the app data directory. They are cleaned up when the associated message, topic, or assistant is deleted.

## Slash Commands

Typing `/` opens the `SlashCommandMenu` component, which shows a fuzzy-search menu. Arrow keys move the highlight, `Enter` inserts only the command name into the input box (press `Enter` again to send), `Tab` inserts and selects, and `Esc` closes the menu. The menu uses Portal positioning to ensure correct placement during scrolling or complex layouts.

### Command Categories

**Prompt Class** (`/review`, `/explain`, `/fix`, `/optimize`, `/translate`, `/summarize`): Each command is associated with a `promptBody` template containing a `$ARGUMENTS` placeholder. After selection, the full Agent pipeline is invoked and the result is written to the conversation history. Prompt class commands accept optional arguments; when no arguments are provided, the current project path is automatically injected.

**Action Class** (`/clear`, `/compact`, `/search`, `/settings`, `/help`): Execute JavaScript handlers directly, without template invocation.

**Special** (`/btw`): Uses an independent streaming request that does not invoke tools, write to topic history, or interrupt the currently running main task. Each side question is saved to that topic's separate BTW history (never part of the main context, exports, or usage totals) and can be reviewed, deleted, or cleared via the BTW button in the chat header.

### Detailed Behavior

| Command        | Detailed Behavior                                                                                                    |
| -------------- | -------------------------------------------------------------------------------------------------------------------- |
| `/clear`       | Displays a confirmation dialog before clearing the current topic history                                             |
| `/compact`     | Automatically triggered at 75% token usage + more than 10 messages; also supports manual invocation                  |
| `/review`      | Reviews code changes and generates a review report                                                                   |
| `/explain`     | Explains code logic in the current context                                                                           |
| `/fix`         | Analyzes and fixes specified issues                                                                                  |
| `/optimize`    | Optimizes code performance or readability                                                                            |
| `/translate`   | Target language depends on UI locale: `en` -> English, `zh` -> Chinese, not hardcoded                                |
| `/summarize`   | Summarizes the current topic content                                                                                 |
| `/search`      | Toggles the web search switch                                                                                        |
| `/settings`    | Opens the settings page                                                                                              |
| `/help`        | Dynamically generates a command list from the command registry                                                       |
| `/btw <query>` | 60s connection timeout / 120s stream timeout; uses a dedicated system prompt that prohibits continuing the main task |

## Usage Statistics

View LLM call data under "Settings -> Usage".

- **Usage Summary** (`UsageSummaryCards`): Total tokens, total requests, estimated cost, active days;
- **Heatmap** (`UsageHeatmap`): 365-day GitHub-style contribution heatmap showing daily request volume;
- **Model Breakdown** (`ModelBreakdown`): Bar chart of token usage and request counts per model;
- **Time Range**: 7 days / 30 days / 90 days / All;
- **Data Source**: The backend reads from the `usage_log` table via `get_usage_summary` and `get_usage_summary_by_model` Tauri commands;
- **i18n**: All UI labels are under the `usage.*` namespace.

## Markdown Rendering

Code blocks in chat display language icons:

- **Source**: Catppuccin VSCode Icons (MIT license), supporting 40+ language SVG icons;
- **CSS Variables**: Defined in `src/index.css` (`:root`-level `--vscode-ctp-*` variables);
- **Icon Mapping**: The language-to-icon mapping table is located in `src/shared/components/Markdown.tsx` (line 25+).

### Reasoning Content Display

When the Provider returns native `reasoning_content`, the reasoning is displayed via the `ThinkBlock` component (`src/shared/components/ThinkBlock.tsx`):

- Auto-expands during streaming, showing reasoning content in real time;
- Collapses to a summary line after generation completes, showing reasoning duration;
- Users can manually expand/collapse the reasoning content.

## Share and Export

### Entry Points

- **Current Topic**: The share icon button on the right side of the ChatInterface header; clicking opens the export flow.
- **Inactive Topics**: The "Export" button in the TopicSidebar right-click context menu; clicking goes directly to the export flow.

### Message Selection Mode

After entering the export flow, a checkbox appears to the left of each message. "Select All"/"Deselect" buttons are provided at the top, and the number of selected messages is shown in real time. After confirming the selection, proceed to the export format and options page.

### Export Formats

- **Screenshot (default)**: Select PNG or JPEG format, with narrow or wide width options. Uses `html-to-image` to capture the message area; supports download or copy to clipboard.
- **Markdown**: Exported content includes topic name, timestamp, and role labels. Reasoning content is displayed in blockquote style, with an optional `tool_calls` inclusion. Supports copy to clipboard or download as `.md` file.
- **JSON**: Two modes available -- `full` retains all fields (role, content, modelId, reasoning, toolCalls, agentSteps, tokens), `simple` retains only role and content. Supports copy or download as `.json` file.
- **PDF**: Messages are first rendered as HTML, converted to a canvas via `toCanvas`, then rendered into a multi-page A4 layout using jsPDF. Download only.

### Filter Options

The following filters can be toggled before export:

- **Include Reasoning Content** (default on)
- **System Messages** (default off)
- **Tool Calls** (default off)

### Architecture

The export functionality is purely frontend-based and does not depend on the Rust backend. Core export functions are located in `src/core/utils/exportConversation.ts`:

- `exportAsMarkdown`: Generates Markdown text
- `exportAsJSON`: Generates JSON data
- `exportAsHtml`: Generates HTML for rendering

Screenshot and PDF exports depend on the `html-to-image` and `jsPDF` libraries respectively.

See [MCP and Skills](mcp-and-skills.md) for MCP and Skill installation, binding, and approval rules.
