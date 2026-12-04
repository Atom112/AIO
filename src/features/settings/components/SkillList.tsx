import {
  Component,
  For,
  Show,
  createMemo,
  createSignal,
  createEffect,
  on,
  onMount,
} from 'solid-js';
import {
  deleteSkill,
  discoverNpxSkills,
  downloadMarketSkill,
  importNpxSkill,
  listSkillMarket,
  listSkills,
  refreshNpxSkill,
  saveSkill,
  searchSkillMarket,
} from '../../../core/api/skills';
import { openSafeUrl } from '../../../core/utils/safeUrl';
import {
  datas,
  saveSingleAssistantToBackend,
  setDatas,
  setSkills,
  skills,
  currentProjectId,
  currentProject,
} from '../../../core/store/store';
import Icon from '../../../shared/components/Icon';
import {
  btnBadge,
  btnBadgeBar,
  btnDangerOutline,
  btnPrimaryOutlineSm,
  btnSecondarySm,
  btnSuccessOutline,
  btnTabXs,
  tabActive,
} from '../../../shared/components/buttonStyles';
import { createJsonCache } from '../../../core/utils/cache';
import { t } from '../../../core/i18n';
import type { MarketSkill, SkillConfig, DiscoveredNpxSkill } from '../../../core/types/skill';

type ViewMode = 'market' | 'downloaded' | 'npx';
type ScopeMode = 'global' | 'project';

const MARKET_CACHE_KEY = 'aio-skill-market-cache-v2';
const MARKET_CACHE_TTL_MS = 6 * 60 * 60 * 1000;

interface SkillMarketCache {
  updatedAt: number;
  market: MarketSkill[];
}

// 阶段4（设置样板收敛）: localStorage JSON cache via the shared factory
// (core/utils/cache) — read is parse-memoized, write swallows quota errors.
const marketCache = createJsonCache<SkillMarketCache>(MARKET_CACHE_KEY, (raw) => {
  if (!raw || typeof raw !== 'object') return null;
  const cache = raw as Partial<SkillMarketCache>;
  if (!cache.updatedAt || !Array.isArray(cache.market)) return null;
  return cache as SkillMarketCache;
});

const formatInstalls = (value: number): string => {
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}K`;
  return String(value);
};

// ====== npx discovery cache (module-level signal: survives leaving the page or switching settings tabs, avoids rescanning on every visit) ======
// Session-only; the first npx tab visit after an app restart still scans. Click "rescan" to force a refresh.
const [cachedNpxSkills, setCachedNpxSkills] = createSignal<DiscoveredNpxSkill[] | null>(null);

const SkillList: Component = () => {
  const initialCache = marketCache.read();
  const [view, setView] = createSignal<ViewMode>('market');
  const [scope, setScope] = createSignal<ScopeMode>(currentProjectId() ? 'project' : 'global');
  const projectId = () => (scope() === 'project' ? currentProjectId() : null);
  const [marketSkills, setMarketSkills] = createSignal<MarketSkill[]>(initialCache?.market ?? []);
  const [query, setQuery] = createSignal('');
  const [loading, setLoading] = createSignal(!initialCache?.market.length);
  const [refreshing, setRefreshing] = createSignal(false);
  const [refreshResult, setRefreshResult] = createSignal<{ ok: boolean; msg: string } | null>(null);
  const [lastRefreshedAt, setLastRefreshedAt] = createSignal<Date | null>(
    initialCache ? new Date(initialCache.updatedAt) : null,
  );
  const [downloadingId, setDownloadingId] = createSignal<string | null>(null);
  const [editing, setEditing] = createSignal<SkillConfig | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  // ====== npx discovery state ======
  const [npxSkills, setNpxSkills] = createSignal<DiscoveredNpxSkill[]>(cachedNpxSkills() ?? []);
  const [npxLoading, setNpxLoading] = createSignal(false);
  const [npxImportingId, setNpxImportingId] = createSignal<string | null>(null);
  const [npxRefreshingId, setNpxRefreshingId] = createSignal<string | null>(null);
  let npxScanned = cachedNpxSkills() !== null; // auto-scan on first npx tab visit, then reuse the cached result

  const discoverNpx = async () => {
    setNpxLoading(true);
    setError(null);
    try {
      const list = await discoverNpxSkills();
      setNpxSkills(list);
      setCachedNpxSkills(list);
      npxScanned = true;
    } catch (e) {
      setError(t('skill.scanFailed', { error: String(e) }));
    } finally {
      setNpxLoading(false);
    }
  };

  const importNpx = async (pkgName: string, sourcePath?: string) => {
    // Safety confirmation: npx import executes unreviewed code from npm
    const confirmed = window.confirm(t('skill.importNpxConfirm', { name: pkgName }));
    if (!confirmed) return;

    setNpxImportingId(pkgName);
    setError(null);
    try {
      const imported = await importNpxSkill(pkgName, projectId(), sourcePath ?? null);
      setSkills({ ...skills(), [imported.id]: imported });
      // Update the alreadyImported flag in the list (keep local signal and module-level cache in sync)
      const next = npxSkills().map((s) =>
        s.packageName === pkgName ? { ...s, alreadyImported: true } : s,
      );
      setNpxSkills(next);
      setCachedNpxSkills(next);
    } catch (e) {
      setError(t('skill.importFailed', { error: String(e) }));
    } finally {
      setNpxImportingId(null);
    }
  };

  const refreshNpx = async (id: string) => {
    // Safety confirmation
    const confirmed = window.confirm(t('skill.refreshConfirm'));
    if (!confirmed) return;

    setNpxRefreshingId(id);
    setError(null);
    try {
      const updated = await refreshNpxSkill(id, projectId());
      setSkills({ ...skills(), [updated.id]: updated });
    } catch (e) {
      setError(t('skill.refreshFailed') + ': ' + e);
    } finally {
      setNpxRefreshingId(null);
    }
  };

  /** Reload the local (installed) skill list for the active scope. */
  const loadLocalSkills = async () => {
    const list = await listSkills(projectId());
    setSkills(Object.fromEntries(list.map((skill) => [skill.id, skill])));
  };

  onMount(async () => {
    const cacheIsFresh =
      initialCache && marketCache.isFresh(initialCache.updatedAt, MARKET_CACHE_TTL_MS);
    setLoading(!initialCache?.market.length);
    try {
      await loadLocalSkills();
      if (cacheIsFresh) return;

      const marketList = await listSkillMarket({ sort: 'all', forceRefresh: false });
      setMarketSkills(marketList);
      const updatedAt = Date.now();
      marketCache.write({ updatedAt, market: marketList });
      setLastRefreshedAt(new Date(updatedAt));
    } catch (e) {
      setError(t('skill.loadMarketFailed', { error: String(e) }));
    } finally {
      setLoading(false);
    }
  });

  // Watch scope switches and reload the skill list for the new scope
  createEffect(
    on(
      projectId,
      async () => {
        try {
          await loadLocalSkills();
        } catch (e) {
          console.warn('Failed to switch skill scope:', e);
        }
      },
      { defer: true },
    ),
  );

  // Market search: the browse endpoint only ships the top slice of skills.sh, so a
  // non-empty query ALSO hits the remote search API (debounced) — results cover
  // the full catalog, not just the downloaded page.
  const [searchResults, setSearchResults] = createSignal<MarketSkill[] | null>(null);
  const [searching, setSearching] = createSignal(false);
  let searchTimer: ReturnType<typeof setTimeout> | undefined;

  const runMarketSearch = async (keyword: string) => {
    setSearching(true);
    try {
      setSearchResults(await searchSkillMarket(keyword));
    } catch (e) {
      console.warn('Skill market search failed:', e);
      setSearchResults([]);
    } finally {
      setSearching(false);
    }
  };

  const onQueryInput = (value: string) => {
    setQuery(value);
    if (searchTimer) clearTimeout(searchTimer);
    const keyword = value.trim();
    // Remote search only applies to the market view; downloaded/npx views filter locally
    if (!keyword || view() !== 'market') {
      setSearchResults(null);
      setSearching(false);
      return;
    }
    searchTimer = setTimeout(() => void runMarketSearch(keyword), 300);
  };

  const selectView = (v: ViewMode) => {
    setView(v);
    if (searchTimer) clearTimeout(searchTimer);
    const keyword = query().trim();
    if (v === 'market' && keyword) {
      void runMarketSearch(keyword);
    } else {
      setSearchResults(null);
      setSearching(false);
    }
  };

  const filteredMarketSkills = createMemo(() => {
    const keyword = query().trim().toLowerCase();
    if (!keyword) return marketSkills();
    return marketSkills().filter((skill) =>
      `${skill.name} ${skill.description} ${skill.owner} ${skill.repo}`
        .toLowerCase()
        .includes(keyword),
    );
  });

  // What the market grid shows: remote full-catalog results while searching,
  // otherwise the locally filtered browse slice
  const displayedMarketSkills = createMemo(() => searchResults() ?? filteredMarketSkills());

  const filteredLocalSkills = createMemo(() => {
    const keyword = query().trim().toLowerCase();
    const list = Object.values(skills()).sort((a, b) => a.name.localeCompare(b.name));
    if (!keyword) return list;
    return list.filter((skill) =>
      `${skill.name} ${skill.description} ${skill.sourceOwner ?? ''} ${skill.sourceRepo ?? ''}`
        .toLowerCase()
        .includes(keyword),
    );
  });

  const refreshMarket = async () => {
    setRefreshing(true);
    setError(null);
    setRefreshResult(null);
    try {
      const marketList = await listSkillMarket({ sort: 'all', forceRefresh: true });
      setMarketSkills(marketList);
      const updatedAt = Date.now();
      marketCache.write({ updatedAt, market: marketList });
      setLastRefreshedAt(new Date(updatedAt));
      setRefreshResult({ ok: true, msg: t('skill.updateCount', { count: marketList.length }) });
    } catch {
      setRefreshResult({ ok: false, msg: t('skill.refreshFailed') });
    } finally {
      setRefreshing(false);
      setTimeout(() => setRefreshResult(null), 3000);
    }
  };

  /** Header refresh: market catalog, installed list, or npx scan depending on the tab. */
  const refreshCurrent = async () => {
    if (view() === 'npx') {
      await discoverNpx();
      return;
    }
    if (view() === 'downloaded') {
      setRefreshing(true);
      try {
        await loadLocalSkills();
      } catch (e) {
        setError(t('skill.loadFailed', { error: String(e) }));
      } finally {
        setRefreshing(false);
      }
      return;
    }
    await refreshMarket();
  };

  const download = async (skill: MarketSkill) => {
    setDownloadingId(skill.id);
    setError(null);
    try {
      const downloaded = await downloadMarketSkill(skill, projectId());
      setSkills({ ...skills(), [downloaded.id]: downloaded });
    } catch (e) {
      setError(t('skill.downloadFailed', { error: String(e) }));
    } finally {
      setDownloadingId(null);
    }
  };

  const updateField = <K extends keyof SkillConfig>(key: K, value: SkillConfig[K]) => {
    const current = editing();
    if (current) setEditing({ ...current, [key]: value });
  };

  const save = async () => {
    const skill = editing();
    if (!skill) return;
    if (!skill.name.trim() || !skill.content.trim()) {
      setError(t('skill.nameAndInstructionRequired'));
      return;
    }
    try {
      await saveSkill(skill, projectId());
      setSkills({ ...skills(), [skill.id]: skill });
      setEditing(null);
    } catch (e) {
      setError(t('skill.saveFailed', { error: String(e) }));
    }
  };

  const remove = async (id: string) => {
    if (!confirm(t('skill.removeConfirm'))) return;
    try {
      await deleteSkill(id, projectId());
      const next = { ...skills() };
      delete next[id];
      setSkills(next);

      const affectedAssistantIds = datas.assistants
        .filter((assistant) => assistant.skillIds?.includes(id))
        .map((assistant) => assistant.id);
      for (const assistantId of affectedAssistantIds) {
        setDatas(
          'assistants',
          (assistant) => assistant.id === assistantId,
          'skillIds',
          (ids: string[] | undefined) => (ids ?? []).filter((skillId) => skillId !== id),
        );
      }
      await Promise.all(affectedAssistantIds.map(saveSingleAssistantToBackend));
    } catch (e) {
      setError(t('skill.removeFailed', { error: String(e) }));
    }
  };

  return (
    <div class="flex flex-col p-6 gap-4" style={{ color: 'rgba(var(--text-base-rgb),0.88)' }}>
      <div
        class="animate-row-in flex items-center justify-between gap-3 flex-wrap"
        style={{ 'animation-delay': '30ms' }}
      >
        <div class="flex items-center gap-3 flex-wrap">
          <div
            class="flex items-center gap-1 p-1 rounded-lg"
            style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
          >
            <button
              class={btnTabXs}
              classList={{ [tabActive]: view() === 'market' }}
              onClick={() => selectView('market')}
            >
              {t('skill.tabMarket')}
            </button>
            <button
              class={btnTabXs}
              classList={{ [tabActive]: view() === 'downloaded' }}
              onClick={() => selectView('downloaded')}
            >
              {t('skill.tabDownloaded', { count: Object.keys(skills()).length })}
            </button>
            <button
              class={btnTabXs}
              classList={{ [tabActive]: view() === 'npx' }}
              onClick={() => {
                selectView('npx');
                if (!npxScanned) discoverNpx();
              }}
            >
              {t('skill.tabNpx')}
            </button>
          </div>
          {/* Show scope switcher when an active project exists (visible in market/downloaded/npx views) */}
          {currentProjectId() && (
            <div
              class="flex items-center gap-1 p-1 rounded-lg"
              style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
            >
              <button
                class={btnTabXs}
                classList={{ [tabActive]: scope() === 'global' }}
                onClick={() => setScope('global')}
              >
                {t('skill.scopeGlobal')}
              </button>
              <button
                class={btnTabXs}
                classList={{ [tabActive]: scope() === 'project' }}
                onClick={() => setScope('project')}
              >
                {t('skill.scopeProject', { name: currentProject()?.name ?? '' })}
              </button>
            </div>
          )}
        </div>
        <div class="flex items-center gap-2">
          <div class="relative">
            <Icon
              name="search"
              size={13}
              class="absolute left-2.5 top-1/2 -translate-y-1/2 text-[rgba(var(--text-base-rgb),0.4)] pointer-events-none"
            />
            <input
              class="w-[280px] max-w-full bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg text-[rgb(var(--text-base-rgb))] transition-[border-color,background,box-shadow] duration-200 placeholder:text-[rgba(var(--text-base-rgb),0.3)] hover:border-[rgba(var(--border-rgb),0.14)] focus:outline-none pl-8 pr-3 py-2 text-sm"
              value={query()}
              onInput={(e) => onQueryInput(e.currentTarget.value)}
              placeholder={t('skill.searchPlaceholder')}
            />
            <Show when={searching()}>
              <Icon
                name="spinner"
                size={13}
                class="absolute right-2.5 top-1/2 -translate-y-1/2 text-[rgba(var(--text-base-rgb),0.4)] animate-spin pointer-events-none"
              />
            </Show>
          </div>
          <button
            type="button"
            class={btnBadgeBar}
            disabled={refreshing() || npxLoading()}
            onClick={() => void refreshCurrent()}
          >
            <Show when={refreshing() || npxLoading()} fallback={<Icon name="refresh" size={11} />}>
              <Icon name="spinner" size={11} class="animate-spin" />
            </Show>
            {refreshing() || npxLoading() ? t('common.loading') : t('common.refresh')}
          </button>
        </div>
      </div>

      {/* Market status: last refresh time + success/failure feedback */}
      <Show when={view() === 'market' && (lastRefreshedAt() || refreshResult())}>
        <div
          class="flex items-center gap-3 text-[10px] -mt-2"
          style={{ color: 'rgba(var(--text-base-rgb),0.35)' }}
        >
          <Show when={lastRefreshedAt()}>
            <span>{t('skill.updatedAt', { time: lastRefreshedAt()!.toLocaleTimeString() })}</span>
          </Show>
          <Show when={refreshResult()}>
            <span
              classList={{
                'text-green-300': refreshResult()!.ok,
                'text-red-300': !refreshResult()!.ok,
              }}
            >
              {refreshResult()!.msg}
            </span>
          </Show>
        </div>
      </Show>

      <Show when={error()}>
        <div
          class="px-3 py-2 rounded-md text-sm"
          style={{ background: 'rgba(255,77,77,0.1)', color: 'var(--color-danger)' }}
        >
          {error()}
          <button class="ml-3 underline" onClick={() => setError(null)}>
            {t('skill.close')}
          </button>
        </div>
      </Show>

      <div class="min-h-0">
        <Show when={loading()}>
          <div
            class="py-16 flex items-center justify-center text-sm"
            style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
          >
            {t('skill.loadingMarket')}
          </div>
        </Show>

        <Show when={!loading() && view() === 'market'}>
          <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
            <For
              each={displayedMarketSkills()}
              fallback={
                <div
                  class="col-span-full py-12 text-center text-sm"
                  style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}
                >
                  {t('skill.noMatch')}
                </div>
              }
            >
              {(skill, index) => {
                const downloaded = () => Boolean(skills()[skill.id]);
                const weekly = () => skill.weeklyInstalls[skill.weeklyInstalls.length - 1] ?? 0;
                return (
                  <div
                    class="animate-row-in flex flex-col gap-3 rounded-xl p-4"
                    style={{
                      'animation-delay': `${Math.min((index() + 3) * 10, 500)}ms`,
                      background: 'rgba(var(--text-base-rgb),0.035)',
                      border: '1px solid var(--border-dim)',
                    }}
                  >
                    <div class="flex items-start gap-3">
                      <div class="flex-1 min-w-0">
                        <div class="font-semibold truncate">{skill.name}</div>
                        <button
                          class="text-xs font-mono truncate hover:underline"
                          style={{ color: 'rgba(var(--primary-rgb),0.8)' }}
                          onClick={() => void openSafeUrl(skill.sourceUrl)}
                        >
                          {skill.owner}/{skill.repo}
                        </button>
                      </div>
                      <div class="text-right shrink-0">
                        <div class="font-mono text-sm">
                          {skill.installsLabel || formatInstalls(skill.installs)}
                        </div>
                        <div
                          class="text-[10px]"
                          style={{ color: 'rgba(var(--text-base-rgb),0.35)' }}
                        >
                          {t('skill.installs')}
                        </div>
                      </div>
                    </div>
                    <p
                      class="text-xs leading-relaxed line-clamp-3 min-h-[3rem]"
                      style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                    >
                      {skill.description || t('skill.noDescription')}
                    </p>
                    <div class="flex items-center justify-between gap-3">
                      <span class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}>
                        {weekly() > 0
                          ? t('skill.weeklyInstalls', { count: formatInstalls(weekly()) })
                          : t('skill.communityContent')}
                      </span>
                      <button
                        class={downloaded() ? btnSuccessOutline : btnSecondarySm}
                        disabled={downloaded() || downloadingId() === skill.id}
                        onClick={() => void download(skill)}
                      >
                        {downloaded()
                          ? t('skill.downloaded')
                          : downloadingId() === skill.id
                            ? t('skill.downloading')
                            : t('skill.download')}
                      </button>
                    </div>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>

        <Show when={!loading() && view() === 'downloaded'}>
          <div class="flex flex-col gap-2">
            <For
              each={filteredLocalSkills()}
              fallback={
                <div
                  class="py-12 text-center text-sm"
                  style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}
                >
                  {t('skill.noInstalled')}
                </div>
              }
            >
              {(skill, index) => (
                <div
                  class="animate-row-in flex items-center justify-between px-4 py-3 rounded-lg"
                  style={{
                    'animation-delay': `${(index() + 3) * 30}ms`,
                    background: 'rgba(var(--text-base-rgb),0.03)',
                    border: '1px solid var(--border-dim)',
                  }}
                >
                  <div class="flex-1 min-w-0">
                    <div class="flex items-center gap-2">
                      <span class="font-medium truncate">{skill.name}</span>
                      <Show when={skill.sourceUrl}>
                        <span class="text-[10px] px-1.5 py-0.5 rounded bg-pri-10 text-pri">
                          skills.sh
                        </span>
                      </Show>
                    </div>
                    <div
                      class="text-xs truncate mt-1"
                      style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                    >
                      {skill.description || skill.content}
                    </div>
                  </div>
                  <div class="flex gap-2 ml-3">
                    <Show when={skill.sourceUrl}>
                      <button class={btnBadge} onClick={() => void openSafeUrl(skill.sourceUrl!)}>
                        {t('skill.source')}
                      </button>
                    </Show>
                    <button class={btnBadge} onClick={() => setEditing({ ...skill })}>
                      {t('skill.edit')}
                    </button>
                    <button class={btnDangerOutline} onClick={() => void remove(skill.id)}>
                      {t('skill.remove')}
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>

        {/* npx discovery tab */}
        <Show when={view() === 'npx'}>
          <div class="animate-row-in flex flex-col gap-3" style={{ 'animation-delay': '30ms' }}>
            <Show
              when={!npxLoading()}
              fallback={
                <div
                  class="py-12 text-center text-sm"
                  style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}
                >
                  {t('skill.scanningNpx')}
                </div>
              }
            >
              <div class="flex flex-col gap-2">
                <For
                  each={npxSkills()}
                  fallback={
                    <div
                      class="py-12 text-center text-sm"
                      style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}
                    >
                      {t('skill.npxEmpty')}
                    </div>
                  }
                >
                  {(item) => (
                    <div
                      class="flex items-center justify-between px-4 py-3 rounded-lg"
                      style={{
                        background: 'rgba(var(--text-base-rgb),0.03)',
                        border: '1px solid var(--border-dim)',
                      }}
                    >
                      <div class="flex-1 min-w-0">
                        <div class="flex items-center gap-2">
                          <span class="font-medium truncate text-sm">{item.packageName}</span>
                          <span class="text-[10px] px-1.5 py-0.5 rounded bg-[rgba(var(--overlay-rgb),0.1)] text-[rgba(var(--text-base-rgb),0.5)]">
                            v{item.version}
                          </span>
                          <span class="text-[10px] px-1.5 py-0.5 rounded bg-pri-10 text-pri">
                            {item.sourceType === 'claude-skills-dir' ? 'Claude' : 'npm'}
                          </span>
                        </div>
                        <Show when={item.description}>
                          <div
                            class="text-xs truncate mt-1"
                            style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                          >
                            {item.description}
                          </div>
                        </Show>
                      </div>
                      <div class="flex gap-2 ml-3">
                        <Show
                          when={item.alreadyImported}
                          fallback={
                            <button
                              class={btnSecondarySm}
                              onClick={() => importNpx(item.packageName, item.sourcePath)}
                              disabled={npxImportingId() === item.packageName}
                            >
                              {npxImportingId() === item.packageName
                                ? t('skill.importing')
                                : t('skill.import')}
                            </button>
                          }
                        >
                          <span
                            class="text-xs px-2 py-1 rounded"
                            style={{
                              background: 'rgba(var(--text-base-rgb),0.05)',
                              color: 'rgba(var(--text-base-rgb),0.5)',
                            }}
                          >
                            {t('skill.imported')}
                          </span>
                          <button
                            class={btnBadge}
                            onClick={() => refreshNpx(`npx-${item.packageName}`)}
                            disabled={npxRefreshingId() === `npx-${item.packageName}`}
                          >
                            {npxRefreshingId() === `npx-${item.packageName}`
                              ? t('skill.refreshing')
                              : t('skill.refresh')}
                          </button>
                        </Show>
                      </div>
                    </div>
                  )}
                </For>
              </div>
            </Show>
          </div>
        </Show>
      </div>

      <Show when={editing()}>
        <div
          class="fixed inset-0 z-50 flex items-center justify-center p-6"
          style={{ background: 'rgba(0,0,0,0.6)', 'backdrop-filter': 'blur(8px)' }}
          onClick={(e) => e.target === e.currentTarget && setEditing(null)}
        >
          <div
            class="w-[640px] max-w-full max-h-[90vh] overflow-y-auto rounded-xl p-6 flex flex-col gap-4"
            style={{
              background: 'rgba(var(--surface-bg),0.98)',
              border: '1px solid var(--border-dim)',
            }}
          >
            <h3 class="text-base font-semibold">{t('skill.editTitle')}</h3>
            <label class="flex flex-col gap-1 text-xs">
              {t('skill.name')}
              <input
                class="px-3 py-2 rounded text-sm outline-none"
                style={{
                  background: 'rgba(var(--overlay-rgb),0.06)',
                  border: '1px solid var(--border-dim)',
                }}
                value={editing()!.name}
                onInput={(e) => updateField('name', e.currentTarget.value)}
              />
            </label>
            <label class="flex flex-col gap-1 text-xs">
              {t('skill.description')}
              <input
                class="px-3 py-2 rounded text-sm outline-none"
                style={{
                  background: 'rgba(var(--overlay-rgb),0.06)',
                  border: '1px solid var(--border-dim)',
                }}
                value={editing()!.description}
                onInput={(e) => updateField('description', e.currentTarget.value)}
              />
            </label>
            <label class="flex flex-col gap-1 text-xs">
              {t('skill.systemPrompt')}
              <textarea
                class="px-3 py-2 rounded text-sm outline-none min-h-[260px] resize-y font-mono"
                style={{
                  background: 'rgba(var(--overlay-rgb),0.06)',
                  border: '1px solid var(--border-dim)',
                }}
                value={editing()!.content}
                onInput={(e) => updateField('content', e.currentTarget.value)}
              />
            </label>
            <div class="flex justify-end gap-2">
              <button class={btnSecondarySm} onClick={() => setEditing(null)}>
                {t('skill.cancel')}
              </button>
              <button class={btnPrimaryOutlineSm} onClick={() => void save()}>
                {t('skill.save')}
              </button>
            </div>
          </div>
        </div>
      </Show>
    </div>
  );
};

export default SkillList;
