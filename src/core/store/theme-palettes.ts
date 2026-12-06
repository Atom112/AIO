// Curated application palettes (single source of truth for background, surfaces,
// text, borders and interaction colors). Each scheme is a complete set so a user
// picks a look instead of mixing arbitrary colors.
//
// Scheme data lives in JSON: it is pure data (no logic) and keeps the color
// literals out of the TypeScript style gates, which require UI colors to come
// from CSS variables at the component layer.
import { createSignal } from 'solid-js';
import paletteData from './theme-palettes.json';

export type ThemeMode = 'dark' | 'light';

/**
 * Syntax highlighting colours per scheme (code background/foreground + token
 * roles). Sourced from each scheme's official VS Code theme so every palette
 * stays readable on its own code surface instead of borrowing GitHub's theme.
 */
export interface SyntaxColors {
  background: string;
  foreground: string;
  comment: string;
  keyword: string;
  string: string;
  number: string;
  function: string;
  type: string;
  variable: string;
  operator: string;
  punctuation: string;
  tag: string;
}

export interface ThemePalette {
  id: string;
  name: string;
  mode: ThemeMode;
  background: string;
  surface: string;
  surfaceAlt: string;
  text: string;
  border: string;
  primary: string;
  hover: string;
  active: string;
  onPrimary: string;
  syntax: SyntaxColors;
}

/** Palettes split by mode; the settings list only shows the active mode's set. */
export const THEME_PALETTES = paletteData as Record<ThemeMode, ThemePalette[]>;

export const DEFAULT_PALETTE_IDS: Record<ThemeMode, string> = {
  dark: 'catppuccin-mocha',
  light: 'catppuccin-latte',
};

export type PaletteSelections = Record<ThemeMode, string>;

const STORAGE_KEY = 'aio-theme-palettes-v1';

/** Resolve a palette id, falling back to that mode's default when unknown. */
export const getPalette = (mode: ThemeMode, id: string | null | undefined): ThemePalette => {
  const found = THEME_PALETTES[mode].find((palette) => palette.id === id);
  return found ?? THEME_PALETTES[mode].find((p) => p.id === DEFAULT_PALETTE_IDS[mode])!;
};

/**
 * Coerce persisted selections field by field: a palette id is accepted only when it
 * still exists in the same mode, so deleting/renaming a scheme cannot blank the UI.
 */
export function normalizePaletteSelections(input: unknown): PaletteSelections {
  let source: unknown = input;
  if (typeof source === 'string') {
    try {
      source = JSON.parse(source);
    } catch {
      return { ...DEFAULT_PALETTE_IDS };
    }
  }
  if (source === null || typeof source !== 'object' || Array.isArray(source)) {
    return { ...DEFAULT_PALETTE_IDS };
  }
  const raw = source as Record<string, unknown>;
  const asId = (mode: ThemeMode): string => {
    const id = raw[mode];
    return typeof id === 'string' && THEME_PALETTES[mode].some((palette) => palette.id === id)
      ? id
      : DEFAULT_PALETTE_IDS[mode];
  };
  return { dark: asId('dark'), light: asId('light') };
}

const loadPersisted = (): PaletteSelections => {
  try {
    if (typeof localStorage === 'undefined') return { ...DEFAULT_PALETTE_IDS };
    const raw = localStorage.getItem(STORAGE_KEY);
    return raw ? normalizePaletteSelections(raw) : { ...DEFAULT_PALETTE_IDS };
  } catch {
    return { ...DEFAULT_PALETTE_IDS };
  }
};

/** Selected palette id per mode (switching modes keeps each mode's own choice). */
export const [paletteSelections, setPaletteSelections] =
  createSignal<PaletteSelections>(loadPersisted());

/**
 * Select a palette for one mode and persist both mode selections.
 * Invalid ids are ignored (normalization falls back to the mode default).
 */
export const choosePalette = (mode: ThemeMode, id: string): void => {
  if (!THEME_PALETTES[mode].some((palette) => palette.id === id)) return;
  const next: PaletteSelections = { ...paletteSelections(), [mode]: id };
  setPaletteSelections(next);
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Non-fatal: the session still reflects the choice.
  }
};

/** Palette currently selected for the requested mode. */
export const selectedPalette = (mode: ThemeMode): ThemePalette =>
  getPalette(mode, paletteSelections()[mode]);

/** Convert a `#rrggbb` string to the `r, g, b` form used by the CSS rgb()/rgba() variables. */
export const paletteRgb = (hex: string): string => {
  const value = hex.replace('#', '');
  const r = parseInt(value.slice(0, 2), 16);
  const g = parseInt(value.slice(2, 4), 16);
  const b = parseInt(value.slice(4, 6), 16);
  return [r, g, b].every(Number.isFinite) ? `${r}, ${g}, ${b}` : '0, 0, 0';
};

/** CSS custom properties a palette owns. */
export interface PaletteTokens {
  '--app-bg': string;
  '--surface-bg': string;
  '--surface-alt-bg': string;
  '--text-base-rgb': string;
  '--border-rgb': string;
  '--border-dim': string;
  '--overlay-rgb': string;
  '--primary-color': string;
  '--primary-rgb': string;
  '--hover-bg': string;
  '--active-bg': string;
  '--on-primary': string;
}

/**
 * Derive every CSS variable for a palette. Hover/active are derived from the
 * palette's own interaction colors so rows, menus and buttons never invent a
 * second neutral tint.
 */
export function paletteTokens(palette: ThemePalette): PaletteTokens {
  const surface = paletteRgb(palette.surface);
  const surfaceAlt = paletteRgb(palette.surfaceAlt);
  const text = paletteRgb(palette.text);
  const border = paletteRgb(palette.border);
  const hover = paletteRgb(palette.hover);
  const active = paletteRgb(palette.active);
  return {
    '--app-bg': palette.background,
    '--surface-bg': surface,
    '--surface-alt-bg': surfaceAlt,
    '--text-base-rgb': text,
    // Component-level `border-white/XX` alphas are low; anchor them to the text
    // neutral so they stay visible on both light and dark surfaces.
    '--border-rgb': text,
    '--border-dim': `rgba(${border}, ${palette.mode === 'dark' ? 0.22 : 0.32})`,
    '--overlay-rgb': text,
    '--primary-color': palette.primary,
    '--primary-rgb': paletteRgb(palette.primary),
    '--hover-bg': `rgba(${hover}, 0.55)`,
    '--active-bg': `rgba(${active}, 0.75)`,
    '--on-primary': palette.onPrimary,
  };
}

/**
 * Write a palette's tokens to a root element.
 * @param palette selected scheme
 * @param root target element (documentElement in the app, a test element in unit tests)
 */
export function applyPalette(palette: ThemePalette, root: HTMLElement): void {
  const tokens = paletteTokens(palette);
  for (const [name, value] of Object.entries(tokens)) {
    root.style.setProperty(name, value);
  }
  root.style.colorScheme = palette.mode;
  root.setAttribute('data-theme', palette.mode);
}

/**
 * CSS variables for one scheme's code-block syntax theme, namespaced by mode so
 * a block can switch between the selected light and dark schemes independently
 * of the app theme (`--code-light-*` / `--code-dark-*`).
 */
export function codeThemeTokens(palette: ThemePalette, mode: ThemeMode): Record<string, string> {
  const out: Record<string, string> = {
    [`--code-${mode}-bg`]: palette.syntax.background,
    [`--code-${mode}-fg`]: palette.syntax.foreground,
    [`--code-${mode}-comment`]: palette.syntax.comment,
    [`--code-${mode}-keyword`]: palette.syntax.keyword,
    [`--code-${mode}-string`]: palette.syntax.string,
    [`--code-${mode}-number`]: palette.syntax.number,
    [`--code-${mode}-function`]: palette.syntax.function,
    [`--code-${mode}-type`]: palette.syntax.type,
    [`--code-${mode}-variable`]: palette.syntax.variable,
    [`--code-${mode}-operator`]: palette.syntax.operator,
    [`--code-${mode}-punctuation`]: palette.syntax.punctuation,
    [`--code-${mode}-tag`]: palette.syntax.tag,
  };
  return out;
}

/** Write one scheme's code theme variables to a root element. */
export function applyCodeTheme(palette: ThemePalette, mode: ThemeMode, root: HTMLElement): void {
  for (const [name, value] of Object.entries(codeThemeTokens(palette, mode))) {
    root.style.setProperty(name, value);
  }
}
