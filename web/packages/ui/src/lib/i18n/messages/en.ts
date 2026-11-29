// English chrome catalog for @axle-lang/ui — ONLY the labels the components in
// this package render themselves (their own vocabulary). Page-level copy
// (titles, leads, intros) lives with the pages in the consuming apps,
// merged into the same locale via svelte-i18n `addMessages`.
//
// Call sites use the `K` keys object ($t(K.nav.guide)), never raw strings.
export default {
  nav: {
    guide: 'Guide',
    reference: 'Reference',
    benchmarks: 'Benchmarks',
    recipes: 'Recipes',
    getStarted: 'Get started'
  },
  search: {
    docs: 'Search docs'
  },
  footer: {
    docs: 'Docs',
    project: 'Project',
    language: 'Language',
    link: {
      guide: 'Guide',
      reference: 'Stdlib reference',
      recipes: 'Recipes',
      repo: 'GitLab',
      roadmap: 'Roadmap',
      issues: 'Issues',
      memory: 'Memory model',
      simd: 'SIMD',
      ffi: 'FFI'
    },
    tagline:
      'TypeScript-grade ergonomics, compiled to the machine code a careful C programmer would have written by hand.',
    note: 'escape analysis included'
  },
  // BenchExplorer table chrome.
  bench: {
    variant: 'Variant',
    source: 'Source'
  },
  // MethodSummary / MethodDetail table chrome (stdlib reference).
  method: {
    type: 'Type',
    summary: 'Method and description',
    detail: 'Method detail',
    parameters: 'Parameters',
    returns: 'Returns',
    throws: 'Throws'
  }
};
