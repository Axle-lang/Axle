// Shapes of the data the landing app's loaders hand to its pages: the
// benchmark set gen-bench writes, and the Markdown copy parsed at build.
import type { BenchData, IconName, Metric } from '@axle/ui';

/** One measured metric; `lowerBetter` says which direction the table prefers. */
export interface BenchMetric extends Metric {
  lowerBetter: boolean;
}

/** `src/lib/data/benchmarks.json`, written by `tools/gen-bench.ts`. */
export interface BenchmarkSet extends BenchData {
  /** True while the committed placeholder stands in for real `axle bench` results. */
  sample: boolean;
  /** Compiler version the numbers were measured against; null when unknown. */
  version: string | null;
  langs: string[];
  metrics: BenchMetric[];
}

/** A "Why Axle" card, from content/features. `desc` is HTML. */
export interface Feature {
  icon: IconName;
  title: string;
  desc: string;
}

/** A hero recipe card, from content/recipes. `src` is the Axle source. */
export interface Recipe {
  file: string;
  title: string;
  note: string;
  src: string;
}

/** The comparison columns a scenario can carry, one per fenced language. */
export type ComparisonColumn = 'C' | 'C++' | 'Rust' | 'Go' | 'Java';

/** One comparison column: the other language's source and its note. */
export interface ScenarioLang {
  src: string;
  note: string;
}

/** A side-by-side comparison, from content/scenarios. */
export interface Scenario {
  label: string;
  file: string;
  axle: string;
  langs: Partial<Record<ComparisonColumn, ScenarioLang>>;
}

/** The hero, why, optimiser, benchmark, roadmap and call-to-action copy (content/landing.md). */
export interface LandingCopy {
  seo: { title: string; description: string };
  hero: {
    kicker: string;
    title: string;
    lead: string;
    install: string;
    ctaPrimary: string;
    ctaSecondary: string;
  };
  why: { eyebrow: string; title: string };
  optimiser: {
    eyebrow: string;
    title: string;
    lead: string;
    points: { title: string; body: string }[];
    note: string;
    cta: string;
  };
  bench: { eyebrow: string; title: string; note: string };
  roadmap: {
    eyebrow: string;
    title: string;
    lead: string;
    items: { title: string; body: string }[];
  };
  cta: {
    kicker: string;
    title: string;
    lead: string;
    ctaPrimary: string;
    ctaRepo: string;
  };
}
