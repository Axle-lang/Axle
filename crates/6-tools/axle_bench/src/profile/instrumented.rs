//! The instrumented profile — the compiler's entry / exit hooks as the profiler,
//! the same on every platform because it asks the kernel for nothing.
//!
//! Entry: a [`ProfileSpec`] and a binary built with the hooks. Exit: a
//! [`ProfileReport`] naming the call tree the run wrote. The driver folds that
//! tree, because the driver owns the function names.

use std::fs;
use std::path::Path;
use std::process::Command;

use axle_common::abi::runtime_env;

use super::{supervise, ProfileReport, ProfileSpec, Sampler};
use crate::consts::{INSTRUMENTED_BACKEND, PROFILE_MAP_EXTENSION, SCHEMA_VERSION};
use crate::error::BenchError;

/// Run the hooked binary at `bin_path` under the supervisor and report the call
/// tree it wrote to `spec.dump_path`.
pub(super) fn profile(
    spec: &ProfileSpec<'_>,
    bin_path: &Path,
) -> Result<ProfileReport, BenchError> {
    let mut command = Command::new(bin_path);
    command.args(spec.program_args);
    // Named rather than left to the default, so two profiles in one directory
    // cannot overwrite each other's tree.
    command.env(runtime_env::PROFILE_OUT_ENV, spec.dump_path);
    let run = supervise::run_supervised(&mut command, spec.timeout)?;
    keep_function_table(bin_path, spec.dump_path);

    let dump = spec.dump_path.display().to_string();
    Ok(ProfileReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        svg_path: None,
        frequency_hz: spec.frequency,
        samples_collected: 0,
        sampler: Sampler::Used(INSTRUMENTED_BACKEND.to_string()),
        ended: run.ended,
        exit_code: run.status.and_then(|s| s.code()),
        elapsed_ms: run.elapsed_ms,
        user_ms: run.user_ms,
        system_ms: run.system_ms,
        max_rss_kb: run.max_rss_kb,
        hot: Vec::new(),
        // The dump's path, not the binary's: the binary's directory is gone by
        // the time the caller reads anything, and the table was copied here.
        binary_path: Some(dump.clone()),
        dump_path: Some(dump),
    })
}

/// Copy the function table the build wrote beside `bin_path` to beside `dump`.
///
/// The binary lives in a scratch directory removed when the profile returns,
/// and without the table every frame of the tree is an id. A table that fails to
/// copy costs the names, not the run.
fn keep_function_table(bin_path: &Path, dump: &Path) {
    let _ = fs::copy(
        bin_path.with_extension(PROFILE_MAP_EXTENSION),
        dump.with_extension(PROFILE_MAP_EXTENSION),
    );
}
