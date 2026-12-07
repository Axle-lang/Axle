import { mdsvex } from 'mdsvex';
import tailwindcss from '@tailwindcss/vite';
import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
import { csp } from '../../csp';
import { mdsvexOptions } from './mdsvex.config';

export default defineConfig({
  plugins: [
    tailwindcss(),
    sveltekit({
      compilerOptions: {
        // Force runes mode for the project, except for libraries. Can be removed in svelte 6.
        runes: ({ filename }) =>
          filename.split(/[/\\]/).includes('node_modules') ? undefined : true
      },
      adapter: adapter(),
      preprocess: [mdsvex(mdsvexOptions)],
      extensions: ['.svelte', '.svx', '.md'],
      // Some links point at not-yet-built routes; warn instead of aborting.
      csp,
      prerender: { handleHttpError: 'warn', handleMissingId: 'warn' }
    })
  ]
});
