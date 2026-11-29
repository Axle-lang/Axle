import type { PageServerLoad } from './$types';
import { benchmarks } from '$lib/server/benchmarks';

export const load: PageServerLoad = () => {
  return { benchmarks };
};
