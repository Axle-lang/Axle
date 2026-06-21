import { redirect } from '@sveltejs/kit';

// The docs site has no separate introduction — the entry point goes
// straight to installing the compiler. Prerendered as a static redirect
// (adapter-static) via the inherited `prerender = true` from +layout.js.
export function load() {
  redirect(308, '/getting-started/install');
}
