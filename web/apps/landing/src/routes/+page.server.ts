import type { PageServerLoad } from './$types';
import { recipes, scenarios, features, landing } from '$lib/server/examples';
import { benchmarks } from '$lib/server/benchmarks';

// Parsed from content/*.md at build (prerender); benchmarks from gen-bench.
export const load: PageServerLoad = () => {
  return { recipes, scenarios, features, landing, benchmarks };
};
