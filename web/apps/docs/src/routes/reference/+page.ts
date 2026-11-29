import type { PageLoad } from './$types';
import { moduleList } from '$lib/reference';

export const load: PageLoad = () => {
  return { modules: moduleList };
};
