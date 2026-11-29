// The benchmark set gen-bench wrote, typed for the pages that render it.
// The JSON import is the trust boundary: its shape is the contract of
// tools/gen-bench.ts, which is the only writer.
import type { BenchmarkSet } from '$lib/types';
import benchmarksJson from '$lib/data/benchmarks.json';

export const benchmarks: BenchmarkSet = benchmarksJson;
