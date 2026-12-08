/**
 * Provider list page (lobehub v2)
 * Route: /settings/ (nested-route default page)
 *
 * Layout:
 * 1. Top: local model management block (migrated from ProviderSettings.tsx, logic unchanged)
 * 2. Middle: catalog metadata stats (provider/model/version)
 * 3. Bottom: provider list (catalog + custom), each row opens its detail page
 *
 * Data flow:
 * - Provider list: catalog.providers + custom entries from providerConfigs
 * - Inline toggles on rows: only flip the `enabled` flag; detailed config lives on the ProviderDetail page
 * - Saving: writes the whole providerConfigs map (same as ProviderDetail)
 */
import { Component, createSignal, For, Show, onMount, createMemo } from 'solid-js';
import { saveProviderMap } from '../../../core/api/providers';
import Icon from '../../../shared/components/Icon';
import Switch from '../../../shared/components/Switch';
// Shared toast state + bubble (settings boilerplate convergence)
import { ToastBubble, useToast } from '../../../shared/components/Toast';
import {
  btnBadge,
  btnDangerOutline,
  btnPrimaryOutline,
  btnSecondary,
  btnSecondarySm,
} from '../../../shared/components/buttonStyles';
import {
  providerConfigs,
  setProviderConfigs,
  modelsCatalog,
  modelsCatalogGeneratedAt,
  reloadCatalogIntoStore,
  providerShowAll,
  persistProviderShowAll,
} from '../../../core/store/store';
import {
  updateModelsCatalog,
  formatRelativeTime,
  searchProviders,
  LOCAL_ENGINE_PROVIDERS,
  isLocalEngineProvider,
  type LocalEngineProvider,
} from '../../../core/utils/models';
import { featuredProviderRank, isFeaturedProvider } from '../../../core/utils/providerFeatured';
import { getProviderLogo } from '../../../core/utils/modelLogo';
import type { ProviderConfig, ProviderMeta } from '../../../core/utils/models';
import { formatNumber, reportError, t } from '../../../core/i18n';

// ============== Catalog stats + sync ==============

const CatalogStats: Component = () => {
  const [updating, setUpdating] = createSignal(false);
  const [result, setResult] = createSignal<{ ok: boolean; msg: string } | null>(null);

  const handleSync = async () => {
    setUpdating(true);
    setResult(null);
    try {
      const r = await updateModelsCatalog();
      if (r.success) {
        await reloadCatalogIntoStore();
        setResult({
          ok: true,
          msg: t('provider.syncSuccess', { count: formatNumber(r.modelCount) }),
        });
      } else {
        console.error('[catalog] sync failed:', r.error);
        setResult({ ok: false, msg: r.error ?? t('common.failed') });
      }
    } catch {
      setResult({ ok: false, msg: t('error.connection') });
    }
    setUpdating(false);
    setTimeout(() => setResult(null), 3000);
  };

  return (
    <div
      class="settings-card mb-4 p-4 flex items-center justify-end animate-row-in"
      style={{ 'animation-delay': '30ms' }}
    >
      <div class="flex items-center gap-3">
        <Show when={result()}>
          <span
            class="text-[10px]"
            classList={{
              'text-green-300': result()!.ok,
              'text-red-300': !result()!.ok,
            }}
          >
            {result()!.msg}
          </span>
        </Show>
        <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.4)]">
          {t('provider.updatedAt', { time: formatRelativeTime(modelsCatalogGeneratedAt()) })}
        </span>
        <button type="button" class={btnBadge} onClick={handleSync} disabled={updating()}>
          <Show when={updating()} fallback={<Icon name="refresh" size={11} />}>
            <Icon name="spinner" size={11} class="animate-spin" />
          </Show>
          {updating() ? t('provider.syncing') : t('provider.sync')}
        </button>
      </div>
    </div>
  );
};

interface ProviderListProps {
  /** Opens the provider detail inline (the settings page no longer has sub-routes). */
  onOpenProvider: (providerId: string) => void;
}

const ProviderList: Component<ProviderListProps> = (props) => {
  const openProvider = (providerId: string) => props.onOpenProvider(providerId);

  const [search, setSearch] = createSignal('');
  // Shared toast state (settings boilerplate convergence)
  const { toast, showToast } = useToast();

  const [showAddCustom, setShowAddCustom] = createSignal(false);
  const [newCustomName, setNewCustomName] = createSignal('');
  const [newCustomUrl, setNewCustomUrl] = createSignal('');
  const [catalogReady, setCatalogReady] = createSignal(false);

  onMount(async () => {
    if (!modelsCatalog()) await reloadCatalogIntoStore();
    setCatalogReady(true);
  });

  /** Custom providers from user config (local engine ids excluded -- engine entries are rendered by the "Local inference engines" section above, avoiding duplicate rows at the end of the list) */
  const customProviders = createMemo(() => {
    return Object.values(providerConfigs()).filter(
      (c) => c.isCustom && !isLocalEngineProvider(c.id),
    );
  });

  /** Every catalog provider (local engine suppliers excluded; rendered separately) */
  const catalogProviders = createMemo(() => {
    const c = modelsCatalog();
    if (!c) return [] as ProviderMeta[];
    return c.providers.filter((p) => !isLocalEngineProvider(p.id));
  });

  /** Catalog providers matching the search box (search always covers the full catalog) */
  const filteredCatalog = createMemo(() => {
    const c = modelsCatalog();
    if (!c) return [] as ProviderMeta[];
    const matched = searchProviders(c, search()).filter((p) => !isLocalEngineProvider(p.id));
    // A search must never be limited by the featured collapse; without one, the
    // list defaults to featured providers plus anything the user already configured.
    if (search().trim() || providerShowAll()) return matched;
    const cfgs = providerConfigs();
    return matched.filter((p) => isFeaturedProvider(p.id) || !!cfgs[p.id]);
  });

  /** Providers the collapsed view hides (not featured and not configured yet). */
  const hiddenCatalogCount = createMemo(() => {
    const cfgs = providerConfigs();
    return catalogProviders().filter((p) => !isFeaturedProvider(p.id) && !cfgs[p.id]).length;
  });

  /** Searched catalog providers, enabled first, then curated featured order */
  const sortedCatalog = createMemo(() => {
    const providers = filteredCatalog();
    const cfgs = providerConfigs();
    const enabled: ProviderMeta[] = [];
    const disabled: ProviderMeta[] = [];
    for (const p of providers) {
      (cfgs[p.id]?.enabled ? enabled : disabled).push(p);
    }
    const byFeaturedThenName = (a: ProviderMeta, b: ProviderMeta) => {
      const rank = featuredProviderRank(a.id) - featuredProviderRank(b.id);
      return rank !== 0 ? rank : a.name.localeCompare(b.name);
    };
    enabled.sort(byFeaturedThenName);
    disabled.sort(byFeaturedThenName);
    return { enabled, disabled };
  });

  /** Custom providers alphabetically sorted, enabled first */
  const sortedCustom = createMemo(() => {
    const providers = customProviders();
    const enabled = providers.filter((c) => c.enabled);
    const disabled = providers.filter((c) => !c.enabled);
    const byName = (a: ProviderConfig, b: ProviderConfig) =>
      a.displayName.localeCompare(b.displayName);
    enabled.sort(byName);
    disabled.sort(byName);
    return { enabled, disabled };
  });

  /** Generic persistence: writes the providers map to disk */
  const persist = async (next: Record<string, ProviderConfig>, okMsg?: string) => {
    try {
      await saveProviderMap(next);
      setProviderConfigs(next);
      if (okMsg) {
        showToast(okMsg, true, 2000);
      }
    } catch (e) {
      showToast(reportError('error.save', e), false);
    }
  };

  /** Toggle: writes to disk immediately, no save button needed */
  const toggleEnabled = (id: string, currentVal: boolean) => {
    const next = { ...providerConfigs() };
    const cur = next[id];
    if (cur) {
      next[id] = { ...cur, enabled: !currentVal };
    } else {
      const meta = modelsCatalog()?.providers.find((p: ProviderMeta) => p.id === id);
      next[id] = {
        id,
        enabled: !currentVal,
        displayName: meta?.name ?? id,
        apiUrl: '',
        apiKey: '',
        enabledModels: [],
        isCustom: false,
        customModelIds: [],
      };
    }
    persist(next);
  };

  const addCustomProvider = () => {
    const name = newCustomName().trim();
    const url = newCustomUrl().trim();
    if (!name || !url) return alert(t('provider.requiredNameUrl'));
    const id =
      'custom-' +
      name
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .slice(0, 32);
    if (providerConfigs()[id]) return alert(t('provider.duplicate'));
    const newCfg: ProviderConfig = {
      id,
      enabled: true,
      displayName: name,
      apiUrl: url,
      apiKey: '',
      enabledModels: [],
      isCustom: true,
      customModelIds: [],
      proxyUrl: undefined,
      fetchedModels: undefined,
    };
    const next = { ...providerConfigs(), [id]: newCfg };
    saveProviderMap(next)
      .then(() => {
        setProviderConfigs(next);
        setShowAddCustom(false);
        setNewCustomName('');
        setNewCustomUrl('');
        showToast(t('provider.customAdded', { name }), true, 2000);
      })
      .catch((e) => alert(reportError('error.save', e)));
  };

  const removeCustomProvider = async (id: string) => {
    if (
      !confirm(
        t('provider.deleteCustomConfirm', { name: providerConfigs()[id]?.displayName ?? id }),
      )
    )
      return;
    const next = { ...providerConfigs() };
    delete next[id];
    try {
      await saveProviderMap(next);
      setProviderConfigs(next);
    } catch (e) {
      alert(reportError('error.save', e));
    }
  };

  return (
    <div class="pr-1">
      <CatalogStats />

      {/* Search */}
      <div
        class="mb-3 flex items-center gap-2.5 animate-row-in"
        style={{ 'animation-delay': '60ms' }}
      >
        <div class="relative flex-1">
          <Icon
            name="search"
            size={14}
            class="absolute left-3 top-1/2 -translate-y-1/2 text-[rgba(var(--text-base-rgb),0.5)] pointer-events-none"
          />
          <input
            type="text"
            placeholder={t('provider.search')}
            class="bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg text-[rgb(var(--text-base-rgb))] transition-[border-color,background,box-shadow] duration-200 placeholder:text-[rgba(var(--text-base-rgb),0.4)] hover:border-[rgba(var(--border-rgb),0.14)] focus:outline-none w-full pl-9 pr-3 py-1.5 text-sm"
            value={search()}
            onInput={(e) => setSearch(e.currentTarget.value)}
          />
        </div>
        <button type="button" class={btnSecondarySm} onClick={() => setShowAddCustom(true)}>
          {t('provider.addCustom')}
        </button>
      </div>

      {/* Custom provider modal */}
      <Show when={showAddCustom()}>
        <div
          class="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur"
          style={{ animation: 'modalOverlayIn 0.2s ease forwards' }}
          onClick={() => setShowAddCustom(false)}
        >
          <div
            class="bg-[rgba(var(--surface-bg),0.85)] border border-[rgba(var(--border-rgb),0.08)] rounded-2xl shadow-[0_20px_60px_rgba(0,0,0,0.55)] p-6 w-[440px] max-w-[90%]"
            style={{
              'backdrop-filter': 'blur(30px) saturate(180%)',
              animation: 'modalIn 0.25s cubic-bezier(0.2, 0.8, 0.2, 1) forwards',
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <h3 class="text-lg font-bold text-[rgb(var(--text-base-rgb))] mb-1">
              {t('provider.addCustom')}
            </h3>
            <p class="text-xs text-[rgba(var(--text-base-rgb),0.65)] mb-5">
              {t('provider.customDescription')}
            </p>
            <div class="mb-3">
              <label class="block text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold mb-1.5">
                {t('provider.displayName')}
              </label>
              <input
                type="text"
                class="bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg text-[rgb(var(--text-base-rgb))] transition-[border-color,background,box-shadow] duration-200 placeholder:text-[rgba(var(--text-base-rgb),0.4)] hover:border-[rgba(var(--border-rgb),0.14)] focus:outline-none w-full px-3 py-2 text-sm"
                placeholder="My OpenAI Gateway"
                value={newCustomName()}
                onInput={(e) => setNewCustomName(e.currentTarget.value)}
              />
            </div>
            <div class="mb-5">
              <label class="block text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold mb-1.5">
                {t('provider.apiUrlLabel')}
              </label>
              <input
                type="text"
                class="bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg text-[rgb(var(--text-base-rgb))] transition-[border-color,background,box-shadow] duration-200 placeholder:text-[rgba(var(--text-base-rgb),0.4)] hover:border-[rgba(var(--border-rgb),0.14)] focus:outline-none w-full px-3 py-2 text-sm font-mono"
                placeholder="https://my-gateway.example.com/v1"
                value={newCustomUrl()}
                onInput={(e) => setNewCustomUrl(e.currentTarget.value)}
              />
            </div>
            <div class="flex justify-end gap-2">
              <button
                type="button"
                class={btnSecondary}
                onClick={() => {
                  setShowAddCustom(false);
                  setNewCustomName('');
                  setNewCustomUrl('');
                }}
              >
                {t('common.cancel')}
              </button>
              <button type="button" class={btnPrimaryOutline} onClick={addCustomProvider}>
                {t('common.add')}
              </button>
            </div>
          </div>
        </div>
      </Show>

      {/* Enabled custom providers (above the catalog; the count covers enabled only).
          mb-5 = the section seam matching the mt-5 headers below — the catalog group
          has no header of its own, so without it the two groups merge. */}
      <Show when={sortedCustom().enabled.length > 0}>
        <div class="flex items-center gap-3 mt-5 mb-2">
          <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
          <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold shrink-0">
            {t('provider.enabledCount', { count: formatNumber(sortedCustom().enabled.length) })}
          </span>
          <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
        </div>
        <div class="space-y-1.5 mb-5">
          <For each={sortedCustom().enabled}>
            {(cfg, i) => (
              <CustomProviderRow
                cfg={cfg}
                i={i()}
                onToggle={toggleEnabled}
                onDelete={removeCustomProvider}
                onClick={() => openProvider(cfg.id)}
              />
            )}
          </For>
        </div>
      </Show>

      {/* Provider list (catalog) */}
      <Show
        when={catalogReady()}
        fallback={
          <div class="text-center text-[rgba(var(--text-base-rgb),0.65)] py-8">
            {t('provider.loadingCatalog')}
          </div>
        }
      >
        <Show when={sortedCatalog().enabled.length === 0 && sortedCatalog().disabled.length === 0}>
          <div class="text-center text-[rgba(var(--text-base-rgb),0.5)] py-8 italic text-sm">
            {t('provider.noMatch')}
          </div>
        </Show>

        {/* Enabled */}
        <Show when={sortedCatalog().enabled.length > 0}>
          <div class="space-y-1.5">
            <For each={sortedCatalog().enabled}>
              {(p, i) => (
                <ProviderRow
                  provider={p}
                  onToggleEnabled={toggleEnabled}
                  onClick={() => openProvider(p.id)}
                  style={{ 'animation-delay': `${(i() + 1) * 30}ms` }}
                />
              )}
            </For>
          </div>
        </Show>

        {/* Local inference engines */}
        <div class="flex items-center gap-3 mt-5 mb-2">
          <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
          <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold shrink-0">
            {t('provider.localEngines')}
          </span>
          <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
        </div>
        <div class="space-y-1.5">
          <For each={LOCAL_ENGINE_PROVIDERS}>
            {(ep) => (
              <LocalEngineRow
                engine={ep}
                config={providerConfigs()[ep.id]}
                onClick={() => openProvider(ep.id)}
              />
            )}
          </For>
        </div>

        {/* Disabled custom providers: own group between local engines and the catalog's not-enabled rows */}
        <Show when={sortedCustom().disabled.length > 0}>
          <div class="flex items-center gap-3 mt-5 mb-2">
            <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
            <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.4)] uppercase tracking-[1.5px] font-semibold shrink-0">
              {t('provider.customNotEnabled')}
            </span>
            <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
          </div>
          <div class="space-y-1.5">
            <For each={sortedCustom().disabled}>
              {(cfg, i) => (
                <CustomProviderRow
                  cfg={cfg}
                  i={i()}
                  onToggle={toggleEnabled}
                  onDelete={removeCustomProvider}
                  onClick={() => openProvider(cfg.id)}
                />
              )}
            </For>
          </div>
        </Show>

        {/* Divider — always shown when disabled catalog rows exist (local engines and/or
            the disabled-custom group always render above; without the divider they merge) */}
        <Show when={sortedCatalog().disabled.length > 0}>
          <div class="flex items-center gap-3 my-4">
            <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
            <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.4)] uppercase tracking-[1.5px] font-semibold shrink-0">
              {t('provider.notEnabled')}
            </span>
            <div class="flex-1 h-px bg-[rgba(var(--overlay-rgb),0.06)]" />
          </div>
        </Show>

        {/* Not enabled */}
        <Show when={sortedCatalog().disabled.length > 0}>
          <div class="space-y-1.5">
            <For each={sortedCatalog().disabled}>
              {(p, i) => (
                <ProviderRow
                  provider={p}
                  onToggleEnabled={toggleEnabled}
                  onClick={() => openProvider(p.id)}
                  style={{ 'animation-delay': `${(i() + 1) * 30}ms` }}
                />
              )}
            </For>
          </div>
        </Show>
        <Show when={!search().trim() && hiddenCatalogCount() > 0}>
          <button
            type="button"
            class="mt-3 w-full flex items-center justify-center gap-1.5 py-2 rounded-lg bg-transparent text-xs text-[rgba(var(--text-base-rgb),0.55)] hover:text-[rgba(var(--text-base-rgb),0.8)] hover:bg-[rgba(var(--overlay-rgb),0.06)] transition-colors duration-200 cursor-pointer"
            onClick={() => persistProviderShowAll(!providerShowAll())}
          >
            <span>
              {providerShowAll() ? t('provider.collapseProviders') : t('provider.expandProviders')}
            </span>
            <Icon
              name="triangle-down"
              size={10}
              class="transition-transform duration-200"
              classList={{ 'rotate-180': providerShowAll() }}
            />
          </button>
        </Show>
      </Show>

      {/* Shared toast bubble (settings boilerplate convergence) */}
      <ToastBubble toast={toast()} />
    </div>
  );
};

// Custom provider row (enabled + disabled sections share it; i = stagger index)
const CustomProviderRow: Component<{
  cfg: ProviderConfig;
  i: number;
  onToggle: (id: string, currentVal: boolean) => void;
  onDelete: (id: string) => void;
  onClick: () => void;
}> = (props) => (
  <div
    class="provider-row relative bg-[rgba(var(--overlay-rgb),0.025)] border border-[rgba(var(--border-rgb),0.05)] rounded-[10px] transition-all duration-[250ms] hover:bg-pri-5 hover:border-pri hover:translate-x-0.5  active:translate-x-0.5 active:scale-[0.995] flex items-center gap-3 px-3 py-2.5 cursor-pointer animate-row-in"
    style={{ 'animation-delay': `${(props.i + 1) * 30}ms` }}
    onClick={() => props.onClick()}
  >
    <div
      class="flex items-center justify-center w-9 h-9 rounded-lg bg-white border border-[rgba(var(--border-rgb),0.85)] shadow-[0_1px_3px_rgba(0,0,0,0.15)] overflow-hidden shrink-0 transition-[border-color,box-shadow] duration-200 text-[var(--color-dark-700)] font-bold text-[15px]"
      style={{ color: 'var(--color-dark-700)' }}
    >
      {props.cfg.displayName.charAt(0).toUpperCase()}
    </div>
    <div class="grow min-w-0">
      <div class="text-sm text-[rgb(var(--text-base-rgb))] truncate font-medium">
        {props.cfg.displayName}
      </div>
      <div class="text-[10px] text-[rgba(var(--text-base-rgb),0.65)] font-mono truncate mt-0.5">
        {props.cfg.apiUrl || `(${t('provider.notConfigured')})`} · {t('provider.custom')}
      </div>
    </div>
    <span class="text-[10px] text-[rgba(var(--text-base-rgb),0.5)] hidden sm:inline">
      {t('provider.enabledModels', { count: formatNumber(props.cfg.enabledModels.length) })}
    </span>
    <Switch
      variant="glow"
      checked={props.cfg.enabled}
      onChange={() => props.onToggle(props.cfg.id, props.cfg.enabled)}
      stopPropagation
      label={props.cfg.enabled ? t('common.disable') : t('common.enable')}
    />
    <button
      type="button"
      class={btnDangerOutline}
      onClick={(e) => {
        e.stopPropagation();
        props.onDelete(props.cfg.id);
      }}
    >
      {t('common.delete')}
    </button>
  </div>
);

// Single provider row
const ProviderRow: Component<{
  provider: ProviderMeta;
  onToggleEnabled: (id: string, currentVal: boolean) => void;
  onClick: () => void;
  style?: any;
}> = (props) => {
  const cfg = createMemo(() => providerConfigs()[props.provider.id]);
  const isEnabled = () => cfg()?.enabled ?? false;
  const status = createMemo(() => {
    const c = cfg();
    if (!c)
      return {
        label: t('provider.notConfigured'),
        cls: 'bg-[rgba(var(--overlay-rgb),0.05)] text-[rgba(var(--text-base-rgb),0.5)] border border-[rgba(var(--border-rgb),0.06)]',
      };
    if (isEnabled() && c.apiKey)
      return {
        label: t('provider.configured'),
        cls: 'bg-green-400/15 text-green-300 border border-green-400/20',
      };
    if (c.apiKey)
      return {
        label: t('provider.configuredDisabled'),
        cls: 'bg-yellow-400/[0.12] text-yellow-200 border border-yellow-400/20',
      };
    return {
      label: t('provider.notConfigured'),
      cls: 'bg-[rgba(var(--overlay-rgb),0.05)] text-[rgba(var(--text-base-rgb),0.5)] border border-[rgba(var(--border-rgb),0.06)]',
    };
  });
  const enabledCount = createMemo(() => cfg()?.enabledModels.length ?? 0);

  return (
    <div
      class="provider-row relative bg-[rgba(var(--overlay-rgb),0.025)] border border-[rgba(var(--border-rgb),0.05)] rounded-[10px] transition-all duration-[250ms] hover:bg-pri-5 hover:border-pri hover:translate-x-0.5  active:translate-x-0.5 active:scale-[0.995] flex items-center gap-3 px-3 py-2.5 cursor-pointer animate-row-in"
      style={props.style}
      onClick={() => props.onClick()}
    >
      <div class="flex items-center justify-center w-9 h-9 rounded-lg bg-white border border-[rgba(var(--border-rgb),0.85)] shadow-[0_1px_3px_rgba(0,0,0,0.15)] overflow-hidden shrink-0 transition-[border-color,box-shadow] duration-200 text-[var(--color-dark-700)]">
        {getProviderLogo(props.provider.id) ? (
          <img
            src={getProviderLogo(props.provider.id)!}
            alt={props.provider.name}
            class="w-5 h-5 object-contain"
          />
        ) : (
          <span class="font-bold text-[15px]" style={{ color: 'var(--color-dark-700)' }}>
            {props.provider.name.charAt(0).toUpperCase()}
          </span>
        )}
      </div>
      <div class="grow min-w-0">
        <div class="flex items-center gap-1.5">
          <span class="text-sm text-[rgb(var(--text-base-rgb))] truncate font-medium">
            {props.provider.name}
          </span>
          <span
            class={`inline-flex items-center px-[7px] py-px rounded-full text-[9px] font-semibold tracking-[0.5px] uppercase leading-[1.6] ${status().cls}`}
          >
            {status().label}
          </span>
          <Show when={props.provider.isAggregator}>
            <span
              class="inline-flex items-center px-[7px] py-px rounded-full text-[9px] font-semibold tracking-[0.5px] uppercase leading-[1.6]"
              style={{
                background: 'rgba(var(--primary-rgb), 0.15)',
                color: 'rgba(var(--primary-rgb), 1)',
                border: '1px solid rgba(var(--primary-rgb), 0.25)',
              }}
            >
              {t('provider.aggregator')}
            </span>
          </Show>
        </div>
        <div class="text-[10px] text-[rgba(var(--text-base-rgb),0.65)] font-mono mt-0.5">
          {t('provider.modelCount', { count: props.provider.modelCount })}
          <Show when={enabledCount() > 0}>
            <span class="ml-2 text-pri">
              · {t('mcp.detail.enabledCount', { count: enabledCount() })}
            </span>
          </Show>
        </div>
      </div>
      <Switch
        variant="glow"
        checked={isEnabled()}
        onChange={() => props.onToggleEnabled(props.provider.id, isEnabled())}
        stopPropagation
        label={isEnabled() ? t('mcp.detail.clickToDisable') : t('mcp.detail.clickToEnable')}
      />
      <span class="text-[rgba(var(--text-base-rgb),0.5)] text-lg transition-transform duration-200 group-hover:translate-x-0.5">
        ›
      </span>
    </div>
  );
};

// Local engine provider row
const LocalEngineRow: Component<{
  engine: LocalEngineProvider;
  config: ProviderConfig | undefined;
  onClick: () => void;
}> = (props) => {
  const status = createMemo(() => {
    if (props.config?.enabled)
      return {
        label: t('provider.configured'),
        cls: 'bg-green-400/15 text-green-300 border border-green-400/20',
      };
    return {
      label: t('provider.localInstallGuide'),
      cls: 'bg-[rgba(var(--overlay-rgb),0.05)] text-[rgba(var(--text-base-rgb),0.5)] border border-[rgba(var(--border-rgb),0.06)]',
    };
  });
  const modelCount = () => props.config?.enabledModels.length ?? 0;

  return (
    <div
      class="provider-row relative bg-[rgba(var(--overlay-rgb),0.025)] border border-[rgba(var(--border-rgb),0.05)] rounded-[10px] transition-all duration-[250ms] hover:bg-pri-5 hover:border-pri hover:translate-x-0.5  active:translate-x-0.5 active:scale-[0.995] flex items-center gap-3 px-3 py-2.5 cursor-pointer animate-row-in"
      onClick={() => props.onClick()}
    >
      <div class="flex items-center justify-center w-9 h-9 rounded-lg bg-white border border-[rgba(var(--border-rgb),0.85)] shadow-[0_1px_3px_rgba(0,0,0,0.15)] overflow-hidden shrink-0 transition-[border-color,box-shadow] duration-200">
        {getProviderLogo(props.engine.id) ? (
          <img
            src={getProviderLogo(props.engine.id)!}
            alt={props.engine.name}
            class="w-5 h-5 object-contain"
          />
        ) : (
          <Icon name="cpu" class="text-[var(--color-dark-700)]" size={18} />
        )}
      </div>
      <div class="grow min-w-0">
        <div class="flex items-center gap-1.5">
          <span class="text-sm text-[rgb(var(--text-base-rgb))] truncate font-medium">
            {props.engine.name}
          </span>
          <span
            class={`inline-flex items-center px-[7px] py-px rounded-full text-[9px] font-semibold tracking-[0.5px] uppercase leading-[1.6] ${status().cls}`}
          >
            {status().label}
          </span>
        </div>
        <div class="text-[10px] text-[rgba(var(--text-base-rgb),0.65)] font-mono mt-0.5">
          {t('provider.modelCount', { count: modelCount() })}
        </div>
      </div>
      <span class="text-[rgba(var(--text-base-rgb),0.5)] text-lg transition-transform duration-200">
        ›
      </span>
    </div>
  );
};

export default ProviderList;
