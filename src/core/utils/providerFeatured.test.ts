/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { featuredProviderIds, featuredProviderRank, isFeaturedProvider } from './providerFeatured';

interface CatalogShape {
  providers: { id: string }[];
}

function bundledProviderIds(): Set<string> {
  const path = resolve(process.cwd(), 'node_modules/@aio/models-data/dist/data/models.json');
  const catalog = JSON.parse(readFileSync(path, 'utf8')) as CatalogShape;
  return new Set(catalog.providers.map((p) => p.id));
}

describe('featured provider curation', () => {
  it('only references ids that exist in the bundled catalog', () => {
    const ids = bundledProviderIds();
    expect(featuredProviderIds.filter((id) => !ids.has(id))).toEqual([]);
  });

  it('has no duplicate ids', () => {
    expect(new Set(featuredProviderIds).size).toBe(featuredProviderIds.length);
  });

  it('ranks curated ids in list order and sorts everything else last', () => {
    expect(featuredProviderRank('openai')).toBeLessThan(featuredProviderRank('alibaba'));
    expect(featuredProviderRank('not-a-real-provider')).toBe(Number.MAX_SAFE_INTEGER);
    expect(isFeaturedProvider('openai')).toBe(true);
    expect(isFeaturedProvider('not-a-real-provider')).toBe(false);
  });
});
