// Copy the hand-written prose docs (docs/public/**/*.md) into the docs app
// so mdsvex can compile them as pages. Excludes SUMMARY.md, the home
// (introduction.md, rendered by the custom landing route), and the
// auto-generated stdlib reference (handled by gen-reference). Run via
// `pnpm gen:docs`.
import { readdirSync, statSync, mkdirSync, copyFileSync, rmSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve, relative, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url)); // web/tools
const repoRoot = resolve(here, '..', '..');
const src = resolve(repoRoot, 'docs/public');
const dest = resolve(here, '..', 'apps/docs/src/content/prose');

const EXCLUDE_DIRS = new Set(['reference']); // stdlib/reference → gen-reference
const EXCLUDE_FILES = new Set(['SUMMARY.md', 'introduction.md']);

if (existsSync(dest)) rmSync(dest, { recursive: true, force: true });
mkdirSync(dest, { recursive: true });

let count = 0;
function walk(dir: string): void {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) {
      if (!EXCLUDE_DIRS.has(name)) walk(full);
      continue;
    }
    if (!name.endsWith('.md') || EXCLUDE_FILES.has(name)) continue;
    const rel = relative(src, full);
    const out = join(dest, rel);
    mkdirSync(dirname(out), { recursive: true });
    copyFileSync(full, out);
    count++;
  }
}
walk(src);
console.log(`gen-docs: copied ${count} prose pages -> apps/docs/src/content/prose`);
