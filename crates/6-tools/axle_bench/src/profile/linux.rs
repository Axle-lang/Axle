//! Linux profiler — `perf record` + `perf script`, folded and
//! rendered through `inferno`.

use super::flamegraph;
use super::{ProfileReport, ProfileSpec};
use crate::consts::{
    AXLE_SUBCMD_BUILD, BIN_PERF, FLAG_OPT_SHORT, FLAG_OUTPUT_SHORT, FLAG_VERSION, LANG_AXLE,
    PERF_ARGV_SEP, PERF_CALLGRAPH_DWARF, PERF_DATA_FILENAME, PERF_FLAG_CALLGRAPH_KIND,
    PERF_FLAG_CALLGRAPH_ON, PERF_FLAG_FREQUENCY, PERF_FLAG_INPUT, PERF_SUBCMD_RECORD,
    PERF_SUBCMD_SCRIPT, PROFILED_BIN_NAME, SCHEMA_VERSION,
};
use crate::error::msg;
use crate::error::BenchError;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

pub(super) fn profile(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    if !is_in_path(BIN_PERF) {
        return Err(BenchError::ProfilerUnavailable(msg::perf_not_in_path()));
    }

    let tmp = TempDir::new()?;
    let bin_path = {
        let mut p = tmp.path().to_path_buf();
        p.push(PROFILED_BIN_NAME);
        p
    };

    // 1. Compile the input.
    let compile_status = Command::new(spec.axle_bin)
        .args([
            AXLE_SUBCMD_BUILD,
            spec.input
                .to_str()
                .ok_or_else(|| BenchError::CompilerNotFound(msg::axle_input_not_utf8()))?,
            FLAG_OPT_SHORT,
            &spec.opt_level.min(3).to_string(),
            FLAG_OUTPUT_SHORT,
            bin_path.display().to_string().as_str(),
        ])
        .output()?;
    if !compile_status.status.success() {
        return Err(BenchError::CompileFailed {
            lang: LANG_AXLE.to_string(),
            code: compile_status.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&compile_status.stderr).into_owned(),
        });
    }

    // 2. perf record.
    let perf_data: PathBuf = {
        let mut p = tmp.path().to_path_buf();
        p.push(PERF_DATA_FILENAME);
        p
    };
    let record = Command::new(BIN_PERF)
        .args([
            PERF_SUBCMD_RECORD,
            PERF_FLAG_FREQUENCY,
            &spec.frequency.to_string(),
            PERF_FLAG_CALLGRAPH_ON,
            PERF_FLAG_CALLGRAPH_KIND,
            PERF_CALLGRAPH_DWARF,
            FLAG_OUTPUT_SHORT,
            perf_data.display().to_string().as_str(),
            PERF_ARGV_SEP,
            bin_path.display().to_string().as_str(),
        ])
        .output()?;
    if !record.status.success() {
        return Err(BenchError::ProfilerUnavailable(msg::perf_record_failed(
            &String::from_utf8_lossy(&record.stderr),
        )));
    }
    let _ = spec.timeout; // reserved for future timeout enforcement

    // 3. perf script -> stdout (the folded input source).
    let script = Command::new(BIN_PERF)
        .args([
            PERF_SUBCMD_SCRIPT,
            PERF_FLAG_INPUT,
            perf_data.display().to_string().as_str(),
        ])
        .output()?;
    if !script.status.success() {
        return Err(BenchError::ProfilerUnavailable(msg::perf_script_failed(
            &String::from_utf8_lossy(&script.stderr),
        )));
    }

    // 4. Fold + render via inferno (in-process — no extra binaries
    //    needed).
    let folded = flamegraph::fold_perf_script(&script.stdout)?;
    let samples_collected = folded.lines().count();
    if samples_collected == 0 {
        return Err(BenchError::FlamegraphFailed(msg::no_samples_too_short()));
    }
    flamegraph::render_svg(&folded, spec.output_svg)?;

    Ok(ProfileReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        svg_path: spec.output_svg.display().to_string(),
        frequency_hz: spec.frequency,
        samples_collected,
    })
}

fn is_in_path(name: &str) -> bool {
    Command::new(name)
        .arg(FLAG_VERSION)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
