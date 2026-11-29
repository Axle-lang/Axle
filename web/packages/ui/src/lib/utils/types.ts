// Shared, public data shapes for the content the consuming apps inject
// into the components. The library renders these; the apps (and their
// generators) produce them. Re-exported from the package barrel.
//
// Prose fields (`desc` / `returns` / param + throw descriptions) carry
// inline HTML — axle_doc renders the source Markdown (code spans) once,
// so the components emit them with `{@html}` and never re-parse Markdown
// in JS. Code-shaped fields (`sig` / `ret` / `name` / throw `type`) stay
// plain text.

/** A documented parameter (axle_doc `@param`). `desc` is inline HTML. */
export interface DocParam {
  name: string;
  desc: string;
}

/** A documented throw (axle_doc `@throws`). `desc` is inline HTML. */
export interface DocThrow {
  type: string;
  desc: string;
}

/**
 * A documented declaration — function, method, or constructor.
 * `desc` / `returns` are inline HTML; `sig` / `ret` / `name` are plain.
 */
export interface DocMethod {
  name: string;
  ret: string;
  sig: string;
  desc: string;
  params?: DocParam[];
  returns?: string;
  throws?: DocThrow[];
}

/** One measured metric column of the benchmark table. */
export interface Metric {
  key: string;
  label: string;
  unit: string;
  group: string;
}

/** One language / opt-level row of results (metric key → value). */
export interface BenchResult {
  lang: string;
  opt: string;
  [metric: string]: string | number;
}

/** One benchmarked program, with its per-language sources. */
export interface BenchProgram {
  name: string;
  blurb?: string;
  results: BenchResult[];
  sources: Record<string, string>;
}

/** A category grouping several programs. */
export interface BenchCategory {
  name: string;
  programs: BenchProgram[];
}

/** The full benchmark dataset consumed by `BenchExplorer`. */
export interface BenchData {
  metrics: Metric[];
  categories: BenchCategory[];
}
