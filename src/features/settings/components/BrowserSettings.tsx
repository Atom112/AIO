/**
 * BrowserSettings — "Browser control" settings card.
 *
 * Configures the isolated Chrome/Edge process that backs the `browser_*` agent
 * tools: enabled toggle, headless mode, and an optional origin allowlist. The
 * browser executable is auto-detected. "Clear" wipes every profile/screenshot
 * (signed-in data) but keeps this settings file.
 */
import { Component, createSignal, For, onMount, Show } from 'solid-js';
import Switch from '../../../shared/components/Switch';
import Icon from '../../../shared/components/Icon';
import {
  btnDangerOutline,
  btnSecondarySm,
  btnSuccessOutline,
} from '../../../shared/components/buttonStyles';
import { t } from '../../../core/i18n';
import {
  loadBrowserConfig,
  resetBrowserProfiles,
  saveBrowserConfig,
  testBrowser,
} from '../../../core/api/browser';
import type { BrowserConfig } from '../../../core/types/browser';

const CARD_CLASS = 'settings-card p-6 animate-row-in';
const INPUT_CLASS =
  'w-full bg-[rgba(var(--overlay-rgb),0.06)] border border-[rgba(var(--border-rgb),0.08)] rounded-lg px-3 py-1.5 text-sm text-[rgb(var(--text-base-rgb))] placeholder:text-[rgba(var(--text-base-rgb),0.4)] focus:outline-none';

const EMPTY: BrowserConfig = {
  enabled: true,
  headless: false,
  allowedOrigins: [],
};

type SaveState = 'idle' | 'saving' | 'saved' | 'error';

const BrowserSettings: Component = () => {
  const [config, setConfig] = createSignal<BrowserConfig>({ ...EMPTY });
  const [testResult, setTestResult] = createSignal<{ ok: boolean; text: string } | null>(null);
  const [saveState, setSaveState] = createSignal<SaveState>('idle');
  const [confirmClear, setConfirmClear] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [urlDraft, setUrlDraft] = createSignal('');

  const patch = (next: Partial<BrowserConfig>) => setConfig({ ...config(), ...next });

  onMount(async () => {
    try {
      setConfig(await loadBrowserConfig());
    } catch {
      setSaveState('error');
    }
  });

  const addUrl = () => {
    const value = urlDraft().trim();
    if (!value) return;
    const current = config().allowedOrigins;
    if (!current.includes(value)) patch({ allowedOrigins: [...current, value] });
    setUrlDraft('');
  };

  const removeUrl = (url: string) => {
    patch({ allowedOrigins: config().allowedOrigins.filter((item) => item !== url) });
  };

  const save = async () => {
    setSaveState('saving');
    setBusy(true);
    try {
      const saved = await saveBrowserConfig(config());
      setConfig(saved);
      setSaveState('saved');
      window.setTimeout(() => setSaveState('idle'), 1500);
    } catch {
      setSaveState('error');
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    setBusy(true);
    setTestResult(null);
    try {
      // Persist first so the test runs against exactly what will be used.
      setConfig(await saveBrowserConfig(config()));
      const result = await testBrowser();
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
            {t('app.browser.allowedUrls')}
          </span>
          <div class="flex items-center gap-2">
            <input
              type="text"
              class={INPUT_CLASS}
              value={urlDraft()}
              placeholder={t('app.browser.allowedUrlsPlaceholder')}
              onInput={(event) => setUrlDraft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') addUrl();
              }}
            />
            <button
              class={`shrink-0 whitespace-nowrap ${btnSecondarySm}`}
              onClick={addUrl}
              disabled={busy() || !urlDraft().trim()}
            >
              {t('app.browser.addUrl')}
            </button>
          </div>
          <Show when={config().allowedOrigins.length > 0}>
            <div class="flex flex-wrap gap-1.5">
              <For each={config().allowedOrigins}>
                {(url) => (
                  <span class="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-mono border border-[rgba(var(--border-rgb),0.1)] bg-[rgba(var(--overlay-rgb),0.04)] text-[rgba(var(--text-base-rgb),0.7)]">
                    <span class="max-w-[360px] truncate">{url}</span>
                    <button
                      class="text-[rgba(var(--text-base-rgb),0.4)] hover:text-danger transition-colors cursor-pointer border-none bg-transparent p-0 flex items-center"
                      disabled={busy()}
                      title={t('app.browser.removeUrl')}
                      onClick={() => removeUrl(url)}
                    >
                      <Icon name="x" size={10} />
                    </button>
                  </span>
                )}
              </For>
            </div>
          </Show>
        </div>

        <div class="flex flex-wrap items-center gap-2">
          <button class={btnSecondarySm} onClick={() => void save()} disabled={busy()}>
            {saveState() === 'saving'
              ? t('app.browser.saving')
              : saveState() === 'saved'
                ? t('app.browser.saved')
                : t('app.browser.save')}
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
