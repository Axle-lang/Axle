import type { EntryGenerator, PageLoad } from './$types';
import { error } from '@sveltejs/kit';
import { pages } from '$lib/prose';

// Prerender one page per prose slug (the route is otherwise dynamic).
export const entries: EntryGenerator = () => Object.keys(pages).map((slug) => ({ slug }));

export const load: PageLoad = ({ params }) => {
  // error() throws the HTTP error itself, so it is not wrapped in `throw`.
  if (!pages[params.slug]) error(404, `No documentation page: ${params.slug}`);
  return { slug: params.slug };
};
