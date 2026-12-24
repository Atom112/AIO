/**
 * @file index.tsx
 * @description App entry point: renders the root node, wires up all routes, and enables lazy loading with Suspense.
 */
import { render } from 'solid-js/web';
import { Router, Route, Navigate, useLocation, useNavigate } from '@solidjs/router';
import { lazy, Suspense, Component, onMount } from 'solid-js';
import Layout from './Layout.tsx';
import './index.css';
import {
  initMcpServers,
  initSkills,
  initProjects,
  initProfileModelOverrides,
  initCustomSubagentProfiles,
  initEngineScan,
  appFontScale,
  appFontSize,
} from './core/store/store';
import { t } from './core/i18n';
import { reconcileActiveStreamKeys } from './core/api/chat';
import { setIsThinking } from './core/store/stream';
import { initCloud } from './core/store/cloud';
import { openSettingsTab } from './core/store/store';

// Apply the persisted app font-size scale before the first render (avoids a
// standard-size flash; Layout keeps it in sync afterwards).
document.documentElement.style.setProperty('--app-font-scale', String(appFontScale(appFontSize())));

// Set the mode before first paint so a persisted dark scheme never flashes the
// light defaults; the palette effect replaces the default scheme tokens afterwards.
try {
  if (localStorage.getItem('dark-mode') === 'true') {
    document.documentElement.setAttribute('data-theme', 'dark');
  }
} catch {
  // Restricted storage: the CSS default (light) stays valid.
}

// Initialize the project list on app startup
initProjects();
// Initialize MCP servers on app startup (load configs + auto-connect servers marked autoStart)
initMcpServers();
initSkills();
// Initialize per-profile model overrides on app startup
initProfileModelOverrides();
// Initialize custom subagent profiles on app startup
initCustomSubagentProfiles();
// Scan for installed inference engines on app startup
initEngineScan();
// Restore the optional team-cloud link (session + change loop) on startup
initCloud();
// Reconcile stream ownership after a webview reload: backend turn tasks survive a
// reload while the module-level stop keys do not — re-import them so the stop button
// and the thinking state keep working for in-flight turns.
void reconcileActiveStreamKeys()
  .then((n) => {
    if (n > 0) setIsThinking(true);
  })
  .catch(() => {
    // Backend not ready yet (cold start): no streams to reconcile.
  });

/**
 * Detect the weak Linux/WebKitGTK rendering engine and enable performance-degradation styles
 * only on that platform (`backdrop-filter: none`, opacity-only message animations). Windows(WebView2)/macOS(WKWebView)
 * do not set `data-webkitgtk`, so visuals and effects are unchanged.
 */
function enableWebKitGTKDegrade() {
  try {
    const ua = navigator.userAgent.toLowerCase();
    const isWebKitGTK = ua.includes('linux') && ua.includes('webkit') && !ua.includes('chrome');
    if (isWebKitGTK) {
      document.documentElement.setAttribute('data-webkitgtk', '');
    }
  } catch {
    /* Ignore in non-browser environments */
  }
}
enableWebKitGTKDegrade();

const ChatPage = lazy(() => import('./features/chat/ChatPage'));

/**
 * Legacy /settings deep links (including `#settings-app` and `?tool=<id>`) open the
 * settings tab inside the chat shell and immediately replace the route.
 */
const SettingsRedirect: Component = () => {
  const location = useLocation();
  const navigate = useNavigate();
  onMount(() => {
    const hash = location.hash;
    const section = hash.startsWith('#settings-') ? hash.slice('#settings-'.length) : undefined;
    const tool = new URLSearchParams(location.search).get('tool') ?? undefined;
    // CLI-tool config moved into Settings → CLI tools; the tool deep link
    // lands on that section (it can no longer open a dedicated chat tab).
    openSettingsTab(tool ? { section: 'cli-tools' } : { section });
    navigate('/chat', { replace: true });
  });
  return null;
};

render(
  () => (
    <Suspense
      fallback={
        <div class="flex items-center justify-center h-screen w-screen text-[rgba(var(--text-base-rgb),0.5)]">
          {t('common.loading')}
        </div>
      }
    >
      <Router root={Layout}>
        <Route path="/" component={() => <Navigate href="/chat" />} />
        <Route path="/chat" component={ChatPage} />
        <Route path="/harness" component={lazy(() => import('./features/harness/HarnessPage'))} />
        <Route path="/apps" component={lazy(() => import('./features/apps/AppsPage'))} />
        {/* Settings is a tab of the chat shell; the route only forwards deep links. */}
        <Route path="/settings" component={SettingsRedirect} />
      </Router>
    </Suspense>
  ),
  document.getElementById('root') as HTMLElement,
);
