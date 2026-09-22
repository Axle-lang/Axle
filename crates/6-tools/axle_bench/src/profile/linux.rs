//! The Linux profiler — the compiler's own instrumentation by default
//! ([`super::instrumented`]), `perf` when sampling is asked for, and a report
//! either way.
//!
//! Entry: a [`ProfileSpec`]. Exit: a [`ProfileReport`], and an SVG beside it
//! when samples were collected.
//!
//! **The program is not waited on forever.** `perf record -- prog` returns when
//! the child does, and a program with a main loop does not;
//! [`supervise::run_supervised`] ends the run on its deadline and keeps what was
//! sampled.
//!
//! **A machine that refuses `perf` is told what to do about it.** Sampling needs
//! `perf_event_paranoid` at 2 or below. That is checked before anything is
//! compiled and reported in one line, and the run still produces its timings.

use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

use super::compile::compile;
use super::{flamegraph, hot, instrumented, supervise, ProfileReport, ProfileSpec, Sampler};
use crate::consts::{
    BIN_PERF, FLAG_OUTPUT_SHORT, FLAG_VERSION, PERF_ARGV_SEP, PERF_CALLGRAPH_DWARF,
    PERF_DATA_FILENAME, PERF_FLAG_CALLGRAPH_KIND, PERF_FLAG_CALLGRAPH_ON, PERF_FLAG_FREQUENCY,
    PERF_FLAG_INPUT, PERF_SUBCMD_RECORD, PERF_SUBCMD_SCRIPT, PROFILED_BIN_NAME, SCHEMA_VERSION,
};
use crate::error::{msg, BenchError};

/// Where the kernel publishes how much unprivileged sampling it allows.
const PARANOID_PATH: &str = "/proc/sys/kernel/perf_event_paranoid";

/// The highest `perf_event_paranoid` that still lets an unprivileged process
/// sample its own program. Above it, `perf record` opens no events at all.
const PARANOID_MAX: i32 = 2;

pub(super) fn profile(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    let tmp = TempDir::new()?;
    let bin_path = tmp.path().join(PROFILED_BIN_NAME);
    if spec.instrument {
        compile(&spec, &bin_path)?;
        return instrumented::profile(&spec, &bin_path);
    }

    // Settled before the program is compiled, so a refusal costs a check rather
    // than a build.
    let sampler = sampler_status();
    compile(&spec, &bin_path)?;
    let perf_data = tmp.path().join(PERF_DATA_FILENAME);
    let mut command = match &sampler {
        Sampler::Used(_) => record_command(&spec, &perf_data, &bin_path),
        Sampler::Unavailable(_) => {
            let mut plain = Command::new(&bin_path);
            plain.args(spec.program_args);
            plain
        }
    };
    let run = supervise::run_supervised(&mut command, spec.timeout)?;

    // A run that collected nothing still has a report: the timings and the
    // peak resident set are the program's, whatever the sampler did.
    let (svg_path, samples, hot_list) = match &sampler {
        Sampler::Used(_) => render(&spec, &perf_data)?,
        Sampler::Unavailable(_) => (None, 0, hot::HotList::default()),
    };

    Ok(ProfileReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        svg_path,
        frequency_hz: spec.frequency,
        samples_collected: samples,
        sampler,
        ended: run.ended,
        exit_code: run.status.and_then(|s| s.code()),
        elapsed_ms: run.elapsed_ms,
        user_ms: run.user_ms,
        system_ms: run.system_ms,
        max_rss_kb: run.max_rss_kb,
        hot: hot_list.functions,
        binary_path: None,
        dump_path: None,
    })
}

/// `perf record -F <hz> -g --call-graph dwarf -o <data> -- <bin> <args>`.
fn record_command(spec: &ProfileSpec<'_>, perf_data: &Path, bin: &Path) -> Command {
    let mut c = Command::new(BIN_PERF);
    c.args([
        PERF_SUBCMD_RECORD,
        PERF_FLAG_FREQUENCY,
        &spec.frequency.to_string(),
        PERF_FLAG_CALLGRAPH_ON,
        PERF_FLAG_CALLGRAPH_KIND,
        PERF_CALLGRAPH_DWARF,
        FLAG_OUTPUT_SHORT,
        perf_data.display().to_string().as_str(),
        PERF_ARGV_SEP,
        bin.display().to_string().as_str(),
    ]);
    c.args(spec.program_args);
    c
}

/// Fold what `perf script` reads back, render the SVG, and reduce to the hot
/// list.
///
/// A run that ended on its deadline or on Ctrl-C still has samples — that is
/// the ordinary way to profile a program with a main loop — so an empty
/// result is reported as zero samples rather than refused.
fn render(
    spec: &ProfileSpec<'_>,
    perf_data: &Path,
) -> Result<(Option<String>, usize, hot::HotList), BenchError> {
    if !perf_data.exists() {
        return Ok((None, 0, hot::HotList::default()));
    }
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
    let folded = flamegraph::fold_perf_script(&script.stdout)?;
    let samples = folded.lines().count();
    if samples == 0 {
        return Ok((None, 0, hot::HotList::default()));
    }
    flamegraph::render_svg(&folded, spec.output_svg)?;
    Ok((
        Some(spec.output_svg.display().to_string()),
        samples,
        hot::hot_functions(&folded, spec.top),
    ))
}

/// Whether `perf` can sample here, and if not, the one thing to do about it.
///
/// Asked **before** the program is built and run, so a refusal costs a second
/// rather than a whole profiling run. Both halves are checked: the binary
/// being on `PATH` says nothing about the kernel allowing it, and the kernel
/// allowing it says nothing about the binary being installed.
fn sampler_status() -> Sampler {
    if !is_in_path(BIN_PERF) {
        return Sampler::Unavailable(msg::perf_not_in_path());
    }
    match paranoid_level() {
        Some(level) if level > PARANOID_MAX => Sampler::Unavailable(msg::perf_paranoid_too_high(
            level,
            PARANOID_MAX,
            PARANOID_PATH,
        )),
        // Unreadable is not refused: a container may hide the file while
        // sampling still works, and the run itself is the honest test.
        _ => Sampler::Used(BIN_PERF.to_string()),
    }
}

fn paranoid_level() -> Option<i32> {
    fs::read_to_string(PARANOID_PATH).ok()?.trim().parse().ok()
}

fn is_in_path(name: &str) -> bool {
    Command::new(name)
        .arg(FLAG_VERSION)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
