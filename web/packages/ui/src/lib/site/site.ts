// Centralised, injectable site config: the version badge and every
// link. Components never hardcode an href — they call `route(key)`,
// which resolves cross-domain (landing vs docs) from the domains the
// app injects, and a version string, both provided via Svelte context
// (`setSite` in the app layout, `getSite` in the component).
import { getContext, setContext } from 'svelte';

/** Built-in production domains; apps override via env. */
export const DEFAULT_DOMAINS = {
  landing: 'https://axle-lang.dev',
  docs: 'https://doc.axle-lang.dev'
} as const;

/** Canonical source repository — single source for repo/issues/roadmap links. */
const REPO = 'https://github.com/Axle-lang/Axle';

type SiteKind = 'landing' | 'docs';
type InternalRoute = { site: SiteKind; path: string };
type ExternalRoute = { url: string };
type RouteDef = InternalRoute | ExternalRoute;

/**
 * Route table. Each key resolves to either an internal page on the
 * landing or docs site, or an external link (used verbatim).
 */
const ROUTES: Record<string, RouteDef> = {
  home: { site: 'landing', path: '/' },
  benchmarks: { site: 'landing', path: '/benchmarks' },
  guide: { site: 'docs', path: '/guide' },
  reference: { site: 'docs', path: '/reference' },
  recipes: { site: 'docs', path: '/recipes' },
  memory: { site: 'docs', path: '/memory' },
  simd: { site: 'docs', path: '/simd' },
  ffi: { site: 'docs', path: '/ffi' },
  repo: { url: REPO },
  issues: { url: `${REPO}/issues` },
  roadmap: { url: `${REPO}/tree/main/.claude/roadmap` }
};

/** Resolver returned by `createRoute`: maps a route key to an href. */
export type RouteFn = (key: string) => string;

export interface RouteConfig {
  landing?: string;
  docs?: string;
  /**
   * The site this app *is*, so same-site links stay relative (work in
   * local dev) and cross-site links go absolute to the configured domain.
   */
  current?: SiteKind;
}

/** Build a `route(key)` resolver. */
export function createRoute({
  landing = DEFAULT_DOMAINS.landing,
  docs = DEFAULT_DOMAINS.docs,
  current = 'landing'
}: RouteConfig = {}): RouteFn {
  const origin: Record<SiteKind, string> = { landing, docs };
  return function route(key) {
    const r = ROUTES[key];
    if (!r) return '#';
    if ('url' in r) return r.url;
    return r.site === current ? r.path : origin[r.site] + r.path;
  };
}

export interface NavItem {
  label: string;
  href: string;
  indent?: boolean;
}

export interface NavSection {
  title: string;
  items: NavItem[];
}

/** The injected site config consumed via context by the components. */
export interface Site {
  version: string;
  origin: string;
  route: RouteFn;
  nav?: NavSection[];
}

/**
 * Per-app site config from `PUBLIC_*` env. Keeps the domain/version
 * resolution in one place so each app's `$lib/site.ts` is a one-liner.
 */
export function buildSite(
  env: Record<string, string | undefined>,
  current: SiteKind
): Omit<Site, 'nav'> {
  const landing = env.PUBLIC_LANDING_DOMAIN || DEFAULT_DOMAINS.landing;
  const docs = env.PUBLIC_DOCS_DOMAIN || DEFAULT_DOMAINS.docs;
  return {
    // The version badge is the app's to provide — the design system holds
    // no compiler version. Empty when the app injects none.
    version: env.PUBLIC_AXLE_VERSION ?? '',
    origin: current === 'docs' ? docs : landing,
    route: createRoute({ landing, docs, current })
  };
}

const SITE_KEY = Symbol('axle.site');

/** Provide `{ route, version, origin, nav }` to descendant components. */
export function setSite(site: Site): void {
  setContext(SITE_KEY, site);
}

/** Read the site config; falls back to defaults when none was set. */
export function getSite(): Site {
  return getContext<Site>(SITE_KEY) ?? { route: createRoute(), version: '', origin: '' };
}
