//! Layer: L4 — Handlers — user entry points.
//! Depends on: nothing in-workspace.
//!
//! Native benchmarking and profiling library for the Axle compiler.
//!
//! Wired into the `axle` CLI as the `bench` and `profile` subcommands.
//! All measurement is built-in (no external `hyperfine`); profiling on
//! Linux uses `perf` + `inferno` to render a flamegraph SVG.

pub(crate) mod consts;
pub mod error;
pub mod lang;
pub mod meta;
pub mod pin;
pub mod process;
pub mod profile;
pub mod report;
pub mod resample;
pub mod runner;
pub mod schedule;
pub mod stats;
mod variants;

/// Backwards-compatible alias for the old `compare` module path.
/// Preserves `axle_bench::compare::*` imports across the
/// `compare.rs` → `lang/` rename. New code should import from
/// [`crate::lang`] directly.
pub mod compare {
    pub use crate::lang::*;
}

pub use error::BenchError;
pub use lang::Lang;
pub use process::{time_command, RunOutcome};
pub use profile::{profile_program, Ended, HotFunction, ProfileReport, ProfileSpec, Sampler};
pub use report::{BenchReport, LangReport};
pub use runner::{
    run_benchmark, run_benchmark_with_progress, BenchEvent, BenchSpec, CompileTiming, Phase,
    Pinning,
};
pub use stats::Stats;
