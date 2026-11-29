// Category pages of the benchmark set: the URL slug of a category and the
// lookup both the index and the per-category pages share, so a link and the
// page it points at can never disagree about the spelling.
import type { BenchCategory } from '@axle/ui';
import type { BenchmarkSet } from '$lib/types';

/** The path segment of a category: lowercase words joined by dashes. */
export function categorySlug(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/(^-|-$)/g, '');
}

/** Every category of the set with its slug, in the order the set lists them. */
export function categoryEntries(set: BenchmarkSet): { slug: string; category: BenchCategory }[] {
  return (set.categories ?? []).map((category) => ({
    slug: categorySlug(category.name),
    category
  }));
}
