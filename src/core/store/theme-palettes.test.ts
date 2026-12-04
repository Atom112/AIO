import { describe, expect, it } from 'vitest';
import {
  DEFAULT_PALETTE_IDS,
  normalizePaletteSelections,
  paletteTokens,
  THEME_PALETTES,
  getPalette,
} from './theme-palettes';

// Palette data is the single source of theme colours. These tests pin the shape
// (so a malformed JSON entry cannot ship) and the token derivation contract.

describe('palette data', () => {
  it('每个模式都有 10 套方案且 id 唯一', () => {
    for (const mode of ['dark', 'light'] as const) {
      expect(THEME_PALETTES[mode]).toHaveLength(10);
      const ids = new Set(THEME_PALETTES[mode].map((palette) => palette.id));
      expect(ids.size).toBe(10);
    }
  });

  it('每套方案都是完整 token 集合', () => {
    for (const mode of ['dark', 'light'] as const) {
      for (const palette of THEME_PALETTES[mode]) {
        expect(palette.mode).toBe(mode);
        expect(palette.name.length).toBeGreaterThan(0);
        for (const value of [
          palette.background,
          palette.surface,
          palette.surfaceAlt,
          palette.text,
          palette.border,
          palette.primary,
          palette.hover,
          palette.active,
          palette.onPrimary,
        ]) {
          expect(value).toMatch(/^#[0-9a-f]{6}$/);
        }
        expect(Object.keys(palette.syntax).sort()).toEqual(
          [
            'background',
            'comment',
            'foreground',
            'function',
            'keyword',
            'number',
            'operator',
            'punctuation',
            'string',
            'tag',
            'type',
            'variable',
          ].sort(),
        );
        for (const value of Object.values(palette.syntax)) {
          expect(value).toMatch(/^#[0-9a-f]{6}$/);
        }
      }
    }
  });

  it('默认 id 指向真实方案', () => {
    expect(getPalette('dark', DEFAULT_PALETTE_IDS.dark).id).toBe(DEFAULT_PALETTE_IDS.dark);
    expect(getPalette('light', DEFAULT_PALETTE_IDS.light).id).toBe(DEFAULT_PALETTE_IDS.light);
  });
});

describe('normalizePaletteSelections', () => {
  it('未知 id / 非对象输入回退各自模式的默认方案', () => {
    expect(normalizePaletteSelections(null)).toEqual(DEFAULT_PALETTE_IDS);
    expect(normalizePaletteSelections({ dark: 'missing', light: 'missing' })).toEqual(
      DEFAULT_PALETTE_IDS,
    );
  });

  it('逐字段保留合法选择', () => {
    const dark = THEME_PALETTES.dark[2].id;
    const light = THEME_PALETTES.light[3].id;
    expect(normalizePaletteSelections({ dark, light })).toEqual({ dark, light });
  });
});

describe('paletteTokens', () => {
  it('背景、卡片、文字、主题色、hover/active 成套派生', () => {
    const palette = getPalette('dark', DEFAULT_PALETTE_IDS.dark);
    const tokens = paletteTokens(palette);
    expect(tokens['--app-bg']).toBe(palette.background);
    expect(tokens['--surface-bg']).toBe('41, 42, 62');
    expect(tokens['--text-base-rgb']).toBe('238, 242, 253');
    expect(tokens['--primary-color']).toBe(palette.primary);
    expect(tokens['--hover-bg']).toContain('rgba(49, 50, 68');
    expect(tokens['--active-bg']).toContain('rgba(69, 71, 90');
    expect(tokens['--on-primary']).toBe(palette.onPrimary);
  });
});
