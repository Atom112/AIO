// Architecture and style governance gates: keep anti-patterns cleaned up in past
// reviews from creeping back; each failing gate lists the exact offending locations.
// Gate list:
//   1. Raw Chinese JSX leaks (user-facing copy must go through i18n)
//   1b. Raw English JSX text leaks (same rule, English heuristic — 阶段5)
//   2. Hardcoded color ban (new colors must use CSS variables; allowlist covers built-in defaults and the standalone export template)
//   2b. Literal rgba/rgb ratchet (same rule as 2 for the rgb() form; legacy stock capped, may only go down — 阶段5)
//   3. `any` ratchet (only the existing baseline is allowed; new `any` raises the count and fails)
//   4. Frontend/backend layering (features/ AND core/utils must not call raw invoke; services/plugins/core/utils must not depend on commands)
//   5. File-size caps (component/module line counts)
//   6. Backend command registration consistency (every #[tauri::command] must be registered in lib.rs)
//   7. Native <select> ban (all dropdowns must use shared/components/Dropdown.tsx)
//   8. Native <input type="checkbox"> ban (all checkboxes must use shared/components/Checkbox.tsx)
//   9. Character-glyph ban in JSX text (× ✕ ✓ ✗ → ← ▲ ▼ as an element's sole content — use Icon)
//  10. Windows child processes must hide their console (the release build is a GUI
//      subsystem binary: an unflagged spawn flashes a terminal window)
import { readFile, readdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const root = fileURLToPath(new URL('..', import.meta.url));
const errors = [];
const push = (gate, file, msg) => errors.push(`[${gate}] ${file}: ${msg}`);

async function* walk(dir, ext) {
  let entries;
  try {
    entries = await readdir(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const e of entries) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) {
      if (['node_modules', 'dist', 'target', '.git', '.claude', '.aio'].includes(e.name)) continue;
      yield* walk(p, ext);
    } else if (ext.some((x) => e.name.endsWith(x))) {
      yield p;
    }
  }
}

const rel = (p) => path.relative(root, p).replaceAll('\\', '/');
const read = async (p) => readFile(p, 'utf8');

// ---------- Gate 1: raw Chinese JSX ----------
const JSX_CHINESE = /^[^<>{}/*"'`=()]*[\u4e00-\u9fff]/;
for await (const p of walk(path.join(root, 'src'), ['.tsx'])) {
  const lines = (await read(p)).split('\n');
  for (let i = 0; i < lines.length; i++) {
    const t = lines[i].trim();
    if (t && JSX_CHINESE.test(t) && !t.startsWith('{') && !t.includes('t(')) {
      // Plain-text JSX node (not inside a {} expression) containing Chinese -> leak
      if (/^[\u4e00-\u9fff]/.test(t) || /^[^<>{}]*[\u4e00-\u9fff][^<>{}]*$/.test(t)) {
        if (!t.includes('t(') && !t.includes('{') && !t.includes('//')) {
          push('i18n-jsx', rel(p), `L${i + 1} 裸中文 JSX: ${t.slice(0, 40)}`);
        }
      }
    }
  }
}

// ---------- Gate 2: hardcoded colors ----------
// Allowed: index.css (token definitions), the export template (standalone HTML where var() is unresolvable), ui-prefs themeColor default
const COLOR_ALLOWLIST = new Set([
  'src/index.css',
  'src/core/utils/exportConversation.ts',
  'src/core/store/ui-prefs.ts',
]);
const HEX_RE = /#[0-9a-fA-F]{3}(?:[0-9a-fA-F]{3,5})?\b/;
for await (const p of walk(path.join(root, 'src'), ['.tsx', '.ts'])) {
  const r = rel(p);
  if (COLOR_ALLOWLIST.has(r)) continue;
  const lines = (await read(p)).split('\n');
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    // Inline exemption: gate-allow: color <reason> on the same line or one/two lines above
    // (a JSX element's class line sits one line after the opening tag, so the exemption must cover the previous 2 lines)
    if (line.includes('gate-allow: color')) continue;
    if (i > 0 && lines[i - 1].includes('gate-allow: color')) continue;
    if (i > 1 && lines[i - 2].includes('gate-allow: color')) continue;
    if (HEX_RE.test(line)) {
      push('color', r, `L${i + 1} 硬编码颜色（应走 CSS 变量）: ${line.trim().slice(0, 60)}`);
    }
  }
}

// ---------- Gate 2b: literal rgba/rgb ratchet (阶段5) ----------
// Numeric rgba()/rgb() literals are the same class of violation as #hex (theme
// colors must come from CSS variables), but the codebase carries a large legacy
// stock — a ratchet (like the `any` gate) instead of an instant red. var()-driven
// forms — rgba(var(--primary-rgb),0.5) — are compliant and excluded by the regex.
// 2026-10 阶段4第5项批次后存量 173，棘轮随实际存量收紧 179 → 173。
const RGBA_BASELINE = 173;
{
  let rgbaCount = 0;
  const rgbaFiles = [];
  for await (const p of walk(path.join(root, 'src'), ['.tsx', '.ts'])) {
    const r = rel(p);
    if (COLOR_ALLOWLIST.has(r)) continue;
    const c = await read(p);
    const n = (c.match(/rgba?\(\s*\d/g) || []).length;
    if (n > 0) {
      rgbaCount += n;
      if (n >= 10) rgbaFiles.push(`${r}(${n})`);
    }
  }
  if (rgbaCount > RGBA_BASELINE) {
    push(
      'color-rgba-ratchet',
      '(global)',
      `字面 rgba/rgb 计数 ${rgbaCount} 超过基准 ${RGBA_BASELINE}（新颜色必须走 CSS 变量）；最大来源: ${rgbaFiles.slice(0, 5).join(', ')}`,
    );
  }
}

// ---------- Gate 1b: raw English JSX text (阶段5 heuristic) ----------
// Same class as the Chinese gate above: user-facing copy must go through t().
// The pattern is deliberately narrow — a JSX text NODE (>English prose<), at least
// two words — so imports/comments/tailwind classes cannot false-positive.
{
  const EN_NODE_RE = />\s*[A-Z][A-Za-z0-9 ,.!?%:()'"-]{8,}?\s*</g;
  for await (const p of walk(path.join(root, 'src'), ['.tsx'])) {
    const c = await read(p);
    EN_NODE_RE.lastIndex = 0;
    let m;
    while ((m = EN_NODE_RE.exec(c)) !== null) {
      const line = c.slice(0, m.index).split('\n').length;
      const text = m[0].slice(1, -1).trim();
      push('i18n-en-jsx', rel(p), `L${line} 裸英文 JSX 文案（应走 t()）: ${text.slice(0, 50)}`);
    }
  }
}

// ---------- Gate 3: `any` ratchet (baseline cap, may only go down) ----------
// Baseline: the `any` count recorded when this gate first went green after the split.
// New code must not add `any`; lower the baseline as the backlog is cleaned up.
// 2026-10 阶段5（FE-21）：流事件载荷类型化（streamPayloads.ts）+ chatEventListeners
// 全量收编后 163 → 100；主发送路径迁移 + CHAT-10 清理抽出（阶段4 第2项切片6，
// PR #73）净降 → 97；MessageBubble 拆分 5 处 as-any 删除 → 93；sendMessagePrep 抽出 → 90；slashHandlers 抽出（prompt 型复用 buildOutgoingMessages，两 handler 的 any 注解经 setDatas 泛型推断消除）→ 78；branchFromMessage 的 (a: any) 注解经泛型推断消除 → 77。
const ANY_BASELINE = 77;
let anyCount = 0;
const anyFiles = [];
for await (const p of walk(path.join(root, 'src'), ['.tsx', '.ts'])) {
  const c = await read(p);
  const n = (c.match(/\b(?:as\s+any|:\s*any\b|<any>|any\[\]|Record<string,\s*any>)/g) || []).length;
  if (n > 0) {
    anyCount += n;
    if (n >= 5) anyFiles.push(`${rel(p)}(${n})`);
  }
}
if (anyCount > ANY_BASELINE) {
  push(
    'any-ratchet',
    '(global)',
    `any 计数 ${anyCount} 超过基准 ${ANY_BASELINE}；最大来源: ${anyFiles.slice(0, 5).join(', ')}`,
  );
}

// ---------- Gate 4: layering ----------
// Frontend: features/ components must not call @tauri-apps/api/core invoke directly (must go through core/api)
for await (const p of walk(path.join(root, 'src/features'), ['.tsx', '.ts'])) {
  const c = await read(p);
  if (/\binvoke[<(]/.test(c)) {
    push('layering-fe', rel(p), '组件层裸 invoke—— 必须经 core/api/ 域封装');
  }
}
// FE-25: the utils layer is also barred from direct invoke — Tauri wrappers belong
// to core/api; utils keeps pure logic only (cache/lookup/formatting). core/api itself
// and core/store (stateful domains managing their own IPC lifecycle) are exempt.
for await (const p of walk(path.join(root, 'src/core/utils'), ['.tsx', '.ts'])) {
  const c = await read(p);
  if (/\binvoke[<(]/.test(c)) {
    push('layering-utils', rel(p), 'utils 层裸 invoke —— Tauri 封装必须下沉到 core/api/');
  }
}
// Backend: lower layers must not depend back on the commands layer
for await (const p of walk(path.join(root, 'src-tauri/src'), ['.rs'])) {
  const r = rel(p);
  if (/[\\/](?:services|plugins|core|utils)[\\/]/.test(r) && !/[\\/]commands[\\/]/.test(r)) {
    const c = await read(p);
    if (/crate::commands::/.test(c)) {
      push('layering-be', r, '低层（services/plugins/core/utils）反向依赖 commands 层');
    }
  }
}

// ---------- Gate 5: file-size caps ----------
// Size caps are growth gates (they pin the current state and ratchet down as components get split):
//   .tsx current max ChatInterface 1293 -> cap 2060 (legacy headroom; split target <900)
//   .ts  current max core/store/cloud.ts 892 -> cap 900
//   .rs  current max core/permission.rs 2592 -> cap 2770 (target <1100; the
//   dangerous-command block moved out of shell_tools into utils/shell_danger in
//   2026-12 plan 011, dropping it to ~2180)
const SIZE_LIMITS = [
  { dir: 'src/features', ext: ['.tsx'], max: 2060 },
  { dir: 'src/core', ext: ['.ts'], max: 900 },
  { dir: 'src/shared', ext: ['.tsx'], max: 900 },
  { dir: 'src-tauri/src', ext: ['.rs'], max: 2770 },
];
for (const { dir, ext, max } of SIZE_LIMITS) {
  for await (const p of walk(path.join(root, dir), ext)) {
    const n = (await read(p)).split('\n').length;
    if (n > max) push('file-size', rel(p), `${n} 行 > 上限 ${max}`);
  }
}

// ---------- Gate 6: backend command registration ----------
{
  const lib = await read(path.join(root, 'src-tauri/src/lib.rs'));
  // Collect full registered command paths (2-3 segments after commands::, e.g. config::save_assistant or llm::btw::ask_btw_question)
  const registered = new Set([...lib.matchAll(/commands::(\w+(?:::\w+)+)/g)].map((m) => m[1]));
  const missing = [];
  for await (const p of walk(path.join(root, 'src-tauri/src/commands'), ['.rs'])) {
    const c = await read(p);
    // Derive the module path from the file's relative path (commands/llm/btw.rs -> llm::btw)
    const relPath = path
      .relative(path.join(root, 'src-tauri/src/commands'), p)
      .replace(/\.rs$/, '')
      .replace(/[\\/]/g, '::')
      .replace(/::mod$/, '');
    for (const m of c.matchAll(/#\[tauri::command\][\s\S]*?pub (?:async )?fn (\w+)/g)) {
      const cmd = `${relPath}::${m[1]}`;
      if (!registered.has(cmd) && !missing.includes(cmd)) missing.push(cmd);
    }
  }
  if (missing.length)
    push('cmd-dispatch', 'src-tauri/src/lib.rs', '未注册的命令: ' + missing.join(', '));
}

// ---------- Gate 7: native <select> ban ----------
// Dropdowns are unified on shared/components/Dropdown.tsx (settings rows use
// variant="ghost", matching the language selector). Native <select> elements style
// inconsistently across platforms/themes and bypass that component's keyboard and
// acrylic behavior — zero tolerance, no baseline.
for await (const p of walk(path.join(root, 'src'), ['.tsx'])) {
  const c = await read(p);
  if (/<select[\s>]/.test(c)) {
    push(
      'dropdown-native-select',
      rel(p),
      '原生 <select> —— 统一使用 shared/components/Dropdown.tsx',
    );
  }
}

// ---------- Gate 8: native checkbox ban ----------
// Checkboxes are unified on shared/components/Checkbox.tsx (the ShareModal style is
// the codified standard). Zero tolerance, no baseline.
for await (const p of walk(path.join(root, 'src'), ['.tsx'])) {
  const c = await read(p);
  if (/<input[^>]*type=["']checkbox["']/.test(c)) {
    push(
      'checkbox-native',
      rel(p),
      '原生 <input type="checkbox"> —— 统一使用 shared/components/Checkbox.tsx',
    );
  }
}

// ---------- Gate 9: character-glyph ban in JSX text ----------
// A symbol character as an element's SOLE text content is an icon substitute — those
// must be <Icon> SVGs (e.g. ×/✕ as a close cross, → as an arrow). String contexts
// (confirm/alert/template literals) are exempt and not matched by this pattern.
const GLYPH_RE = />\s*[×✕✓✗→←▲▼]\s*</g;
for await (const p of walk(path.join(root, 'src'), ['.tsx'])) {
  const c = await read(p);
  GLYPH_RE.lastIndex = 0;
  let m;
  while ((m = GLYPH_RE.exec(c)) !== null) {
    const line = c.slice(0, m.index).split('\n').length;
    push('icon-glyph', rel(p), `L${line} 字符代替图标: ${m[0].trim()} —— 使用 <Icon> SVG`);
  }
}

// ---------- Gate 10: Windows console window (terminal flash) ----------
// AIO ships as a GUI-subsystem binary (`windows_subsystem = "windows"`, main.rs), so
// the process owns NO console. Every console-subsystem child (cmd / powershell / git /
// npx / node / nvidia-smi / reg / taskkill …) spawned without CREATE_NO_WINDOW makes
// Windows allocate a fresh console — the user sees a terminal window flash open on
// every agent command, MCP server start, git query and skills import. Debug builds hide
// the bug (they are console programs, children inherit that console), so it only
// reproduces from an installed release build.
// Two rules: (a) the raw flag literal lives in exactly one place per path — the shared
// helper in utils::exec_resolve and the hand-rolled CreateProcessW in win_appcontainer;
// (b) every production `Command::new` either chains `.hidden_console()` (or the SEC-8
// suspended variant — it composes the same CREATE_NO_WINDOW flag) or is covered by
// one within the same statement block. Tests are exempt (they spawn local fixtures).
{
  const CONSOLE_FLAG_ALLOWLIST = new Set([
    'src-tauri/src/utils/exec_resolve.rs',
    'src-tauri/src/utils/sandbox/win_appcontainer.rs',
    // Hand-rolled CreateProcessW (restricted-token sandbox): sets
    // CREATE_NO_WINDOW + STARTF_USESHOWWINDOW/SW_HIDE on the STARTUPINFO itself
    // (spawn block ~L560-582); there is no Command::new here.
    'src-tauri/src/utils/sandbox/win_restricted_token.rs',
  ]);
  // A spawn's flag is usually applied on the tail of the same builder chain, which can
  // sit a few dozen lines below the `Command::new` (shell_tools builds the argv in
  // branches first), so the window is generous.
  const SPAWN_WINDOW = 60;
  for await (const p of walk(path.join(root, 'src-tauri', 'src'), ['.rs'])) {
    const r = rel(p);
    const lines = (await read(p)).split('\n');
    if (!CONSOLE_FLAG_ALLOWLIST.has(r)) {
      lines.forEach((line, i) => {
        if (/0x0800_?0000/.test(line) && !line.trim().startsWith('//')) {
          push(
            'console-window',
            r,
            `L${i + 1} 裸 CREATE_NO_WINDOW 字面量 —— 使用 utils::exec_resolve::HiddenConsole`,
          );
        }
      });
    }
    const testAt = lines.findIndex((l) => l.trim() === '#[cfg(test)]');
    lines.forEach((line, i) => {
      if (!/(?<!\/\/.*)(?:std::process::|tokio::process::)?(?:Std)?Command::new\(/.test(line))
        return;
      if (/^\s*(\/\/|\/\*|\*)/.test(line)) return;
      if (testAt >= 0 && i > testAt) return; // test fixture spawns: no user-visible console
      const window = lines.slice(i, Math.min(lines.length, i + SPAWN_WINDOW)).join('\n');
      // SEC-8: hidden_console_suspended (spawn frozen for Job-Object assignment)
      // composes CREATE_NO_WINDOW | CREATE_SUSPENDED — equally console-free.
      if (!/hidden_console(?:_suspended)?\(/.test(window)) {
        push(
          'console-window',
          r,
          `L${i + 1} 子进程未隐藏控制台（安装版会闪终端窗口）—— 链式加 .hidden_console()`,
        );
      }
    });
  }
}

// ---------- Output ----------
if (errors.length) {
  console.error('架构门禁失败（' + errors.length + ' 项）:');
  for (const e of errors) console.error('  ' + e);
  process.exit(1);
}
{
  // Recount for the summary line (rgba count lives in a scoped block above)
  let rgbaTotal = 0;
  for await (const p of walk(path.join(root, 'src'), ['.tsx', '.ts'])) {
    if (COLOR_ALLOWLIST.has(rel(p))) continue;
    rgbaTotal += ((await read(p)).match(/rgba?\(\s*\d/g) || []).length;
  }
  console.log(
    'gates passed: i18n-jsx=0, i18n-en-jsx=0, color=0, rgba=' +
      rgbaTotal +
      ' (≤' +
      RGBA_BASELINE +
      '), any=' +
      anyCount +
      ' (≤' +
      ANY_BASELINE +
      '), layering=0, file-size=0, cmd-dispatch=0, console-window=0',
  );
}
