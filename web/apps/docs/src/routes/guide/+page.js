import { redirect } from '@sveltejs/kit';

// `route('guide')` (the header + landing "Get Started" target) lands on
// installing the compiler — there is no separate guide overview page.
export function load() {
  redirect(308, '/getting-started/install');
}
