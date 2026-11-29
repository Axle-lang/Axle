import { addMessages, init } from 'svelte-i18n';
import en from './messages/en.js';

// Register synchronously (not async `register`) so `$t` is ready during
// SSR / prerender without a `waitLocale`. Idempotent — safe to call from
// every app layout.
let started = false;
export function initI18n(): void {
  if (started) return;
  started = true;
  addMessages('en', en);
  // The locale is already registered above; init's promise has nothing left to await.
  void init({ fallbackLocale: 'en', initialLocale: 'en' });
}

// Mirror a catalog as an object of dotted-path strings, so call sites
// reference variables — `$t(K.nav.guide)` — instead of raw string keys.
// Exported so a consuming app can build the same kind of keys object for
// its own page-level messages.
export type Keys<T> = { [P in keyof T]: T[P] extends object ? Keys<T[P]> : string };

export function keysOf<T extends Record<string, unknown>>(obj: T, prefix = ''): Keys<T> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    out[k] =
      v !== null && typeof v === 'object' ? keysOf(v as Record<string, unknown>, path) : path;
  }
  return out as Keys<T>;
}

export const K = keysOf(en);
