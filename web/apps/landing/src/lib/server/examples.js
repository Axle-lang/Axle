// Build-time only (lives under $lib/server, so it never reaches the
// client bundle). Parses the hero recipe cards and the side-by-side
// comparison scenarios from Markdown: YAML frontmatter for metadata,
// fenced code blocks for the code. The components receive plain data.
import matter from 'gray-matter';
import landingDoc from '../../../content/landing.md?raw';

const recipeRaw = import.meta.glob('../../../content/recipes/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});
const scenarioRaw = import.meta.glob('../../../content/scenarios/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});
const featureRaw = import.meta.glob('../../../content/features/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});

/** Extract the first fenced code block per language: { lang: code }. */
function fences(body) {
  const out = {};
  const re = /```([a-zA-Z0-9+#]+)\n([\s\S]*?)```/g;
  let m;
  while ((m = re.exec(body)) !== null) {
    const lang = m[1].toLowerCase();
    if (!(lang in out)) out[lang] = m[2].replace(/\n$/, '');
  }
  return out;
}

/** Map a Markdown fence tag to a comparison column key. */
const COLUMN_BY_FENCE = { c: 'C', cpp: 'C++', rust: 'Rust', go: 'Go', java: 'Java' };

/** Glob entries sorted by their (numeric-prefixed) file path. */
function sortedByPath(globbed) {
  return Object.keys(globbed)
    .sort()
    .map((key) => globbed[key]);
}

export const recipes = sortedByPath(recipeRaw).map((raw) => {
  const { data, content } = matter(raw);
  return {
    file: data.file,
    title: data.title,
    note: data.note,
    src: fences(content).axle ?? ''
  };
});

export const scenarios = sortedByPath(scenarioRaw).map((raw) => {
  const { data, content } = matter(raw);
  const blocks = fences(content);
  const notes = data.notes ?? {};
  const langs = {};
  for (const [fence, column] of Object.entries(COLUMN_BY_FENCE)) {
    if (blocks[fence]) langs[column] = { src: blocks[fence], note: notes[column] ?? '' };
  }
  return { label: data.label, file: data.file, axle: blocks.axle ?? '', langs };
});

// A minimal inline formatter for card copy: HTML-escape first, then map
// **bold** and ==highlight== to markup. Keeps the source Markdown clean
// (no raw HTML in the .md), rendered via {@html} on the card side.
function inlineFmt(md) {
  return md
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>')
    .replace(/==(.+?)==/g, '<span class="mark text-accent">$1</span>');
}

// "Why Axle" cards: frontmatter icon/title, the body is the description
// (Markdown with **bold** / ==highlight==, formatted by inlineFmt).
export const features = sortedByPath(featureRaw).map((raw) => {
  const { data, content } = matter(raw);
  return { icon: data.icon, title: data.title, desc: inlineFmt(content.trim()) };
});

// Hero / "Why Axle" header / CTA copy (all in the frontmatter).
export const landing = matter(landingDoc).data;
