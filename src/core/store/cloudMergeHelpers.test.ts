// @vitest-environment happy-dom
import { describe, expect, it, vi } from 'vitest';

// The helpers module imports the chat store (setDatas), whose module init reads
// document/localStorage via i18n — mocked out, matching models.test.ts. The
// happy-dom docblock supplies localStorage for the ui-prefs module init.
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../i18n', () => ({ t: (k: string) => k, locale: () => 'zh-CN' }));

const { asAgentMode, asAssistantType, asRole } = await import('./cloudMergeHelpers');

describe('cloudMerge union narrowers', () => {
  it('asAgentMode passes valid modes and rejects unknown strings', () => {
    expect(asAgentMode('danger')).toBe('danger');
    expect(asAgentMode('off')).toBe('off');
    expect(asAgentMode('aggressive')).toBeUndefined();
    expect(asAgentMode(undefined)).toBeUndefined();
    expect(asAgentMode(42)).toBeUndefined();
  });

  it('asRole passes valid roles and falls back to assistant', () => {
    expect(asRole('user')).toBe('user');
    expect(asRole('tool')).toBe('tool');
    expect(asRole('bot')).toBe('assistant');
    expect(asRole(null)).toBe('assistant');
  });

  it('asAssistantType passes valid types and rejects unknown strings', () => {
    expect(asAssistantType('chat')).toBe('chat');
    expect(asAssistantType('project')).toBe('project');
    expect(asAssistantType('agent')).toBeUndefined();
  });
});
