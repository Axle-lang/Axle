import { recipes, scenarios, features, landing } from '$lib/server/examples.js';
import benchmarks from '$lib/data/benchmarks.json';

// Parsed from content/*.md at build (prerender); benchmarks from gen-bench.
export function load() {
  return { recipes, scenarios, features, landing, benchmarks };
}
