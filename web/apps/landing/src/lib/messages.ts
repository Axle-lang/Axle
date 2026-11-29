// Page-level copy for the landing app. The design system (@axle/ui)
// holds only chrome; product page copy lives here, merged into the same
// locale. Call sites use `K` (never raw string keys): $t(K.page.benchmarks.title).
import { addMessages } from 'svelte-i18n';
import { keysOf } from '@axle/ui';

const messages = {
  action: {
    seeAllBenchmarks: 'See all benchmarks',
    downloadPrebuilt: 'Or download a prebuilt release'
  },
  // Header label added by the in-app SiteHeader (not part of the design
  // system's nav vocabulary), merged into the same locale.
  nav: {
    download: 'Download'
  },
  // Overrides for the @axle/ui footer chrome, merged into the same
  // locale so the footer speaks the product's own language rather than the
  // design system's generic defaults.
  footer: {
    tagline:
      'High-level classes and generics, compiled ahead of time to one native binary — no garbage collector, no borrow checker, no runtime.',
    note: 'Pre-1.0 · moving fast'
  },
  page: {
    benchmarks: {
      seoTitle: 'Benchmarks',
      seoDesc:
        'Axle measured against C++ and Rust — run time, peak RAM and binary size, with the source for every program.',
      eyebrow: 'Benchmarks',
      title: "Measured against the languages you'd compare to.",
      lead: 'Every number comes from axle bench: run time, peak RAM at compile and run, and binary size — with the exact source for each language.',
      // Version badge above the table, e.g. “Benchmarks for v0.3.1”.
      runFor: 'Benchmarks for {version}',
      // Shown in place of the table until the bench CI has produced real
      // numbers — never fabricated values standing in for measurements.
      pendingTitle: 'Benchmarks for {version} — pending',
      pendingBody:
        'Numbers appear here only once axle bench has actually run in CI. Nothing on this page is hand-written.',
      // One page per category, each prerendered so its tables are plain HTML.
      categorySeoTitle: '{category} benchmarks',
      categorySeoDesc:
        'Axle {category} benchmarks against C++ and Rust: {count} programs ({programs}) with run time, peak RAM and binary size, and the source of each.',
      categoryTitle: '{category} benchmarks',
      categoryLead:
        '{count} programs measured with axle bench: {programs}. Run time, peak RAM at compile and run, and binary size, with the exact source for each language.',
      categoriesHeading: 'Categories',
      programsCount: '{count} programs',
      allCategories: 'All benchmark categories',
      otherCategories: 'Other benchmark categories'
    },
    download: {
      seoTitle: 'Download',
      seoDesc:
        'Download the latest Axle release — the Debian/Ubuntu package, the Windows installer, and the VS Code extension.',
      eyebrow: 'Download',
      title: 'Get the latest Axle release.',
      lead: 'Every download below is the most recent release, published straight from CI. Pick your platform — the editor extension talks to the bundled language server.',
      // Badge over the cards, e.g. “Latest — v0.3.1”.
      latest: 'Latest — {version}',
      linuxName: 'Linux',
      linuxKind: 'Debian / Ubuntu · .deb',
      linuxDesc:
        'Installs the axle compiler and the axle-lsp language server. Open it with your package manager or run apt install ./<file>.deb.',
      linuxCta: 'Download .deb',
      windowsName: 'Windows',
      windowsKind: 'x86-64 · .msi',
      windowsDesc:
        'Signed MSI installer. Adds axle and axle-lsp to your PATH so the VS Code extension finds the server automatically.',
      windowsCta: 'Download .msi',
      vscodeName: 'VS Code extension',
      vscodeKind: 'Editor · .vsix',
      vscodeDesc:
        'Syntax, completion, hover, diagnostics, rename and formatting. Install with “Extensions: Install from VSIX…”, or search the Marketplace once published.',
      vscodeCta: 'Download .vsix',
      // Footer note under the cards.
      sourceNote: 'Prefer building from source? See the install guide.'
    }
  }
};

/** Merge the landing page copy into the locale (call after initI18n). */
export function registerPageMessages() {
  addMessages('en', messages);
}

/** Keys for the page copy — referenced as variables, never string literals. */
export const K = keysOf(messages);
