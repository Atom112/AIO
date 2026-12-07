/**
 * LocalModelMarket - the standalone "local model market" settings sub-page
 * (route /settings/local-models) for downloading GGUF chat models without a browser.
 *
 * - Discovery: HuggingFace + ModelScope merged rankings (download counts), search-first,
 *   classified by parameter-size segments; hardware-fit models are floated to the top
 *   - Download: one quant-family (all shards) at a time with pause / resume / cancel and
 *   progress events; finished models are registered into the selected local engine
 *   (llama.cpp / Ollama) via providerConfigs, exactly like the manual file import
 * - Icons: rows reuse the lobehub provider logos (same source as the online model list)
 * - Persistence: market query results cached in localStorage (6h TTL, stale-while-revalidate,
 *   same pattern as the skill market); hardware profile cached at module level
 */
import {
  Component,
  createEffect,
  createMemo,
  createSignal,
  For,
  Show,
  onMount,
  onCleanup,
} from 'solid-js';
import { listen } from '@tauri-apps/api/event';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import Icon from '../../../shared/components/Icon';
import {
  btnDangerOutline,
  btnSecondarySm,
  btnTabXs,
  tabActive,
} from '../../../shared/components/buttonStyles';
import { t, formatNumber } from '../../../core/i18n';
import { formatSize } from '../../../core/utils/format';
import { openSafeUrl } from '../../../core/utils/safeUrl';
import { getLogo } from '../../../core/utils/modelLogo';
import { compareQuant, pickDefaultQuant, quantLabel } from '../utils/quantPick';
import { LOCAL_ENGINE_PROVIDERS, type ProviderConfig } from '../../../core/utils/models';
import { providerConfigs, setProviderConfigs } from '../../../core/store/store';
import { saveProviderConfigs } from '../../../core/api/providers';
import { EVENTS } from '../../../core/api/events';
import {
  localModelCancelDownload,
  localModelDelete,
  localModelDownload,
  localModelHardwareProfile,
  localModelHfTokenGet,
  localModelHfTokenSet,
  localModelInstalledList,
  localModelMarketFiles,
  localModelMarketList,
  localModelPauseDownload,
  localModelsGetDir,
  localModelsSetDir,
} from '../../../core/api/localModel';
// Shared localStorage JSON cache factory (settings boilerplate convergence)
import { createJsonCache } from '../../../core/utils/cache';
// Download-source preference persistence goes through the domain API (no raw localStorage)
import { loadDownloadSourcePref, saveDownloadSourcePref } from '../../../core/store/ui-prefs';
import type {
  DownloadSource,
  HardwareProfile,
  InstalledLocalModel,
  MarketFile,
  MarketModel,
} from '../../../core/api/localModel';

// v3: per-source cache buckets ("auto" / "huggingface" / "modelscope" prefixes);
// bumped to invalidate lists cached while the ModelScope PascalCase deserialization
// bug produced empty rows
const MARKET_CACHE_KEY = 'aio-local-model-market-cache-v3';
const MARKET_CACHE_TTL_MS = 6 * 60 * 60 * 1000;

interface MarketCacheEntry {
  models: MarketModel[];
  failedSources: string[];
  cachedAt: number;
}
interface MarketCache {
  updatedAt: number;
  queries: Record<string, MarketCacheEntry>;
}

/** Cache bucket key: source + query, so each source keeps an independent list */
function cacheKeyFor(source: DownloadSource, queryKey: string): string {
  return `${source}::${queryKey}`;
}

// The FE-17 hand-rolled parse-memo + read/write pair is replaced by the shared
// factory (core/utils/cache) — same single-parse semantics, one implementation
// for all three market pages (settings boilerplate convergence).
const marketCache = createJsonCache<MarketCache>(MARKET_CACHE_KEY, (raw) => {
  if (!raw || typeof raw !== 'object') return null;
  const cache = raw as Partial<MarketCache>;
  if (!cache.updatedAt || !cache.queries) return null;
  return cache as MarketCache;
});

function readMarketCache(): MarketCache | null {
  return marketCache.read();
}

function writeMarketCache(key: string, entry: MarketCacheEntry) {
  const cache = marketCache.read() ?? { updatedAt: 0, queries: {} };
  cache.queries[key] = entry;
  marketCache.write({ ...cache, updatedAt: Date.now() });
}

// Hardware profile never changes at runtime: cache at module level so switching
// settings tabs / providers never re-probes.
const [cachedHardware, setCachedHardware] = createSignal<HardwareProfile | null>(null);

// Download source preference: persisted via the ui-prefs domain API (no raw localStorage)
const [dlSource, setDlSource] = createSignal<DownloadSource>(loadDownloadSourcePref());
const selectSource = (s: DownloadSource) => {
  setDlSource(s);
  saveDownloadSourcePref(s);
};

/** One downloadable quant-family (a single file, or all shards of a split GGUF). */
interface FileGroup {
  /** Install folder / modelId (family stem, e.g. "Qwen3-14B-Q4_K_M") */
  id: string;
  display: string;
  files: MarketFile[];
  totalSize: number;
  complete: boolean;
}

const SHARD_RE = /^(.*)-(\d{5})-of-(\d{5})\.gguf$/i;

function buildFileGroups(files: MarketFile[]): FileGroup[] {
  const families = new Map<string, MarketFile[]>();
  for (const f of files) {
    const base = f.name.split('/').pop() ?? f.name;
    const m = base.match(SHARD_RE);
    if (m) {
      const list = families.get(m[1]) ?? [];
      list.push(f);
      families.set(m[1], list);
    } else {
      const key = base.replace(/\.gguf$/i, '');
      const list = families.get(key) ?? [];
      list.push(f);
      families.set(key, list);
    }
  }
  const groups: FileGroup[] = [];
  for (const [id, list] of families) {
    list.sort((a, b) => a.name.localeCompare(b.name));
    const first = list[0];
    const base = first.name.split('/').pop() ?? first.name;
    const m = base.match(SHARD_RE);
    // Split GGUF: complete only when every shard 1..N is present
    const complete = m ? list.length >= parseInt(m[3], 10) : true;
    groups.push({
      id,
      display: m ? `${id}.gguf` : base,
      files: list,
      totalSize: list.reduce((s, f) => s + f.size, 0),
      complete,
    });
  }
  // Complete families first, then by quant preference: the top row of the expanded list is
  // exactly the family the collapsed one-click button downloads (utils/quantPick).
  groups.sort((a, b) => {
    if (a.complete !== b.complete) return a.complete ? -1 : 1;
    return compareQuant(a.id, b.id);
  });
  return groups;
}

/** Parameter-size segments (total params, memory-fit oriented); labels are literal i18n
 *  keys. The leading "installed" segment shows the downloaded-models list instead of the
 *  market list (its test never matches market rows). */
const SEGMENTS: ReadonlyArray<{
  id: string;
  label:
    | 'provider.localModelMarket.segInstalled'
    | 'provider.localModelMarket.segAll'
    | 'provider.localModelMarket.segU1'
    | 'provider.localModelMarket.seg1to3'
    | 'provider.localModelMarket.seg3to7'
    | 'provider.localModelMarket.seg7to14'
    | 'provider.localModelMarket.seg14to32'
    | 'provider.localModelMarket.seg32plus';
  test: (b: number | null) => boolean;
}> = [
  {
    id: 'installed',
    label: 'provider.localModelMarket.segInstalled',
    test: () => false,
  },
  { id: 'all', label: 'provider.localModelMarket.segAll', test: () => true },
  { id: 'u1', label: 'provider.localModelMarket.segU1', test: (b) => b !== null && b <= 1 },
  {
    id: '1-3',
    label: 'provider.localModelMarket.seg1to3',
    test: (b) => b !== null && b > 1 && b <= 3,
  },
  {
    id: '3-7',
    label: 'provider.localModelMarket.seg3to7',
    test: (b) => b !== null && b > 3 && b <= 7,
  },
  {
    id: '7-14',
    label: 'provider.localModelMarket.seg7to14',
    test: (b) => b !== null && b > 7 && b <= 14,
  },
  {
    id: '14-32',
    label: 'provider.localModelMarket.seg14to32',
    test: (b) => b !== null && b > 14 && b <= 32,
  },
  { id: '32plus', label: 'provider.localModelMarket.seg32plus', test: (b) => b !== null && b > 32 },
];

/** Engines that can load GGUF files (the market registers finished models into one of them). */
const GGUF_ENGINES = LOCAL_ENGINE_PROVIDERS.filter((p) => p.allowModelFileSelection);

const LocalModelMarket: Component = () => {
  /**
   * Target engines for registration (llama.cpp / Ollama), multi-selectable: the GGUF on
   * disk is shared, so one download can serve both engines. Download proxy follows the
   * first selected engine provider that has a proxy configured.
   */
  const [engineIds, setEngineIds] = createSignal<Set<string>>(
    new Set(GGUF_ENGINES.map((e) => e.id)),
  );
  const toggleEngine = (id: string) => {
    setEngineIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  const [query, setQuery] = createSignal('');
  const [debouncedQuery, setDebouncedQuery] = createSignal('');
  const [segment, setSegment] = createSignal('all');
  const [models, setModels] = createSignal<MarketModel[]>([]);
  const [failedSources, setFailedSources] = createSignal<string[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal('');
  const [expandedId, setExpandedId] = createSignal<string | null>(null);
  /** model id -> download id of its in-flight (or paused) quant-family download */
  const [activeDownload, setActiveDownload] = createSignal<Record<string, string>>({});
  const [fileGroups, setFileGroups] = createSignal<Record<string, FileGroup[]>>({});
  const [filesLoading, setFilesLoading] = createSignal<Record<string, boolean>>({});
  const [filesError, setFilesError] = createSignal<Record<string, string>>({});
  const [progress, setProgress] = createSignal<
    Record<string, { file: string; downloaded: number; total: number; source: string }>
  >({});
  const [downloading, setDownloading] = createSignal<Record<string, boolean>>({});
  const [pausedIds, setPausedIds] = createSignal<Record<string, boolean>>({});
  /** One-second button flashes replacing status text lines (cancel / download done) */
  const [flashIds, setFlashIds] = createSignal<Record<string, 'cancelled' | 'done'>>({});
  const flash = (id: string, kind: 'cancelled' | 'done') => {
    setFlashIds((prev) => ({ ...prev, [id]: kind }));
    setTimeout(() => {
      setFlashIds((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    }, 1000);
  };
  const [installed, setInstalled] = createSignal<InstalledLocalModel[]>([]);
  const [installDir, setInstallDir] = createSignal('');
  // Editable directory input (applied on save; mirrors the embedding page's install-dir card)
  const [dirInput, setDirInput] = createSignal('');
  const [savingDir, setSavingDir] = createSignal(false);
  const [tokenInput, setTokenInput] = createSignal('');
  const [tokenSaved, setTokenSaved] = createSignal(false);
  const [notice, setNotice] = createSignal('');

  /** Provider logo (lobehub) for a market row: org table first, then model-name rules */
  const rowLogo = (m: MarketModel) => getLogo(m.org, m.name);

  const engineProxyUrl = () => {
    for (const e of engineIds()) {
      const p = providerConfigs()[e]?.proxyUrl;
      if (p) return p;
    }
    return undefined;
  };

  /**
   * Registers a downloaded model into every selected engine provider (the same shape as
   * the manual GGUF import on the provider detail page: localModelPaths + enabledModels).
   */
  const registerModel = async (modelId: string, entryPath: string) => {
    for (const pid of engineIds()) {
      const def = GGUF_ENGINES.find((p) => p.id === pid);
      const cfgs = providerConfigs();
      const cur = cfgs[pid];
      const next: ProviderConfig = {
        ...(cur ?? {
          id: pid,
          enabled: false,
          displayName: def?.name ?? pid,
          apiUrl: def?.defaultApiUrl ?? '',
          apiKey: '',
          enabledModels: [],
          isCustom: true,
          customModelIds: [],
        }),
        id: pid,
        enabled: true,
        enabledModels: (cur?.enabledModels ?? []).includes(modelId)
          ? cur!.enabledModels
          : [...(cur?.enabledModels ?? []), modelId],
        localModelPaths: { ...(cur?.localModelPaths ?? {}), [modelId]: entryPath },
      };
      const map = { ...cfgs, [pid]: next };
      const file = { version: 2, updatedAt: String(Date.now()), providers: map };
      await saveProviderConfigs(file);
      setProviderConfigs(map);
    }
  };

  const hardware = () => cachedHardware();
  /** Whether a model's parameter size fits the hardware recommendation. */
  const fitsHardware = (m: MarketModel) => {
    const h = hardware();
    if (!h || m.paramsB === null) return false;
    return m.paramsB <= h.recommendedParamsB && m.paramsB >= h.recommendedParamsB / 3;
  };

  const queryKey = () => debouncedQuery().trim().toLowerCase() || 'default';

  /** The cache entry for the currently selected source + query. */
  const currentEntry = () => readMarketCache()?.queries[cacheKeyFor(dlSource(), queryKey())];

  /**
   * Fetches the market for one source and writes caches for every platform the response
   * carries: an "auto" response includes the raw per-platform lists, so one call
   * refreshes all three cache buckets (auto / huggingface / modelscope).
   */
  const fetchMarket = async (source: DownloadSource, queryText: string) => {
    const key = queryText.trim().toLowerCase() || 'default';
    const resp = await localModelMarketList(queryText.trim(), 50, source);
    writeMarketCache(cacheKeyFor(source, key), {
      models: resp.models,
      failedSources: resp.failedSources,
      cachedAt: Date.now(),
    });
    if (resp.hfModels) {
      writeMarketCache(cacheKeyFor('huggingface', key), {
        models: resp.hfModels,
        failedSources: resp.failedSources.filter((s) => s === 'huggingface'),
        cachedAt: Date.now(),
      });
    }
    if (resp.msModels) {
      writeMarketCache(cacheKeyFor('modelscope', key), {
        models: resp.msModels,
        failedSources: resp.failedSources.filter((s) => s === 'modelscope'),
        cachedAt: Date.now(),
      });
    }
  };

  /** Renders the currently selected source's cache entry (if present). */
  const applyDisplay = () => {
    const entry = currentEntry();
    if (entry) {
      setModels(entry.models);
      setFailedSources(entry.failedSources);
    }
    return entry;
  };

  const loadMarket = async (source: DownloadSource, queryText: string, silent: boolean) => {
    if (!silent) setLoading(true);
    setError('');
    try {
      await fetchMarket(source, queryText);
      applyDisplay();
    } catch (e) {
      if (!silent) setError(String(e));
    } finally {
      if (!silent) setLoading(false);
    }
  };

  /**
   * Manual refresh: always fetches "auto" (both platforms in one call, each source's
   * cache updated), then renders the currently selected source's fresh list —
   * switching sources afterwards is instant.
   */
  const refreshAll = async () => {
    setLoading(true);
    setError('');
    try {
      await fetchMarket('auto', debouncedQuery());
      applyDisplay();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };

  // Debounced search: typing re-queries after 500ms
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  const onQueryInput = (value: string) => {
    setQuery(value);
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => setDebouncedQuery(value), 500);
  };
  onCleanup(() => {
    if (searchTimer) clearTimeout(searchTimer);
  });

  // Source / query change re-applies that source's cache; stale-while-revalidate
  // (a fresh cache skips the network; the background refresh covers only the
  // selected source, segment filtering is client-side)
  createEffect(() => {
    void queryKey();
    void dlSource();
    const entry = applyDisplay();
    const fresh = entry && Date.now() - entry.cachedAt < MARKET_CACHE_TTL_MS;
    if (fresh) return;
    void loadMarket(dlSource(), debouncedQuery(), true);
  });

  const refreshInstalled = async () => {
    try {
      setInstalled(await localModelInstalledList());
    } catch {
      /* non-fatal */
    }
  };

  onMount(() => {
    if (!cachedHardware()) {
      localModelHardwareProfile()
        .then(setCachedHardware)
        .catch(() => {});
    }
    void localModelsGetDir()
      .then((dir) => {
        setInstallDir(dir);
        setDirInput(dir);
      })
      .catch(() => {});
    void localModelHfTokenGet()
      .then((tok) => setTokenInput(tok ?? ''))
      .catch(() => {});
    void refreshInstalled();
  });

  const visibleModels = createMemo(() => {
    const segId = segment();
    const seg = SEGMENTS.find((s) => s.id === segId);
    const list = seg ? models().filter((m) => seg.test(m.paramsB)) : models();
    // Hardware-fit models float to the top (the recommendation row zone); the profile is
    // hoisted out of the comparator so no signal read happens inside the sort callback.
    const h = cachedHardware();
    const fit = (m: MarketModel): number =>
      h &&
      m.paramsB !== null &&
      m.paramsB <= h.recommendedParamsB &&
      m.paramsB >= h.recommendedParamsB / 3
        ? 0
        : 1;
    return [...list].sort((a, b) => fit(a) - fit(b));
  });

  /** Loads a model's file groups (once); returns null when the listing fails. */
  const ensureGroups = async (m: MarketModel): Promise<FileGroup[] | null> => {
    const existing = fileGroups()[m.id];
    if (existing) return existing;
    setFilesLoading((prev) => ({ ...prev, [m.id]: true }));
    setFilesError((prev) => ({ ...prev, [m.id]: '' }));
    try {
      const sources: Array<{ source: string; repo: string | null }> = [
        { source: 'modelscope', repo: m.msRepo },
        { source: 'huggingface', repo: m.hfRepo },
      ];
      const results = await Promise.all(
        sources
          .filter((s) => s.repo)
          .map((s) => localModelMarketFiles(s.source, s.repo!).catch(() => null)),
      );
      const all = results.flatMap((r) => r ?? []);
      if (all.length === 0) {
        setFilesError((prev) => ({
          ...prev,
          [m.id]: t('provider.localModelMarket.noFiles'),
        }));
        return null;
      }
      // Merge by lowercase file name (same file may exist on both platforms)
      const byName = new Map<string, MarketFile>();
      for (const f of all) {
        const key = f.name.toLowerCase();
        const existingFile = byName.get(key);
        if (!existingFile || f.size > existingFile.size) byName.set(key, f);
      }
      const groups = buildFileGroups([...byName.values()]);
      setFileGroups((prev) => ({ ...prev, [m.id]: groups }));
      return groups;
    } finally {
      setFilesLoading((prev) => ({ ...prev, [m.id]: false }));
    }
  };

  const toggleExpand = async (m: MarketModel) => {
    if (expandedId() === m.id) {
      setExpandedId(null);
      return;
    }
    setExpandedId(m.id);
    await ensureGroups(m);
  };

  // The collapsed row shows WHICH quant the one-click button will fetch, which needs the
  // repo's file list. Prefetch it when a row scrolls into view (concurrency 2: one
  // prefetch hits both platforms' listing endpoints) instead of firing all ~50 rows at
  // once — the list is small and the click path would request the same thing anyway.
  const PREFETCH_LIMIT = 2;
  let prefetchRunning = 0;
  const prefetchWaiters: Array<() => void> = [];
  const acquirePrefetchSlot = () =>
    new Promise<void>((resolve) => {
      const take = () => {
        if (prefetchRunning < PREFETCH_LIMIT) {
          prefetchRunning += 1;
          resolve();
        } else {
          prefetchWaiters.push(take);
        }
      };
      take();
    });
  const releasePrefetchSlot = () => {
    prefetchRunning -= 1;
    prefetchWaiters.shift()?.();
  };
  const prefetchGroups = async (m: MarketModel) => {
    if (fileGroups()[m.id] || filesLoading()[m.id]) return;
    await acquirePrefetchSlot();
    try {
      if (!fileGroups()[m.id] && !filesLoading()[m.id]) await ensureGroups(m);
    } catch {
      /* prefetch is best-effort: the click path retries */
    } finally {
      releasePrefetchSlot();
    }
  };

  const pct = (id: string) => {
    const p = progress()[id];
    if (!p || p.total <= 0) return 0;
    return Math.min(100, Math.round((p.downloaded / p.total) * 100));
  };

  const downloadGroup = async (m: MarketModel, g: FileGroup) => {
    if (!g.complete) return;
    const id = g.id;
    setActiveDownload((prev) => ({ ...prev, [m.id]: id }));
    setDownloading((prev) => ({ ...prev, [id]: true }));
    setPausedIds((prev) => ({ ...prev, [id]: false }));
    setProgress((prev) => ({ ...prev, [id]: { file: '', downloaded: 0, total: 0, source: '' } }));
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen(EVENTS.localModelDownloadProgress, (ev) => {
        const p = ev.payload as {
          id?: string;
          file?: string;
          downloaded?: number;
          total?: number;
          source?: string;
          done?: boolean;
        };
        if (!p || p.id !== id) return;
        if (p.done) {
          setProgress((prev) => {
            const next = { ...prev };
            delete next[id];
            return next;
          });
          return;
        }
        setProgress((prev) => ({
          ...prev,
          [id]: {
            file: p.file ?? '',
            downloaded: p.downloaded ?? 0,
            total: p.total ?? 0,
            source: p.source ?? '',
          },
        }));
      });
      const outcome = await localModelDownload({
        id,
        hfRepo: m.hfRepo,
        msRepo: m.msRepo,
        files: g.files.map((f) => ({ name: f.name, size: f.size })),
        proxyUrl: engineProxyUrl(),
        source: dlSource(),
      });
      await refreshInstalled();
      if (outcome.status === 'ok' && outcome.entryPath) {
        await registerModel(id, outcome.entryPath);
        flash(id, 'done');
      } else if (outcome.status === 'paused') {
        // The row already switches to the [resume][cancel] layout: a visible state change
        setPausedIds((prev) => ({ ...prev, [id]: true }));
      } else {
        flash(id, 'cancelled');
      }
    } catch (e) {
      setNotice(t('provider.localModelMarket.downloadFail', { error: String(e) }));
    } finally {
      unlisten?.();
      setDownloading((prev) => ({ ...prev, [id]: false }));
      setProgress((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    }
  };

  /** Row-level one-click download: fetches the file list if needed and downloads the
   *  preferred quant-family (utils/quantPick — the same family the row's chip shows). */
  const downloadDefault = async (m: MarketModel) => {
    const groups = await ensureGroups(m);
    if (!groups) {
      setNotice(filesError()[m.id] || t('provider.localModelMarket.noFiles'));
      return;
    }
    const g = pickDefaultQuant(groups);
    if (!g) {
      // Every family is missing shards (broken upstream repo): say so instead of no-op
      setNotice(t('provider.localModelMarket.noFiles'));
      return;
    }
    await downloadGroup(m, g);
  };

  const pauseDownload = (id: string) => {
    void localModelPauseDownload(id);
  };

  const cancelDownload = async (id: string) => {
    // Flash immediately so the visible cancel button flips to "cancelled" while the
    // in-flight download winds down; the outcome branch re-flashes after it settles.
    flash(id, 'cancelled');
    const wasActive = downloading()[id];
    try {
      await localModelCancelDownload(id);
    } catch {
      /* ignore */
    }
    if (!wasActive) {
      setPausedIds((prev) => ({ ...prev, [id]: false }));
    }
  };

  const removeInstalled = async (m: InstalledLocalModel) => {
    if (!window.confirm(t('provider.localModelMarket.deleteConfirm', { name: m.id }))) return;
    try {
      await localModelDelete(m.id);
      await refreshInstalled();
    } catch (e) {
      setNotice(t('provider.localModelMarket.deleteFail', { error: String(e) }));
    }
  };

  /** Folder picker fills the input only; the change applies on save (embedding-page flow). */
  const pickDir = async () => {
    try {
      const dir = await openDialog({ directory: true, multiple: false });
      if (dir && typeof dir === 'string') setDirInput(dir);
    } catch {
      /* user cancelled */
    }
  };

  /** Applies the typed directory (backend migrates models + rewrites provider paths). */
  const saveDir = async () => {
    setSavingDir(true);
    try {
      const effective = await localModelsSetDir(dirInput().trim());
      setInstallDir(effective);
      setDirInput(effective);
      await refreshInstalled();
    } catch (e) {
      setNotice(t('provider.localModelMarket.dirSaveFail', { error: String(e) }));
    } finally {
      setSavingDir(false);
    }
  };

  /** Restores the default directory immediately (same as clearing + saving). */
  const resetDir = async () => {
    setSavingDir(true);
    try {
      const effective = await localModelsSetDir('');
      setInstallDir(effective);
      setDirInput(effective);
      await refreshInstalled();
    } catch (e) {
      setNotice(t('provider.localModelMarket.dirSaveFail', { error: String(e) }));
    } finally {
      setSavingDir(false);
    }
  };

  const saveToken = async () => {
    try {
      await localModelHfTokenSet(tokenInput().trim());
      setTokenSaved(true);
      setTimeout(() => setTokenSaved(false), 2000);
    } catch (e) {
      setNotice(t('provider.localModelMarket.tokenSaveFail', { error: String(e) }));
    }
  };

  const renderModelRow = (m: MarketModel, index: () => number) => {
    const groups = () => fileGroups()[m.id] ?? [];
    /** The family the collapsed one-click button will download (null until the list loads) */
    const defaultGroup = createMemo(() => pickDefaultQuant(groups()));
    const isExpanded = () => expandedId() === m.id;
    const filesErr = () => filesError()[m.id];
    // Row-level download state: the active quant-family download of this model
    const activeId = () => activeDownload()[m.id];
    const rowFlash = () => (activeId() ? flashIds()[activeId()!] : undefined);
    const isDownloading = () => (activeId() ? !!downloading()[activeId()!] : false);
    const isPaused = () => (activeId() ? !!pausedIds()[activeId()!] : false);
    const dlProgress = () => (activeId() ? progress()[activeId()!] : undefined);
    const rowPct = () => (activeId() ? pct(activeId()!) : 0);
    /** Resume the paused download (or fall back to the default quant) */
    const resumeRow = async () => {
      const g = groups().find((x) => x.id === activeId());
      if (g) await downloadGroup(m, g);
      else await downloadDefault(m);
    };
    // Load the quant list once the row is near the viewport, so the chip below shows the
    // real default without the user having to expand the row first.
    let rowEl: HTMLDivElement | undefined;
    onMount(() => {
      const el = rowEl;
      if (!el) return;
      if (typeof IntersectionObserver === 'undefined') {
        void prefetchGroups(m);
        return;
      }
      const io = new IntersectionObserver(
        (entries) => {
          if (!entries.some((e) => e.isIntersecting)) return;
          io.disconnect();
          void prefetchGroups(m);
        },
        { rootMargin: '400px 0px' },
      );
      io.observe(el);
      onCleanup(() => io.disconnect());
    });
    return (
      <div
        ref={rowEl}
        class="rounded-[10px] border border-[rgba(var(--border-rgb),0.05)] bg-[rgba(var(--overlay-rgb),0.02)] animate-row-in"
        style={{ 'animation-delay': (index() + 1) * 30 + 'ms' }}
      >
        <div class="flex items-center gap-3 px-3 py-2.5">
          {/* Left: expandable info area (click toggles the quant list) */}
          <button
            type="button"
            class="flex items-center gap-3 grow min-w-0 text-left"
            onClick={() => void toggleExpand(m)}
          >
            <div class="flex items-center justify-center w-9 h-9 rounded-lg bg-white border border-[rgba(var(--border-rgb),0.85)] shadow-[0_1px_3px_rgba(0,0,0,0.15)] overflow-hidden shrink-0">
              {rowLogo(m) ? (
                <img src={rowLogo(m)!} alt={m.org} class="w-5 h-5 object-contain" />
              ) : (
                <span class="font-bold text-[15px]" style={{ color: 'var(--color-dark-700)' }}>
                  {(m.org || m.name).charAt(0).toUpperCase()}
                </span>
              )}
            </div>
            <div class="grow min-w-0">
              <div class="flex items-center gap-2 flex-wrap">
                <span class="text-[13px] text-[rgba(var(--text-base-rgb),0.85)] font-medium truncate">
                  {m.name}
                </span>
                <Show when={m.paramsB !== null}>
                  <span class="px-1 py-0.5 rounded bg-[rgba(var(--overlay-rgb),0.1)] text-[10px] shrink-0 font-mono">
                    {m.paramsB}B
                  </span>
                </Show>
                <Show when={fitsHardware(m)}>
                  <span class="px-1 py-0.5 rounded bg-pri-20 text-pri text-[10px] shrink-0">
                    {t('provider.localModelMarket.hwFit')}
                  </span>
                </Show>
                <Show when={m.license}>
                  <span
                    class="px-1 py-0.5 rounded text-[10px] shrink-0"
                    style={{ background: 'rgba(var(--text-base-rgb),0.08)' }}
                  >
                    {m.license}
                  </span>
                </Show>
              </div>
              <div class="text-[10px] mt-0.5" style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
                {m.org}
                <Show when={m.chineseName}>
                  <span class="ml-1.5">{m.chineseName}</span>
                </Show>
                <span class="ml-1.5 opacity-70">
                  {formatNumber(m.downloads)} {t('provider.localModelMarket.downloads')}
                </span>
                <For each={m.sources}>
                  {(s) => (
                    <span class="ml-1.5 opacity-70">
                      {s === 'huggingface' ? 'HuggingFace' : 'ModelScope'}
                    </span>
                  )}
                </For>
              </div>
              <Show when={dlProgress()}>
                <div class="flex flex-col gap-1 mt-1.5">
                  <div class="h-1 w-full overflow-hidden rounded bg-[rgba(var(--overlay-rgb),0.1)]">
                    <div
                      class="h-1 rounded bg-pri transition-[width] duration-200"
                      style={{ width: rowPct() + '%' }}
                    />
                  </div>
                  <div
                    class="text-right text-[10px]"
                    style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                  >
                    {t('provider.localModelMarket.downloadingPct', {
                      file: dlProgress()!.file.split('/').pop() ?? '',
                      pct: String(rowPct()),
                      source: dlProgress()!.source,
                    })}
                  </div>
                </div>
              </Show>
            </div>
            <Show when={filesLoading()[m.id]}>
              <Icon name="spinner" size={12} class="animate-spin shrink-0" />
            </Show>
            {/* Affordance for the inline quant list (the row body is the expand toggle) */}
            <Icon
              name="chevron-down"
              size={13}
              class="shrink-0 transition-transform duration-200"
              classList={{ 'rotate-180': isExpanded() }}
            />
          </button>
          {/* Right: download controls (one download per row at a time); status outcomes are
              expressed as one-second button flashes instead of status text lines */}
          <div class="flex items-center gap-1.5 shrink-0">
            {/* Shows WHICH quant the one-click button fetches (one family, never all of
                them) as soon as the file list is known — no expand needed */}
            <Show when={!isDownloading() && defaultGroup()}>
              <span
                class="text-[10px] font-mono shrink-0 whitespace-nowrap"
                style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                title={defaultGroup()!
                  .files.map((f) => f.name)
                  .join('\n')}
              >
                {quantLabel(defaultGroup()!.id)}
                <span class="mx-1 opacity-60">·</span>
                {formatSize(defaultGroup()!.totalSize)}
              </span>
            </Show>
            <Show
              when={!isDownloading()}
              fallback={
                <>
                  <button
                    type="button"
                    class={btnSecondarySm}
                    onClick={() => activeId() && pauseDownload(activeId()!)}
                  >
                    <Icon name="pause" size={12} />
                    {t('provider.localModelMarket.pause')}
                  </button>
                  <button
                    type="button"
                    class={btnSecondarySm}
                    onClick={() => activeId() && void cancelDownload(activeId()!)}
                  >
                    <Icon name="x" size={12} />
                    {rowFlash() === 'cancelled'
                      ? t('provider.localModelMarket.flashCancelled')
                      : t('common.cancel')}
                  </button>
                </>
              }
            >
              <button
                type="button"
                class={btnSecondarySm}
                classList={{ 'text-green-400/80': rowFlash() === 'done' }}
                disabled={isDownloading()}
                onClick={() => void (isPaused() ? resumeRow() : downloadDefault(m))}
              >
                <Show
                  when={rowFlash() === undefined}
                  fallback={<Icon name={rowFlash() === 'done' ? 'check-circle' : 'x'} size={12} />}
                >
                  <Icon name={isPaused() ? 'play' : 'download'} size={12} />
                </Show>
                {rowFlash() === 'done'
                  ? t('provider.localModelMarket.flashDone')
                  : rowFlash() === 'cancelled'
                    ? t('provider.localModelMarket.flashCancelled')
                    : isPaused()
                      ? t('provider.localModelMarket.resume')
                      : t('provider.localModelMarket.download')}
              </button>
              <Show when={isPaused()}>
                <button
                  type="button"
                  class={btnSecondarySm}
                  onClick={() => activeId() && void cancelDownload(activeId()!)}
                >
                  <Icon name="x" size={12} />
                  {rowFlash() === 'cancelled'
                    ? t('provider.localModelMarket.flashCancelled')
                    : t('common.cancel')}
                </button>
              </Show>
            </Show>
          </div>
        </div>
        <Show when={isExpanded()}>
          <div class="px-3 pb-3 space-y-1.5">
            <Show when={filesErr()}>
              <div class="text-[11px] text-red-300/80">{filesErr()}</div>
            </Show>
            <For each={groups()}>
              {(g) => {
                const isInstalled = () => installed().some((i) => i.id === g.id);
                const isDownloading = () => downloading()[g.id];
                return (
                  <div class="flex items-center gap-2 px-3 py-2 rounded-lg bg-[rgba(var(--overlay-rgb),0.03)] border border-[rgba(var(--border-rgb),0.06)] flex-wrap">
                    <span class="text-[11px] text-[rgba(var(--text-base-rgb),0.75)] font-mono truncate grow min-w-[120px] max-w-full">
                      {g.display}
                      <Show when={!g.complete}>
                        <span class="ml-1.5 text-red-300/80">
                          {t('provider.localModelMarket.incompleteShards')}
                        </span>
                      </Show>
                    </span>
                    <Show when={defaultGroup()?.id === g.id}>
                      <span class="px-1 py-0.5 rounded bg-pri-20 text-pri text-[10px] shrink-0">
                        {t('provider.localModelMarket.recommendedQuant')}
                      </span>
                    </Show>
                    <span
                      class="text-[10px] shrink-0"
                      style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                    >
                      {formatSize(g.totalSize)}
                    </span>
                    <div class="flex items-center gap-1.5 shrink-0">
                      <Show
                        when={!isInstalled()}
                        fallback={
                          <span class="text-[11px] text-green-400/70">
                            {t('provider.localModelMarket.installed')}
                          </span>
                        }
                      >
                        <button
                          type="button"
                          class={btnSecondarySm}
                          disabled={!g.complete || isDownloading()}
                          onClick={() => void downloadGroup(m, g)}
                        >
                          <Show
                            when={!isDownloading()}
                            fallback={<Icon name="spinner" size={12} class="animate-spin" />}
                          >
                            <Icon name="download" size={12} />
                          </Show>
                          {isDownloading()
                            ? t('provider.localModelMarket.downloading')
                            : t('provider.localModelMarket.download')}
                        </button>
                      </Show>
                    </div>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>
      </div>
    );
  };

  return (
    <div class="flex flex-col p-6 gap-4" style={{ color: 'rgba(var(--text-base-rgb),0.88)' }}>
      {/* Hardware recommendation banner and refresh share one row; the banner takes the
          remaining width and wraps onto its own line only on narrow viewports. */}
      <div class="animate-row-in flex items-center gap-3 flex-wrap">
        <Show when={hardware()}>
          <div
            class="flex items-center gap-2 px-3 py-2 rounded-lg border grow min-w-[240px]"
            style={{
              background: 'rgba(var(--primary-rgb),0.08)',
              'border-color': 'rgba(var(--primary-rgb),0.25)',
            }}
          >
            <Icon name="cpu" size={14} class="text-pri shrink-0" />
            <span class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.75)' }}>
              {t('provider.localModelMarket.hwBanner', {
                params: String(hardware()!.recommendedParamsB),
                cpu: hardware()!.cpuBrand,
                gpu: hardware()!.gpuName ?? t('provider.localModelMarket.noDiscreteGpu'),
                ram: formatSize(hardware()!.totalRamBytes),
              })}
            </span>
          </div>
        </Show>
        <button
          type="button"
          class={btnSecondarySm + ' shrink-0 ml-auto'}
          disabled={loading()}
          onClick={() => void refreshAll()}
        >
          <Show when={loading()} fallback={<Icon name="refresh" size={12} />}>
            <Icon name="spinner" size={12} class="animate-spin" />
          </Show>
          {loading() ? t('provider.localModelMarket.refreshing') : t('common.refresh')}
        </button>
      </div>

      {/* Config card: engine multi-select (one download serves all selected engines),
          download source, optional HF token — embedding-page card style. The stored token
          is never cleared when its row hides; switching back restores it. */}
      <div class="bg-[rgba(var(--overlay-rgb),0.03)] rounded-xl border border-[var(--border-dim)] p-4 shrink-0 animate-row-in">
        <div class="flex items-center gap-3 flex-wrap">
          <span
            class="text-[11px] w-[80px] shrink-0"
            style={{ color: 'rgba(var(--text-base-rgb),0.65)' }}
          >
            {t('provider.localModelMarket.engineLabel')}
          </span>
          <div
            class="flex items-center gap-1 p-1 rounded-lg"
            style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
          >
            <For each={GGUF_ENGINES}>
              {(e) => (
                <button
                  class={btnTabXs + ' inline-flex items-center gap-1'}
                  classList={{ [tabActive]: engineIds().has(e.id) }}
                  onClick={() => toggleEngine(e.id)}
                >
                  <Show when={engineIds().has(e.id)}>
                    <Icon name="check-circle" size={11} />
                  </Show>
                  {e.name}
                </button>
              )}
            </For>
          </div>
        </div>
        <div class="flex items-center gap-3 flex-wrap mt-2.5">
          <span
            class="text-[11px] w-[80px] shrink-0"
            style={{ color: 'rgba(var(--text-base-rgb),0.65)' }}
          >
            {t('provider.localModelMarket.sourceLabel')}
          </span>
          <div
            class="flex items-center gap-1 p-1 rounded-lg"
            style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
          >
            <For
              each={
                [
                  ['auto', 'provider.localModelMarket.sourceAuto'],
                  ['modelscope', 'provider.localModelMarket.sourceModelscope'],
                  ['huggingface', 'provider.localModelMarket.sourceHuggingface'],
                ] as const
              }
            >
              {([value, label]) => (
                <button
                  class={btnTabXs}
                  classList={{ [tabActive]: dlSource() === value }}
                  onClick={() => selectSource(value)}
                >
                  {t(label)}
                </button>
              )}
            </For>
          </div>
        </div>
        <Show when={dlSource() !== 'modelscope'}>
          <div class="flex items-center gap-3 flex-wrap mt-2.5">
            <span
              class="text-[11px] w-[80px] shrink-0"
              style={{ color: 'rgba(var(--text-base-rgb),0.65)' }}
            >
              {t('provider.localModelMarket.tokenLabel')}
            </span>
            <input
              type="password"
              class="grow min-w-[120px] px-3 py-2 bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg text-[rgba(var(--text-base-rgb),0.88)] text-xs placeholder:text-[rgba(var(--text-base-rgb),0.35)] focus:outline-none focus:border-pri-50 font-mono"
              value={tokenInput()}
              onInput={(e) => setTokenInput(e.currentTarget.value)}
              placeholder={t('provider.localModelMarket.tokenPlaceholder')}
            />
            <button type="button" class={btnSecondarySm} onClick={() => void saveToken()}>
              <Show when={tokenSaved()}>
                <Icon name="check-circle" size={12} />
              </Show>
              {t('common.save')}
            </button>
            <button
              type="button"
              class={btnSecondarySm}
              onClick={() => void openSafeUrl('https://huggingface.co/settings/tokens')}
            >
              {t('provider.localModelMarket.getToken')}
            </button>
          </div>
        </Show>
      </div>

      {/* Download directory: embedding-page install-dir card style */}
      <div class="bg-[rgba(var(--overlay-rgb),0.03)] rounded-xl border border-[var(--border-dim)] p-4 shrink-0 animate-row-in">
        <div class="flex items-center justify-between gap-3 mb-2">
          <div class="text-sm text-[rgb(var(--text-base-rgb))] font-medium">
            {t('provider.localModelMarket.dirLabel')}
          </div>
          <Icon name="folder" size={18} class="text-[rgba(var(--text-base-rgb),0.35)] shrink-0" />
        </div>
        <div class="flex items-center gap-2">
          <input
            type="text"
            class="flex-1 min-w-0 px-3 py-2 bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg text-[rgba(var(--text-base-rgb),0.88)] text-xs placeholder:text-[rgba(var(--text-base-rgb),0.35)] focus:outline-none focus:border-pri-50"
            placeholder={installDir()}
            value={dirInput()}
            onInput={(e) => setDirInput(e.currentTarget.value)}
          />
          <button type="button" class={btnSecondarySm} onClick={() => void pickDir()}>
            {t('provider.localModelMarket.dirBrowse')}
          </button>
          <button
            type="button"
            class={btnSecondarySm}
            disabled={savingDir()}
            onClick={() => void resetDir()}
          >
            {t('provider.localModelMarket.resetDir')}
          </button>
          <button
            type="button"
            class={btnSecondarySm}
            disabled={savingDir() || dirInput() === installDir()}
            onClick={() => void saveDir()}
          >
            {t('common.save')}
          </button>
        </div>
      </div>

      <div class="shrink-0 border-t" style={{ 'border-color': 'var(--border-dim)' }} />

      {/* Search + parameter segments */}
      <div class="flex items-center gap-3 flex-wrap shrink-0">
        <div class="relative">
          <Icon
            name="search"
            size={13}
            class="absolute left-2.5 top-1/2 -translate-y-1/2 text-[rgba(var(--text-base-rgb),0.5)] pointer-events-none"
          />
          <input
            class="w-[240px] max-w-full bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-md text-[rgb(var(--text-base-rgb))] transition-[border-color,background,box-shadow] duration-200 placeholder:text-[rgba(var(--text-base-rgb),0.4)] hover:border-[rgba(var(--border-rgb),0.14)] focus:outline-none pl-8 pr-3 py-1.5 text-xs"
            value={query()}
            onInput={(e) => onQueryInput(e.currentTarget.value)}
            placeholder={t('provider.localModelMarket.searchPlaceholder')}
          />
        </div>
        <div
          class="flex items-center gap-1 p-1 rounded-lg"
          style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
        >
          <For each={SEGMENTS}>
            {(s) => (
              <button
                class={btnTabXs}
                classList={{ [tabActive]: segment() === s.id }}
                onClick={() => setSegment(s.id)}
              >
                {t(s.label)}
              </button>
            )}
          </For>
        </div>
      </div>

      <Show when={failedSources().length > 0}>
        <div class="text-[10px] text-amber-300/70">
          {t('provider.localModelMarket.partialSources', {
            sources: failedSources().join(', '),
          })}
        </div>
      </Show>
      <Show when={error()}>
        <div class="text-[11px] text-red-300/80">{error()}</div>
      </Show>
      <Show when={notice()}>
        <div class="text-[11px] text-green-400/70">{notice()}</div>
      </Show>

      {/* Model list (fills the remaining height): the "installed" segment renders the
          downloaded-models list; other segments render market rows that expand inline */}
      <Show
        when={segment() === 'installed'}
        fallback={
          <Show
            when={visibleModels().length > 0}
            fallback={
              <div class="text-xs text-[rgba(var(--text-base-rgb),0.55)] py-4 text-center">
                {loading()
                  ? t('provider.localModelMarket.loading')
                  : t('provider.localModelMarket.empty')}
              </div>
            }
          >
            <div class="space-y-1.5 pr-1">
              <For each={visibleModels()}>{renderModelRow}</For>
            </div>
          </Show>
        }
      >
        <Show
          when={installed().length > 0}
          fallback={
            <div class="text-xs text-[rgba(var(--text-base-rgb),0.55)] py-4 text-center">
              {t('provider.localModelMarket.installedEmpty')}
            </div>
          }
        >
          <div class="space-y-1.5 pr-1">
            <For each={installed()}>
              {(m) => (
                <div class="flex items-center gap-2 px-3 py-2 rounded-lg bg-[rgba(var(--overlay-rgb),0.03)] border border-[rgba(var(--border-rgb),0.06)]">
                  <Icon name="file" size={13} />
                  <span class="flex-1 text-[11px] text-[rgba(var(--text-base-rgb),0.75)] font-mono truncate">
                    {m.id}
                  </span>
                  <span
                    class="text-[10px] shrink-0"
                    style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                  >
                    {formatSize(m.sizeBytes)}
                  </span>
                  <button
                    type="button"
                    class={btnDangerOutline}
                    onClick={() => void removeInstalled(m)}
                  >
                    {t('common.delete')}
                  </button>
                </div>
              )}
            </For>
          </div>
        </Show>
      </Show>
    </div>
  );
};

export default LocalModelMarket;
