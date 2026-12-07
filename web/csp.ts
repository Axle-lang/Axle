/**
 * The Content-Security-Policy both sites ship, as SvelteKit's `kit.csp` option.
 *
 * `mode: 'hash'` lets the framework hash the one inline bootstrap script of
 * each prerendered page and put the policy in a `<meta>` tag, so `script-src`
 * needs no `'unsafe-inline'`. `style-src` keeps it because Svelte writes
 * `style=` attributes, which cannot be hashed without `'unsafe-hashes'`.
 * The directives a `<meta>` cannot carry (`frame-ancestors`) are in each app's
 * `static/_headers`.
 */
export const csp = {
  mode: 'hash' as const,
  directives: {
    'default-src': ['self'],
    'script-src': ['self'],
    'style-src': ['self', 'unsafe-inline', 'https://fonts.googleapis.com'],
    'font-src': ['self', 'https://fonts.gstatic.com'],
    'img-src': ['self', 'data:'],
    'connect-src': ['self'],
    'object-src': ['none'],
    'base-uri': ['self'],
    'form-action': ['self']
  }
};
