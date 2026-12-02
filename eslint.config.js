import js from '@eslint/js';
import prettier from 'eslint-config-prettier';
import solid from 'eslint-plugin-solid';
import globals from 'globals';
import tseslint from 'typescript-eslint';

export default tseslint.config(
  {
    ignores: [
      'dist/**',
      'node_modules/**',
      'src-tauri/**',
      '.temp/**',
      'public/**',
      'docs/assets/**',
      'aio-models-data/**',
    ],
  },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  {
    files: ['src/**/*.{ts,tsx}'],
    languageOptions: {
      globals: globals.browser,
    },
    plugins: {
      solid,
    },
    rules: {
      ...solid.configs['flat/typescript'].rules,
      'no-unassigned-vars': 'off',
      '@typescript-eslint/no-explicit-any': 'off',
    },
  },
  {
    files: ['*.config.js', 'scripts/**/*.mjs'],
    languageOptions: {
      globals: globals.node,
    },
  },
  {
    // Micro-app SDK / UI packages run inside the sandboxed app document (browser context),
    // and the example bundles are plain browser scripts copied into catalog submissions.
    files: ['packages/app-sdk/**/*.js', 'packages/app-ui/**/*.js', 'examples/**/*.js'],
    languageOptions: {
      globals: globals.browser,
    },
  },
  prettier,
);
