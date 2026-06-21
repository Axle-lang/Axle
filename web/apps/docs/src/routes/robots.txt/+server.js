import { env } from '$env/dynamic/public';
import { DEFAULT_DOMAINS } from '@axle-lang/ui';

export const prerender = true;

export function GET() {
  const origin = env.PUBLIC_DOCS_DOMAIN || DEFAULT_DOMAINS.docs;
  return new Response(`User-agent: *\nAllow: /\nSitemap: ${origin}/sitemap.xml\n`, {
    headers: { 'content-type': 'text/plain' }
  });
}
