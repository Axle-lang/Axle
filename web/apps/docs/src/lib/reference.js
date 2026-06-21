// Loads the axle_doc-generated reference JSON at build time.
// `apps/docs/src/content/reference/*.json` is produced by
// `node web/tools/gen-reference.mjs` (or the CI step). Each module
// file is keyed by its slug; `index.json` is excluded here (it only
// mirrors the slug/label list this module already derives).
const files = import.meta.glob('../content/reference/*.json', {
  eager: true,
  import: 'default'
});

const slugOf = (path) =>
  path
    .split('/')
    .pop()
    .replace(/\.json$/, '');

/** @type {Record<string, any>} slug → module model */
export const modules = Object.fromEntries(
  Object.entries(files)
    .filter(([path]) => slugOf(path) !== 'index')
    .map(([path, mod]) => [slugOf(path), mod])
);

/** Flat, label-sorted list of { slug, label } for the index + nav. */
export const moduleList = Object.values(modules)
  .map((m) => ({ slug: m.slug, label: m.label }))
  .sort((a, b) => a.label.localeCompare(b.label));
