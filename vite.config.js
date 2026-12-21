import { defineConfig } from 'vite';
import solid from 'vite-plugin-solid';
import tailwindcss from '@tailwindcss/vite';

const host = process.env.TAURI_DEV_HOST;
// vitest reuses this config: solid-refresh's virtual HMR module resolves to an
// invalid file:// URL under vitest and crashes before any test runs, so the
// plugin runs without hot wiring there (app dev keeps HMR).
const isTest = !!process.env.VITEST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [
    solid({ hot: !isTest }),
    // Tailwind v4 via its dedicated Vite plugin (no PostCSS layer; postcss.config.js is gone).
    tailwindcss(),
  ],

  // Unit tests cover pure-logic modules AND one DOM-render suite
  // (SubagentConversationView.dom.test.tsx opts into happy-dom via a docblock;
  // node remains the default so the other tests keep the zero-setup stack).
  test: {
    environment: 'node',
    include: ['src/**/*.{test,spec}.{ts,tsx}'],
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    // Bind IPv4 loopback explicitly: with `host: false` Node resolves
    // "localhost" to ::1, and where IPv6 loopback is blocked (WSAEACCES) the
    // Tauri CLI's dev-server probe on http://localhost:1420 never succeeds — the
    // CLI then waits forever on "Waiting for your frontend dev server to start"
    // while Vite reports itself ready. TAURI_DEV_HOST still wins, so on-device
    // (mobile/LAN) debugging is unaffected.
    host: host || '127.0.0.1',
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ['**/src-tauri/**'],
    },
  },
}));
