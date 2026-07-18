//! `axle profile`: compile a program then sample its execution and
//! emit a flamegraph SVG.
//!
//! Layout:
//! * `mod.rs` — `ProfileSpec`, `ProfileReport`, and the
//!   cfg-dispatched `profile_program` entry point.
//! * `linux.rs` — `perf record` + `perf script` path.
//! * `windows.rs` — `blondie` ETW path + symsrv setup.
//! * `flamegraph.rs` — inferno fold/render helpers shared by both.
//!
//! On any other platform `profile_program` returns
//! [`BenchError::ProfilerUnavailable`] with an actionable message —
//! no panic, no half-baked output.

use crate::error::BenchError;
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use crate::error::msg;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod flamegraph;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

/// Inputs for [`profile_program`].
#[derive(Debug, Clone)]
pub struct ProfileSpec<'a> {
    pub input: &'a Path,
    pub axle_bin: &'a Path,
    pub opt_level: u8,
    pub frequency: u32,
    pub output_svg: &'a Path,
    pub timeout: Duration,
}

/// Result of a successful profiling run.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileReport {
    pub schema_version: u32,
    pub input: String,
    pub svg_path: String,
    pub frequency_hz: u32,
    pub samples_collected: usize,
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
