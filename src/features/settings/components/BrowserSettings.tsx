/**
 * BrowserSettings — "Browser control" settings card.
 *
 * Configures the isolated Chrome/Edge process that backs the `browser_*` agent
 * tools: enabled toggle, explicit executable (or auto-detect), headless mode, and
 * an optional origin allowlist. "Clear" wipes every profile/screenshot (signed-in
 * data) but keeps this settings file.
 */
import { Component, createSignal, onMount, Show } from 'solid-js';
import Switch from '../../../shared/components/Switch';
import Icon from '../../../shared/components/Icon';
import {
  btnDangerOutline,
  btnSecondarySm,
  btnSuccessOutline,
} from '../../../shared/components/buttonStyles';
import { t } from '../../../core/i18n';
import { pickOpenPath } from '../../../core/api/dialog';
import {
  detectBrowser,
  loadBrowserConfig,
  resetBrowserProfiles,
  saveBrowserConfig,
  testBrowser,
} from '../../../core/api/browser';
import type { BrowserConfig, BrowserInstallInfo } from '../../../core/types/browser';

const CARD_CLASS = 'settings-card p-6 animate-row-in';
const INPUT_CLASS =
  'w-full bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg px-3 py-1.5 text-sm text-[rgb(var(--text-base-rgb))] placeholder:text-[rgba(var(--text-base-rgb),0.4)] focus:outline-none';

const EMPTY: BrowserConfig = {
  enabled: true,
  executablePath: '',
  headless: false,
  allowedOrigins: [],
};

type SaveState = 'idle' | 'saving' | 'saved' | 'error';

const BrowserSettings: Component = () => {
  const [config, setConfig] = createSignal<BrowserConfig>({ ...EMPTY });
  const [detected, setDetected] = createSignal<BrowserInstallInfo | null>(null);
  const [testResult, setTestResult] = createSignal<{ ok: boolean; text: string } | null>(null);
  const [saveState, setSaveState] = createSignal<SaveState>('idle');
  const [confirmClear, setConfirmClear] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  /** Origins textarea content (one origin per line; empty lines dropped on save) */
  const [originsText, setOriginsText] = createSignal('');

  const patch = (next: Partial<BrowserConfig>) => setConfig({ ...config(), ...next });

  const refreshDetection = async (cfg: BrowserConfig) => {
    try {
      setDetected(await detectBrowser(cfg));
    } catch {
      setDetected({ found: false, path: null, version: null });
    }
  };

  onMount(async () => {
    try {
      const loaded = await loadBrowserConfig();
      setConfig(loaded);
      setOriginsText(loaded.allowedOrigins.join('\n'));
      await refreshDetection(loaded);
    } catch {
      setSaveState('error');
    }
  });

  const currentWithOrigins = (): BrowserConfig => ({
    ...config(),
    allowedOrigins: originsText()
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line.length > 0),
  });

  const browse = async () => {
    try {
      const picked = await pickOpenPath();
      if (picked) patch({ executablePath: picked });
    } catch {
      // A cancelled/failed dialog leaves the current value untouched.
    }
  };

  const save = async () => {
    setSaveState('saving');
    setBusy(true);
    try {
      const saved = await saveBrowserConfig(currentWithOrigins());
      setConfig(saved);
      setOriginsText(saved.allowedOrigins.join('\n'));
      setSaveState('saved');
      window.setTimeout(() => setSaveState('idle'), 1500);
      await refreshDetection(saved);
    } catch {
      setSaveState('error');
    } finally {
      setBusy(false);
    }
  };

  const detect = async () => {
    setBusy(true);
    try {
      await refreshDetection(currentWithOrigins());
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    setBusy(true);
    setTestResult(null);
    try {
      // Persist first so the test runs against exactly what will be used.
      const saved = await saveBrowserConfig(currentWithOrigins());
      setConfig(saved);
      setOriginsText(saved.allowedOrigins.join('\n'));
      const result = await testBrowser(saved);
      setTestResult({ ok: true, text: t('app.browser.testOk', { version: result.version }) });
    } catch (error) {
      setTestResult({ ok: false, text: String(error) });
    } finally {
      setBusy(false);
    }
  };

  const clear = async () => {
    setBusy(true);
    try {
      await resetBrowserProfiles();
      setTestResult({ ok: true, text: t('app.browser.clearDone') });
    } catch (error) {
      setTestResult({ ok: false, text: `${t('app.browser.clearFailed')} ${String(error)}` });
    } finally {
      setBusy(false);
      setConfirmClear(false);
    }
  };

  return (
    <div class={CARD_CLASS}>
      <div class="flex justify-between items-center mb-5">
        <h3 class="m-0 text-base text-[rgb(var(--text-base-rgb))]">{t('app.browser.title')}</h3>
        <Switch
          checked={config().enabled}
          onChange={(checked) => patch({ enabled: checked })}
          label={t('app.browser.enabled')}
          variant="glow"
        />
      </div>

      <div class="flex flex-col gap-4">
        <div class="flex flex-wrap items-center gap-x-6 gap-y-3">
          <span class="text-sm text-[rgba(var(--text-base-rgb),0.7)]">
            {t('app.browser.headless')}
          </span>
          <Switch
            checked={config().headless}
            onChange={(checked) => patch({ headless: checked })}
            label={t('app.browser.headless')}
            variant="glow"
          />
        </div>

        <div class="flex flex-col gap-2">
          <span class="text-sm text-[rgba(var(--text-base-rgb),0.7)]">
            {t('app.browser.executable')}
          </span>
          <div class="flex items-center gap-2">
            <input
              type="text"
              class={INPUT_CLASS}
              value={config().executablePath}
              placeholder={t('app.browser.executablePlaceholder')}
              onInput={(event) => patch({ executablePath: event.currentTarget.value })}
            />
            <button
              class={`shrink-0 whitespace-nowrap ${btnSecondarySm}`}
              onClick={() => void browse()}
              disabled={busy()}
            >
              <Icon name="folder" size={12} />
              <span>{t('app.browser.browse')}</span>
            </button>
          </div>
          <span class="text-[11px] text-[rgba(var(--text-base-rgb),0.5)] break-all">
            {detected()?.found
              ? `${t('app.browser.detected')} ${detected()!.path ?? ''} (${detected()!.version ?? ''})`
              : detected()
                ? t('app.browser.notFound')
                : t('app.browser.executablePlaceholder')}
          </span>
        </div>

        <div class="flex flex-col gap-2">
          <span class="text-sm text-[rgba(var(--text-base-rgb),0.7)]">
            {t('app.browser.allowedOrigins')}
          </span>
          <textarea
            class={INPUT_CLASS}
            rows={3}
            value={originsText()}
            onInput={(event) => setOriginsText(event.currentTarget.value)}
          />
          <span class="text-[11px] text-[rgba(var(--text-base-rgb),0.45)]">
            {t('app.browser.allowedOriginsHint')}
          </span>
        </div>

        <div class="flex flex-wrap items-center gap-2">
          <button class={btnSecondarySm} onClick={() => void save()} disabled={busy()}>
            {saveState() === 'saving'
              ? t('app.browser.saving')
              : saveState() === 'saved'
                ? t('app.browser.saved')
                : t('app.browser.save')}
          </button>
          <button class={btnSecondarySm} onClick={() => void detect()} disabled={busy()}>
            {t('app.browser.autoDetect')}
          </button>
          <button class={btnSuccessOutline} onClick={() => void test()} disabled={busy()}>
            {busy() ? t('app.browser.testing') : t('app.browser.test')}
          </button>
          <button
            class={btnDangerOutline}
            onClick={() => (confirmClear() ? void clear() : setConfirmClear(true))}
            disabled={busy()}
            title={t('app.browser.clearHint')}
          >
            {confirmClear() ? t('app.browser.clearConfirm') : t('app.browser.clear')}
          </button>
          <Show when={saveState() === 'error'}>
            <span class="text-[11px] text-danger">{t('app.browser.saveFailed')}</span>
          </Show>
        </div>

        <Show when={testResult()}>
          <div
            class={
              testResult()!.ok
                ? 'text-[11px] text-success break-all'
                : 'text-[11px] text-danger break-all'
            }
          >
            {testResult()!.ok
              ? testResult()!.text
              : `${t('app.browser.testFailed')} ${testResult()!.text}`}
          </div>
        </Show>
      </div>
    </div>
  );
};

export default BrowserSettings;
