# 微应用

微应用是运行在 AIO 内部的独立产品：自己的界面、自己的数据库，以及一组固定的宿主能力。
它与 AIO 共用基础设施（模型、嵌入、主题），但不共用数据——会话、项目、记忆、MCP 工具、
Git 都不在它的可及范围内。

本页是开发者需要的契约：一个包包含什么、宿主授权什么、以及目录审核会强制哪些样式规则。

## 包结构

```
my-app/
├── aio.app.json      # 清单（必需）
├── index.html        # 入口（必需；默认单文件包）
├── icon.svg          # 磁贴图标（可选，png/svg/webp/jpg）
└── screenshot.svg    # 详情页截图（可选，≤ 4 张）
```

单个包上限 20 MB / 400 个文件，只允许标记、样式、脚本、图片、字体与 JSON。
可执行文件、压缩包与符号链接在安装阶段即被拒绝。

## 清单字段

| 字段                                       | 必需 | 说明                                                                                                    |
| ------------------------------------------ | ---- | ------------------------------------------------------------------------------------------------------- |
| `id`                                       | 是   | 反向域名风格，3–64 位 `a-z0-9.-_`；同时是数据命名空间                                                   |
| `name`                                     | 是   | `{ "zh-CN": …, "en-US": … }`                                                                            |
| `version`                                  | 是   | `1.2.3`，可带预发布后缀                                                                                 |
| `entry`                                    | 是   | 包内相对 `.html` 路径                                                                                   |
| `ui.mode`                                  | 是   | `panel`（宿主保留外框，应用占一列）· `canvas`（填满内容区）· `inline`（消息尺度的浮动卡片，右下角停靠） |
| `capabilities`                             | 否   | 声明的能力；用户在安装时只授予其中一部分                                                                |
| `description`                              | 否   | 商店展示的多语言介绍                                                                                    |
| `author` / `license` / `homepage` / `tags` | 否   | 商店元数据（`homepage` 仅 http/https）                                                                  |
| `icon` / `screenshots`                     | 否   | 包内相对图片路径                                                                                        |
| `network.allow`                            | 否   | 必须为空：`net.fetch` 尚未提供                                                                          |

样式与清单规则由 `scripts/check-app-bundle.mjs` 强制，见下文「门禁」。

## 能力

| 能力                                                        | 桥方法                                                                       | 默认                                 |
| ----------------------------------------------------------- | ---------------------------------------------------------------------------- | ------------------------------------ |
| `ai.chat`                                                   | `ai/chat`                                                                    | 允许；应用只拿到回复，永远拿不到密钥 |
| `storage.kv`                                                | `storage/kv/get \| set \| del \| list`                                         | 允许；数据在自己的 `apps.db` 命名空间内 |
| `storage.file`                                               | `storage/file/read \| write \| list \| delete`                                  | 已实现                               |
| `vector.self`                                                | `vector/upsert \| query \| delete \| list`                                      | 已实现                               |
| `import.file`、`export.file`                                 | `import/file`、`export/file`（仅限对话框确认的路径）                          | 已实现                               |
| `ui.notify`、`ui.openLink`、`ui.theme`                       | `ui/notify`、`ui/openLink`、`ui/theme`                                          | 已实现                               |
| `ai.embed`、`ai.image`                                       | `ai/embed`、`ai/image`                                                          | 已实现                               |
| `net.fetch`                                                  | `net/fetch`                                                                    | v1 拒绝（尚无代理）                  |

不在清单内的能力会导致安装失败。**桥接层按用户实际授予的能力判定**，而不是按 manifest，
因此未勾选的能力在运行期返回 `capability_denied`。

## 桥协议

应用运行在不透明来源的沙箱 iframe（`allow-scripts`，无 `allow-same-origin`），无法读取宿主
DOM、Cookie 或存储。所有交互通过 `postMessage`：

```js
// 应用 → 宿主
window.parent.postMessage({ aio: 'hello', sdkVersion: '1.0.0' }, '*');
// 宿主 → 应用（对 hello 的回复）
{ aio: 'initialize', appId, capabilities, uiMode, locale, theme: { mode, tokens, css } }
// 应用 → 宿主（一次调用）
{ aio: 'rpc', id: 'r1', method: 'storage/kv/set', params: { key: 'note', value: '…' } }
// 宿主 → 应用
{ aio: 'rpc-reply', id: 'r1', ok: true, result: { updatedAt: 1795400894 } }
```

错误码：`capability_denied`、`rate_limited`、`storage_error`、`model_unavailable`、
`invalid_params`、`upstream_error`、`not_implemented`、`app_not_installed`、`app_disabled`。

`ai/chat` 使用桌面端当前选中的模型，应用始终拿不到 provider 密钥。

### 文件与宿主动作

除 `ai/chat` 与 `storage.kv` 之外已实现的方法：

| 方法                  | 能力           | 行为                                                                                    |
| --------------------- | -------------- | --------------------------------------------------------------------------------------- |
| `storage/file/write`  | `storage.file` | 写 `{name, text}` 或 `{name, base64}`；扁平文件名、单文件 100 MB、单应用 500 MB         |
| `storage/file/read`   | `storage.file` | 返回 `{name, size, base64}`                                                             |
| `storage/file/list`   | `storage.file` | 返回 `{items: [{name, size, modifiedAt}]}`                                              |
| `storage/file/delete` | `storage.file` | 返回 `{deleted}`                                                                        |
| `import/file`         | `import.file`  | 宿主打开文件选择框 → 复制进应用存储；返回 `{entry}`                                     |
| `export/file`         | `export.file`  | 宿主保存框 → 把应用内文件写出；返回 `{bytes}`                                           |
| `ui/notify`           | `ui.notify`    | 宿主提示条                                                                              |
| `ui/openLink`         | `ui.openLink`  | 用系统浏览器打开 http(s) 链接                                                           |
| `ai/embed`            | `ai.embed`     | `{texts}`（1-32 条）→ `{model, dim, vectors}`；未安装嵌入模型时 `embedding_unavailable` |
| `vector/upsert`       | `vector.self`  | `{id, text, vector, meta?}` 写入一篇文档向量                                            |
| `vector/query`        | `vector.self`  | `{vector, topK?}` → 仅本应用内余弦检索，`{items: [{id, text, score}]}`                  |
| `vector/delete`       | `vector.self`  | `{id}` → `{deleted}`                                                                    |
| `vector/list`         | `vector.self`  | `{items: [{id, text, dim}]}`（不返回向量本体）                                          |
| `ai/image`            | `ai.image`     | `{prompt}`（≤2000 字符）→ 生成 PNG 并存入应用文件：`{name, size, mime}`                 |
| `ui/theme`            | `ui.theme`     | 返回当前 `{mode, tokens, css}` 快照（正常变化会主动推送）                               |

SDK 已封装：`app.files.write/read/readText/list/del`、`app.importFile()`、`app.exportFile()`、
`app.embed(texts)`、`app.vectors.*`、`app.image(prompt)`、`app.notify()`、`app.openLink()`、`app.refreshTheme()`。宿主侧命令（`import`/`export`）会再次校验已授权能力，
绕过 SDK 也绕不过授权。

## 主题与样式

`initialize` 时宿主下发 `theme.css`——声明 `--aio-*` 变量、字体、选区与滚动条的基础样式表，
以及解析后的 token 值。

| Token                                           | 用途                                   |
| ----------------------------------------------- | -------------------------------------- |
| `--aio-primary-rgb`                             | 强调色，`rgb()`/`rgba()` 通道形式      |
| `--aio-text-rgb`                                | 基础文字色；弱化文字用同一通道降透明度 |
| `--aio-surface-bg` / `--aio-surface-alt-bg`     | 面板背景                               |
| `--aio-border-dim` / `--aio-border-rgb`         | 边框                                   |
| `--aio-danger` / `--aio-success` / `--aio-warn` | 语义色                                 |

规则（由 CI 强制，不只是建议）：

1. 先注入 `theme.css`；不要自行声明 `color-scheme` 或 body 字体。
2. 禁止颜色字面量：使用 `var(--aio-…)`、`rgb(var(--aio-primary-rgb))` 或
   `rgba(var(--aio-text-rgb), 0.04)`；十六进制、数字形式的 `rgb()` 与 `hsl()` 会被拒绝。
3. 字体使用宿主字体栈，自定义 `font-family` 会被拒绝。
4. 圆角遵循 8 / 10 / 12 / 16 px 刻度，间距为 4 的倍数。
5. 保留空、加载、错误三种状态；错误用文字表达，不要弹窗。

`ui.mode: "panel"` 让应用待在宿主提供的列内（最大 900 px）；`canvas` 填满内容区。无论哪种，
窗口外壳、导航与主题始终属于 AIO。

## 安装与分发

| 方式                             | 签名                         | 说明                                            |
| -------------------------------- | ---------------------------- | ----------------------------------------------- |
| 本地目录（`apps_install_local`） | 无                           | 开发者路径；能力按 manifest 授予并在商店展示    |
| 内置目录                         | 随 AIO 分发                  | `examples/apps/` 下的示例，来源标记为 `bundled` |
| 注册表                           | `http(s)` 必需，本地路径可选 | 安装流程：prepare → 授权 → commit               |

注册表索引为 `{ schema, payload, signature }`：`payload` 是
`{ updatedAt, apps[], revoked[] }` 的 base64，`signature` 是发布者密钥对解码后 payload 字节的
ed25519 签名（公钥在商店「在线目录」中配置）。产物按 sha256 锁定；撤销条目按 digest 或
id+version 命中后停用对应安装，并在界面中说明原因。

## 安全模型（一句话）

应用代码从不以宿主权限运行：它是 `aio-app://` 下、带逐应用 CSP（`default-src 'none'`、
`connect-src 'none'`）的不透明来源 iframe，每次能力调用都校验两次——外壳校验消息来源，
Rust 桥校验已授予能力并限流。应用数据存放在独立的 `apps.db`，`app_id` 由宿主注入、应用
无法指定；卸载会同时删除数据行与文件。

### 线上目录

官方目录位于 <https://github.com/Atom112/aio-apps>：

| 字段       | 值                                                                    |
| ---------- | --------------------------------------------------------------------- |
| 注册表地址 | `https://cdn.jsdelivr.net/gh/Atom112/aio-apps@registry/registry.json` |
| 发布者公钥 | `9u2f5E2YBdmETe2+GoutiQq9WkhgZcITAijhWpRhUfI=`                        |

该仓库的 CI 会运行同一套 bundle 门禁、构建 `artifacts/*.zip`、用仓库 secret
`PUBLISHER_KEY` 为 `registry.json` 签名、校验签名，并把二者回写到 `main`。若该主机可达，
`raw.githubusercontent.com` 提供同样内容；默认用 jsDelivr 是因为部分网络会重置 raw 域名。

该仓库的治理：`main` 只接受评审（PR + CODEOWNERS 审核 + `verify` 检查），签名在需要人工批准的
`production` 环境中执行，生成物被强制推送到不受保护的 `registry` 分支。发布打 tag（`v0.1.0` …），
客户端可用 tag 获得不可变快照；撤销是一次签名索引变更，不会静默删除（见其 `SECURITY.md`）。

## 门禁

```bash
node scripts/check-app-bundle.mjs examples/apps   # 或任意包目录
```

校验清单、允许的扩展名、体积/文件数上限、入口/图标/截图是否存在、id 是否重复，以及上述样式
规则。它以 `npm run check:apps` 的形式包含在 `npm run check:frontend` 中，未来目录 CI 会对提交
运行同一个脚本。

## SDK 与多文件包

应用包可以加载自己的文件（`<script src="aio-app-sdk.js">`、`<link rel="stylesheet"
href="aio-app-ui.css">`）：逐应用 CSP 放行内联标记 **加上包自身来源**，别的都不放行
（`connect-src 'none'`，无任何远端主机）。

本仓库提供两个无框架、需要"随包内置"的包（每个应用只带一个版本）：

| 包             | 文件                              | 提供什么                                                                                                         |
| -------------- | --------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `@aio/app-sdk` | `packages/app-sdk/aio-app-sdk.js` | `AIO.connect()` 握手、`app.chat()`、`app.kv.*`、`app.onTheme()`、启动即应用主题、底层 `app.call()`               |
| `@aio/app-ui`  | `packages/app-ui/aio-app-ui.css`  | 中性原语（`.aio-btn`、`.aio-input`、`.aio-card`、`.aio-title`、`.aio-badge`、`.aio-muted`），只用 `--aio-*` 令牌 |

```html
<link rel="stylesheet" href="aio-app-ui.css" />
<script src="aio-app-sdk.js"></script>
<script>
  (async () => {
    const app = await AIO.connect();
    status.textContent = `${app.appId} · ${app.uiMode} · ${app.theme.mode}`;
    await app.kv.set('note', 'hello');
    const reply = await app.chat([{ role: 'user', content: 'ping' }]);
  })();
</script>
```

两个内置示例就是这样写的，直接复制其中一个是最快的起点。

## 发布

目录仓库（`aio-apps`）保存应用包、审核清单与 CI；AIO 只消费其中的 `registry.json`。

```bash
# 一次性（离线）：生成发布者密钥对（私钥只放 CI）
node scripts/apps-registry-tool.mjs keygen --out-dir publisher

# 每次发布：校验全部应用包、打包产物、生成并签名索引
node scripts/apps-registry-tool.mjs build --apps apps --artifacts artifacts \
  --key publisher/publisher.key --out registry.json

# 校验客户端将来验证的内容
node scripts/apps-registry-tool.mjs verify --in registry.json --pubkey "$(cat publisher/publisher.pub)"

# 撤销但不删除历史：写入受评审的清单（build 会用它填充 revoked[]）
node scripts/apps-registry-tool.mjs revoke --revocations revocations.json \
  --id io.example.app --digest <sha256> --reason "凭据外泄"
# 提交 revocations.json，合并后 CI 重新签名索引
```

目录结构：`apps/<publisher>/<app>/` + `REVIEW.md` + `pull_request_template.md` +
`.github/workflows/catalog.yml`（锁定 AIO 版本标签，运行时会拉取门禁脚本与本工具）。

提交流程：PR → 门禁（结构 + 样式）→ 人工清单 → 合并到 `main` → CI 构建并签名
`registry.json`，发布 `artifacts/`。用户在 **商店 → 在线目录** 填入地址与公钥；被篡改的
payload 会在下载任何产物之前就因签名校验失败而被拒绝。
