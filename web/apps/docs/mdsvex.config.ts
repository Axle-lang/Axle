import type { MdsvexOptions } from 'mdsvex';
import remarkGfm from 'remark-gfm';
import rehypeSlug from 'rehype-slug';
import { highlight } from '@axle/ui/tokenizer';

// The mdast/hast fields the transforms below read and write. Typed here rather
// than through @types/mdast and @types/hast, which this app does not depend on.
interface TreeNode {
  type: string;
  tagName?: string;
  url?: string;
  properties?: Record<string, unknown>;
  children?: TreeNode[];
}

// Code blocks: the shared tokenizer highlights Axle, the comparison
// languages (C/C++/Rust/Go/Java) and shell. Curly braces are
// entity-escaped so mdsvex doesn't read them as Svelte expressions.
const PRE_CLASS =
  'not-prose overflow-x-auto rounded-lg border border-line bg-surface my-5 px-5 py-4 font-mono text-[13px] leading-relaxed';

function highlighter(code: string, lang: string | null | undefined): string {
  const safe = highlight(code, lang ?? undefined)
    .replace(/\{/g, '&#123;')
    .replace(/\}/g, '&#125;');
  return `<pre class="${PRE_CLASS}"><code class="text-fg">${safe}</code></pre>`;
}

// Tailwind Typography gives a table no scroll container of its own, so a
// table wider than the column widens the page instead of scrolling inside
// it. Wrapping each one in a block gives it a box of its own to scroll in;
// the table keeps `width: 100%`, so it still fills the column when it fits
// and overflows into the scroll only when its content outgrows it.
function rehypeScrollableTables() {
  const wrap = (node: TreeNode): TreeNode => {
    if (node.tagName === 'table') {
      return {
        type: 'element',
        tagName: 'div',
        properties: { className: ['table-scroll'] },
        children: [node]
      };
    }
    if (node.children) node.children = node.children.map(wrap);
    return node;
  };
  return (tree: TreeNode) => {
    tree.children = tree.children?.map(wrap);
  };
}

// Map a docs/public-relative path to a docs-site route (mirrors gen-nav).
function toHref(p: string): string {
  if (p === 'introduction.md') return '/';
  if (p === 'stdlib/reference/README.md') return '/reference';
  if (p.startsWith('stdlib/reference/'))
    return '/reference/' + p.slice('stdlib/reference/'.length).replace(/\.md$/, '');
  return '/' + p.replace(/\.md$/, '');
}

function posixResolve(dir: string, rel: string): string {
  const out: string[] = [];
  for (const seg of (dir ? dir.split('/') : []).concat(rel.split('/'))) {
    if (seg === '' || seg === '.') continue;
    if (seg === '..') out.pop();
    else out.push(seg);
  }
  return out.join('/');
}

// Rewrite in-page Markdown links to .md docs into their site routes,
// resolved relative to the current page's location.
function remarkRewriteLinks() {
  return (tree: TreeNode, file: { filename?: string; path?: string }) => {
    const fname = (file.filename || file.path || '').replace(/\\/g, '/');
    const m = fname.match(/\/content\/prose\/(.*)$/);
    const fromRel = m ? m[1] : '';
    const fromDir = fromRel.includes('/') ? fromRel.slice(0, fromRel.lastIndexOf('/')) : '';

    const rewrite = (url: string): string => {
      if (/^[a-z]+:/i.test(url) || url.startsWith('/') || url.startsWith('#')) return url;
      const hash = url.indexOf('#');
      const frag = hash >= 0 ? url.slice(hash) : '';
      const p = hash >= 0 ? url.slice(0, hash) : url;
      if (!p.endsWith('.md')) return url;
      return toHref(posixResolve(fromDir, p)) + frag;
    };

    const walk = (node: TreeNode): void => {
      if (node.type === 'link' && typeof node.url === 'string') node.url = rewrite(node.url);
      if (node.children) for (const c of node.children) walk(c);
    };
    walk(tree);
  };
}

type MdsvexPlugin = NonNullable<MdsvexOptions['rehypePlugins']>[number];

// rehype-slug types its tree against a newer @types/unist than the one mdsvex's
// Plugin type resolves to; the plugin is the same function at runtime.
const rehypeSlugPlugin = rehypeSlug as unknown as MdsvexPlugin;

export const mdsvexOptions: MdsvexOptions = {
  extensions: ['.svx', '.md'],
  highlight: { highlighter },
  remarkPlugins: [remarkGfm, remarkRewriteLinks],
  rehypePlugins: [rehypeSlugPlugin, rehypeScrollableTables]
};
