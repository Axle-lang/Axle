// Loads the axle_doc-generated reference JSON at build time.
// `apps/docs/src/content/reference/*.json` is produced by
// `node web/tools/gen-reference.ts` (or the CI step). Each module
// file is keyed by its slug; `index.json` is excluded here (it only
// mirrors the slug/label list this module already derives).
import type { ModuleLink, ReferenceModule } from './types';

const files = import.meta.glob<ReferenceModule>('../content/reference/*.json', {
  eager: true,
  import: 'default'
});

const slugOf = (path: string): string =>
  path
    .split('/')
    .pop()
    ?.replace(/\.json$/, '') ?? '';

/** slug → module model */
export const modules: Record<string, ReferenceModule> = Object.fromEntries(
  Object.entries(files)
    .filter(([path]) => slugOf(path) !== 'index')
    .map(([path, mod]) => [slugOf(path), mod])
);

/** Flat, label-sorted list of { slug, label } for the index + nav. */
export const moduleList: ModuleLink[] = Object.values(modules)
  .map((m) => ({ slug: m.slug, label: m.label }))
  .sort((a, b) => a.label.localeCompare(b.label));
