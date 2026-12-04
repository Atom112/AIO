/**
 * Curated featured providers for the settings provider list.
 *
 * This is a UI curation, not provider dispatch: the provider list shows this
 * subset (plus every configured provider) by default so the 300+ entry catalog
 * stays scannable; everyone else remains reachable through search, and any
 * OpenAI-compatible endpoint can still be added as a custom provider.
 *
 * Ids match `@aio/models-data` provider ids (see `providerFeatured.test.ts`,
 * which fails if a curated id disappears from the bundled catalog).
 */
const FEATURED_PROVIDER_IDS: readonly string[] = [
  // Direct API providers
  'openai',
  'anthropic',
  'google',
  'google-vertex',
  'xai',
  'mistral',
  'cohere',
  'deepseek',
  'groq',
  'cerebras',
  'nvidia',
  'perplexity',
  // Cloud / aggregation gateways
  'amazon-bedrock',
  'azure',
  'openrouter',
  'togetherai',
  'fireworks-ai',
  'deepinfra',
  'vercel',
  'github-copilot',
  'huggingface',
  'poe',
  // China / regional providers
  'alibaba',
  'alibaba-cn',
  'siliconflow',
  'siliconflow-cn',
  'modelscope',
  'moonshotai',
  'zai',
  'zhipuai',
  'minimax',
  'stepfun',
  'qiniu-ai',
  // Coding-agent compatible endpoints
  'opencode',
];

const FEATURED_PROVIDER_RANKS = new Map(
  FEATURED_PROVIDER_IDS.map((id, index) => [id, index] as const),
);

/** Curated ids in display order (read-only; exported for tests). */
export const featuredProviderIds: readonly string[] = FEATURED_PROVIDER_IDS;

/** Whether the provider belongs to the curated default list. */
export function isFeaturedProvider(id: string): boolean {
  return FEATURED_PROVIDER_RANKS.has(id);
}

/**
 * Sort rank for a provider id: curated ids keep their list order, everything
 * else sorts last (alphabetically among themselves).
 */
export function featuredProviderRank(id: string): number {
  return FEATURED_PROVIDER_RANKS.get(id) ?? Number.MAX_SAFE_INTEGER;
}
