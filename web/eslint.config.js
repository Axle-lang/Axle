import js from '@eslint/js';
import svelte from 'eslint-plugin-svelte';
import globals from 'globals';
import prettier from 'eslint-config-prettier';

// Shared flat config for the whole workspace (the landing + docs apps).
export default [
  {
    ignores: [
      '**/build/',
      '**/.svelte-kit/',
      '**/dist/',
      '**/node_modules/',
      'apps/docs/src/content/**',
      '**/*.json',
      'pnpm-lock.yaml'
    ]
  },
  js.configs.recommended,
  ...svelte.configs.recommended,
  prettier,
  ...svelte.configs.prettier,
  {
    languageOptions: {
      ecmaVersion: 2023,
      sourceType: 'module',
      globals: { ...globals.browser, ...globals.node }
    },
    rules: {
      // We render only our own trusted HTML (syntax-highlighted code, mdsvex output).
      'svelte/no-at-html-tags': 'off',
      // Static, never-reordered lists — keys would add noise without benefit.
      'svelte/require-each-key': 'off',
      // Links go through our own cross-domain route() helper, not SvelteKit's resolve().
      'svelte/no-navigation-without-resolve': 'off',
      'no-unused-vars': ['error', { argsIgnorePattern: '^_', varsIgnorePattern: '^_' }]
    }
  }
];
