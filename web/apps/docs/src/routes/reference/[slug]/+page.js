import { error } from '@sveltejs/kit';
import { modules, moduleList } from '$lib/reference.js';

// Enumerate every module slug so adapter-static prerenders one page
// each (the route is otherwise dynamic and would be skipped).
export function entries() {
  return moduleList.map((m) => ({ slug: m.slug }));
}

export function load({ params }) {
  const mod = modules[params.slug];
  if (!mod) throw error(404, `Unknown stdlib module: ${params.slug}`);
  return { mod };
}
