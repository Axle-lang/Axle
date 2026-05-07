//! Native benchmarking and profiling library for the Axle compiler.
//!
//! Wired into the `axle` CLI as the `bench` and `profile` subcommands.
//! All measurement is built-in (no external `hyperfine`); profiling on
//! Linux uses `perf` + `inferno` to render a flamegraph SVG.

pub mod compare;
pub(crate) mod consts;
pub mod error;
pub mod meta;
pub mod process;
pub mod profile;
pub mod report;
pub mod runner;
pub mod timing;

pub use compare::Lang;
pub use error::BenchError;
pub use process::{time_command, RunOutcome};
pub use profile::{profile_program, ProfileReport, ProfileSpec};
pub use report::{BenchReport, LangReport};
pub use runner::{run_benchmark, run_benchmark_with_progress, BenchEvent, BenchSpec};
pub use timing::Stats;
