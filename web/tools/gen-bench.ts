// Normalise `axle bench --format json` output into the shape the
// benchmarks page + landing preview consume. CI runs
//   axle bench tests/bench/<name>/<stem>.axle --compare cpp,rust --format json
// for each program and drops the BenchReport JSON into web/bench-input/;
// this reads the variants (language × opt-level) + sibling sources and
// writes apps/landing/src/lib/data/benchmarks.json. Programs are grouped
// into categories via an optional tests/bench/manifest.json
//   { "mandelbrot": { "category": "Numerics", "blurb": "…" }, … }
// With no input it keeps the committed sample. Run via `pnpm gen:bench`.
import { readFileSync, writeFileSync, readdirSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve, join, basename, extname } from 'node:path';

// The shape the landing app's benchmarks.json carries (apps/landing/src/lib/types.ts).
interface Metric {
  key: string;
  label: string;
  unit: string;
  group: string;
  lowerBetter: boolean;
}

interface BenchResult {
  lang: string;
  opt: string;
  runMs: number;
  runRssKb: number;
  compileMs: number;
  compileRssKb: number;
  binaryBytes: number;
}

interface BenchProgram {
  name: string;
  blurb: string;
  sources: Record<string, string>;
  results: BenchResult[];
}

interface BenchCategory {
  name: string;
  programs: BenchProgram[];
}

// The `axle bench --format json` report, as far as this generator reads it.
interface BenchVariant {
  language: string;
  opt_level: number;
  exec?: { mean_ms?: number; peak_max_rss_kb?: number };
  compile?: { mean_ms?: number; peak_max_rss_kb?: number };
  binary_size_bytes?: number;
}

interface BenchReport {
  input?: string;
  variants?: BenchVariant[];
}

interface ProgramManifestEntry {
  category?: string;
  blurb?: string;
}

const here = dirname(fileURLToPath(import.meta.url)); // web/tools
const repoRoot = resolve(here, '..', '..');
const inputDir = process.argv[2] || resolve(repoRoot, 'web/bench-input');
const out = resolve(here, '..', 'apps/landing/src/lib/data/benchmarks.json');

// Stamp the compiler version these numbers were measured against, so the
// site can render "Benchmarks for vX.Y.Z". Read from the SSOT Cargo.toml
// like gen-version; null if it cannot be parsed (the badge then falls
// back to the live site version).
const cargoToml = readFileSync(resolve(repoRoot, 'Cargo.toml'), 'utf8');
const version: string | null =
  cargoToml.match(/\[workspace\.package\][\s\S]*?\bversion\s*=\s*"([^"]+)"/)?.[1] ?? null;

// One time column per group, not two. On a single-threaded program the CPU
// time a run costs tracks its wall clock within a few percent, so the pair
// reads as the same number twice; the wall clock is the one a user waits for
// and the one the rows are sorted by. The only programs that separate the two
// are the concurrent ones, where `axle bench` reports the split locally.
const METRICS: Metric[] = [
  { key: 'runMs', label: 'Run time', unit: 'ms', group: 'Run', lowerBetter: true },
  { key: 'runRssKb', label: 'RAM', unit: 'KB', group: 'Run', lowerBetter: true },
  { key: 'compileMs', label: 'Compile time', unit: 'ms', group: 'Compile', lowerBetter: true },
  { key: 'compileRssKb', label: 'RAM', unit: 'KB', group: 'Compile', lowerBetter: true },
  { key: 'binaryBytes', label: 'Binary', unit: 'B', group: 'Output', lowerBetter: true }
];
const LANG: Record<string, string | undefined> = { axle: 'Axle', cpp: 'C++', rust: 'Rust' };
const EXT: Record<string, string> = { '.axle': 'Axle', '.cpp': 'C++', '.cc': 'C++', '.rs': 'Rust' };

if (!existsSync(inputDir)) {
  console.warn(`gen-bench: no bench input at ${inputDir} — keeping the committed sample.`);
  process.exit(0);
}
const files = readdirSync(inputDir).filter((f) => f.endsWith('.json'));
if (files.length === 0) {
  console.warn(`gen-bench: ${inputDir} has no *.json — keeping the committed sample.`);
  process.exit(0);
}

// JSON is the trust boundary here: the reports come from `axle bench` and the
// manifest is hand-written; the shapes above are the contract they must meet.
function readJson<T>(path: string): T {
  return JSON.parse(readFileSync(path, 'utf8')) as T;
}

const manifestPath = resolve(repoRoot, 'tests/bench/manifest.json');
const manifest: Record<string, ProgramManifestEntry | undefined> = existsSync(manifestPath)
  ? readJson<Record<string, ProgramManifestEntry>>(manifestPath)
  : {};

const langs = new Set<string>();

function readSources(inputPath: string | undefined): Record<string, string> {
  const sources: Record<string, string> = {};
  if (!inputPath) return sources;
  const abs = resolve(repoRoot, inputPath);
  const dir = dirname(abs);
  const stem = basename(abs, extname(abs));
  for (const [ext, lang] of Object.entries(EXT)) {
    const p = join(dir, stem + ext);
    if (existsSync(p)) sources[lang] = readFileSync(p, 'utf8').trimEnd();
  }
  return sources;
}

const programs = files.map((f) => {
  const report = readJson<BenchReport>(join(inputDir, f));
  const name = basename(report.input ?? f, extname(report.input ?? f));
  const results: BenchResult[] = (report.variants ?? []).map((v) => {
    const lang = LANG[v.language] ?? v.language;
    langs.add(lang);
    return {
      lang,
      opt: `-O${v.opt_level}`,
      runMs: Math.round(v.exec?.mean_ms ?? 0),
      runRssKb: v.exec?.peak_max_rss_kb ?? 0,
      compileMs: Math.round(v.compile?.mean_ms ?? 0),
      compileRssKb: v.compile?.peak_max_rss_kb ?? 0,
      binaryBytes: v.binary_size_bytes ?? 0
    };
  });
  return {
    name,
    blurb: manifest[name]?.blurb ?? '',
    category: manifest[name]?.category ?? 'Benchmarks',
    sources: readSources(report.input),
    results
  };
});

// Group into categories, preserving first-seen order.
const byCat = new Map<string, BenchProgram[]>();
for (const p of programs) {
  const bucket = byCat.get(p.category) ?? [];
  bucket.push({ name: p.name, blurb: p.blurb, sources: p.sources, results: p.results });
  byCat.set(p.category, bucket);
}
const categories: BenchCategory[] = [...byCat].map(([name, programs]) => ({ name, programs }));

writeFileSync(
  out,
  JSON.stringify(
    { sample: false, version, langs: [...langs], metrics: METRICS, categories },
    null,
    2
  ) + '\n'
);
console.log(
  `gen-bench: ${programs.length} program(s) in ${categories.length} categor(ies) -> benchmarks.json`
);
