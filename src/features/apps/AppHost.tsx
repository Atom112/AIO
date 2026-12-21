/**
 * Micro-app host: the sandboxed iframe plus the bridge that answers its calls.
 *
 * Security invariants (each one is why this file exists):
 * - The iframe carries `sandbox="allow-scripts"` without `allow-same-origin`: the app runs
 *   in an opaque origin, so it cannot read the host DOM, cookies or storage.
 * - Incoming messages are only accepted from *this* iframe's window; anything else on the
 *   page (other frames, extensions, an opened link) is ignored.
 * - The app never receives credentials. `ai/chat` is executed host-side with the model the
 *   desktop already selected; the sandbox only gets the resulting text.
 * - The bridge forwards to Rust, which re-checks the capability list from the installed
 *   manifest. A compromised host page alone cannot widen an app's capabilities.
 */
import { Component, Show, createEffect, createSignal, onCleanup, onMount, untrack } from 'solid-js';
import {
  appsBridgeCall,
  appsExportFile,
  appsImportFile,
  type BridgeModel,
  type InstalledApp,
} from '../../core/api/apps';
import { llmCreds } from '../../core/api/chat';
import { selectedModel } from '../../core/store/store';
import { locale as localeSignal, t } from '../../core/i18n';
import Icon from '../../shared/components/Icon';
import { pickOpenPath, pickSavePath } from '../../core/api/dialog';
import { openSafeUrl } from '../../core/utils/safeUrl';
import { readAppTheme } from './theme';

/** Toast-style notice inside the host (bridge failure, handshake timeout). */
interface HostNotice {
  text: string;
}

/** Narrows an unknown postMessage payload to a plain record. */
function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : null;
}

const AppHost: Component<{ app: InstalledApp }> = (props) => {
  let frame: HTMLIFrameElement | undefined;
  const [notice, setNotice] = createSignal<HostNotice | null>(null);
  /** Set once the app answers the handshake; read by the timeout guard, never rendered. */
  let handshaken = false;

  /** Model connection for `ai/chat`, taken from the desktop's current selection. */
  const hostModel = (): BridgeModel | undefined => {
    const model = selectedModel();
    if (!model) return undefined;
    const creds = llmCreds(model);
    return { apiUrl: creds.apiUrl, apiKey: creds.apiKey, modelId: creds.model };
  };

  const reply = (payload: Record<string, unknown>): void => {
    // The sandbox has an opaque origin, so its origin string is unusable as a target;
    // the message is addressed to the specific window object instead.
    frame?.contentWindow?.postMessage(payload, '*');
  };

  /** Host-owned effects: Rust checks the grant first, then the host performs the UI action. */
  const runHostEffect = async (
    method: string,
    params: Record<string, unknown>,
  ): Promise<Record<string, unknown> | null> => {
    if (method === 'ui/theme') {
      // The app asks for the current tokens; the handshake/`aio:theme` push normally
      // covers this, but a re-created page may need to re-read.
      return { theme: readAppTheme() };
    }
    if (method === 'ui/notify') {
      const text = String(params.text ?? '').slice(0, 300);
      if (text) setNotice({ text });
      window.setTimeout(() => setNotice(null), 4000);
      return null;
    }
    if (method === 'ui/openLink') {
      await openSafeUrl(String(params.url ?? ''));
    }
    return null;
  };

  /** `import/file`: native open dialog (backend — the picked path is
   * session-approved for the gated read command), then a host-side copy into
   * app storage. */
  const importFile = async (params: Record<string, unknown>): Promise<unknown> => {
    const picked = await pickOpenPath();
    if (!picked) throw { code: 'cancelled', message: 'import cancelled' };
    const name = typeof params.name === 'string' ? params.name : undefined;
    return appsImportFile(props.app.id, picked, name);
  };

  /** `export/file`: native save dialog (backend — session-approved for the
   * gated write command), then a host-side copy out of app storage. */
  const exportFile = async (params: Record<string, unknown>): Promise<unknown> => {
    const name = String(params.name ?? '');
    if (!name) throw { code: 'invalid_params', message: 'name is required' };
    const target = await pickSavePath(
      typeof params.suggestedName === 'string' ? params.suggestedName : name,
    );
    if (!target) throw { code: 'cancelled', message: 'export cancelled' };
    return { bytes: await appsExportFile(props.app.id, name, target) };
  };

  const handleRpc = async (id: unknown, method: unknown, params: unknown): Promise<void> => {
    if (typeof id !== 'string' || typeof method !== 'string') return;
    const callParams = asRecord(params) ?? {};
    const model = method === 'ai/chat' || method === 'ai/image' ? hostModel() : undefined;
    try {
      const response = await appsBridgeCall(props.app.id, method, callParams, model);
      if (response.ok) {
        if (method === 'ui/notify' || method === 'ui/openLink' || method === 'ui/theme') {
          const effect = await runHostEffect(method, callParams);
          reply({
            aio: 'rpc-reply',
            id,
            ok: true,
            result: effect ?? response.result ?? null,
          });
          return;
        }
        if (method === 'import/file') {
          reply({
            aio: 'rpc-reply',
            id,
            ok: true,
            result: { entry: await importFile(callParams) },
          });
          return;
        }
        if (method === 'export/file') {
          reply({ aio: 'rpc-reply', id, ok: true, result: await exportFile(callParams) });
          return;
        }
        reply({ aio: 'rpc-reply', id, ok: true, result: response.result ?? null });
      } else {
        reply({
          aio: 'rpc-reply',
          id,
          ok: false,
          error: response.error ?? { code: 'bridge_error', message: 'bridge call failed' },
        });
      }
    } catch (error) {
      // Dialogs reject with plain `{ code, message }` objects; normalise both shapes.
      const asObject = asRecord(error);
      reply({
        aio: 'rpc-reply',
        id,
        ok: false,
        error: {
          code: (asObject && typeof asObject.code === 'string' && asObject.code) || 'host_error',
          message:
            (asObject && typeof asObject.message === 'string' && asObject.message) ||
            (typeof error === 'string' ? error : String(error)),
        },
      });
    }
  };

  const onMessage = (event: MessageEvent): void => {
    // Only this app's frame may talk to us; the iframe reload replaces `contentWindow`.
    if (!frame || event.source !== frame.contentWindow) return;
    const data = asRecord(event.data);
    if (!data) return;

    if (data.aio === 'hello') {
      handshaken = true;
      setNotice(null);
      reply({
        aio: 'initialize',
        bridgeVersion: 1,
        appId: props.app.id,
        capabilities: props.app.capabilities,
        uiMode: props.app.uiMode,
        // Read outside the reactive graph: the handshake must report the current locale,
        // not subscribe the bridge to locale changes.
        locale: untrack(() => localeSignal()),
        // Full design-token contract: variables plus the base sheet, so an app that only
        // injects `theme.css` already matches the host's typography and scrollbars.
        theme: untrack(() => readAppTheme()),
      });
      return;
    }
    if (data.aio === 'rpc') {
      void handleRpc(data.id, data.method, data.params);
    }
  };

  // Live theme updates: the handshake carries the first snapshot, later changes (dark/light,
  // accent colour) are pushed so an open app never keeps stale colours.
  createEffect(() => {
    const theme = readAppTheme();
    if (!handshaken) return;
    reply({ aio: 'theme', theme });
  });

  onMount(() => {
    window.addEventListener('message', onMessage);
    // A silent app (no handshake) is almost always a broken bundle; say so instead of
    // showing an empty canvas forever.
    const timer = window.setTimeout(() => {
      if (!handshaken) setNotice({ text: t('apps.host.noHandshake') });
    }, 4000);
    onCleanup(() => {
      window.clearTimeout(timer);
      window.removeEventListener('message', onMessage);
    });
  });

  return (
    <div class="flex flex-col h-full min-h-0 relative">
      <Show when={notice()}>
        {(current) => (
          <div class="flex items-center gap-2 px-3 py-2 mb-2 rounded-lg border border-warn/40 bg-[rgba(var(--overlay-rgb),0.04)] text-xs text-[rgba(var(--text-base-rgb),0.7)]">
            <Icon name="info" size={13} class="text-warn shrink-0" />
            <span>{current().text}</span>
          </div>
        )}
      </Show>
      {/* Shell: the host always owns the frame. `canvas` fills the content area; `panel`
          keeps a readable column with the host's backdrop around it, so a small app does
          not stretch its form controls across a maximized window. */}
      <div
        class="flex-grow min-h-0 flex"
        classList={{
          'justify-center px-4 py-2': props.app.uiMode === 'panel',
        }}
      >
        <iframe
          ref={frame}
          title={props.app.id}
          src={props.app.url}
          // No `allow-same-origin`: opaque origin, no host storage/DOM access.
          sandbox="allow-scripts"
          // Deny sensors/popups by default; `allow-scripts` alone cannot open windows.
          allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-write 'none'"
          class="min-h-0 rounded-xl border border-[var(--border-dim)]"
          classList={{
            'w-full flex-grow': props.app.uiMode !== 'panel',
            'w-full max-w-[900px] flex-grow': props.app.uiMode === 'panel',
          }}
          // The app's own `theme.css` keeps its body transparent, so the host must provide
          // the surface: a fixed dark backdrop made light-mode apps unreadable.
          style={{ background: 'rgb(var(--surface-bg))' }}
        />
      </div>
    </div>
  );
};

export default AppHost;
