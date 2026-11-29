import type { RequestHandler } from './$types';
import { env } from '$env/dynamic/public';
import { DEFAULT_DOMAINS } from '@axle/ui';
import { pages } from '$lib/prose';
import { moduleList } from '$lib/reference';

export const prerender = true;

export const GET: RequestHandler = () => {
  const origin = env.PUBLIC_DOCS_DOMAIN || DEFAULT_DOMAINS.docs;
  const paths = [
    '/',
    '/reference',
    ...Object.keys(pages).map((s) => '/' + s),
    ...moduleList.map((m) => '/reference/' + m.slug)
  ];
  const body =
    `<?xml version="1.0" encoding="UTF-8"?>\n` +
    `<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n` +
    paths.map((p) => `  <url><loc>${origin}${p}</loc></url>`).join('\n') +
    `\n</urlset>\n`;
  return new Response(body, { headers: { 'content-type': 'application/xml' } });
};
