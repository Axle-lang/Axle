import type { RequestHandler } from './$types';
import { env } from '$env/dynamic/public';
import { DEFAULT_DOMAINS } from '@axle/ui';
import { categoryEntries } from '$lib/benchmarkCategories';
import { benchmarks } from '$lib/server/benchmarks';

export const prerender = true;

export const GET: RequestHandler = () => {
  const origin = env.PUBLIC_LANDING_DOMAIN || DEFAULT_DOMAINS.landing;
  const categoryPaths = benchmarks.sample
    ? []
    : categoryEntries(benchmarks).map(({ slug }) => `/benchmarks/${slug}`);
  const paths = ['/', '/benchmarks', ...categoryPaths];
  const body =
    `<?xml version="1.0" encoding="UTF-8"?>\n` +
    `<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n` +
    paths.map((p) => `  <url><loc>${origin}${p}</loc></url>`).join('\n') +
    `\n</urlset>\n`;
  return new Response(body, { headers: { 'content-type': 'application/xml' } });
};
