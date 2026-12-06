import {
  getProjectPermissionsStatus,
  getProjectPermissionsConfig,
  saveProjectPermissionsConfig,
  confirmProjectPermissions,
  listProjectDirs,
  type ProjectPermissionsStatus,
  type ProjectPermissionsConfig,
  type PermissionRule,
} from '../../../core/api/project';
import { listSystemCommands } from '../../../core/api/config';
import { Component, createSignal, createEffect, createMemo, For, Show } from 'solid-js';
import {
  datas,
  setDatas,
  saveSingleAssistantToBackend,
  setAssistantModel,
  allAvailableModels,
  isLocalModel,
  resolveAssistantModel,
  modelKey,
  ActivatedModel,
  modelsCatalog,
  mcpServers,
  mcpServerStatus,
  skills,
  projects,
  initSkills,
  startMcpServerAndRefresh,
} from '../../../core/store/store';
import { getLogo as getLogoByIds } from '../../../core/utils/modelLogo';
import { findModel, formatContextWindow } from '../../../core/utils/models';
import { transportLabel, statusLabel, statusColor } from '../../../core/utils/mcp';
import { memoryGetStatus, memorySetEnabled } from '../../../core/api/memory';
import type { MemoryStatus } from '../../../core/types/memory';
import MemoryPanel from './MemoryPanel';
import Icon from '../../../shared/components/Icon';
import {
  btnDangerOutline,
  btnSecondarySm,
  btnTabXs,
  tabActive,
} from '../../../shared/components/buttonStyles';
import Switch from '../../../shared/components/Switch';
import { t } from '../../../core/i18n';

interface ProjectSettingsPanelProps {
  assistantId: string | null;
  projectId: string | null;
}

/** File tools covered by a trusted directory (read-only vs read/write). */
const TRUST_READ_TOOLS = ['read_file', 'list_directory', 'search_content', 'glob'];
const TRUST_WRITE_TOOLS = ['write_file', 'replace_in_file', 'delete_file', 'make_directory'];
/** Trust rules apply to the auto mode only — danger mode intentionally bypasses permission gating. */
const TRUST_MODES = ['auto'];
/** Session cache for the one-time PATH scan (settings autocomplete). */
let systemCommandsCache: string[] | null = null;

/**
 * Project settings panel (rendered as a tab)
 * Central management for a single project's name, bound model, MCP servers, and skills.
 * - Name: saved immediately on blur/Enter
 * - Model: click takes effect immediately (setAssistantModel syncs selectedModel + persists + starts the local engine if needed)
 */
const ProjectSettingsPanel: Component<ProjectSettingsPanelProps> = (props) => {
  const [memoryStatus, setMemoryStatus] = createSignal<MemoryStatus | null>(null);
  const [showPanel, setShowPanel] = createSignal(false);

  const [permStatus, setPermStatus] = createSignal<ProjectPermissionsStatus | null>(null);
  const [permConfirming, setPermConfirming] = createSignal(false);
  const [permConfig, setPermConfig] = createSignal<ProjectPermissionsConfig | null>(null);
  const [permSaving, setPermSaving] = createSignal(false);
  const [permError, setPermError] = createSignal<string | null>(null);
  const [dirFormOpen, setDirFormOpen] = createSignal(false);
  const [dirPattern, setDirPattern] = createSignal('src/**');
  const [dirAccess, setDirAccess] = createSignal<'read' | 'write'>('read');
  const [dirPopupOpen, setDirPopupOpen] = createSignal(false);
  const [dirActiveIndex, setDirActiveIndex] = createSignal(-1);
  const [projectDirs, setProjectDirs] = createSignal<string[] | null>(null);
  const [cmdFormOpen, setCmdFormOpen] = createSignal(false);
  const [cmdPrefix, setCmdPrefix] = createSignal('');
  const [cmdPopupOpen, setCmdPopupOpen] = createSignal(false);
  const [cmdActiveIndex, setCmdActiveIndex] = createSignal(-1);
  const [systemCommands, setSystemCommands] = createSignal<string[] | null>(null);
  let dirListRef: HTMLDivElement | undefined;
  let cmdListRef: HTMLDivElement | undefined;
  const trustInputClass =
    'w-full p-2 bg-[rgba(var(--overlay-rgb),0.06)] border border-[var(--border-dim)] rounded-lg text-[rgba(var(--text-base-rgb),0.88)] text-xs focus:outline-none focus:border-pri-50';

  createEffect(() => {
    if (props.assistantId && props.projectId) {
      void memoryGetStatus(props.projectId)
        .then(setMemoryStatus)
        .catch(() => setMemoryStatus(null));
      // Refresh the skills pool on open: store downloads / npx imports happen in
      // settings (another store writer), so re-read here instead of relying on
      // every writer remembering setSkills (a stale store once showed
      // "downloaded in store, unconfigured in this panel").
      void initSkills(props.projectId);
      // Repo-provided permission rules: refresh confirmation status on open
      void getProjectPermissionsStatus(props.projectId)
        .then(setPermStatus)
        .catch(() => setPermStatus(null));
      // Editable custom rules (trusted directories / commands)
      void getProjectPermissionsConfig(props.projectId)
        .then(setPermConfig)
        .catch(() => setPermConfig(null));
    }
  });

  const memoryEnabled = () => memoryStatus()?.enabled ?? false;
  const memoryReady = () => memoryStatus()?.embedder.available ?? false;
  const memoryStatsText = () => {
    const s = memoryStatus()?.stats;
    if (!s) return '';
    return t('project.memory.stats', {
      total: String(s.totalFacts),
      active: String(s.activeFacts),
      embedded: String(s.embeddedFacts),
    });
  };
  const toggleMemory = async (enabled: boolean) => {
    const pid = props.projectId;
    if (!pid) return;
    try {
      await memorySetEnabled(pid, enabled);
      const st = await memoryGetStatus(pid);
      setMemoryStatus(st);
    } catch (err) {
      console.warn('Failed to toggle project memory:', err);
    }
  };

  /** Confirm the repo-shipped permissions.json (records the fingerprint out-of-repo). */
  const confirmProjectPermissionsRules = async () => {
    const pid = props.projectId;
    if (!pid || permConfirming()) return;
    setPermConfirming(true);
    try {
      await confirmProjectPermissions(pid);
      const st = await getProjectPermissionsStatus(pid);
      setPermStatus(st);
    } catch (err) {
      console.warn('Failed to confirm project permissions:', err);
    } finally {
      setPermConfirming(false);
    }
  };

  /** Content equality for dedupe (IDs are ignored by design). */
  const sameRule = (a: PermissionRule, b: PermissionRule) =>
    a.toolPattern === b.toolPattern &&
    a.action === b.action &&
    (a.serverId ?? '') === (b.serverId ?? '') &&
    (a.pathPattern ?? '') === (b.pathPattern ?? '') &&
    (a.commandPrefix ?? '') === (b.commandPrefix ?? '') &&
    [...a.modes].sort().join(',') === [...b.modes].sort().join(',');

  const persistRules = async (next: PermissionRule[]) => {
    const pid = props.projectId;
    if (!pid || permSaving()) return;
    setPermSaving(true);
    setPermError(null);
    try {
      const cfg = await saveProjectPermissionsConfig(pid, next);
      setPermConfig(cfg);
      const st = await getProjectPermissionsStatus(pid);
      setPermStatus(st);
    } catch (err) {
      setPermError(String(err));
    } finally {
      setPermSaving(false);
    }
  };

  /** Create Allow rules for one trusted directory (read-only or read/write file tools). */
  const addDirectoryTrust = () => {
    const raw = dirPattern().trim().replace(/\\/g, '/').replace(/\/+$/, '');
    if (!raw) {
      setPermError(t('project.permissions.dirRequired'));
      return;
    }
    const patterns = raw.includes('*') ? [raw] : [raw, `${raw}/**`];
    const tools =
      dirAccess() === 'read' ? TRUST_READ_TOOLS : [...TRUST_READ_TOOLS, ...TRUST_WRITE_TOOLS];
    const stamp = Date.now().toString(36);
    const next = [...(permConfig()?.rules ?? [])];
    for (const tool of tools) {
      for (let i = 0; i < patterns.length; i++) {
        const candidate: PermissionRule = {
          id: `ui-dir-${stamp}-${tool}-${i}`,
          toolPattern: tool,
          modes: [...TRUST_MODES],
          action: 'allow',
          pathPattern: patterns[i],
          priority: 50,
        };
        if (!next.some((rule) => sameRule(rule, candidate))) next.push(candidate);
      }
    }
    setDirFormOpen(false);
    void persistRules(next);
  };

  /** Create one Allow rule for a command's first token. */
  const addCommandTrust = () => {
    const token = cmdPrefix().trim().split(/\s+/)[0] ?? '';
    if (!token) {
      setPermError(t('project.permissions.cmdRequired'));
      return;
    }
    const candidate: PermissionRule = {
      id: `ui-cmd-${Date.now().toString(36)}`,
      toolPattern: 'execute_command',
      modes: [...TRUST_MODES],
      action: 'allow',
      commandPrefix: token,
      priority: 50,
    };
    const next = [...(permConfig()?.rules ?? [])];
    if (!next.some((rule) => sameRule(rule, candidate))) next.push(candidate);
    setCmdFormOpen(false);
    setCmdPrefix('');
    void persistRules(next);
  };

  const removeRule = (rule: PermissionRule) => {
    void persistRules((permConfig()?.rules ?? []).filter((item) => item.id !== rule.id));
  };

  /** UI-created trust points grouped back into one row per directory / command. */
  const trustGroups = createMemo(() => {
    const groups = new Map<
      string,
      {
        key: string;
        kind: 'dir' | 'cmd';
        label: string;
        modes: string[];
        tools: Set<string>;
        ids: Set<string>;
      }
    >();
    for (const rule of permConfig()?.rules ?? []) {
      if (rule.action !== 'allow') continue;
      if (rule.id.startsWith('ui-dir-') && rule.pathPattern) {
        const key = rule.id.split('-').slice(0, 3).join('-');
        const group = groups.get(key) ?? {
          key,
          kind: 'dir' as const,
          label: rule.pathPattern.replace(/\/\*\*$/, ''),
          modes: rule.modes,
          tools: new Set<string>(),
          ids: new Set<string>(),
        };
        group.tools.add(rule.toolPattern);
        group.ids.add(rule.id);
        groups.set(key, group);
      } else if (rule.id.startsWith('ui-cmd-') && rule.commandPrefix) {
        groups.set(rule.id, {
          key: rule.id,
          kind: 'cmd',
          label: rule.commandPrefix,
          modes: rule.modes,
          tools: new Set([rule.toolPattern]),
          ids: new Set([rule.id]),
        });
      }
    }
    return [...groups.values()];
  });

  const otherRules = createMemo(() =>
    (permConfig()?.rules ?? []).filter((rule) => {
      if (rule.action !== 'allow') return true;
      if (rule.id.startsWith('ui-dir-') || rule.id.startsWith('ui-cmd-')) return false;
      return true;
    }),
  );

  const modesLabel = (modes: string[]) => {
    if (modes.length === 0) return t('project.permissions.allModes');
    const label = (mode: string) => {
      switch (mode) {
        case 'auto':
          return t('agent.mode.auto');
        case 'danger':
          return t('agent.mode.danger');
        case 'normal':
          return t('agent.mode.normal');
        case 'plan':
          return t('agent.mode.plan');
        default:
          return t('agent.mode.chat');
      }
    };
    return modes.map(label).join(' / ');
  };

  const removeTrustGroup = (group: { ids: Set<string> }) => {
    void persistRules((permConfig()?.rules ?? []).filter((rule) => !group.ids.has(rule.id)));
  };

  const projectRootPath = () =>
    projects().find((project) => project.id === props.projectId)?.path ?? null;

  const ensureProjectDirs = async () => {
    if (projectDirs() !== null) return;
    const path = projectRootPath();
    if (!path) {
      setProjectDirs([]);
      return;
    }
    try {
      setProjectDirs(await listProjectDirs(path));
    } catch {
      setProjectDirs([]);
    }
  };

  const ensureSystemCommands = async () => {
    if (systemCommands() !== null) return;
    if (systemCommandsCache) {
      setSystemCommands(systemCommandsCache);
      return;
    }
    try {
      const list = await listSystemCommands();
      systemCommandsCache = list;
      setSystemCommands(list);
    } catch {
      setSystemCommands([]);
    }
  };

  /** `dir/**` → `dir/*` → matching subdirectories alphabetically. */
  const dirSuggestions = createMemo(() => {
    const dirs = projectDirs() ?? [];
    const raw = dirPattern().trim().replace(/\\/g, '/');
    if (/\*$/.test(raw)) return [] as string[];
    const cleaned = raw.replace(/\/+$/, '');
    if (!cleaned) {
      return [...new Set(dirs.map((dir) => dir.split('/')[0]))]
        .filter(Boolean)
        .sort((a, b) => a.localeCompare(b))
        .slice(0, 12);
    }
    const lower = cleaned.toLowerCase();
    const exact = dirs.some((dir) => dir.toLowerCase() === lower);
    const out: string[] = [];
    if (exact) {
      out.push(`${cleaned}/**`, `${cleaned}/*`);
    }
    const prefix = exact ? `${lower}/` : lower;
    for (const dir of dirs
      .filter((dir) => dir.toLowerCase().startsWith(prefix) && dir.toLowerCase() !== lower)
      .sort((a, b) => a.localeCompare(b))) {
      if (out.length >= 12) break;
      out.push(dir);
    }
    return out;
  });

  /** PATH executable names filtered by prefix, alphabetically sorted. */
  const cmdSuggestions = createMemo(() => {
    const raw = cmdPrefix().trim();
    if (!raw) return [] as string[];
    const lower = raw.toLowerCase();
    return (systemCommands() ?? [])
      .filter((command) => command.toLowerCase().startsWith(lower))
      .sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()))
      .slice(0, 12);
  });

  const asst = () =>
    datas.assistants.find((a: any) => a.id === props.assistantId) as
      | {
          id: string;
          name: string;
          prompt: string;
          modelId?: string;
          mcpServerIds?: string[];
          skillIds?: string[];
          agentMode?: string;
        }
      | undefined;

  /** Pick a model: bind at once + sync global state + persist (local models also start the engine) */
  const handlePickModel = (model: ActivatedModel) => {
    const id = props.assistantId;
    if (!id) return;
    void setAssistantModel(id, model);
  };

  /** Enable or disable an MCP server for the current assistant and persist immediately.
   *  Auto-starts the server if it is not running when enabled. */
  const handleToggleMcpServer = async (serverId: string, enabled: boolean) => {
    const id = props.assistantId;
    const current = asst()?.mcpServerIds ?? [];
    if (!id) return;

    const next = enabled
      ? Array.from(new Set([...current, serverId]))
      : current.filter((existingId) => existingId !== serverId);
    setDatas('assistants', (a) => a.id === id, 'mcpServerIds', next);
    await saveSingleAssistantToBackend(id);

    // Auto-start the server if it is not running when enabled
    if (enabled) {
      const status = mcpServerStatus()[serverId]?.status;
      if (!status || status === 'disconnected' || status === 'error') {
        void startMcpServerAndRefresh(serverId, props.projectId ?? undefined);
      }
    }
  };

  const sortedMcpServers = () =>
    Object.values(mcpServers())
      .filter((s) => s.id !== '__aio-filesystem__')
      .sort((a, b) => a.displayName.localeCompare(b.displayName));

  /** Enable or disable a skill for the current assistant and persist immediately. */
  const handleToggleSkill = async (skillId: string, enabled: boolean) => {
    const id = props.assistantId;
    const current = asst()?.skillIds ?? [];
    if (!id) return;

    const next = enabled
      ? Array.from(new Set([...current, skillId]))
      : current.filter((existingId) => existingId !== skillId);
    setDatas('assistants', (a) => a.id === id, 'skillIds', next);
    await saveSingleAssistantToBackend(id);
  };

  const sortedSkills = () => Object.values(skills()).sort((a, b) => a.name.localeCompare(b.name));

  // NOTE: branch copy of getProviderIdFor in SubagentModelSettings.tsx;
  // behavior differs slightly (this version lacks .trim() and the deepseek.ai check).
  // Confirm the difference is intentional before merging. See also detectProviderByUrl in core/utils/models.ts.
  const getProviderIdFor = (model: ActivatedModel): string => {
    if ((model as any).provider_id) return (model as any).provider_id;

    const getHostname = (rawUrl: string): string => {
      try {
        return new URL(rawUrl).hostname.toLowerCase();
      } catch {
        return '';
      }
    };

    const hostMatches = (host: string, allowedHost: string): boolean =>
      host === allowedHost || host.endsWith(`.${allowedHost}`);

    const host = getHostname(model.api_url || '');
    if (hostMatches(host, 'api.openai.com')) return 'openai';
    if (hostMatches(host, 'api.anthropic.com')) return 'anthropic';
    if (hostMatches(host, 'generativelanguage.googleapis.com')) return 'google';
    if (hostMatches(host, 'api.deepseek.com')) return 'deepseek';
    if (hostMatches(host, 'api.groq.com')) return 'groq';
    if (hostMatches(host, 'api.mistral.ai')) return 'mistral';
    if (hostMatches(host, 'api.x.ai')) return 'xai';
    if (hostMatches(host, 'api.cohere.ai')) return 'cohere';
    if (hostMatches(host, 'openrouter.ai')) return 'openrouter';
    return 'openai';
  };

  const getMeta = (model: ActivatedModel) => {
    const cat = modelsCatalog();
    if (!cat) return null;
    const pid = getProviderIdFor(model);
    return findModel(cat, pid, model.model_id);
  };

  const getModelLogo = (modelName: string) => getLogoByIds(null, modelName);

  /** Currently effective model (used to echo the "in use" marker) */
  const activeModel = () => resolveAssistantModel(asst() as any);

  const cloudModels = () => allAvailableModels().filter((m) => !isLocalModel(m));
  const localModels = () => allAvailableModels().filter((m) => isLocalModel(m));

  /**
   * Whether a model is the "currently selected" one.
   * Matches exactly by the composite modelKey: when the assistant has a bound modelId, match against it;
   * otherwise fall back to the key of the currently effective model (resolveAssistantModel).
   */
  const isSelected = (model: ActivatedModel): boolean => {
    const bound = asst()?.modelId;
    const targetKey = bound ?? (activeModel() ? modelKey(activeModel()!) : null);
    if (!targetKey) return false;
    if (modelKey(model) === targetKey) return true;
    // Legacy data compat: when the bound modelId is a bare id (no @), fall back to matching local models by model_id
    if (bound && !bound.includes('@') && isLocalModel(model) && model.model_id === bound)
      return true;
    return false;
  };

  return (
    <>
      <div class="h-full overflow-y-auto p-6 text-[rgba(var(--text-base-rgb),0.88)]">
        <div class="w-full max-w-[900px] mx-auto flex flex-col gap-4">
          {/* Model */}
          <div class="flex flex-col gap-1.5">
            <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold">
              {t('project.bindModel')}
            </label>
            <div class="flex flex-row h-[240px] rounded-lg overflow-hidden border border-[var(--border-dim)]">
              {/* Cloud models */}
              <div class="flex-1 flex flex-col min-w-0">
                <div
                  class="px-3 py-2 text-[11px] font-bold uppercase tracking-widest"
                  style={{
                    color: 'rgba(var(--text-base-rgb),0.45)',
                    background: 'rgba(var(--text-base-rgb),0.04)',
                    'border-bottom': '1px solid var(--border-dim)',
                  }}
                >
                  {t('chat.model.cloud')}
                </div>
                <div class="flex-1 overflow-y-auto p-1.5 scrollbar-thin">
                  <For each={cloudModels()}>
                    {(model) => {
                      const meta = () => getMeta(model);
                      const noKey = () => !model.api_key;
                      const selected = () => isSelected(model);
                      return (
                        <div
                          class="flex flex-row items-center gap-2.5 p-2 text-sm rounded-lg cursor-pointer select-none transition-all"
                          style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}
                          classList={{
                            '!bg-[rgba(var(--primary-rgb),0.12)] !border-l-[3px] !border-[rgba(var(--primary-rgb),0.2)]':
                              selected(),
                          }}
                          onClick={() => handlePickModel(model)}
                          onMouseEnter={(e) => {
                            if (!selected()) {
                              e.currentTarget.style.background = 'rgba(var(--text-base-rgb),0.06)';
                              e.currentTarget.style.color = 'white';
                            }
                          }}
                          onMouseLeave={(e) => {
                            if (!selected()) {
                              e.currentTarget.style.background = 'transparent';
                              e.currentTarget.style.color = 'rgba(var(--text-base-rgb),0.6)';
                            }
                          }}
                        >
                          <div class="w-7 h-7 bg-white rounded-full flex items-center justify-center shrink-0 shadow-sm">
                            <img
                              src={getModelLogo(model.model_id)}
                              alt="logo"
                              class="w-[18px] h-[18px] object-contain"
                            />
                          </div>
                          <div class="flex-1 flex flex-col items-start justify-center overflow-hidden text-left min-w-0">
                            <div class="max-w-[200px] text-[13px] text-[rgb(var(--text-base-rgb))] font-medium truncate">
                              {model.model_id}
                            </div>
                            <div
                              style={{
                                color: 'rgba(var(--primary-rgb),0.5)',
                                'font-size': '10px',
                              }}
                            >
                              {model.owned_by}
                            </div>
                            <div class="flex gap-1 mt-0.5 flex-wrap">
                              <Show when={meta()}>
                                <span class="text-[9px] px-1 py-0.5 rounded bg-pri-20 text-pri">
                                  {formatContextWindow(meta()!.contextWindow)}
                                </span>
                                <Show when={meta()!.capabilities.tools}>
                                  <span class="text-[9px] px-1 py-0.5 rounded bg-green-500/20 text-green-300">
                                    {t('project.capability.tools')}
                                  </span>
                                </Show>
                                <Show when={meta()!.capabilities.vision}>
                                  <span class="text-[9px] px-1 py-0.5 rounded bg-blue-500/20 text-blue-300">
                                    {t('project.capability.vision')}
                                  </span>
                                </Show>
                                <Show when={meta()!.capabilities.reasoning}>
                                  <span class="text-[9px] px-1 py-0.5 rounded bg-purple-500/20 text-purple-300">
                                    {t('project.capability.reasoning')}
                                  </span>
                                </Show>
                                <Show when={meta()!.status === 'deprecated'}>
                                  <span class="text-[9px] px-1 py-0.5 rounded bg-red-500/20 text-red-300">
                                    {t('project.capability.deprecated')}
                                  </span>
                                </Show>
                              </Show>
                              <Show when={noKey()}>
                                <span
                                  class="text-[9px] px-1 py-0.5 rounded bg-yellow-500/20 text-yellow-300 inline-flex items-center gap-0.5"
                                  title={t('project.noKeyTitle') as string}
                                >
                                  <Icon name="alert-triangle" size={9} />{' '}
                                  {t('project.noKeyConfigured')}
                                </span>
                              </Show>
                            </div>
                          </div>
                        </div>
                      );
                    }}
                  </For>
                  <Show when={cloudModels().length === 0}>
                    <div
                      class="p-5 text-center text-[13px]"
                      style={{ color: 'rgba(var(--text-base-rgb),0.2)' }}
                    >
                      <div>{t('chat.model.noCloud')}</div>
                      <div
                        class="text-[10px] mt-1.5 leading-relaxed"
                        style={{ color: 'rgba(var(--text-base-rgb),0.35)' }}
                      >
                        {t('chat.model.noCloudGoTo')}{' '}
                        <span
                          style={{
                            color: 'rgba(var(--primary-rgb),0.5)',
                            'font-weight': '500',
                          }}
                        >
                          {t('chat.model.noCloudSettingsPath')}
                        </span>
                        <br />
                        {t('chat.model.noCloudEnableProvider')}
                      </div>
                    </div>
                  </Show>
                </div>
              </div>
              <div
                style={{
                  width: '1px',
                  background: 'rgba(var(--text-base-rgb),0.04)',
                  'align-self': 'stretch',
                }}
              />
              {/* Local models */}
              <div class="flex-1 flex flex-col min-w-0">
                <div
                  class="px-3 py-2 text-[11px] font-bold uppercase tracking-widest"
                  style={{
                    color: 'rgba(var(--text-base-rgb),0.45)',
                    background: 'rgba(var(--text-base-rgb),0.04)',
                    'border-bottom': '1px solid var(--border-dim)',
                  }}
                >
                  {t('chat.model.local')}
                </div>
                <div class="flex-1 overflow-y-auto p-1.5 scrollbar-thin">
                  <For each={localModels()}>
                    {(model) => {
                      const selected = () => isSelected(model);
                      return (
                        <div
                          class="flex flex-row items-center gap-2.5 p-2 text-sm rounded-lg cursor-pointer select-none transition-all"
                          style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}
                          classList={{
                            '!bg-[rgba(var(--primary-rgb),0.12)] !border-l-[3px] !border-[rgba(var(--primary-rgb),0.2)]':
                              selected(),
                          }}
                          onClick={() => handlePickModel(model)}
                          onMouseEnter={(e) => {
                            if (!selected()) {
                              e.currentTarget.style.background = 'rgba(var(--text-base-rgb),0.06)';
                              e.currentTarget.style.color = 'white';
                            }
                          }}
                          onMouseLeave={(e) => {
                            if (!selected()) {
                              e.currentTarget.style.background = 'transparent';
                              e.currentTarget.style.color = 'rgba(var(--text-base-rgb),0.6)';
                            }
                          }}
                        >
                          <div class="w-7 h-7 bg-white rounded-full flex items-center justify-center shrink-0 shadow-sm">
                            <img
                              src={getModelLogo(model.model_id)}
                              alt="logo"
                              class="w-[18px] h-[18px] object-contain"
                            />
                          </div>
                          <div class="flex-1 flex flex-col items-start justify-center overflow-hidden text-left min-w-0">
                            <div class="max-w-[180px] text-[13px] text-[rgb(var(--text-base-rgb))] font-medium truncate">
                              {model.model_id}
                            </div>
                            <div
                              style={{
                                color: 'rgba(var(--primary-rgb),0.5)',
                                'font-size': '10px',
                              }}
                            >
                              {model.owned_by}
                            </div>
                          </div>
                        </div>
                      );
                    }}
                  </For>
                  <Show when={localModels().length === 0}>
                    <div
                      class="p-5 text-center text-[13px]"
                      style={{ color: 'rgba(var(--text-base-rgb),0.2)' }}
                    >
                      {t('chat.model.noLocal')}
                    </div>
                  </Show>
                </div>
              </div>
            </div>
          </div>

          {/* Project memory */}
          <div class="flex flex-col gap-1.5">
            <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold">
              {t('project.memory.title')}
            </label>
            <div class="flex flex-col gap-2 rounded-lg border border-[var(--border-dim)] p-2.5">
              <div class="flex items-center justify-between gap-3">
                <div class="flex-1 min-w-0">
                  <div class="text-sm text-[rgb(var(--text-base-rgb))] truncate">
                    {t('project.memory.enabled')}
                  </div>
                  <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
                    {memoryReady()
                      ? t('project.memory.statusReady')
                      : t('project.memory.statusNotReady')}
                  </div>
                  <Show when={memoryStatsText()}>
                    <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
                      {memoryStatsText()}
                    </div>
                  </Show>
                </div>
                <Switch
                  checked={memoryEnabled()}
                  label={t('project.memory.enabled')}
                  onChange={(enabled) => void toggleMemory(enabled)}
                />
              </div>
              <div class="flex justify-end">
                <button class={btnSecondarySm} onClick={() => setShowPanel(true)}>
                  {t('project.memory.openPanel')}
                </button>
              </div>
            </div>
          </div>

          {/* MCP servers */}
          <div class="flex flex-col gap-1.5">
            <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold">
              {t('mcp.title')}
              <span
                class="ml-2 text-[11px] font-normal"
                style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
              >
                {t('project.skillHint')}
              </span>
            </label>
            <div class="flex flex-col gap-1.5 max-h-[180px] overflow-y-auto rounded-lg border border-[var(--border-dim)] p-1.5">
              <For each={sortedMcpServers()}>
                {(server) => {
                  const checked = () => (asst()?.mcpServerIds ?? []).includes(server.id);
                  const status = () => mcpServerStatus()[server.id]?.status ?? 'disconnected';
                  return (
                    <div class="flex items-center gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--hover-bg)]">
                      <div class="flex-1 min-w-0">
                        <div class="text-sm text-[rgb(var(--text-base-rgb))] truncate">
                          {server.displayName || server.id}
                        </div>
                        <div
                          class="text-[11px] truncate"
                          style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                        >
                          {transportLabel(server.transport)}
                        </div>
                      </div>
                      <span
                        class="px-1.5 py-0.5 rounded text-[10px] shrink-0"
                        style={{
                          background: `${statusColor(status())}22`,
                          color: statusColor(status()),
                        }}
                      >
                        {statusLabel(status())}
                      </span>
                      <Switch
                        checked={checked()}
                        label={t('project.mcpEnable', { name: server.displayName || server.id })}
                        onChange={(enabled) => void handleToggleMcpServer(server.id, enabled)}
                      />
                    </div>
                  );
                }}
              </For>
              <Show when={sortedMcpServers().length === 0}>
                <div
                  class="px-3 py-5 text-center text-xs"
                  style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                >
                  {t('project.mcpEmpty')}
                </div>
              </Show>
            </div>
          </div>

          {/* Skills */}
          <div class="flex flex-col gap-1.5">
            <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold">
              {t('project.skill')}
              <span
                class="ml-2 text-[11px] font-normal"
                style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
              >
                {t('project.skillHint')}
              </span>
            </label>
            <div class="flex flex-col gap-1.5 max-h-[180px] overflow-y-auto rounded-lg border border-[var(--border-dim)] p-1.5">
              <For each={sortedSkills()}>
                {(skill) => {
                  const checked = () => (asst()?.skillIds ?? []).includes(skill.id);
                  return (
                    <div class="flex items-center gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--hover-bg)]">
                      <div class="flex-1 min-w-0">
                        <div class="text-sm text-[rgb(var(--text-base-rgb))] truncate">
                          {skill.name}
                        </div>
                        <div
                          class="text-[11px] line-clamp-2"
                          style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                        >
                          {skill.description || skill.content}
                        </div>
                      </div>
                      <Switch
                        checked={checked()}
                        label={t('project.skillEnable', { name: skill.name })}
                        onChange={(enabled) => void handleToggleSkill(skill.id, enabled)}
                      />
                    </div>
                  );
                }}
              </For>
              <Show when={sortedSkills().length === 0}>
                <div
                  class="px-3 py-5 text-center text-xs"
                  style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                >
                  {t('project.skillEmpty')}
                </div>
              </Show>
            </div>
          </div>

          {/* Repo-shipped permission rules confirmation (security gate) */}
          <Show when={permStatus()?.hasRules && !permStatus()!.confirmed}>
            <div class="flex flex-col gap-1.5">
              <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold">
                {t('project.permissions.title')}
              </label>
              <div class="flex flex-col gap-2 rounded-lg border border-[var(--border-dim)] p-2.5">
                <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}>
                  {t('project.permissions.pending', {
                    count: String(permStatus()!.pendingAllowRules.length),
                  })}
                </div>
                <ul class="m-0 p-0 flex flex-col gap-1.5 list-none max-h-[180px] overflow-y-auto">
                  <For each={permStatus()!.pendingAllowRules}>
                    {(rule) => (
                      <li
                        class="text-[11px] rounded-md px-2 py-1.5 flex flex-col gap-0.5"
                        style={{
                          background: 'rgba(var(--text-base-rgb),0.04)',
                          color: 'rgba(var(--text-base-rgb),0.65)',
                        }}
                      >
                        <span class="font-medium">
                          {rule.toolPattern} → {rule.action}
                          {rule.commandPrefix ? ` (${rule.commandPrefix})` : ''}
                          {rule.pathPattern ? ` (${rule.pathPattern})` : ''}
                        </span>
                        <span style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
                          {t('project.permissions.ruleMeta', {
                            priority: String(rule.priority),
                            modes:
                              rule.modes.length === 0
                                ? t('project.permissions.allModes')
                                : rule.modes.join(', '),
                          })}
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
                <div class="flex justify-end">
                  <button
                    class={btnSecondarySm}
                    disabled={permConfirming()}
                    onClick={() => void confirmProjectPermissionsRules()}
                  >
                    {permConfirming()
                      ? t('project.permissions.confirming')
                      : t('project.permissions.confirm')}
                  </button>
                </div>
              </div>
            </div>
          </Show>

          {/* Graphical trust points for full permission (writes .aio/permissions.json) */}
          <div class="flex flex-col gap-1.5">
            <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)] uppercase tracking-[1.5px] font-semibold">
              {t('project.permissions.trustTitle')}
            </label>
            <div class="flex flex-col gap-2.5 rounded-lg border border-[var(--border-dim)] p-2.5">
              <div class="flex items-center gap-2">
                <button
                  class={btnSecondarySm}
                  onClick={() => {
                    setCmdFormOpen(false);
                    setCmdPopupOpen(false);
                    setDirFormOpen((open) => !open);
                    void ensureProjectDirs();
                  }}
                >
                  {t('project.permissions.dirAdd')}
                </button>
                <button
                  class={btnSecondarySm}
                  onClick={() => {
                    setDirFormOpen(false);
                    setDirPopupOpen(false);
                    setCmdFormOpen((open) => !open);
                    void ensureSystemCommands();
                  }}
                >
                  {t('project.permissions.cmdAdd')}
                </button>
              </div>

              <Show when={dirFormOpen()}>
                <div
                  class="flex flex-col gap-2 rounded-md p-2"
                  style={{ background: 'rgba(var(--text-base-rgb),0.03)' }}
                >
                  <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)]">
                    {t('project.permissions.dirPattern')}
                  </label>
                  <div class="relative">
                    <input
                      class={trustInputClass}
                      value={dirPattern()}
                      onInput={(e) => {
                        setDirPattern(e.currentTarget.value);
                        setDirActiveIndex(-1);
                        setDirPopupOpen(true);
                      }}
                      onFocus={(e) => {
                        e.currentTarget.scrollIntoView({ block: 'center' });
                        void ensureProjectDirs();
                        setDirActiveIndex(-1);
                        setDirPopupOpen(true);
                      }}
                      onBlur={() => window.setTimeout(() => setDirPopupOpen(false), 120)}
                      onKeyDown={(e) => {
                        const list = dirSuggestions();
                        if (e.key === 'Escape') {
                          setDirPopupOpen(false);
                          setDirActiveIndex(-1);
                          return;
                        }
                        if (!dirPopupOpen() || list.length === 0) return;
                        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                          e.preventDefault();
                          const current = dirActiveIndex();
                          const next =
                            current < 0
                              ? 0
                              : (current + (e.key === 'ArrowDown' ? 1 : -1) + list.length) %
                                list.length;
                          setDirActiveIndex(next);
                          requestAnimationFrame(() =>
                            dirListRef
                              ?.querySelectorAll('button')
                              [next]?.scrollIntoView({ block: 'nearest' }),
                          );
                        } else if (
                          e.key === 'Enter' &&
                          dirActiveIndex() >= 0 &&
                          dirActiveIndex() < list.length
                        ) {
                          e.preventDefault();
                          setDirPattern(list[dirActiveIndex()]);
                          setDirPopupOpen(false);
                          setDirActiveIndex(-1);
                        }
                      }}
                      placeholder="src/**"
                    />
                    <Show when={dirPopupOpen() && dirSuggestions().length > 0}>
                      <div
                        ref={dirListRef}
                        class="absolute left-0 right-0 top-full mt-1 z-30 max-h-[200px] overflow-y-auto rounded-lg border border-[var(--border-dim)] shadow-lg"
                        style={{
                          background: 'var(--popup-bg)',
                          'backdrop-filter': 'var(--popup-blur)',
                        }}
                      >
                        <For each={dirSuggestions()}>
                          {(suggestion, index) => (
                            <button
                              type="button"
                              class="w-full text-left px-2.5 py-1.5 text-xs truncate border-none cursor-pointer text-[rgba(var(--text-base-rgb),0.75)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
                              classList={{
                                'bg-transparent': dirActiveIndex() !== index(),
                                'bg-[var(--hover-bg)] text-[rgb(var(--text-base-rgb))]':
                                  dirActiveIndex() === index(),
                              }}
                              onMouseDown={(e) => e.preventDefault()}
                              onMouseEnter={() => setDirActiveIndex(index())}
                              onClick={() => {
                                setDirPattern(suggestion);
                                setDirPopupOpen(false);
                                setDirActiveIndex(-1);
                              }}
                            >
                              {suggestion}
                            </button>
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                  <div class="flex items-center gap-2">
                    <div
                      class="flex items-center gap-1 p-1 rounded-lg"
                      style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
                    >
                      <button
                        class={btnTabXs}
                        classList={{ [tabActive]: dirAccess() === 'read' }}
                        onClick={() => setDirAccess('read')}
                      >
                        {t('project.permissions.dirRead')}
                      </button>
                      <button
                        class={btnTabXs}
                        classList={{ [tabActive]: dirAccess() === 'write' }}
                        onClick={() => setDirAccess('write')}
                      >
                        {t('project.permissions.dirWrite')}
                      </button>
                    </div>
                    <div class="flex-1" />
                    <button class={btnSecondarySm} onClick={() => setDirFormOpen(false)}>
                      {t('common.cancel')}
                    </button>
                    <button
                      class={btnSecondarySm}
                      disabled={permSaving()}
                      onClick={addDirectoryTrust}
                    >
                      {t('project.permissions.dirSave')}
                    </button>
                  </div>
                </div>
              </Show>

              <Show when={cmdFormOpen()}>
                <div
                  class="flex flex-col gap-2 rounded-md p-2"
                  style={{ background: 'rgba(var(--text-base-rgb),0.03)' }}
                >
                  <label class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)]">
                    {t('project.permissions.cmdPrefix')}
                  </label>
                  <div class="relative">
                    <input
                      class={trustInputClass}
                      value={cmdPrefix()}
                      onInput={(e) => {
                        setCmdPrefix(e.currentTarget.value);
                        setCmdActiveIndex(-1);
                        setCmdPopupOpen(true);
                      }}
                      onFocus={(e) => {
                        e.currentTarget.scrollIntoView({ block: 'center' });
                        void ensureSystemCommands();
                        setCmdActiveIndex(-1);
                        setCmdPopupOpen(true);
                      }}
                      onBlur={() => window.setTimeout(() => setCmdPopupOpen(false), 120)}
                      onKeyDown={(e) => {
                        const list = cmdSuggestions();
                        if (e.key === 'Escape') {
                          setCmdPopupOpen(false);
                          setCmdActiveIndex(-1);
                          return;
                        }
                        if (!cmdPopupOpen() || list.length === 0) return;
                        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                          e.preventDefault();
                          const current = cmdActiveIndex();
                          const next =
                            current < 0
                              ? 0
                              : (current + (e.key === 'ArrowDown' ? 1 : -1) + list.length) %
                                list.length;
                          setCmdActiveIndex(next);
                          requestAnimationFrame(() =>
                            cmdListRef
                              ?.querySelectorAll('button')
                              [next]?.scrollIntoView({ block: 'nearest' }),
                          );
                        } else if (
                          e.key === 'Enter' &&
                          cmdActiveIndex() >= 0 &&
                          cmdActiveIndex() < list.length
                        ) {
                          e.preventDefault();
                          setCmdPrefix(list[cmdActiveIndex()]);
                          setCmdPopupOpen(false);
                          setCmdActiveIndex(-1);
                        }
                      }}
                      placeholder="npm"
                    />
                    <Show when={cmdPopupOpen() && cmdSuggestions().length > 0}>
                      <div
                        ref={cmdListRef}
                        class="absolute left-0 right-0 top-full mt-1 z-30 max-h-[200px] overflow-y-auto rounded-lg border border-[var(--border-dim)] shadow-lg"
                        style={{
                          background: 'var(--popup-bg)',
                          'backdrop-filter': 'var(--popup-blur)',
                        }}
                      >
                        <For each={cmdSuggestions()}>
                          {(suggestion, index) => (
                            <button
                              type="button"
                              class="w-full text-left px-2.5 py-1.5 text-xs truncate border-none cursor-pointer text-[rgba(var(--text-base-rgb),0.75)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
                              classList={{
                                'bg-transparent': cmdActiveIndex() !== index(),
                                'bg-[var(--hover-bg)] text-[rgb(var(--text-base-rgb))]':
                                  cmdActiveIndex() === index(),
                              }}
                              onMouseDown={(e) => e.preventDefault()}
                              onMouseEnter={() => setCmdActiveIndex(index())}
                              onClick={() => {
                                setCmdPrefix(suggestion);
                                setCmdPopupOpen(false);
                                setCmdActiveIndex(-1);
                              }}
                            >
                              {suggestion}
                            </button>
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                  <div class="flex justify-end gap-2">
                    <button class={btnSecondarySm} onClick={() => setCmdFormOpen(false)}>
                      {t('common.cancel')}
                    </button>
                    <button
                      class={btnSecondarySm}
                      disabled={permSaving()}
                      onClick={addCommandTrust}
                    >
                      {t('project.permissions.cmdSave')}
                    </button>
                  </div>
                </div>
              </Show>

              <Show
                when={trustGroups().length > 0}
                fallback={
                  <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}>
                    {t('project.permissions.trustEmpty')}
                  </div>
                }
              >
                <div class="flex flex-col gap-1.5">
                  <For each={trustGroups()}>
                    {(group) => (
                      <div
                        class="flex items-center gap-2 rounded-md px-2 py-1.5"
                        style={{ background: 'rgba(var(--text-base-rgb),0.04)' }}
                      >
                        <Icon
                          name={group.kind === 'dir' ? 'folder' : 'terminal'}
                          size={13}
                          class="shrink-0 text-pri"
                        />
                        <div class="flex-1 min-w-0">
                          <div
                            class="text-[12px] truncate"
                            style={{ color: 'rgba(var(--text-base-rgb),0.8)' }}
                          >
                            {group.label}
                          </div>
                          <div
                            class="text-[10px]"
                            style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}
                          >
                            {group.kind === 'dir'
                              ? t('project.permissions.dirGroupMeta', {
                                  count: String(group.tools.size),
                                  modes: modesLabel(group.modes),
                                })
                              : t('project.permissions.cmdGroupMeta', {
                                  modes: modesLabel(group.modes),
                                })}
                          </div>
                        </div>
                        <button class={btnDangerOutline} onClick={() => removeTrustGroup(group)}>
                          {t('common.delete')}
                        </button>
                      </div>
                    )}
                  </For>
                </div>
              </Show>

              <Show when={otherRules().length > 0}>
                <div class="flex flex-col gap-1">
                  <div class="text-[10px] text-[rgba(var(--text-base-rgb),0.55)]">
                    {t('project.permissions.otherRules')}
                  </div>
                  <For each={otherRules()}>
                    {(rule) => (
                      <div
                        class="flex items-center gap-2 rounded-md px-2 py-1.5"
                        style={{ background: 'rgba(var(--text-base-rgb),0.03)' }}
                      >
                        <span
                          class="text-[10px] px-1.5 py-0.5 rounded shrink-0 bg-[rgba(var(--text-base-rgb),0.06)]"
                          classList={{
                            'text-success': rule.action === 'allow',
                            'text-danger': rule.action === 'deny',
                            'text-[rgba(var(--text-base-rgb),0.65)]': rule.action === 'ask',
                          }}
                        >
                          {rule.action}
                        </span>
                        <div
                          class="flex-1 min-w-0 text-[11px] truncate"
                          style={{ color: 'rgba(var(--text-base-rgb),0.7)' }}
                        >
                          {rule.toolPattern}
                          {rule.serverId ? ` · ${rule.serverId}` : ''}
                          {rule.pathPattern ? ` · ${rule.pathPattern}` : ''}
                          {rule.commandPrefix ? ` · ${rule.commandPrefix}` : ''}
                        </div>
                        <span
                          class="text-[10px] shrink-0"
                          style={{ color: 'rgba(var(--text-base-rgb),0.45)' }}
                        >
                          {modesLabel(rule.modes)}
                        </span>
                        <button class={btnDangerOutline} onClick={() => removeRule(rule)}>
                          {t('common.delete')}
                        </button>
                      </div>
                    )}
                  </For>
                </div>
              </Show>

              <Show when={permSaving()}>
                <div class="text-[10px]" style={{ color: 'rgba(var(--text-base-rgb),0.5)' }}>
                  {t('common.loading')}
                </div>
              </Show>
              <Show when={permError()}>
                <div class="text-[11px] text-danger">{permError()}</div>
              </Show>
            </div>
          </div>
        </div>
      </div>
      <MemoryPanel
        show={showPanel()}
        projectId={props.projectId ?? ''}
        onClose={() => setShowPanel(false)}
      />
    </>
  );
};

export default ProjectSettingsPanel;
