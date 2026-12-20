/**
 * Per-profile model overrides resolution (shared util).
 *
 * Extracted from ChatPage so the turn-done follow-up listener (chatEventListeners,
 * which lives outside the component tree) resolves overrides exactly like the main
 * send path and the collaboration host path do.
 */
import { allAvailableModels, modelKey, profileModelOverrides } from '../../../core/store/store';

/** Resolved per-profile override for one agent turn (matches RunAgentTurnArgs shape). */
export interface ResolvedProfileOverride {
  profileId: string;
  modelId: string;
  apiUrl: string;
  apiKey: string;
}

/**
 * Per-profile model overrides for one agent turn: maps the profile → modelKey signal
 * to concrete model credentials, skipping profiles whose model is no longer available.
 */
export function resolveProfileOverrides(): ResolvedProfileOverride[] {
  const resolved: ResolvedProfileOverride[] = [];
  for (const [profileId, mKey] of Object.entries(profileModelOverrides())) {
    if (!mKey) continue;
    const mdl = allAvailableModels().find((m) => modelKey(m) === mKey);
    if (mdl) {
      resolved.push({
        profileId,
        modelId: mdl.model_id,
        apiUrl: mdl.api_url,
        apiKey: mdl.api_key ?? '',
      });
    }
  }
  return resolved;
}
