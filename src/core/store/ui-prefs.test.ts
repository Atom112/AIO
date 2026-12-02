import { describe, expect, it, vi } from 'vitest';

// ui-prefs reads localStorage at module load (theme/dark defaults), so a memory stub
// must exist before the dynamic import below.
const memory = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (key: string) => memory.get(key) ?? null,
  setItem: (key: string, value: string) => void memory.set(key, value),
  removeItem: (key: string) => void memory.delete(key),
});

const {
  normalizeAppFont,
  appFontStack,
  persistAppFont,
  normalizeAppFontSize,
  appFontSize,
  persistAppFontSize,
  appFontScale,
} = await import('./ui-prefs');

describe('app font size', () => {
  it('normalizes unknown values to standard', () => {
    expect(normalizeAppFontSize('large')).toBe('large');
    expect(normalizeAppFontSize('xlarge')).toBe('xlarge');
    expect(normalizeAppFontSize('bogus')).toBe('standard');
    expect(normalizeAppFontSize(null)).toBe('standard');
  });

  it('persists the stop and exposes the matching scale', () => {
    persistAppFontSize('large');
    expect(appFontSize()).toBe('large');
    expect(memory.get('aio-app-font-size')).toBe('large');
    expect(appFontScale('small')).toBeLessThan(1);
    expect(appFontScale('standard')).toBe(1);
    expect(appFontScale('large')).toBeGreaterThan(1);
    expect(appFontScale('xlarge')).toBeGreaterThan(appFontScale('large'));
    persistAppFontSize('standard');
  });
});

describe('app font preference', () => {
  it('去空白与控制字符，空值表示系统默认', () => {
    expect(normalizeAppFont('  Microsoft YaHei  ')).toBe('Microsoft YaHei');
    expect(normalizeAppFont('Arial\n')).toBe('Arial');
    expect(normalizeAppFont('   ')).toBe('');
    expect(normalizeAppFont(null)).toBe('');
  });

  it('font-family 栈给字体名加引号并保留系统回退', () => {
    expect(appFontStack('Times New Roman')).toBe(
      '"Times New Roman", ui-sans-serif, system-ui, sans-serif',
    );
    expect(appFontStack('')).toBe('');
  });

  it('选择后持久化，恢复系统默认时清除存储', () => {
    persistAppFont('Microsoft YaHei');
    expect(localStorage.getItem('aio-app-font')).toBe('Microsoft YaHei');
    persistAppFont('');
    expect(localStorage.getItem('aio-app-font')).toBeNull();
  });
});
