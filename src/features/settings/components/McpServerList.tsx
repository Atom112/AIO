import { Component, For, Show, createMemo, createSignal, onMount } from 'solid-js';
import {
  addMcpServer,
  checkMcpCatalogRuntime,
  installMcpCatalogServer,
  listMcpCatalogAll,
  listMcpServers,
  removeMcpServer,
  stopMcpServer,
  testMcpServerConnection,
} from '../../../core/api/mcp';
import { openSafeUrl } from '../../../core/utils/safeUrl';
import {
  datas,
  mcpServers,
  mcpServerStatus,
  saveSingleAssistantToBackend,
  setDatas,
  setMcpServers,
  setMcpServerStatus,
  startMcpServerAndRefresh,
  currentProjectId,
  currentProject,
  dismissProjectMcpServer,
  refreshMcpToolsCache,
} from '../../../core/store/store';
import type {
  McpCatalogDelivery,
  McpCatalogInstallRequest,
  McpCatalogServer,
  McpServerConfig,
} from '../../../core/types/mcp';
import { statusColor, statusLabel, transportLabel } from '../../../core/utils/mcp';
import Icon from '../../../shared/components/Icon';
import Dropdown from '../../../shared/components/Dropdown';
import {
  btnBadgeBar,
  btnDangerOutline,
  btnPrimaryOutlineSm,
  btnSecondary,
  btnSecondarySm,
  btnSuccessOutline,
  btnTabXs,
  tabActive,
} from '../../../shared/components/buttonStyles';
import McpServerDetail from './McpServerDetail';
import { createJsonCache } from '../../../core/utils/cache';
import { formatNumber, reportError, t } from '../../../core/i18n';

type ViewMode = 'market' | 'downloaded';

// Frontend render-cache for the catalog's default first page (empty search,
// limit 30): localStorage snapshot rendered synchronously on mount so the
// market opens instantly, mirroring the skills-market pattern. The backend
// already disk-caches registry pages (6h TTL); this layer removes the
// loading flash and the blocking wait on TTL expiry (stale-while-revalidate).
const CATALOG_CACHE_KEY = 'aio-mcp-catalog-cache-v1';
const CATALOG_CACHE_TTL_MS = 6 * 60 * 60 * 1000;

interface McpCatalogCache {
  updatedAt: number;
  servers: McpCatalogServer[];
  nextCursor?: string;
}

// 阶段4（设置样板收敛）: localStorage JSON cache via the shared factory
// (core/utils/cache) — read is parse-memoized, write swallows quota errors.
const catalogCache = createJsonCache<McpCatalogCache>(CATALOG_CACHE_KEY, (raw) => {
  if (!raw || typeof raw !== 'object') return null;
  const cache = raw as Partial<McpCatalogCache>;
  if (!cache.updatedAt || !Array.isArray(cache.servers)) return null;
  return cache as McpCatalogCache;
});

const McpServerList: Component = () => {
  const [view, setView] = createSignal<ViewMode>('market');
  const [catalog, setCatalog] = createSignal<McpCatalogServer[]>([]);
  // Client-side display window over the full table (search filters the whole
  // table instantly; the window only caps how many cards render at once)
  const [visibleCount, setVisibleCount] = createSignal(30);
  const [query, setQuery] = createSignal('');
  const [loading, setLoading] = createSignal(false);
  const [refreshing, setRefreshing] = createSignal(false);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [editingConfig, setEditingConfig] = createSignal<McpServerConfig | null>(null);
  const [installing, setInstalling] = createSignal<McpCatalogServer | null>(null);
  const [selectedDeliveryId, setSelectedDeliveryId] = createSignal('');
  const [installValues, setInstallValues] = createSignal<Record<string, string>>({});
  const [runtimeAvailable, setRuntimeAvailable] = createSignal(true);
  const [installingId, setInstallingId] = createSignal<string | null>(null);
  const [installScope, setInstallScope] = createSignal<'global' | 'project'>('global');
  const [error, setError] = createSignal<string | null>(null);
  // Ids living in the global config file — a merged-list id missing here is project-scoped
  const [globalIds, setGlobalIds] = createSignal<ReadonlySet<string>>(new Set());

  const loadLocal = async () => {
    const pid = currentProjectId();
    const [list, globalList] = await Promise.all([
      listMcpServers(pid),
      pid ? listMcpServers(null) : Promise.resolve(null),
    ]);
    setMcpServers(Object.fromEntries(list.map((server) => [server.id, server])));
    setGlobalIds(new Set((globalList ?? list).map((server) => server.id)));
  };

  const isProjectScoped = (id: string) => !!currentProjectId() && !globalIds().has(id);

  // The market now works on the FULL registry table (backend downloads every
  // page once and disk-caches it 6h): typing filters locally with zero network
  // round-trips; the refresh button is the only path that re-downloads.
  const loadCatalog = async (forceRefresh = false): Promise<boolean> => {
    // Only show the blocking spinner when there is nothing to render yet;
    // with cached data the refresh happens silently in the background.
    if (catalog().length === 0) setLoading(true);
    setError(null);
    try {
      const all = await listMcpCatalogAll(forceRefresh);
      setCatalog(all);
      // Persist a small head slice for the instant-render-on-mount path
      // (the full table can exceed the localStorage budget).
      catalogCache.write({
        updatedAt: Date.now(),
        servers: all.slice(0, 30),
      });
      return true;
    } catch (e) {
      setError(reportError('error.load', e));
      return false;
    } finally {
      setLoading(false);
    }
  };

  onMount(async () => {
    try {
      // Render the persisted snapshot synchronously: the market opens with
      // content immediately; a fresh cache skips the network entirely.
      const cache = catalogCache.read();
      const cacheIsFresh = !!cache && catalogCache.isFresh(cache.updatedAt, CATALOG_CACHE_TTL_MS);
      if (cache) {
        setCatalog(cache.servers);
      }
      await Promise.all([loadLocal(), cacheIsFresh ? Promise.resolve() : loadCatalog()]);
    } catch (e) {
      setError(reportError('error.load', e));
    }
  });

  const sortedServers = createMemo(() =>
    Object.values(mcpServers())
      .filter((s) => s.id !== '__aio-filesystem__')
      .sort((a, b) => a.displayName.localeCompare(b.displayName)),
  );
  const installedSourceIds = createMemo(
    () =>
      new Set(
        Object.values(mcpServers())
          .map((server) => server.fromCatalog?.sourceId)
          .filter(Boolean),
      ),
  );
  const filteredLocal = createMemo(() => {
    const keyword = query().trim().toLowerCase();
    if (!keyword) return sortedServers();
    return sortedServers().filter((server) =>
      `${server.displayName} ${server.fromCatalog?.sourceId ?? ''} ${transportLabel(server.transport)}`
        .toLowerCase()
        .includes(keyword),
    );
  });

  // Real-time local filter over the full registry table (no network per keystroke)
  const filteredCatalog = createMemo(() => {
    const keyword = query().trim().toLowerCase();
    if (!keyword) return catalog();
    return catalog().filter((server) =>
      `${server.displayName} ${server.name} ${server.description}`.toLowerCase().includes(keyword),
    );
  });
  const visibleCatalog = createMemo(() => filteredCatalog().slice(0, visibleCount()));
  const hasMoreCatalog = createMemo(() => filteredCatalog().length > visibleCount());

  const onQueryInput = (value: string) => {
    setQuery(value);
    setVisibleCount(30);
  };

  const resultCount = createMemo(() =>
    view() === 'market' ? filteredCatalog().length : filteredLocal().length,
  );
  const selectedDelivery = createMemo(() =>
    installing()?.deliveries.find((delivery) => delivery.id === selectedDeliveryId()),
  );

  const refresh = async () => {
    setRefreshing(true);
    setNotice(null);
    if (view() === 'downloaded') {
      try {
        await loadLocal();
      } catch (e) {
        setError(reportError('error.load', e));
      } finally {
        setRefreshing(false);
      }
      return;
    }
    const ok = await loadCatalog(true);
    setRefreshing(false);
    if (ok) {
      setNotice(t('mcp.refreshSuccess', { count: formatNumber(catalog().length) }));
      setTimeout(() => setNotice(null), 3000);
    }
  };

  const handleStart = async (id: string) => {
    try {
      await startMcpServerAndRefresh(id, currentProjectId());
    } catch (e) {
      setError(reportError('error.connection', e));
    }
  };

  const handleStop = async (id: string) => {
    try {
      await stopMcpServer(id);
      setMcpServerStatus({
        ...mcpServerStatus(),
        [id]: { id, status: 'disconnected', toolCount: 0, resourceCount: 0, promptCount: 0 },
      });
    } catch (e) {
      setError(reportError('error.generic', e));
    }
  };

  const handleRemove = async (id: string) => {
    if (!confirm(t('mcp.removeConfirm'))) return;
    try {
      await removeMcpServer(id, currentProjectId());
      const next = { ...mcpServers() };
      delete next[id];
      setMcpServers(next);
      // A pending trust confirmation must not outlive the deleted server
      dismissProjectMcpServer(id);
      // Drop the deleted server's tools from the display cache immediately
      void refreshMcpToolsCache();
      const affected = datas.assistants
        .filter((a) => a.mcpServerIds?.includes(id))
        .map((a) => a.id);
      for (const assistantId of affected) {
        setDatas(
          'assistants',
          (assistant) => assistant.id === assistantId,
          'mcpServerIds',
          (ids: string[] | undefined) => (ids ?? []).filter((serverId) => serverId !== id),
        );
      }
      await Promise.all(affected.map(saveSingleAssistantToBackend));
    } catch (e) {
      setError(reportError('error.save', e));
    }
  };

  const handleSave = async (config: McpServerConfig) => {
    try {
      await addMcpServer(config, currentProjectId());
      setMcpServers({ ...mcpServers(), [config.id]: config });
      setEditingConfig(null);
    } catch (e) {
      setError(reportError('error.save', e));
    }
  };

  const handleTest = async (config: McpServerConfig) => {
    try {
      const tools = await testMcpServerConnection(config);
      return { ok: true, tools };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  };

  const chooseDelivery = async (delivery: McpCatalogDelivery) => {
    setSelectedDeliveryId(delivery.id);
    setInstallValues(
      Object.fromEntries(delivery.inputs.map((input) => [input.name, input.defaultValue ?? ''])),
    );
    const available = await checkMcpCatalogRuntime(delivery.kind).catch(() => false);
    setRuntimeAvailable(available);
  };

  const openInstall = (server: McpCatalogServer) => {
    setInstalling(server);
    const preferred =
      server.deliveries.find((d) => d.kind === 'http') ??
      server.deliveries.find((d) => d.kind === 'npm') ??
      server.deliveries[0];
    if (preferred) void chooseDelivery(preferred);
  };

  const install = async () => {
    const server = installing();
    const delivery = selectedDelivery();
    if (!server || !delivery) return;
    const missing = delivery.inputs.find(
      (input) => input.required && !installValues()[input.name]?.trim(),
    );
    if (missing) {
      setError(t('mcp.requiredField', { name: missing.name }));
      return;
    }
    setInstallingId(server.id);
    setError(null);
    try {
      const values: Record<string, string> = {};
      const secrets: Record<string, string> = {};
      for (const input of delivery.inputs) {
        const value = installValues()[input.name] ?? '';
        (input.secret ? secrets : values)[input.name] = value;
      }
      const request: McpCatalogInstallRequest = {
        server,
        deliveryId: delivery.id,
        values,
        secrets,
        projectId: installScope() === 'project' ? currentProjectId() : null,
      };
      const config = await installMcpCatalogServer(request);
      setMcpServers({ ...mcpServers(), [config.id]: config });
      setInstalling(null);
      setView('downloaded');
      try {
        await startMcpServerAndRefresh(config.id, currentProjectId());
      } catch (e) {
        console.error('[mcp] first start failed:', e);
        setError(t('mcp.firstStartFailed'));
      }
    } catch (e) {
      setError(reportError('error.save', e));
    } finally {
      setInstallingId(null);
    }
  };

  return (
    <div class="flex flex-col p-6 gap-4" style={{ color: 'rgba(var(--text-base-rgb),0.88)' }}>
      <div
        class="flex items-center justify-between gap-3 flex-wrap animate-row-in"
        style={{ 'animation-delay': '30ms' }}
      >
        <div
          class="flex items-center gap-1 p-1 rounded-lg"
          style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
        >
          <button
            class={btnTabXs}
            classList={{ [tabActive]: view() === 'market' }}
            onClick={() => setView('market')}
          >
            {t('mcp.market')}
          </button>
          <button
            class={btnTabXs}
            classList={{ [tabActive]: view() === 'downloaded' }}
            onClick={() => setView('downloaded')}
          >
            {t('mcp.downloaded', { count: formatNumber(sortedServers().length) })}
          </button>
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
              onInput={(event) => onQueryInput(event.currentTarget.value)}
              placeholder={t('mcp.search')}
            />
          </div>
          <button
            type="button"
            class={btnBadgeBar}
            disabled={refreshing()}
            onClick={() => void refresh()}
          >
            <Show when={refreshing()} fallback={<Icon name="refresh" size={11} />}>
              <Icon name="spinner" size={11} class="animate-spin" />
            </Show>
            {refreshing() ? t('common.loading') : t('common.refresh')}
          </button>
        </div>
      </div>

      {/* Market status: exact result count + transient refresh feedback */}
      <Show when={view() === 'market' || notice()}>
        <div
          class="flex items-center gap-3 text-[10px] -mt-2"
          style={{ color: 'rgba(var(--text-base-rgb),0.35)' }}
        >
          <Show when={view() === 'market'}>
            <span>{t('mcp.results', { count: formatNumber(resultCount()) })}</span>
          </Show>
          <Show when={notice()}>
            <span class="text-success">{notice()}</span>
          </Show>
        </div>
      </Show>

      <Show when={error()}>
        <div
          class="px-3 py-2 rounded-md text-sm"
          style={{ background: 'rgba(255,77,77,0.1)', color: 'var(--color-danger)' }}
        >
          {error()}{' '}
          <button class="ml-3 underline" onClick={() => setError(null)}>
            {t('common.close')}
          </button>
        </div>
      </Show>

      <div class="min-h-0">
        <Show when={loading()}>
          <div
            class="py-16 flex items-center justify-center text-sm"
            style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
          >
            {t('mcp.loadingRegistry')}
          </div>
        </Show>

        <Show when={!loading() && view() === 'market'}>
          <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
            <For
              each={visibleCatalog()}
              fallback={
                <div
                  class="col-span-full py-12 text-center text-sm"
                  style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}
                >
                  {t('mcp.noMatch')}
                </div>
              }
            >
              {(server, index) => {
                const installed = () => installedSourceIds().has(server.name);
                return (
                  <div
                    class="flex flex-col gap-3 rounded-xl p-4 animate-row-in"
                    style={{
                      background: 'rgba(var(--text-base-rgb),0.035)',
                      border: '1px solid var(--border-dim)',
                      'animation-delay': `${(index() + 2) * 30}ms`,
                    }}
                  >
                    <div class="flex items-start justify-between gap-3">
                      <div class="min-w-0">
                        <div class="font-semibold truncate">{server.displayName}</div>
                        <div
                          class="text-[11px] font-mono truncate mt-1"
                          style={{ color: 'rgba(var(--primary-rgb),0.85)' }}
                        >
                          {server.name}
                        </div>
                      </div>
                      <Show when={server.version}>
                        <span
                          class="text-[10px] px-2 py-1 rounded shrink-0"
                          style={{ background: 'rgba(var(--text-base-rgb),0.06)' }}
                        >
                          v{server.version}
                        </span>
                      </Show>
                    </div>
                    <p
                      class="text-xs leading-relaxed line-clamp-3 min-h-[3rem]"
                      style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}
                    >
                      {server.description || t('mcp.noDescription')}
                    </p>
                    <div class="flex items-center gap-1 flex-wrap">
                      <For each={server.deliveries}>
                        {(delivery) => (
                          <span class="text-[10px] px-1.5 py-0.5 rounded bg-pri-10 text-pri">
                            {delivery.label}
                          </span>
                        )}
                      </For>
                    </div>
                    <div class="flex items-center justify-between gap-3">
                      <button
                        class="text-[11px] hover:underline"
                        style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                        disabled={!server.repositoryUrl && !server.websiteUrl}
                        onClick={() => void openSafeUrl(server.repositoryUrl || server.websiteUrl)}
                      >
                        {t('mcp.detail.officialRegistry')}
                      </button>
                      <button
                        class={installed() ? btnSuccessOutline : btnSecondarySm}
                        disabled={installed() || installingId() === server.id}
                        onClick={() => openInstall(server)}
                      >
                        {installed()
                          ? t('skill.installed')
                          : installingId() === server.id
                            ? t('mcp.installing')
                            : t('mcp.install')}
                      </button>
                    </div>
                  </div>
                );
              }}
            </For>
          </div>
          <Show when={hasMoreCatalog()}>
            <div class="flex justify-center py-5">
              <button class={btnSecondary} onClick={() => setVisibleCount((c) => c + 30)}>
                {t('mcp.loadMore')}
              </button>
            </div>
          </Show>
        </Show>

        <Show when={view() === 'downloaded'}>
          <div class="flex flex-col gap-2">
            <For
              each={filteredLocal()}
              fallback={
                <div
                  class="py-12 text-center text-sm"
                  style={{ color: 'rgba(var(--text-base-rgb),0.4)' }}
                >
                  {t('mcp.noInstalled')}
                </div>
              }
            >
              {(config) => {
                const status = () => mcpServerStatus()[config.id]?.status ?? 'disconnected';
                return (
                  <div
                    class="flex items-center justify-between px-4 py-3 rounded-lg"
                    style={{
                      background: 'rgba(var(--text-base-rgb),0.03)',
                      border: '1px solid var(--border-dim)',
                    }}
                  >
                    <div class="flex-1 min-w-0">
                      <div class="flex items-center gap-2">
                        <span class="font-medium truncate">{config.displayName || config.id}</span>
                        <span
                          class="px-1.5 py-0.5 rounded text-[10px]"
                          style={{
                            background: `${statusColor(status())}22`,
                            color: statusColor(status()),
                          }}
                        >
                          {statusLabel(status())}
                        </span>
                        <Show when={config.fromCatalog}>
                          <span class="text-[10px] px-1.5 py-0.5 rounded bg-pri-10 text-pri">
                            Registry
                          </span>
                        </Show>
                        <Show when={isProjectScoped(config.id)}>
                          <span
                            class="text-[10px] px-1.5 py-0.5 rounded"
                            style={{
                              background: 'rgba(var(--text-base-rgb),0.07)',
                              color: 'rgba(var(--text-base-rgb),0.55)',
                            }}
                          >
                            {t('mcp.scopeBadgeProject')}
                          </span>
                        </Show>
                      </div>
                      <div
                        class="text-xs truncate mt-1"
                        style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                      >
                        {transportLabel(config.transport)}
                        {status() === 'connected'
                          ? ` · ${t('mcp.toolsCount', { count: formatNumber(mcpServerStatus()[config.id]?.toolCount ?? 0) })}`
                          : ''}
                      </div>
                    </div>
                    <div class="flex items-center gap-2 ml-3">
                      <Show when={status() !== 'connected' && status() !== 'connecting'}>
                        <button
                          class={btnSuccessOutline}
                          onClick={() => void handleStart(config.id)}
                        >
                          {t('mcp.start')}
                        </button>
                      </Show>
                      <Show when={status() === 'connected'}>
                        <button class={btnDangerOutline} onClick={() => void handleStop(config.id)}>
                          {t('mcp.stop')}
                        </button>
                      </Show>
                      <button
                        class={btnSecondarySm}
                        onClick={() => setEditingConfig({ ...config })}
                      >
                        {t('common.edit')}
                      </button>
                      <button class={btnDangerOutline} onClick={() => void handleRemove(config.id)}>
                        {t('common.delete')}
                      </button>
                    </div>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>
      </div>

      <Show when={installing()}>
        <div
          class="fixed inset-0 z-50 flex items-center justify-center p-6 bg-black/25"
          onClick={(event) => event.target === event.currentTarget && setInstalling(null)}
        >
          <div
            class="w-[620px] max-w-full max-h-[90vh] overflow-y-auto rounded-xl p-6 flex flex-col gap-4"
            style={{
              background: 'var(--dialog-bg)',
              'backdrop-filter': 'var(--popup-blur)',
              border: '1px solid var(--border-dim)',
            }}
          >
            <div>
              <h3 class="font-semibold">
                {t('mcp.installTitle', { name: installing()!.displayName })}
              </h3>
              <p class="text-xs mt-1" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
                {t('mcp.securityNotice')}
              </p>
            </div>
            <label class="flex flex-col gap-1 text-xs">
              {t('mcp.installMethod')}
              <Dropdown
                variant="ghost"
                class="w-full"
                value={selectedDeliveryId()}
                onChange={(id) => {
                  const delivery = installing()!.deliveries.find((item) => item.id === id);
                  if (delivery) void chooseDelivery(delivery);
                }}
                options={installing()!.deliveries.map((delivery) => ({
                  value: delivery.id,
                  label: delivery.label,
                }))}
              />
            </label>
            {/* Install scope (mirrors the skills market): global is the default so a
                catalog install never silently writes into the repo's .aio/ */}
            <Show when={currentProjectId()}>
              <label class="flex flex-col gap-1 text-xs">
                {t('mcp.installScope')}
                <Dropdown
                  variant="ghost"
                  class="w-full"
                  value={installScope()}
                  onChange={(v) => setInstallScope(v === 'project' ? 'project' : 'global')}
                  options={[
                    { value: 'global', label: t('mcp.scopeGlobal') },
                    {
                      value: 'project',
                      label: t('mcp.scopeProject', { name: currentProject()?.name ?? '' }),
                    },
                  ]}
                />
              </label>
            </Show>
            <Show when={selectedDelivery()?.kind !== 'http' && !runtimeAvailable()}>
              <div
                class="px-3 py-2 rounded text-xs"
                style={{ background: 'rgba(250,204,21,0.12)', color: 'var(--color-warn)' }}
              >
                {selectedDelivery()?.kind === 'npm'
                  ? t('mcp.runtimeMissingNpm')
                  : t('mcp.runtimeMissingUvx')}
              </div>
            </Show>
            <Show when={selectedDelivery()}>
              <div
                class="px-3 py-2 rounded font-mono text-xs break-all"
                style={{
                  background: 'rgba(var(--overlay-rgb),0.05)',
                  color: 'rgba(var(--text-base-rgb),0.6)',
                }}
              >
                {selectedDelivery()!.kind === 'http'
                  ? selectedDelivery()!.url
                  : `${selectedDelivery()!.command} ${selectedDelivery()!.args.join(' ')}`}
              </div>
              <For each={selectedDelivery()!.inputs}>
                {(input) => (
                  <label class="flex flex-col gap-1 text-xs">
                    <span>
                      {input.name}
                      {input.required ? ' *' : ''}
                    </span>
                    <input
                      type={input.secret ? 'password' : 'text'}
                      class="px-3 py-2 rounded-lg text-sm outline-none"
                      style={{
                        background: 'rgba(var(--overlay-rgb),0.06)',
                        border: '1px solid var(--border-dim)',
                      }}
                      value={installValues()[input.name] ?? ''}
                      placeholder={input.description || input.defaultValue}
                      onInput={(event) =>
                        setInstallValues({
                          ...installValues(),
                          [input.name]: event.currentTarget.value,
                        })
                      }
                    />
                  </label>
                )}
              </For>
            </Show>
            <div class="flex justify-end gap-2">
              <button class={btnSecondarySm} onClick={() => setInstalling(null)}>
                {t('common.cancel')}
              </button>
              <button
                class={btnPrimaryOutlineSm}
                disabled={installingId() !== null || !runtimeAvailable()}
                onClick={() => void install()}
              >
                {installingId() ? t('mcp.installing') : t('mcp.installAndStart')}
              </button>
            </div>
          </div>
        </div>
      </Show>

      <Show when={editingConfig()}>
        <McpServerDetail
          config={editingConfig()!}
          isNew={false}
          onSave={handleSave}
          onCancel={() => setEditingConfig(null)}
          onTest={handleTest}
        />
      </Show>
    </div>
  );
};

export default McpServerList;
