// The prose doc pages, compiled by mdsvex at build. Each .md under
// content/prose (copied from docs/public by gen-docs) becomes a Svelte
// component, keyed by slug. Per-page SEO metadata is taken from
// frontmatter (title / description / tags) when present, otherwise
// derived from the first heading + first paragraph.
import type { ProseModule, ProsePage } from './types';

const mods = import.meta.glob<ProseModule>('../content/prose/**/*.md', { eager: true });
const raws = import.meta.glob<string>('../content/prose/**/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});

function firstHeading(md: string): string | null {
  const m = md.match(/^#\s+(.+?)\s*$/m);
  return m ? m[1].trim().replace(/[`*_]/g, '') : null;
}

function firstParagraph(md: string): string {
  const buf: string[] = [];
  for (const line of md.split('\n')) {
    const t = line.trim();
    const skip = !t || /^(#|```|\||[-*>]\s|<!--)/.test(t);
    if (skip) {
      if (buf.length) break;
      continue;
    }
    buf.push(t);
  }
  const s = buf
    .join(' ')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .replace(/[*_]/g, '');
  return s.length > 200 ? s.slice(0, 197).trimEnd() + '…' : s;
}

export const pages: Record<string, ProsePage> = {};
for (const [path, mod] of Object.entries(mods)) {
  const slug = path.replace(/^.*\/content\/prose\//, '').replace(/\.md$/, '');
  const fm = mod.metadata ?? {};
  const raw = raws[path] ?? '';
  pages[slug] = {
    Component: mod.default,
    title: fm.title ?? firstHeading(raw) ?? slug,
    description: fm.description ?? firstParagraph(raw),
    tags: fm.tags ?? []
  };
}
