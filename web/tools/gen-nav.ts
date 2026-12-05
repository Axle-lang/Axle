// Generate the docs sidebar nav from docs/public/SUMMARY.md (the docs
// table of contents — the single source of truth for doc structure).
// Writes apps/docs/src/lib/nav.json: [{ title, items: [{label, href, indent}] }].
// Run via `pnpm gen:nav`.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve, basename } from 'node:path';

interface NavItem {
  label: string;
  href: string;
  indent: boolean;
}

interface NavSection {
  title: string;
  items: NavItem[];
}

const here = dirname(fileURLToPath(import.meta.url)); // web/tools
const repoRoot = resolve(here, '..', '..');
const summary = readFileSync(resolve(repoRoot, 'docs/public/SUMMARY.md'), 'utf8');

// Map a SUMMARY.md link target to a docs-site route.
function toHref(target: string): string {
  const p = target.replace(/^\.\//, '').replace(/\\/g, '/');
  if (p === 'introduction.md') return '/';
  if (p === 'stdlib/reference/README.md') return '/reference';
  if (p.startsWith('stdlib/reference/')) return '/reference/' + basename(p, '.md');
  return '/' + p.replace(/\.md$/, '');
}

const LINK = /^(\s*)(?:-\s*)?\[([^\]]+)\]\(([^)]+)\)/;

const sections: NavSection[] = [];
let current: NavSection | null = null;

for (const raw of summary.split('\n')) {
  const header = /^#\s+(.+?)\s*$/.exec(raw);
  if (header) {
    const title = header[1];
    if (title.toLowerCase() === 'summary') continue; // SUMMARY.md title, not a section
    current = { title, items: [] };
    sections.push(current);
    continue;
  }
  const link = LINK.exec(raw);
  if (!link) continue;
  if (!current) {
    current = { title: 'Overview', items: [] };
    sections.push(current);
  }
  current.items.push({
    label: link[2].replace(/`/g, ''),
    href: toHref(link[3]),
    indent: link[1].length >= 4
  });
}

const out = resolve(here, '..', 'apps/docs/src/lib/nav.json');
writeFileSync(out, JSON.stringify(sections, null, 2) + '\n');
const count = sections.reduce((n, s) => n + s.items.length, 0);
console.log(`gen-nav: ${sections.length} sections, ${count} items -> apps/docs/src/lib/nav.json`);
