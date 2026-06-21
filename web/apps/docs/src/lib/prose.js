// The prose doc pages, compiled by mdsvex at build. Each .md under
// content/prose (copied from docs/src by gen-docs) becomes a Svelte
// component, keyed by slug. Per-page SEO metadata is taken from
// frontmatter (title / description / tags) when present, otherwise
// derived from the first heading + first paragraph.
const mods = import.meta.glob('../content/prose/**/*.md', { eager: true });
const raws = import.meta.glob('../content/prose/**/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});

function firstHeading(md) {
  const m = md.match(/^#\s+(.+?)\s*$/m);
  return m ? m[1].trim().replace(/[`*_]/g, '') : null;
}

function firstParagraph(md) {
  const buf = [];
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

/** @type {Record<string, { Component: any, title: string, description: string, tags: string[] }>} */
export const pages = {};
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
