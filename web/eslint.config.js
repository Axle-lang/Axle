import js from '@eslint/js';
import svelte from 'eslint-plugin-svelte';
import globals from 'globals';
import prettier from 'eslint-config-prettier';
import tseslint from 'typescript-eslint';

// Shared flat config for the whole workspace (the landing + docs apps and tools/).
// This file stays JavaScript: a .ts config would sit outside every tsconfig.json.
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
  },
  // TypeScript: .ts files are parsed and type-checked against the nearest
  // tsconfig.json (apps/*, tools/); .svelte scripts with lang="ts" use the
  // same parser through svelte-eslint-parser.
  tseslint.configs.eslintRecommended,
  ...tseslint.configs.recommendedTypeCheckedOnly.map((config) => ({
    ...config,
    files: ['**/*.ts']
  })),
  {
    files: ['**/*.ts'],
    languageOptions: {
      parser: tseslint.parser,
      parserOptions: { projectService: true, tsconfigRootDir: import.meta.dirname }
    }
  },
  {
    files: ['**/*.svelte'],
    languageOptions: {
      parserOptions: {
        parser: tseslint.parser,
        projectService: true,
        extraFileExtensions: ['.svelte'],
        tsconfigRootDir: import.meta.dirname
      }
    }
  },
  {
    files: ['**/*.ts', '**/*.svelte'],
    plugins: { '@typescript-eslint': tseslint.plugin },
    rules: {
      'no-unused-vars': 'off',
      '@typescript-eslint/no-unused-vars': [
        'error',
        { argsIgnorePattern: '^_', varsIgnorePattern: '^_' }
      ]
    }
  }
];
