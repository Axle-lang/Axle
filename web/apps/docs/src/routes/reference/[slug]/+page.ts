import type { ReferenceModule } from '$lib/types';
import type { EntryGenerator, PageLoad } from './$types';
import { error } from '@sveltejs/kit';
import { modules, moduleList } from '$lib/reference';

// Enumerate every module slug so adapter-static prerenders one page
// each (the route is otherwise dynamic and would be skipped).
export const entries: EntryGenerator = () => moduleList.map((m) => ({ slug: m.slug }));

export const load: PageLoad = ({ params }) => {
  const mod: ReferenceModule | undefined = modules[params.slug];
  // error() throws the HTTP error itself, so it is not wrapped in `throw`.
  if (!mod) error(404, `Unknown stdlib module: ${params.slug}`);
  return { mod };
};
