// Shapes of the data the docs app's loaders hand to its pages: the prose
// pages mdsvex compiles, and the stdlib reference axle_doc writes as JSON.
import type { Component } from 'svelte';
import type { DocMethod, NavSection } from '@axle/ui';

export type { NavSection };

/** Frontmatter a prose page may declare; every field is optional. */
export interface ProseFrontmatter {
  title?: string;
  description?: string;
  tags?: string[];
}

/** What `import.meta.glob` yields for one compiled `.md` page. */
export interface ProseModule {
  default: Component<Record<string, never>>;
  metadata?: ProseFrontmatter;
}

/** A prose page as the routes read it, keyed by slug in `pages`. */
export interface ProsePage {
  Component: Component<Record<string, never>>;
  title: string;
  description: string;
  tags: string[];
}

/** A function, method or constructor in the reference. `native` marks a Rust-backed one. */
export interface ReferenceFunction extends DocMethod {
  native: boolean;
}

export interface ReferenceField {
  name: string;
  ty: string;
  description: string;
}

export interface ReferenceClass {
  name: string;
  description: string;
  generics: string;
  header?: string;
  constructors?: ReferenceFunction[];
  methods?: ReferenceFunction[];
  fields?: ReferenceField[];
  /** Read by the reference page; axle_doc does not emit it yet, so the branch stays dark. */
  instantiations?: string[];
}

export interface ReferenceTrait {
  name: string;
  description: string;
  generics: string;
  header?: string;
  methods: ReferenceFunction[];
}

/** One stdlib module, `apps/docs/src/content/reference/<slug>.json`, written by axle_doc. */
export interface ReferenceModule {
  schemaVersion: number;
  slug: string;
  label: string;
  /** Inline HTML: axle_doc renders the module's doc comment. */
  description: string;
  freeFunctions?: ReferenceFunction[];
  classes?: ReferenceClass[];
  traits?: ReferenceTrait[];
}

/** The slug and label the reference index and the sitemap list. */
export interface ModuleLink {
  slug: string;
  label: string;
}
