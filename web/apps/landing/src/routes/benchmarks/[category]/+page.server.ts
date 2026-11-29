import { error } from '@sveltejs/kit';
import type { EntryGenerator, PageServerLoad } from './$types';
import { categoryEntries } from '$lib/benchmarkCategories';
import { benchmarks } from '$lib/server/benchmarks';

// One prerendered page per category, so a crawler reads every table as plain
// HTML instead of waiting for a client-side tab switch.
export const entries: EntryGenerator = () =>
  benchmarks.sample ? [] : categoryEntries(benchmarks).map(({ slug }) => ({ category: slug }));

export const load: PageServerLoad = ({ params }) => {
  const all = categoryEntries(benchmarks);
  const index = all.findIndex(({ slug }) => slug === params.category);
  if (benchmarks.sample || index < 0) {
    error(404, 'Unknown benchmark category');
  }
  const previous = all[index - 1];
  const next = all[index + 1];
  return {
    category: all[index].category,
    slug: all[index].slug,
    metrics: benchmarks.metrics,
    version: benchmarks.version,
    previous: previous && { slug: previous.slug, name: previous.category.name },
    next: next && { slug: next.slug, name: next.category.name }
  };
};
