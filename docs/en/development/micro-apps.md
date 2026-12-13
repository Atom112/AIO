# Micro-apps

A micro-app is an independent product that runs inside AIO: its own UI, its own database,
and a fixed set of host capabilities. It shares AIO's infrastructure (models, embeddings,
theme) but never its data — no conversations, projects, memory, MCP tools or Git.

This page is the contract a developer needs: what a bundle contains, what the host grants,
and the style rules the catalog enforces.

## Bundle layout

```
my-app/
├── aio.app.json      # manifest (required)
├── index.html        # entry (required; single-file bundles are the default)
├── icon.svg          # optional tile icon (png/svg/webp/jpg)
└── screenshot.svg    # optional detail-page screenshots (≤ 4)
```

A bundle is capped at 20 MB / 400 files and may only contain markup, styles, scripts,
images, fonts and JSON. Executables, archives and symlinks are rejected at install.

## Manifest

| Field                                      | Required | Notes                                                                                                                                                 |
| ------------------------------------------ | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `id`                                       | yes      | Reverse-DNS style, 3–64 chars of `a-z0-9.-_`; becomes the storage namespace                                                                           |
| `name`                                     | yes      | `{ "zh-CN": …, "en-US": … }`                                                                                                                          |
| `version`                                  | yes      | `1.2.3`, optional pre-release suffix                                                                                                                  |
| `entry`                                    | yes      | Bundle-relative `.html`                                                                                                                               |
| `ui.mode`                                  | yes      | `panel` (host keeps the frame, app gets a column) · `canvas` (fills the content area) · `inline` (message-scale floating card, anchored bottom-right) |
| `capabilities`                             | no       | Declared capabilities; the user grants a subset at install                                                                                            |
| `description`                              | no       | Localized text shown in the store                                                                                                                     |
| `author` / `license` / `homepage` / `tags` | no       | Store metadata (`homepage` must be http/https)                                                                                                        |
| `icon` / `screenshots`                     | no       | Bundle-relative image paths                                                                                                                           |
| `network.allow`                            | no       | Must stay empty: `net.fetch` is not available yet                                                                                                     |

`GET /v1`-style review rules live in `scripts/check-app-bundle.mjs` (see "Gates").

## Capabilities

| Capability                                                  | Bridge methods                                                                                          | Default                                          |
| ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- | ------------------------------------------------ |
| `ai.chat`                                                   | `ai/chat`                                                                                               | Allowed; the app only sees the reply, never keys |
| `storage.kv`                                                | `storage/kv/get \| set \| del \| list`                                                                    | Allowed; data lives in the app's own `apps.db` namespace |
| `storage.file`                                               | `storage/file/read \| write \| list \| delete`                                                             | Implemented                                       |
| `vector.self`                                                | `vector/upsert \| query \| delete \| list`                                                                 | Implemented                                       |
| `import.file`, `export.file`                                 | `import/file`, `export/file` (dialog-approved paths only)                                                | Implemented                                       |
| `ui.notify`, `ui.openLink`, `ui.theme`                       | `ui/notify`, `ui/openLink`, `ui/theme`                                                                     | Implemented                                       |
| `ai.embed`, `ai.image`                                       | `ai/embed`, `ai/image`                                                                                      | Implemented                                       |
| `net.fetch`                                                  | `net/fetch`                                                                                               | Refused in v1 (no proxy yet)                      |

Capabilities outside this list fail install. The **bridge authorizes against what the user
granted**, not against the manifest, so an unchecked capability is denied at runtime with
`capability_denied`.

## Bridge protocol

The app runs in a sandboxed iframe (`allow-scripts`, no `allow-same-origin`), so it cannot
touch the host DOM, cookies or storage. Everything goes through `postMessage`:

```js
// app → host
window.parent.postMessage({ aio: 'hello', sdkVersion: '1.0.0' }, '*');
// host → app (reply to the hello)
{ aio: 'initialize', appId, capabilities, uiMode, locale, theme: { mode, tokens, css } }
// app → host (one call)
{ aio: 'rpc', id: 'r1', method: 'storage/kv/set', params: { key: 'note', value: '…' } }
// host → app
{ aio: 'rpc-reply', id: 'r1', ok: true, result: { updatedAt: 1795400894 } }
```

Error codes: `capability_denied`, `rate_limited`, `storage_error`, `model_unavailable`,
`invalid_params`, `upstream_error`, `not_implemented`, `app_not_installed`, `app_disabled`.

The desktop's shared model is used for `ai/chat`; an app never receives a provider key.

### Files and host actions

Implemented methods beyond `ai/chat` and `storage/kv`:

| Method                | Capability     | Behaviour                                                                           |
| --------------------- | -------------- | ----------------------------------------------------------------------------------- |
| `storage/file/write`  | `storage.file` | Writes `{name, text}` or `{name, base64}`; flat names, 100 MB/file, 500 MB/app      |
| `storage/file/read`   | `storage.file` | Returns `{name, size, base64}`                                                      |
| `storage/file/list`   | `storage.file` | Returns `{items: [{name, size, modifiedAt}]}`                                       |
| `storage/file/delete` | `storage.file` | Returns `{deleted}`                                                                 |
| `import/file`         | `import.file`  | Host open dialog → file copied into app storage; returns `{entry}`                  |
| `export/file`         | `export.file`  | Host save dialog → one stored file written out; returns `{bytes}`                   |
| `ui/notify`           | `ui.notify`    | Host toast                                                                          |
| `ui/openLink`         | `ui.openLink`  | Opens an http(s) link in the system browser                                         |
| `ai/embed`            | `ai.embed`     | `{texts}` (1-32) → `{model, dim, vectors}`; `embedding_unavailable` without a model |
| `vector/upsert`       | `vector.self`  | `{id, text, vector, meta?}` stores one document vector                              |
| `vector/query`        | `vector.self`  | `{vector, topK?}` → cosine-ranked `{items: [{id, text, score}]}` for this app       |
| `vector/delete`       | `vector.self`  | `{id}` → `{deleted}`                                                                |
| `vector/list`         | `vector.self`  | `{items: [{id, text, dim}]}` (embeddings are not returned)                          |
| `ai/image`            | `ai.image`     | `{prompt}` (≤2000 chars) → PNG stored as an app file: `{name, size, mime}`          |
| `ui/theme`            | `ui.theme`     | Returns the current `{mode, tokens, css}` snapshot (live updates arrive unprompted) |

The SDK wraps all of them: `app.files.write/read/readText/list/del`, `app.importFile()`,
`app.exportFile()`, `app.notify()`, `app.openLink()`. Host-initiated commands (`import`/`export`)
re-check the installed app's grants, so skipping the SDK does not skip consent.

## Theme and style

On `initialize` the host sends `theme.css` — a base stylesheet that declares the
`--aio-*` tokens, typography, selection and scrollbars — plus the resolved token values.

| Token                                           | Purpose                                                          |
| ----------------------------------------------- | ---------------------------------------------------------------- |
| `--aio-primary-rgb`                             | Accent colour, `rgb()`/`rgba()` channel form                     |
| `--aio-text-rgb`                                | Base text colour; muted text is the same channels at lower alpha |
| `--aio-surface-bg` / `--aio-surface-alt-bg`     | Panel backgrounds                                                |
| `--aio-border-dim` / `--aio-border-rgb`         | Borders                                                          |
| `--aio-danger` / `--aio-success` / `--aio-warn` | Semantic colours                                                 |

Rules (enforced in CI, not just recommended):

1. Inject `theme.css` first; do not redeclare `color-scheme` or a body font.
2. No colour literals: use `var(--aio-…)`, `rgb(var(--aio-primary-rgb))` or
   `rgba(var(--aio-text-rgb), 0.04)`. Hex, `rgb()` with numbers and `hsl()` fail the gate.
3. Fonts come from the host stack; custom `font-family` values fail the gate.
4. Radii follow the scale 8 / 10 / 12 / 16 px; spacing is a multiple of 4 px.
5. Keep the three states (empty, loading, error) visible; errors are text, never a modal.

`ui.mode: "panel"` keeps the app inside a host-provided column (max 900 px); `canvas` fills
the content area. Either way the window chrome, navigation and theme belong to AIO.

## Installing and distributing

| Path                                | Signed                                      | Notes                                                                             |
| ----------------------------------- | ------------------------------------------- | --------------------------------------------------------------------------------- |
| Local folder (`apps_install_local`) | no                                          | Developer path; capabilities are granted from the manifest and shown in the store |
| Bundled catalog                     | ships with AIO                              | Examples under `examples/apps/`, installed as `bundled`                           |
| Registry                            | yes for `http(s)`, optional for local paths | Install is prepare → consent → commit                                             |

A registry index is `{ schema, payload, signature }`: `payload` is base64 of
`{ updatedAt, apps[], revoked[] }` and `signature` is an ed25519 signature over the decoded
payload bytes with the publisher key configured in the store. Artifacts are sha256-pinned;
revocations disable matching installs (by digest or id+version) and are reported in the UI.

## Security model in one paragraph

App code never runs with host privileges: it is an iframe with an opaque origin, served from
`aio-app://` with a per-app CSP (`default-src 'none'`, `connect-src 'none'`), and every
capability call is checked twice — the shell verifies the message source, the Rust bridge
checks the granted set and rate limits. App data lives in a separate `apps.db` with an
`app_id` the app cannot choose, and uninstall deletes both rows and files.

### Live catalog

The official catalog lives at <https://github.com/Atom112/aio-apps>:

| Field                | Value                                                                 |
| -------------------- | --------------------------------------------------------------------- |
| Registry URL         | `https://cdn.jsdelivr.net/gh/Atom112/aio-apps@registry/registry.json` |
| Publisher public key | `9u2f5E2YBdmETe2+GoutiQq9WkhgZcITAijhWpRhUfI=`                        |

CI in that repository runs the same bundle gate, builds `artifacts/*.zip`, signs
`registry.json` with its `PUBLISHER_KEY` secret, verifies the signature and commits both back
to `main`. `raw.githubusercontent.com` serves the same files when that host is reachable; the
jsDelivr URL is the default because some networks reset it.

Governance of that repository: `main` is review-only (PR + CODEOWNERS review + the `verify`
check), signing runs in a `production` environment that requires manual approval, and generated
output is force-pushed to the unprotected `registry` branch. Releases are tagged
(`v0.1.0` …); point clients at a tag for an immutable snapshot. Revocation is a signed index
change, never a silent deletion (see its `SECURITY.md`).

## Gates

```bash
node scripts/check-app-bundle.mjs examples/apps   # or any bundle directory
```

Checks the manifest, allowed extensions, size/file caps, entry/icon/screenshot existence,
duplicate ids, and the style rules above. It runs as `npm run check:apps` inside
`npm run check:frontend`, and the catalog CI will run the same script over submissions.

## SDK and multi-file bundles

Bundles may load their own files (`<script src="aio-app-sdk.js">`, `<link rel="stylesheet"
href="aio-app-ui.css">`): the per-app CSP allows inline markup **plus the bundle's own
origin** and nothing else (`connect-src 'none'`, no remote hosts).

Two framework-free packages ship in this repository and are meant to be vendored into a
bundle (one SDK version per app):

| Package        | File                              | What it gives you                                                                                                                   |
| -------------- | --------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| `@aio/app-sdk` | `packages/app-sdk/aio-app-sdk.js` | `AIO.connect()` handshake, `app.chat()`, `app.kv.*`, `app.onTheme()`, themed startup, raw `app.call()`                              |
| `@aio/app-ui`  | `packages/app-ui/aio-app-ui.css`  | Neutral primitives (`.aio-btn`, `.aio-input`, `.aio-card`, `.aio-title`, `.aio-badge`, `.aio-muted`) built only on `--aio-*` tokens |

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

Both bundled examples use exactly this path, so copying one is the shortest way to start.

## Publishing

The catalog repository (`aio-apps`) holds bundles, the review checklist and CI; AIO only
consumes its `registry.json`.

```bash
# one-time, offline: publisher key pair (the private key stays in CI)
node scripts/apps-registry-tool.mjs keygen --out-dir publisher

# per release: validate every bundle, pack artifacts, write + sign the index
node scripts/apps-registry-tool.mjs build --apps apps --artifacts artifacts \
  --key publisher/publisher.key --out registry.json

# check what a client will verify
node scripts/apps-registry-tool.mjs verify --in registry.json --pubkey "$(cat publisher/publisher.pub)"

# revoke without deleting history: append to the reviewed list (build seeds revoked[] from it)
node scripts/apps-registry-tool.mjs revoke --revocations revocations.json \
  --id io.example.app --digest <sha256> --reason "credential exfiltration"
# commit revocations.json; CI re-signs the index on merge
```

Layout: `apps/<publisher>/<app>/` + `REVIEW.md` + `pull_request_template.md` +
`.github/workflows/catalog.yml` (pinned to an AIO tag; it fetches the gate and this tool).

A submission goes: PR → gate (structure + style) → human checklist → merge to `main` →
CI builds/signs `registry.json` and publishes `artifacts/`. Users paste the registry URL and
public key into **Store → Online catalog**; a tampered payload fails signature verification
before any artifact is downloaded.
