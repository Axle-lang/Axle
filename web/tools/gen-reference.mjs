// Generate the stdlib API reference JSON consumed by apps/docs.
// Runs axle_doc (lexer-only, no LLVM) and writes one {slug}.json per
// module plus index.json into apps/docs/src/content/reference.
//
// Usage: node web/tools/gen-reference.mjs   (run from anywhere)
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url)); // web/tools
const repoRoot = resolve(here, '..', '..'); // repository root
const out = 'web/apps/docs/src/content/reference';

console.log(`axle_doc → ${out}`);
execFileSync(
  'cargo',
  ['run', '-q', '-p', 'axle_doc', '--', '--root', 'crates/5-stdlib/axle_stdlib/axle', '--out', out],
  { cwd: repoRoot, stdio: 'inherit' }
);
