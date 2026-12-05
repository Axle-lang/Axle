// Landing-app site config. Domains + version come from PUBLIC_* env
// (per Cloudflare project), with production defaults in @axle/ui.
import { env } from '$env/dynamic/public';
import { buildSite } from '@axle/ui';
import { VERSION } from './version';

const site = buildSite(env, 'landing');
export const { origin, route } = site;
// The lib holds no compiler version; fall back to the generated one.
export const version = site.version || `v${VERSION}`;

// Docs origin, for deep links the shared `route()` table has no key for
// (individual chapters rather than section landing pages). Same env var and
// same default the design system resolves `route('guide')` through.
export const docsOrigin = env.PUBLIC_DOCS_DOMAIN || 'https://doc.axle-lang.dev';

// Public origin for release artifacts: a Cloudflare R2 bucket fronted by a
// custom domain. Latest-only — the release CI overwrites stable `latest/*`
// keys each tag, so these URLs never change. Overridable per Cloudflare
// project via PUBLIC_DOWNLOADS_ORIGIN.
export const downloads = env.PUBLIC_DOWNLOADS_ORIGIN || 'https://dl.axle-lang.dev';

// Stable R2 keys for the latest artifact of each platform.
export const artifacts = {
  linux: '/latest/axle-linux-amd64.deb',
  windows: '/latest/axle-windows-x86_64.msi',
  vscode: '/latest/axle-lang.vsix',
  jetbrains: '/latest/axle-lang-jetbrains.zip'
};
