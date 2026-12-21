/**
 * @file Layout.tsx
 * @description Root layout component: a frameless window with a persistent background layer; pages own their own chrome.
 * The background is the active palette's flat `--app-bg`, and the palette's primary color applies to
 * interactive elements like buttons and switches.
 */
import AppBootstrap from './shared/components/AppBootstrap';
import WindowControls from './shared/components/WindowControls';
import { AnnouncementBanner } from './shared/components/AnnouncementBanner';
import UpdateNotification from './shared/components/UpdateNotification';
import TooltipHost from './shared/components/TooltipHost';
import GlobalKeyboardHandler from './shared/components/GlobalKeyboardHandler';
import CommandPalette from './shared/components/CommandPalette';
import { Transition } from 'solid-transition-group';
import {
  Component,
  createEffect,
  createSignal,
  onCleanup,
  onMount,
  ParentProps,
  Show,
} from 'solid-js';
import { useLocation, useNavigate } from '@solidjs/router';
import { t } from './core/i18n';
import { openSettingsTab, setSettingsTabActive } from './core/store/store';
import Icon from './shared/components/Icon';
import { loadProviderConfigs } from './core/api/config';
import { checkAppUpdate } from './core/api/update';
import { closeSplashscreen } from './core/api/splashscreen';
import { Window } from '@tauri-apps/api/window';
import { listen } from '@tauri-apps/api/event';
import { getVersion } from '@tauri-apps/api/app';
import { loadModelsCatalog, updateModelsCatalog, getCatalogMeta } from './core/utils/models';
import { EVENTS } from './core/api/events';
import {
  setAppUpdateAvailable,
  setAppUpdateInfo,
  setAppUpdateDismissed,
  setAppUpdateDownloading,
  setAppUpdateProgress,
  setAppUpdateReady,
  getIgnoredUpdateVersion,
  setModelsCatalog,
  setModelsCatalogStatus,
  setModelsCatalogSource,
  setModelsCatalogPath,
  setModelsCatalogVersion,
  setModelsCatalogGeneratedAt,
  reloadCatalogIntoStore,
  setProviderConfigs,
  appFont,
  appFontStack,
  appFontSize,
  appFontScale,
} from './core/store/store';
import { updateDiagnostics, type LspDiagnosticsUpdatePayload } from './core/store/diagnostics';
import { registerChatStreamListeners } from './features/chat/hooks/chatEventListeners';
import { registerBackgroundTaskListeners } from './features/chat/hooks/backgroundTaskListeners';
import { registerHarnessEventListeners } from './features/harness/hooks/harnessEventListeners';

/**
 * Layout component
 * @param props - contains children (the matched route's component content)
 * @returns a content area with global navigation and transition animations
 */
const Layout: Component<ParentProps> = (props) => {
  const location = useLocation();
  const navigate = useNavigate();
  /** Auxiliary full-page routes get a slim home bar; chat/settings/harness/apps
   *  carry their own VSCode-style shell (sidebar chrome + tab strip). */
  const isAuxRoute = () => {
    const p = location.pathname;
    return (
      !p.startsWith('/chat') &&
      !p.startsWith('/settings') &&
      !p.startsWith('/harness') &&
      !p.startsWith('/apps')
    );
  };
  // Whether the window is maximized (a transparent window should drop rounded corners when maximized so the desktop doesn't show through the corners)
  const [windowMaximized, setWindowMaximized] = createSignal(false);
  const appWindow = new Window('main');
  let unlistenDiagnostics: (() => void) | undefined;
  let unlistenResized: (() => void) | undefined;

  /**
   * Check for app updates automatically on startup
   * Flow: delay 1.5s (to avoid the first-paint peak) -> call check_app_update
   *      -> if a new version is found and not user-ignored, light up the bottom-left Toast
   */
  onMount(async () => {
    const currentVersion = await getVersion().catch(() => '');

    // Initialize the maximized state and keep it in sync on window resize (drives rounded corners)
    setWindowMaximized(await appWindow.isMaximized().catch(() => false));
    unlistenResized = await appWindow.onResized(async () => {
      setWindowMaximized(await appWindow.isMaximized().catch(() => false));
    });

    // Reset one-shot state on startup (guards against leftovers from the previous session)
    setAppUpdateAvailable(false);
    setAppUpdateDismissed(false);
    setAppUpdateDownloading(false);
    setAppUpdateProgress(0);
    setAppUpdateReady(false);

    // Listen for LSP diagnostics update events
    unlistenDiagnostics = await listen<LspDiagnosticsUpdatePayload>(
      EVENTS.lspDiagnosticsUpdated,
      (event) => {
        updateDiagnostics(event.payload);
      },
    );

    // CHAT-12: register the chat stream listeners once at the root — they must
    // outlive every page component. They used to be registered inside ChatPage, so
    // leaving the chat page mid-generation destroyed them: the backend kept
    // streaming but chunks never reached the store and the final `done` handler
    // (which persists the assistant) never ran, losing the whole turn. The Layout
    // never unmounts, so these listeners stay for the whole app lifetime.
    registerChatStreamListeners();

    // Background-task listeners (memory jobs / index rebuilds / model downloads)
    // also live for the whole app: the jobs keep running no matter which page is
    // open, and the status-bar pull-up menu reads the registry from anywhere.
    registerBackgroundTaskListeners();

    // Harness workbench listeners (CLI agent event stream / approvals / states):
    // harness agents keep running across page navigation — the drivers feed the
    // store from here no matter which page is open.
    registerHarnessEventListeners();

    // Reveal the main window now that the shell is mounted and its global
    // listeners are registered: the splash screen has covered the startup so
    // far, and close_splashscreen (idempotent) swaps it for the real UI. The
    // double rAF waits for the first actual paint, not just the virtual DOM.
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        void closeSplashscreen().catch((e) => console.warn('Failed to close splashscreen:', e));
      }),
    );

    // Load the models catalog asynchronously (non-blocking for first paint; consumed on demand by the settings page)
    setModelsCatalogStatus('loading');
    loadModelsCatalog()
      .then((c) => {
        const meta = getCatalogMeta();
        setModelsCatalog(c);
        setModelsCatalogSource(meta.source);
        setModelsCatalogPath(meta.path);
        setModelsCatalogVersion(meta.version);
        setModelsCatalogGeneratedAt(meta.generatedAt);
        setModelsCatalogStatus('ready');
      })
      .catch(() => setModelsCatalogStatus('failed'));

    // Load provider configs asynchronously (once after startup)
    loadProviderConfigs()
      .then((file) => setProviderConfigs(file.providers))
      .catch((e) => console.warn('[provider-configs] startup load failed:', e));

    // Silently check for catalog updates in the background (fires only after the initial load completes, to avoid blocking first paint)
    setTimeout(async () => {
      try {
        const result = await updateModelsCatalog();
        // Reload into the store signals: a successful sync rewrites the AppData
        // catalog, and only the store-level reload makes the settings UI (and
        // provider list) see the new data without a restart.
        if (result.success) await reloadCatalogIntoStore();
      } catch (e) {
        console.warn('[catalog] startup background update failed:', e);
      }
    }, 8000);

    // Startup update check: deferred well past first paint and bounded on both
    // sides (Rust: 15 s; this module: 20 s). A blocked release host must never
    // compete with chat/startup work — the app is fully usable without it.
    setTimeout(async () => {
      if (typeof navigator !== 'undefined' && navigator.onLine === false) return;
      try {
        const result = await checkAppUpdate();

        if (result.kind === 'update_available') {
          const info = result.info;
          // Skip re-prompting if the user already snoozed this version
          if (getIgnoredUpdateVersion() === info.version) return;

          setAppUpdateInfo({
            version: info.version,
            currentVersion: info.currentVersion || currentVersion,
            notes: info.notes,
            pubDate: info.pubDate,
          });
          setAppUpdateAvailable(true);
        }
        // Other cases: up_to_date / service_not_ready / network / failed -> stay silent
      } catch (e) {
        // Handle network failures silently; do not disturb the user
        console.warn('Startup update check failed:', e);
      }
    }, 12000);
  });

  onCleanup(() => {
    // Clean up the LSP diagnostics listener and the window resize listener
    unlistenDiagnostics?.();
    unlistenResized?.();
  });

  // App font (settings → App settings): applied on <body> so every page inherits it
  // (index.css gives `html, body` an explicit font stack, so the root alone would not
  // cascade); mono/code surfaces keep their own explicit font-family stacks.
  createEffect(() => {
    const stack = appFontStack(appFont());
    if (stack) document.body.style.setProperty('font-family', stack);
    else document.body.style.removeProperty('font-family');
  });

  // App font size: the CSS text tokens multiply by this scale (Layout's effect
  // keeps live slider changes in sync; index.tsx sets the initial value).
  createEffect(() => {
    document.documentElement.style.setProperty(
      '--app-font-scale',
      String(appFontScale(appFontSize())),
    );
  });

  return (
    <div
      class="app-container relative h-screen flex flex-col overflow-hidden"
      classList={{ maximized: windowMaximized() }}
      style={{ background: 'var(--app-bg)' }}
    >
      <div id="app-content" class="relative z-[1] flex flex-col flex-1 min-h-0">
        <AppBootstrap />
        <GlobalKeyboardHandler />
        <CommandPalette />
        <AnnouncementBanner />
        <Show when={isAuxRoute()}>
          <div class="h-10 shrink-0 flex items-center gap-1 px-3 [app-region:drag]">
            <button
              class="w-8 h-8 flex items-center justify-center rounded-md text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] [app-region:no-drag]"
              title={t('nav.chat')}
              onClick={() => {
                setSettingsTabActive(false);
                navigate('/chat');
              }}
            >
              <Icon name="chat" size={16} />
            </button>
            <button
              class="w-8 h-8 flex items-center justify-center rounded-md text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] [app-region:no-drag]"
              title={t('nav.settings')}
              onClick={() => {
                navigate('/chat');
                openSettingsTab();
              }}
            >
              <Icon src="/icons/app-logo/settings-gear.svg" class="w-4 h-4" />
            </button>
          </div>
        </Show>
        <main class="flex-1 relative overflow-hidden">
          <Transition name="page-fade">{props.children}</Transition>
        </main>
        <UpdateNotification />
      </div>
      <WindowControls />
      <TooltipHost />
    </div>
  );
};

export default Layout;
