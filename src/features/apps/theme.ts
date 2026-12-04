// Design-token contract between AIO and micro-apps.
//
// A micro-app cannot read the host DOM (sandboxed, opaque origin), so the theme is handed
// over on the bridge: a map of stable `--aio-*` variables plus a small base stylesheet. That
// sheet is the *only* place the host decides typography, scrollbars and surface colour, so
// an app that includes it looks native without guessing, and an app that ignores it is
// visibly off-brand in review.
//
// Rules for apps (enforced by `scripts/check-app-bundle.mjs` in the catalog CI):
// - Colours come from `--aio-*` tokens; no hex/rgb()/hsl() literals.
// - Fonts come from the host stack; no custom `font-family` outside the allowlist.
// - Radii and spacing use the documented scale (constants below), not arbitrary values.
import { isDarkMode } from '../../core/store/ui-prefs';
import { paletteSelections } from '../../core/store/theme-palettes';

/** Stable token names. Renaming one is a breaking change for every installed app. */
export const APP_THEME_TOKENS = [
  '--aio-primary-rgb',
  '--aio-surface-bg',
  '--aio-surface-alt-bg',
  '--aio-text-rgb',
  '--aio-text-muted-rgb',
  '--aio-border-dim',
  '--aio-border-rgb',
  '--aio-danger',
  '--aio-success',
  '--aio-warn',
] as const;

/** Radii shipped with the base sheet (px) — the documented scale for app CSS. */
export const APP_RADIUS_SCALE = { sm: 8, md: 10, lg: 12, xl: 16 } as const;

/** Reading order: the host variable each token mirrors. */
const SOURCE_VARS: Record<string, string> = {
  '--aio-primary-rgb': '--primary-rgb',
  '--aio-surface-bg': '--surface-bg',
  '--aio-surface-alt-bg': '--surface-alt-bg',
  '--aio-text-rgb': '--text-base-rgb',
  '--aio-text-muted-rgb': '--text-base-rgb',
  '--aio-border-dim': '--border-dim',
  '--aio-border-rgb': '--border-rgb',
  '--aio-danger': '--color-danger',
  '--aio-success': '--color-success',
  '--aio-warn': '--color-warn',
};

/** A concrete theme snapshot handed to an app on `initialize`. */
export interface AppTheme {
  mode: 'light' | 'dark';
  /** `--aio-*` variable values (already resolved to usable CSS values). */
  tokens: Record<string, string>;
  /** Base stylesheet to inject once; also declares the tokens on `:root`. */
  css: string;
}

/** Themed scrollbar + selection so an app does not introduce its own chrome. */
function baseCss(): string {
  return `
html, body {
  margin: 0;
  padding: 0;
  background: transparent;
  color: rgba(var(--aio-text-rgb), 0.88);
  font-family: ui-sans-serif, system-ui, -apple-system, "Segoe UI", "Noto Sans SC", sans-serif;
  font-size: 13px;
  line-height: 1.55;
  -webkit-font-smoothing: antialiased;
}
h1, h2, h3 { font-weight: 600; margin: 0; }
button, input, textarea, select { font: inherit; color: inherit; }
::selection { background: rgba(var(--aio-primary-rgb), 0.28); }
::-webkit-scrollbar { width: 10px; height: 10px; }
::-webkit-scrollbar-thumb {
  background: rgba(var(--aio-text-rgb), 0.18);
  border-radius: ${APP_RADIUS_SCALE.sm}px;
}
::-webkit-scrollbar-thumb:hover { background: rgba(var(--aio-text-rgb), 0.28); }
::-webkit-scrollbar-track { background: transparent; }
[hidden] { display: none !important; }
`.trim();
}

/** Snapshot of the host theme (also used as a reactive dependency by the theme effect). */
export function readAppTheme(): AppTheme {
  // `isDarkMode` and `paletteSelections` are read so a caller inside an effect re-sends the
  // theme when the mode or scheme changes; CSS variables are resolved from the live style.
  void paletteSelections();
  const style = getComputedStyle(document.documentElement);
  const tokens: Record<string, string> = {};
  for (const token of APP_THEME_TOKENS) {
    const value = style.getPropertyValue(SOURCE_VARS[token] ?? token).trim();
    if (value) tokens[token] = value;
  }
  // Muted text is the same base colour at a lower alpha in app CSS; expose the anchor so
  // apps never need to invent a second grey.
  const declarations = Object.entries(tokens)
    .map(([name, value]) => `  ${name}: ${value};`)
    .join('\n');
  const css = `:root {\n${declarations}\n  color-scheme: ${isDarkMode() ? 'dark' : 'light'};\n}\n${baseCss()}`;
  return { mode: isDarkMode() ? 'dark' : 'light', tokens, css };
}
