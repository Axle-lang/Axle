// Landing-app site config. Domains + version come from PUBLIC_* env
// (per Cloudflare project), with production defaults in @axle-lang/ui.
import { env } from '$env/dynamic/public';
import { buildSite } from '@axle-lang/ui';
import { VERSION } from './version.js';

const site = buildSite(env, 'landing');
export const { origin, route } = site;
// The lib holds no compiler version; fall back to the generated one.
export const version = site.version || `v${VERSION}`;
