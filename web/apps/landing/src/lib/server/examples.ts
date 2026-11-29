// Build-time only (lives under $lib/server, so it never reaches the
// client bundle). Parses the hero recipe cards and the side-by-side
// comparison scenarios from Markdown: YAML frontmatter for metadata,
// fenced code blocks for the code. The components receive plain data.
import type { ComparisonColumn, Feature, LandingCopy, Recipe, Scenario } from '$lib/types';
import matter from 'gray-matter';
import { icons, type IconName } from '@axle/ui';
import landingDoc from '../../../content/landing.md?raw';

// Frontmatter is author-written content; these interfaces are its contract.
// The gray-matter result is `{ [key: string]: any }`, so each cast is the
// point where that contract is taken on.
interface RecipeFrontmatter {
  file: string;
  title: string;
  note: string;
}

interface ScenarioFrontmatter {
  label: string;
  file: string;
  notes?: Partial<Record<ComparisonColumn, string>>;
}

interface FeatureFrontmatter {
  icon: string;
  title: string;
}

const recipeRaw = import.meta.glob<string>('../../../content/recipes/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});
const scenarioRaw = import.meta.glob<string>('../../../content/scenarios/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});
const featureRaw = import.meta.glob<string>('../../../content/features/*.md', {
  query: '?raw',
  import: 'default',
  eager: true
});

/** Extract the first fenced code block per language: { lang: code }. */
function fences(body: string): Record<string, string | undefined> {
  const out: Record<string, string | undefined> = {};
  const re = /```([a-zA-Z0-9+#]+)\r?\n([\s\S]*?)```/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(body)) !== null) {
    const lang = m[1].toLowerCase();
    if (!(lang in out)) out[lang] = m[2].replace(/\r?\n$/, '').replace(/\r\n/g, '\n');
  }
  return out;
}

/** Map a Markdown fence tag to a comparison column key. */
const COLUMN_BY_FENCE: Record<string, ComparisonColumn> = {
  c: 'C',
  cpp: 'C++',
  rust: 'Rust',
  go: 'Go',
  java: 'Java'
};

/** Glob entries sorted by their (numeric-prefixed) file path. */
function sortedByPath<T>(globbed: Record<string, T>): T[] {
  return Object.keys(globbed)
    .sort()
    .map((key) => globbed[key]);
}

/** Whether a frontmatter icon names one of the design system's icons. */
function isIconName(name: string): name is IconName {
  return name in icons;
}

export const recipes: Recipe[] = sortedByPath(recipeRaw).map((raw) => {
  const { data, content } = matter(raw);
  const meta = data as RecipeFrontmatter;
  return {
    file: meta.file,
    title: meta.title,
    note: meta.note,
    src: fences(content).axle ?? ''
  };
});

export const scenarios: Scenario[] = sortedByPath(scenarioRaw).map((raw) => {
  const { data, content } = matter(raw);
  const meta = data as ScenarioFrontmatter;
  const blocks = fences(content);
  const notes = meta.notes ?? {};
  const langs: Scenario['langs'] = {};
  for (const [fence, column] of Object.entries(COLUMN_BY_FENCE)) {
    const src = blocks[fence];
    if (src) langs[column] = { src, note: notes[column] ?? '' };
  }
  return { label: meta.label, file: meta.file, axle: blocks.axle ?? '', langs };
});

// A minimal inline formatter for card copy: HTML-escape first, then map
// **bold** and ==highlight== to markup. Keeps the source Markdown clean
// (no raw HTML in the .md), rendered via {@html} on the card side.
function inlineFmt(md: string): string {
  return md
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>')
    .replace(/==(.+?)==/g, '<span class="mark text-accent">$1</span>');
}

// "Why Axle" cards: frontmatter icon/title, the body is the description
// (Markdown with **bold** / ==highlight==, formatted by inlineFmt). An icon
// the design system does not ship fails the build instead of rendering blank.
export const features: Feature[] = sortedByPath(featureRaw).map((raw) => {
  const { data, content } = matter(raw);
  const meta = data as FeatureFrontmatter;
  if (!isIconName(meta.icon)) throw new Error(`features: unknown icon "${meta.icon}"`);
  return { icon: meta.icon, title: meta.title, desc: inlineFmt(content.trim()) };
});

// Hero / "Why Axle" header / CTA copy (all in the frontmatter).
export const landing = matter(landingDoc).data as LandingCopy;
