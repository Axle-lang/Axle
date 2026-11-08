//! `axle profile`: compile a program, run it, and say where its time went.
//!
//! Layout:
//! * `mod.rs` — [`ProfileSpec`], [`ProfileReport`], and the cfg-dispatched
//!   [`profile_program`] entry point.
//! * `supervise.rs` — running the child under a deadline without taking its
//!   terminal, and measuring it.
//! * `hot.rs` — folded stacks reduced to the functions the samples landed in.
//! * `compile.rs` — building the profiled program, the same on both platforms.
//! * `instrumented.rs` — the hooked run, the default on both platforms.
//! * `linux.rs` — the `perf record` + `perf script` sampler.
//! * `windows.rs` — the `blondie` ETW sampler + symbol-server pre-seed.
//! * `flamegraph.rs` — inferno fold/render helpers shared by both.
//!
//! # A profile is produced even when the sampler is not
//!
//! The two samplers both need something the machine may refuse: `perf` needs
//! `perf_event_paranoid` low enough, and ETW needs an elevated session. The
//! command does **not** stop there. It runs the program, times it, and reports
//! wall clock, user and system CPU and peak resident set — which is answerable
//! anywhere — and says in one line why there is no flamegraph beside it.
//!
//! An unusable sampler is a missing section of the report, not a failed run.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use crate::error::msg;
use crate::error::BenchError;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod compile;
/// Rendering folded stacks to an SVG. Public because the driver folds the
/// instrumented call tree itself — it owns the function names — and needs
/// somewhere to send the result.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod flamegraph;
pub mod hot;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod instrumented;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(unix, windows))]
pub mod supervise;
#[cfg(target_os = "windows")]
mod windows;

pub use hot::HotFunction;
#[cfg(any(unix, windows))]
pub use supervise::Ended;

/// How the profiled run came to an end, on a platform with no supervisor.
///
/// The report names it on every target, so the type exists on every target;
/// where nothing can be run, nothing but `Exited` is reachable.
#[cfg(not(any(unix, windows)))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Exited,
    TimedOut,
    Interrupted,
}

/// Inputs for [`profile_program`].
#[derive(Debug, Clone)]
pub struct ProfileSpec<'a> {
    /// A `.axle` file, a project directory, or the directory the user is in.
    /// Handed to `axle build` as written — it already tells the three apart.
    pub input: &'a Path,
    pub axle_bin: &'a Path,
    pub opt_level: u8,
    /// Features turned on in the root crate of the build being measured, as
    /// `axle build --features` takes them. A profile is a measurement of one
    /// build, and a build without the features it was asked for is a
    /// different program.
    pub features: &'a [String],
    pub frequency: u32,
    pub output_svg: &'a Path,
    /// How long the program may run before it is asked to stop. A profile of
    /// a program with a main loop is ended by this or by Ctrl-C; neither is a
    /// failure.
    pub timeout: Duration,
    /// Forwarded to the program verbatim, after `--`.
    pub program_args: &'a [String],
    /// How many functions the hot list carries.
    pub top: usize,
    /// Build with the compiler's entry / exit hooks and read the call tree
    /// they produce, instead of asking the OS to sample.
    ///
    /// The portable answer: it needs no kernel permission and no symbol
    /// table, it names inlined frames because the names are taken before the
    /// optimiser runs, and it works the same on both platforms. What it costs
    /// is two clock reads and a lock per call, which is why it is a choice
    /// and not the only mode.
    pub instrument: bool,
    /// Where the instrumented run writes its call tree.
    pub dump_path: &'a Path,
}

/// Whether a sampler ran, and if not, why.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "detail")]
pub enum Sampler {
    /// Samples were collected by the named backend.
    Used(String),
    /// No sampler ran. The string is what the user has to do about it.
    Unavailable(String),
}

/// Result of a profiling run.
///
/// Every field but `hot` / `svg_path` / `samples_collected` is answerable
/// without a sampler, which is what makes the report worth printing on a
/// machine that refuses one.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileReport {
    pub schema_version: u32,
    pub input: String,
    pub svg_path: Option<String>,
    pub frequency_hz: u32,
    pub samples_collected: usize,
    pub sampler: Sampler,
    pub ended: Ended,
    pub exit_code: Option<i32>,
    pub elapsed_ms: f64,
    pub user_ms: Option<f64>,
    pub system_ms: Option<f64>,
    pub max_rss_kb: Option<u64>,
    pub hot: Vec<HotFunction>,
    /// The throwaway binary that was profiled, so the caller can find the
    /// function table written beside it.
    pub binary_path: Option<String>,
    /// The call tree an instrumented run left, when there was one.
    pub dump_path: Option<String>,
}

#[cfg(target_os = "linux")]
pub fn profile_program(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    linux::profile(spec)
}

#[cfg(target_os = "windows")]
pub fn profile_program(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    windows::profile(spec)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn profile_program(_spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    Err(BenchError::ProfilerUnavailable(
        msg::profiler_unsupported_platform(),
    ))
}
