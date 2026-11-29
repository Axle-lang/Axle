import type { PageLoad } from './$types';
import { redirect } from '@sveltejs/kit';

// `route('guide')` (the header + landing "Get Started" target) lands on
// installing the compiler — there is no separate guide overview page.
export const load: PageLoad = () => {
  redirect(308, '/getting-started/install');
};
