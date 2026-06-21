import { error } from '@sveltejs/kit';
import { pages } from '$lib/prose.js';

// Prerender one page per prose slug (the route is otherwise dynamic).
export function entries() {
  return Object.keys(pages).map((slug) => ({ slug }));
}

export function load({ params }) {
  if (!pages[params.slug]) throw error(404, `No documentation page: ${params.slug}`);
  return { slug: params.slug };
}
