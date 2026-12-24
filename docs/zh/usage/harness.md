# Harness 工作台（CLI 工具兼容层）

Harness 工作台让 AIO 作为各类 CLI 编码智能体（Claude Code、Codex、OpenCode、Oh My Pi、Gemini CLI、Qwen Code、goose、DSH 等）的图形化兼容层：在 AIO 内驱动这些 CLI 工具干活，并把它们的消息记录、思维链、工具调用与文件改动以 AIO 原生界面呈现。

## 边界：AIO 在这里做什么

- **AIO 负责**：启动与监管 CLI 工具进程、把其事件流映射为原生 UI、转发用户输入与审批决定、在本机保存显示用的会话记录。
- **AIO 不负责**：该场景下 AIO 自身的工具集、沙箱、记忆、技能与子智能体完全不参与。工具执行与权限控制完全由所选 CLI 工具自身承担（例如其自带的沙箱模式、权限询问或 `--yolo` 类配置）。
- AIO 不注入任何系统提示词，也不改写 CLI 工具的行为；对话内容原样往返。

## 页面结构

页面与对话页同构，导航栏「终端」图标进入：

- **左侧栏（项目工作区视图，与主页面同构）**：品牌头下方是**「CLI 工具」下拉**（当前工具 logo + 名称 + 折角箭头，向下展开为每个已检测工具一行，带状态点与选中勾），其下为当前所选工具下注册的每个工作区一行，各自展开为**话题子菜单**（新建 / 重命名 / 删除，折叠状态在重启后保留）。不再有独立的工具列表面板，也不支持脱离工作区的话题视图——话题始终挂在工作区下。设置齿轮位于头部右侧操作位（与对话页同位置），打开设置 → CLI 工具。
- **工具选择**：侧栏的「CLI 工具」下拉。切换工具会重新划定左侧工作区视图范围，并对之后拉起的每个会话生效。
- **中间消息区**：上方状态栏显示工具 / 工作区、运行状态（连接中 / 运行中 / 空闲 / 出错）与 Token 读数；消息气泡复用对话页组件（Markdown、思考块、Agent 过程块、Diff 视图）。

话题标题默认「新话题」，首次发送消息后自动截取消息开头命名；也可手动重命名。

## 支持的 CLI 工具与安装

除 DSH 外均需要本机安装 Node.js 20+（`npx` 可用）。标注「自动安装」的工具在 AIO 内首次使用时经 `npx -y` 自动拉取适配器包，首次可能需要数十秒下载。

| 工具        | 接入方式                                                      | 安装命令（终端执行）                                                                                                                                                                                                                             |
| ----------- | ------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Claude Code | 原生驱动优先；未探测到原生二进制时回退官方 ACP 适配器（npm）  | 推荐：`irm https://claude.ai/install.ps1 \| iex`（官方安装器，自动更新）；或 `npm i -g @anthropic-ai/claude-code`（**同样走原生驱动**——AIO 会定位包内的真实二进制）。两种方式都需自行完成 `claude` 登录；登录状态（`~/.claude`）在两种安装间共享 |
| Codex       | 原生驱动优先（`codex` CLI）；未装时回退官方 ACP 适配器（npm） | `npm i -g @openai/codex`（或 winget `OpenAI.Codex`），并在终端完成 `codex` 登录；或 `npm i -g @agentclientprotocol/codex-acp`（并完成 `codex` 登录）                                                                                             |
| OpenCode    | 原生 ACP（`opencode acp`）                                    | `npm i -g opencode-ai` 或 `curl -fsSL https://opencode.ai/install \| bash`                                                                                                                                                                       |
| Oh My Pi    | 原生 ACP（`omp acp`）                                         | `irm https://omp.sh/install.ps1 \| iex`                                                                                                                                                                                                          |
| Gemini CLI  | 原生 ACP（`gemini --acp`）                                    | `npm i -g @google/gemini-cli`                                                                                                                                                                                                                    |
| Qwen Code   | 原生 ACP（`qwen --acp`）                                      | `npm i -g @qwen-code/qwen-code`                                                                                                                                                                                                                  |
| goose       | 原生 ACP（`goose acp`）                                       | 参见 goose 官方安装文档                                                                                                                                                                                                                          |
| DSH         | 原生 ACP（`dsh --profile acp`）                               | `npm i -g @deepseek-ai/dsh`                                                                                                                                                                                                                      |

暂不支持 crush（无 ACP/机器可读输出）与 aider（纯文本输出、无会话恢复，上游已停滞）。

### 自定义 ACP 工具

任何「说 ACP 协议」的 CLI 都能注册为 harness 工具：打开 **设置 → CLI 工具 →「添加自定义 ACP 工具」**，填写显示名称、命令与参数（每行一个，如 `my-agent` + `acp`）即可。自定义工具与内置工具完全同权（工作区/话题/审批/恢复），可在同一设置页随时编辑或删除，也可在 Harness 页工作区行上删除。命令由你自己编写，与 MCP stdio 服务器同等的信任边界。

## 使用流程

1. 用侧栏「CLI 工具」下拉（品牌头下方、工作区列表上方）选择 CLI 工具（绿点=已就绪、黄点=可自动安装、灰点=未安装）。
2. 点击「添加工作区」，从文件夹选择器或 AIO 项目列表注册一个目录。
3. 选中话题即自动建立与 CLI 工具的连接（进程启动 + 协议握手，无需先发送消息），输入框左下角随即出现该工具的配置控件；输入消息发送。CLI 工具的工作进展（文本、思维链、工具调用、文件 Diff）实时渲染在消息区；工具推送执行计划时，状态栏下方会出现可折叠的任务清单；离开 Harness 页后，运行中的工具会出现在对话页状态栏的后台任务菜单里，随时可回看。
4. 工具执行完毕后，本轮回复自动保存在 AIO 本地；重新打开话题即可回看完整记录。

### 权限审批

所选 CLI 工具请求执行敏感操作时，消息区底部会弹出审批气泡：工具名、参数预览、涉及文件的 Diff 预览，以及工具提供的选项（通常为「允许一次 / 总是允许 / 拒绝一次 / 总是拒绝」）。审批没有超时——工具会一直等待你的决定；切换页面不会打断等待。

Claude Code（原生接入）的审批选项为「允许一次 / 拒绝」（其协议不提供 always 档）；此外状态栏提供权限模式下拉：默认（逐次确认）/ 自动接受编辑 / 计划模式 / 不再询问 / 完全放手。模式在会话运行时即时切换，同时作为下一次新会话的默认模式。

Codex（原生接入）没有审批交互——无头 exec 模式固定不询问，沙箱与审批策略由 `~/.codex/config.toml` 决定（如 `approval_policy` / `sandbox_mode`）。该页面不会为 Codex 弹出审批气泡。

### 模型与思考强度

输入框左下角提供所选工具的配置控件（按工具实际暴露的能力自动出现，未提供的不渲染；上次使用过的工具会立即显示其最近上报的选项，原生接入的 Claude Code / Codex 首次使用也会直接显示预设；ACP 工具在本机从未跑过时，需先发出一条消息建立会话后才会出现其上报的选项）：

- **ACP 系工具**（OpenCode / Oh My Pi / Gemini CLI / Qwen Code / goose / DSH / 自定义 ACP 工具，以及回退 ACP 模式的 Claude Code / Codex）：下拉列表来自工具自身在会话建立时上报的配置项，选择后即时下发给工具——工具协议规定变更自下一回合生效。实测 Oh My Pi 上报三项：**模式**（默认 / 计划——只读规划）、**模型**（数百项供应商目录，下拉中以「供应商 · 模型名」标注来源）、**思考强度**（off / auto / high）。
- **Claude Code（原生）**：模型下拉可运行中热切换（协议 `set_model` 控制帧）；思考强度为启动参数（`--effort`），修改后会自动重启会话进程并在下次发送时恢复上下文。
- **Codex（原生）**：模型与思考强度按回合生效（每次发送都是新的 `codex exec` 进程，参数 `-m` / `-c model_reasoning_effort=`）；模型列表为常用预设。

除协议内选项外，个别工具还有 CLI flag 形态的开关——AIO 将其映射为「spawn 期选项」下拉（修改后自动重启会话生效）：

- **Oh My Pi：审批模式**——逐次确认（默认）/ 受限修改（写操作需确认）/ 完全权限（全部自动批准），对应 omp 的 `--approval-mode`（always-ask | write | yolo）。ACP 通道本身不暴露此面，AIO 在会话启动时注入对应 flag。
- **Gemini CLI / Qwen Code：审批模式**——默认（逐次确认）/ 自动编辑 / 完全权限 / 计划模式，对应 `--approval-mode`（default | auto_edit | yolo | plan）。
- **goose：权限模式**——完全自主（默认）/ 手动批准 / 智能批准 / 仅聊天，对应 `GOOSE_MODE` 环境变量（auto | approve | smart_approve | chat）。
- **Codex：沙箱**——工具默认 / 只读 / 工作区可写 / 完全访问，对应 `codex exec -s`（read-only | workspace-write | danger-full-access），每回合生效。

偏好（原生适配器的模型/思考强度、spawn 期选项）按工具持久化保存在本地，重启 AIO 后保持。

### 工具设置（认证与 API Key）

工具配置集中在 **设置 → CLI 工具**（每个工具一个二级页：概览、通用配置、凭据、高级配置、指令与技能、MCP）；Harness 页的工作区行保留齿轮快捷入口，跳转到同一页面。

- **认证状态**：AIO 探测该工具自身的配置目录（如 `~/.claude/.credentials.json`、`~/.codex/auth.json`），显示是否已完成官方登录/配置。
- **API Key**（Claude Code / Codex / Gemini CLI / Qwen Code）：可填对应供应商的 API Key——保存在系统钥匙串（不写入工具自己的文件），仅在启动该工具的会话进程时注入为对应环境变量（`ANTHROPIC_API_KEY` / `OPENAI_API_KEY` / `GEMINI_API_KEY` / `DASHSCOPE_API_KEY`），对新会话生效。
- **官方文档**：一键打开该工具的认证/配置指南。

Oh My Pi / OpenCode / goose / DSH 使用各自的登录或配置体系（无 API Key 注入项），设置页提供状态检测与文档入口。

### 工作区指令（CLAUDE.md / AGENTS.md 等）

每个 CLI 工具会读取工作区根目录下的约定指令文件。悬停工作区行的编辑图标即可在 AIO 内直接查看/编辑该文件（不存在时保存即创建）：

| 工具                                           | 指令文件      |
| ---------------------------------------------- | ------------- |
| Claude Code                                    | `CLAUDE.md`   |
| Codex / OpenCode / Oh My Pi / DSH / 自定义工具 | `AGENTS.md`   |
| Gemini CLI                                     | `GEMINI.md`   |
| Qwen Code                                      | `QWEN.md`     |
| goose                                          | `.goosehints` |

### 停止与恢复

- 运行中可点状态栏或输入区的「停止」：先走协议级取消，超时后强制结束进程树。
- 每个 CLI 工具维护自己的会话；AIO 记录其会话 ID。停止后再次发送会自动恢复原会话（工具支持恢复时）；应用重启后同样如此。若工具支持 `session/load` 且 AIO 本地尚无该话题的显示记录（或恢复失败），AIO 会重放工具自己的会话记录作为显示历史——此时以工具的记录为准，AIO 的旧显示行会被替换而不是重复追加。
- 斜杠命令按所选工具自身的命令体系原样透传：工具通过协议上报的命令（ACP `available_commands_update`、Claude Code 原生 `system/init.slash_commands`）会出现在输入框的 `/` 菜单中，选中后填入 `/命令名`，随下一条消息发送给工具执行。工具的交互式/终端专用命令不会上报，无头模式下也可能无响应，此时用「停止」结束即可。
- 子智能体：AIO 声明 ACP 子智能体会话能力（`clientCapabilities.subagents`）。支持该标准的适配器（Claude Code ACP、Codex ACP 等）会把每个子智能体作为独立子会话上报，AIO 渲染为可展开的子智能体卡片；此外 Oh My Pi 的 `task` / `wait` 工具结构化输出、Codex 原生 `collab_tool_call`、Claude Code 原生 Task/Agent 帧、Qwen Code 的 `_meta.parentToolCallId` 标记也都会转为同一套卡片。工具完全不上报子智能体时，只能看到其普通工具调用——AIO 不会伪造工具未提供的数据。

### 导入工具已有的会话

工作区子菜单的「导入已有会话」按工具类型工作：

- **ACP 工具**：调用 `session/list` 列出该工作区下工具自己保存的会话（标题/更新时间/消息数）；选择后创建 AIO 话题并绑定会话 ID，连接时用 `session/load` 重放完整记录。需要工具同时声明 `sessionCapabilities.list` 与 `session/load`（Oh My Pi、OpenCode 已验证；只有列表、不能重放历史的 DSH 不提供导入）。
- **Claude Code / Codex 原生**：读取各自本地会话目录（Claude `~/.claude/projects`、Codex `~/.codex/sessions`）列出当前工作区的会话，导入时把用户/助手文本回放为显示历史，之后由原生 `--resume` / `exec resume` 恢复完整上下文（原生转录只解析文本轮次，工具调用卡片不重建）。

已导入的会话会标记为「已导入」，重复选择返回原话题。

### 各工具能力边界（实测 / 协议能力）

| 工具                    | 会话历史                                                             | 斜杠命令                           | 子智能体                                               |
| ----------------------- | -------------------------------------------------------------------- | ---------------------------------- | ------------------------------------------------------ |
| Oh My Pi                | `session/load` 重放（实测）                                          | 上报 109 条（实测）                | `task` / `wait` 结构化进度（实测）                     |
| Claude Code（原生）     | 本地转录导入 + `--resume`                                            | `system/init.slash_commands`       | Task/Agent 帧 + `parent_tool_use_id`                   |
| Claude Code（ACP 回退） | ACP `session/load`                                                   | ACP `available_commands_update`    | ACP 子智能体 RFD                                       |
| Codex（原生 exec）      | 本地 rollout 导入 + `codex exec resume`                              | 无（exec 无命令面）                | `collab_tool_call`（multi_agent）                      |
| Codex（ACP 回退）       | ACP 能力                                                             | ACP 能力                           | ACP 子智能体 RFD                                       |
| OpenCode                | `session/list` + `session/load`（1.19 实测）                         | 工具上报命令（实测上报）           | 工具上报 RFD / 结构化输出时显示                        |
| Gemini CLI              | `session/load`（0.66 实测）；未声明 `session/list`，不能导入既有会话 | 工具上报命令时显示                 | 工具上报时显示                                         |
| goose / Qwen Code       | 按各自 ACP 上报（未本机实测）                                        | 按各自上报                         | Qwen 额外识别 `_meta.parentToolCallId`（若该版本上报） |
| DSH                     | `session/list` + `session/resume`，未声明 `loadSession`，不能导入    | 当前未上报                         | 当前未上报                                             |
| 自定义 ACP 工具         | 取决于该工具声明的 ACP 能力                                          | 取决于 `available_commands_update` | 取决于 RFD / 结构化工具输出                            |

## 工具设置页（设置 → CLI 工具）

设置页新增「CLI 工具」分区（列表 + 每工具二级页）。工具配置以**工具自己的配置文件为唯一事实源**——AIO 直接读写 CLI 读取的同一份文件（`~/.claude/settings.json`、`~/.codex/config.toml`、`~/.config/opencode/opencode.json(c)`、`~/.omp/agent/config.yml`、`~/.gemini/settings.json`、`~/.qwen/settings.json`、goose 的 `config.yaml`/`permission.yaml`、DSH 的 `settings.yaml`），在 GUI 改的即 CLI 用的。

每个工具页包含：

- **概览**：安装/认证状态、配置文件探测（路径/是否存在/备份标记）、DSH 的 profile 层叠只读展示；
- **常用配置**（全部 8 工具）：高频配置键的结构化表单，按工具的配置格式走对应写入通道——
  - **JSON 工具**（Claude Code / Gemini CLI / Qwen Code / OpenCode）：默认模型、默认权限模式（claude）、审批模式（gemini/qwen）、始终思考、权限规则（allow/ask/deny 芯片编辑）、环境变量键值对等；每次修改直接写入 settings.json（保留其它键；清空/移除即恢复默认）。OpenCode 使用 JSONC 时自动禁用（避免并行 .json 覆盖）；
  - **Codex**（TOML，`toml_edit` 保注释）：默认模型、审批策略、沙箱模式、上下文窗口、通知命令——注释与表结构在结构化编辑下逐字节保留；
  - **goose**（YAML 行级手术）：Provider、默认模型、工具执行模式、温度、max tokens/turns、工具解释——只动目标 `KEY: value` 一行，其余行（含注释）逐字节保留；
  - **Oh My Pi**（**官方通道**）：`omp config list --json` 驱动**全量设置目录**（448 键，含类型与描述）分组折叠 + 过滤检索；写入走 `omp config set`（omp 自带解析校验，枚举合法值错误直接透传）、恢复默认走 `omp config reset`——与 CLI 完全同源，零 schema 重复实现。omp 未安装时该区隐藏（原始编辑器仍可用）；
- **凭据**：认证探测 + API Key（OS 钥匙串，spawn 时注入）+ 官方文档；
- **高级配置**：每个配置文件的带校验原始编辑器——保存前按格式重解析校验（JSON/JSONC/TOML/YAML，解析失败拒绝落盘）、**首次写入前自动备份**（`<file>.aio-bak`，可一键还原）、外部修改的陈旧检测（编辑期间文件被外部改动则拒绝覆盖）。

信任边界：只写用户级文件（不碰企业/managed 层与任何凭据文件）；密钥永不写入配置文件。

每个工具页还提供：

- **MCP 服务器**：管理工具自己配置文件里的 MCP 服务器——claude `~/.claude.json` 的 `mcpServers`（新增槽位）、gemini/qwen `settings.json` 的 `mcpServers`、opencode 的 `mcp`（local/remote）、codex `config.toml` 的 `[mcp_servers.<名>]`、goose 的 `extensions`——列表（stdio 命令或 HTTP URL 一行预览）/添加/编辑（stdio：命令 + 参数（每行一个）+ 环境变量；HTTP：URL）/删除，写入按各工具的原生形状（名称白名单防路径逃逸；codex 走 toml_edit 保注释；goose 全文件重写有备份提示）。omp/dsh 的 MCP 走原始编辑器；
- **指令与技能**：工具自己发现的全局指令文件（claude `~/.claude/CLAUDE.md`、codex `~/.codex/AGENTS.md`、gemini `~/.gemini/GEMINI.md`、qwen `~/.qwen/QWEN.md`、opencode `~/.config/opencode/AGENTS.md`、omp `~/.omp/AGENTS.md`——走高级配置的带备份编辑器）与 **markdown 目录管理**：claude skills（`~/.claude/skills/<名称>/SKILL.md`，目录型）、goose 提示词模板（`prompts/*.md`）、opencode 自定义命令（`commands/*.md`）——列表/新建/编辑/删除，名称限字母数字连字符（防路径逃逸），原子写入 + 首次覆盖前备份。工作区级指令文件仍在 Harness 页工作区行内编辑。

## 数据与隐私

- 显示记录保存在 AIO 本地数据库（`harness_*` 表），仅用于回看与话题管理，不会发送到任何远端。
- CLI 工具自身的会话文件、认证凭据与配置位于各自默认目录（如 `~/.claude`、`~/.codex`、`~/.omp`），由各工具自行管理；AIO 不读取、不存储这些凭据。
- 子进程环境变量按白名单透传（PATH、HOME/USERPROFILE、代理等），AIO 保存的密钥不会注入。

## 排障

- **提示未安装 Node.js**：安装 Node 20+ 后重启 AIO 再试。
- **首次启动很慢**：`npx` 正在下载适配器包（Claude Code / Codex），属预期；后续启动走缓存。
- **连接中卡住**：检查对应 CLI 在终端是否能正常启动与登录（`claude` / `codex login` 等）；也可查看 AIO 日志中的 `[harness:...]` 输出。
- **Windows 提示找不到命令**：确保安装后将命令目录加入 PATH，并重启 AIO（GUI 进程启动时只继承精简环境）。
