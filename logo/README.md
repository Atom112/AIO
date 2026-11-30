# AIO Logo

The selected logo: `aio-logo.svg` — three layered glass strokes forming a letter A.

- **Back layer (violet `#5b46e8`)**: providers
- **Middle layer (blue `#7c9ab3` → `#2b7fd4`)**: engines
- **Front layer (bright cyan `#06b6d4` → `#22d3ee`, neon glow)**: agents

Transparent background, works on light and dark surfaces.

## Regenerating Tauri icons

The SVG is the single source of truth. After changing it, regenerate all
platform icons (taskbar/dock/tray PNGs, `.ico`, `.icns`, Android/iOS launchers):

```bash
npm run tauri icon logo/aio-logo.svg
```

`tauri icon` requires a rasterized source on some toolchains; it accepts the
SVG directly here and writes to `src-tauri/icons/`. The generated files are
committed (the app build does not regenerate them).

## Related files

- `src-tauri/icons/` — generated platform icons (from `tauri icon`)
- `public/icons/app-logo/logo.svg` — in-app logo (NavBar, WelcomeScreen)
