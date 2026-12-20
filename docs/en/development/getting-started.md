# Development Environment

## Required Dependencies

- Git;
- Node.js 20.19 or higher with npm;
- Rust stable via rustup (the repository scripts run on the stable toolchain and require `rustfmt` and `clippy`);
- [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform;
- The `aio-models-data` repository at the same level as AIO.

`package.json` uses `file:../aio-models-data`, and requires its `dist/data/models.json` during packaging:

```text
workspace/
├── AIO/
└── aio-models-data/
    └── dist/data/models.json
```

## Getting the Code

```bash
git clone https://github.com/Atom112/aio-models-data.git
git clone https://github.com/Atom112/AIO.git
cd AIO
npm ci
```

## Development and Checks

```bash
# Frontend development server
npm run dev

# Tauri desktop development
npm run tauri dev

# Frontend production build
npm run build

# Full verification before commit
npm run verify
```

`npm run dev` only starts Vite; it cannot verify Tauri invoke, file selection, system credential store, local engines or update functionality. Daily feature development should use `npm run tauri dev`.

Collaboration process (issue rules, branch naming, commit messages, PR checklist) lives in the [contributing guide](../../../CONTRIBUTING.md) at the repository root; coding standards (style, comments, interfaces, gates) live in [AGENTS.md](../../../AGENTS.md). Run `npm run verify` locally before committing — PR CI runs the same baseline.

The default registry is crates.io. On some Windows networks IPv6 + Schannel TLS negotiation with crates.io fails; in that case add the rsproxy sparse mirror to your **user-level** `~/.cargo/config.toml` (not the repository) — dependency versions and checksums stay constrained by `Cargo.lock`:

```toml
[source.crates-io]
replace-with = "rsproxy"

[source.rsproxy]
registry = "sparse+https://rsproxy.cn/index/"
```

## Linux

The release workflow installs on Ubuntu 22.04:

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  libappindicator3-dev \
  librsvg2-dev \
  patchelf \
  rpm
```

For other distributions, use the equivalent package names from the Tauri documentation.

## Release Build

```bash
npm run tauri build
```

The Tauri configuration declares `deb`, `rpm`, `nsis`, `msi`, `app` and `dmg` targets. Actual releases are built by `.github/workflows/release.yml` on Windows, Ubuntu and both macOS architectures serially, also generating update metadata.

Local builds do not automatically acquire release signing keys. Do not use local packages as substitutes for official Releases when signing environment variables are missing.

## Before Committing

Run uniformly:

```bash
npm run verify
```

`verify` sequentially checks i18n dictionaries, documentation links, Prettier, ESLint, TypeScript, frontend production build, Rustfmt, Clippy strict mode and Rust tests. To isolate specific issues, run `npm run format:check`, `npm run lint`, `npm run typecheck`, `npm run check:frontend` or `npm run check:rust`.

When adding a new Rust Tauri command, also confirm module export, `lib.rs` registration and command doc comments. Use Tailwind utility classes for new UI styles; do not include emoji in code text.
