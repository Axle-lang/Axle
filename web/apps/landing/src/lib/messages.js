// Page-level copy for the landing app. The design system (@axle-lang/ui)
// holds only chrome; product page copy lives here, merged into the same
// locale. Call sites use `K` (never raw string keys): $t(K.page.benchmarks.title).
import { addMessages } from 'svelte-i18n';
import { keysOf } from '@axle-lang/ui';

const messages = {
  action: {
    seeAllBenchmarks: 'See all benchmarks'
  },
  page: {
    benchmarks: {
      seoTitle: 'Benchmarks',
      seoDesc:
        'Axle measured against C++ and Rust — run time, CPU, peak RAM and binary size, with the source for every program.',
      eyebrow: 'Benchmarks',
      title: "Measured against the languages you'd compare to.",
      lead: 'Every number comes from axle bench: run time, CPU time, peak RAM at compile and run, and binary size — with the exact source for each language.',
      sample: 'Sample data; CI replaces it with live runs.'
    }
  }
};

/** Merge the landing page copy into the locale (call after initI18n). */
export function registerPageMessages() {
  addMessages('en', messages);
}

/** Keys for the page copy — referenced as variables, never string literals. */
export const K = keysOf(messages);
