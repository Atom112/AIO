import { defineConfig } from 'vitest/config';
import solid from 'vite-plugin-solid';

// Unit tests cover pure-logic modules AND one DOM-render suite
// (SubagentConversationView.dom.test.tsx opts into happy-dom via a docblock;
// node remains the default so the other tests keep the zero-setup stack).
// vite-plugin-solid is required for vitest to transform .tsx (same as the app);
// hot:false drops the solid-refresh HMR wiring — vitest resolves its virtual
// module as an invalid file:// URL and crashes before running any test.
export default defineConfig({
  plugins: [solid({ hot: false })],
  test: {
    environment: 'node',
    include: ['src/**/*.{test,spec}.{ts,tsx}'],
  },
});
