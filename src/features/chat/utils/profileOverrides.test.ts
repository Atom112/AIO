/**
 * Tests for the shared per-profile override resolution (utils/profileOverrides.ts).
 *
 * The function moved verbatim from ChatPage so the turn-done follow-up listener
 * resolves overrides identically to the main send path; these tests pin the
 * observable behavior: mapping, missing-model skipping, and empty-key skipping.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const storeMock = vi.hoisted(() => ({
  profileModelOverrides: vi.fn<() => Record<string, string | null>>(),
  allAvailableModels:
    vi.fn<() => Array<{ model_id: string; api_url: string; api_key?: string | null }>>(),
  modelKey: (m: { model_id: string; api_url: string }) => `${m.api_url}::${m.model_id}`,
}));

vi.mock('../../../core/store/store', () => storeMock);

import { resolveProfileOverrides } from './profileOverrides';

describe('resolveProfileOverrides', () => {
  beforeEach(() => {
    storeMock.profileModelOverrides.mockReset().mockReturnValue({});
    storeMock.allAvailableModels.mockReset().mockReturnValue([]);
  });

  it('maps each profile to concrete model credentials keyed by modelKey', () => {
    storeMock.profileModelOverrides.mockReturnValue({
      coder: 'https://api.x.com::gpt-x',
      reviewer: 'https://api.x.com::gpt-r',
    });
    storeMock.allAvailableModels.mockReturnValue([
      { model_id: 'gpt-x', api_url: 'https://api.x.com', api_key: 'k1' },
      { model_id: 'gpt-r', api_url: 'https://api.x.com', api_key: null },
    ]);
    expect(resolveProfileOverrides()).toEqual([
      { profileId: 'coder', modelId: 'gpt-x', apiUrl: 'https://api.x.com', apiKey: 'k1' },
      { profileId: 'reviewer', modelId: 'gpt-r', apiUrl: 'https://api.x.com', apiKey: '' },
    ]);
  });

  it('skips profiles with a null key or a model that is no longer available', () => {
    storeMock.profileModelOverrides.mockReturnValue({
      coder: 'https://api.x.com::gpt-x',
      gone: 'https://api.x.com::missing',
    });
    storeMock.allAvailableModels.mockReturnValue([
      { model_id: 'gpt-x', api_url: 'https://api.x.com', api_key: 'k1' },
    ]);
    expect(resolveProfileOverrides()).toEqual([
      { profileId: 'coder', modelId: 'gpt-x', apiUrl: 'https://api.x.com', apiKey: 'k1' },
    ]);
  });

  it('returns an empty list when no profile has an override', () => {
    storeMock.profileModelOverrides.mockReturnValue({});
    expect(resolveProfileOverrides()).toEqual([]);
  });
});
