import { describe, expect, it, vi } from 'vitest';

// The shortcuts module restores localStorage bindings and pulls the i18n lexicon
// at load time — in node, stubs must be in place before the dynamic import. i18n
// is a directory module, so mock the original specifier ./i18n (same path from
// this file) to ensure the mock is hit.
vi.mock('./i18n', () => ({ t: (key: string) => key }));
vi.stubGlobal('localStorage', {
  getItem: () => null,
  setItem: () => {},
  removeItem: () => {},
});

const { getRegisteredCommands, findLeadingSlashCommand } = await import('./shortcuts');

describe('findLeadingSlashCommand', () => {
  it('locates only the recognized command token at the start', () => {
    expect(findLeadingSlashCommand('/compact keep this')).toEqual({
      start: 0,
      end: 8,
      token: '/compact',
    });
    expect(findLeadingSlashCommand('  /compact')).toEqual({
      start: 2,
      end: 10,
      token: '/compact',
    });
  });

  it('does not color partial, unknown, or non-leading commands', () => {
    expect(findLeadingSlashCommand('/com')).toBeNull();
    expect(findLeadingSlashCommand('/not-a-command')).toBeNull();
    expect(findLeadingSlashCommand('hello /compact')).toBeNull();
    expect(findLeadingSlashCommand('https://example.com')).toBeNull();
  });
});

describe('default shortcut uniqueness (FE-03)', () => {
  it('factory defaults have no key conflicts', () => {
    // Registration order decides the getActionByKeys winner — a factory-default
    // collision means "never triggerable", and the conflict check only runs on
    // user recording, not against the default table.
    const seen = new Map<string, string>();
    for (const cmd of getRegisteredCommands()) {
      if (!cmd.defaultKeys) continue;
      const owner = seen.get(cmd.defaultKeys);
      expect(
        owner,
        `默认键 ${cmd.defaultKeys} 同时绑定 ${owner} 与 ${cmd.id}（${cmd.id} 将永不可触发）`,
      ).toBeUndefined();
      seen.set(cmd.defaultKeys, cmd.id);
    }
  });
});
