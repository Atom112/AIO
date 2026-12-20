// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from 'vitest';

// The merge module imports the chat store (setDatas), whose module init reads
// document/localStorage via i18n — mocked out, matching cloudMergeHelpers.test.ts.
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../i18n', () => ({ t: (k: string) => k, locale: () => 'zh-CN' }));

const { mergeDisplayFiles, mergeRemoteChanges } = await import('./cloudMerge');
const { datas, setDatas } = await import('./chat');

describe('mergeDisplayFiles id/sha binding (plan 015)', () => {
  it('keeps the local storagePath when ids match', () => {
    const merged = mergeDisplayFiles(
      [{ id: 'local-1', name: 'a.png', storagePath: '/store/a.png' }],
      [{ id: 'local-1', name: 'a.png' }],
    );
    expect(merged?.[0].storagePath).toBe('/store/a.png');
  });

  it('binds across id spaces via sha256: a cloud-id ref matches the local record', () => {
    const merged = mergeDisplayFiles(
      [{ id: 'local-1', name: 'a.png', sha256: 'sha-a', storagePath: '/store/a.png' }],
      [{ id: 'cloud-9', name: 'a.png', sha256: 'sha-a' }],
    );
    // The cloud ref wins (its id is the cross-device key) but the local path survives.
    expect(merged?.[0].id).toBe('cloud-9');
    expect(merged?.[0].storagePath).toBe('/store/a.png');
  });

  it('does not bind when both sha256 are absent or differ', () => {
    const noSha = mergeDisplayFiles(
      [{ id: 'local-1', name: 'a.png', storagePath: '/store/a.png' }],
      [{ id: 'cloud-9', name: 'a.png' }],
    );
    expect(noSha?.[0].storagePath).toBeUndefined();

    const diffSha = mergeDisplayFiles(
      [{ id: 'local-1', name: 'a.png', sha256: 'sha-a', storagePath: '/store/a.png' }],
      [{ id: 'cloud-9', name: 'a.png', sha256: 'sha-b' }],
    );
    expect(diffSha?.[0].storagePath).toBeUndefined();
  });

  it('passes previous through when incoming is absent and vice versa', () => {
    const previous = [{ id: 'local-1', name: 'a.png' }];
    expect(mergeDisplayFiles(previous, undefined)).toBe(previous);
    const incoming = [{ id: 'cloud-9', name: 'a.png' }];
    expect(mergeDisplayFiles(undefined, incoming)).toBe(incoming);
  });
});

describe('mergeRemoteChanges agentMode (plan 024)', () => {
  beforeEach(() => {
    setDatas('assistants', []);
  });

  it('keeps the local agentMode when an existing assistant is updated remotely', () => {
    setDatas('assistants', [
      { id: 'a1', name: 'Local', prompt: '', agentMode: 'plan', topics: [] },
    ]);

    mergeRemoteChanges([
      {
        id: 'a1',
        type: 'assistant.upsert',
        payload: {
          id: 'a1',
          name: 'Remote Rename',
          agentMode: 'danger',
          assistantType: 'chat',
          version: 2,
        },
      },
    ]);

    const assistant = datas.assistants.find((a) => a.id === 'a1');
    expect(assistant?.agentMode).toBe('plan');
    expect(assistant?.name).toBe('Remote Rename');
  });

  it('creates a new synced assistant with agentMode off', () => {
    setDatas('assistants', []);

    mergeRemoteChanges([
      {
        id: 'a2',
        type: 'assistant.upsert',
        payload: {
          id: 'a2',
          name: 'Remote New',
          agentMode: 'danger',
          assistantType: 'chat',
          version: 2,
        },
      },
    ]);

    const assistant = datas.assistants.find((a) => a.id === 'a2');
    expect(assistant).toBeDefined();
    expect(assistant?.agentMode).toBe('off');
  });

  it('keeps the local agentMode when the remote payload omits agentMode', () => {
    setDatas('assistants', [
      { id: 'a3', name: 'Local', prompt: '', agentMode: 'normal', topics: [] },
    ]);

    mergeRemoteChanges([
      {
        id: 'a3',
        type: 'assistant.upsert',
        payload: {
          id: 'a3',
          name: 'Remote Rename',
          assistantType: 'chat',
          version: 2,
        },
      },
    ]);

    expect(datas.assistants.find((a) => a.id === 'a3')?.agentMode).toBe('normal');
  });
});
