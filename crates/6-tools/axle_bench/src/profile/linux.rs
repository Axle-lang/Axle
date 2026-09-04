//! The Linux profiler — build, run under `perf` when it is allowed, and
//! report either way.
//!
//! Entry: a [`ProfileSpec`]. Exit: a [`ProfileReport`], and an SVG beside it
//! when samples were collected.
//!
//! # The three things this gets right that the previous one did not
//!
//! **The program is not waited on forever.** `perf record -- prog` was run
//! through `Command::output()`, which returns when the child does — and a
//! program with a main loop does not. `axle profile` on a game printed one
//! line and hung. The deadline it was given was read into `let _`.
//! [`supervise::run_supervised`] ends the run and keeps what was sampled.
//!
//! **The binary keeps its symbols.** The link line strips them unless
//! `AXLE_DEBUG_INFO` asks otherwise, so every sample resolved to an address.
//! The Windows path already set it; this one did not.
//!
//! **A machine that refuses `perf` is told what to do about it.** Sampling
//! needs `perf_event_paranoid` at 2 or below, and the failure was perf's own
//! multi-paragraph advice dumped to the terminal — after which the command
//! exited 0. It is now one line, checked before anything is compiled, and the
//! run still produces its timings.

use super::supervise;
use super::{flamegraph, hot, ProfileReport, ProfileSpec, Sampler};
use crate::consts::{
    AXLE_SUBCMD_BUILD, BIN_PERF, ENV_AXLE_DEBUG_INFO, ENV_PROFILE_OUT, ENV_TRUTHY, FLAG_OPT_SHORT,
    FLAG_OUTPUT_SHORT, FLAG_PROFILE_HOOKS, FLAG_VERSION, LANG_AXLE, PERF_ARGV_SEP,
    PERF_CALLGRAPH_DWARF, PERF_DATA_FILENAME, PERF_FLAG_CALLGRAPH_KIND, PERF_FLAG_CALLGRAPH_ON,
    PERF_FLAG_FREQUENCY, PERF_FLAG_INPUT, PERF_SUBCMD_RECORD, PERF_SUBCMD_SCRIPT,
    PROFILED_BIN_NAME, SCHEMA_VERSION,
};
use crate::error::msg;
use crate::error::BenchError;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// Where the kernel publishes how much unprivileged sampling it allows.
const PARANOID_PATH: &str = "/proc/sys/kernel/perf_event_paranoid";

/// The highest `perf_event_paranoid` that still lets an unprivileged process
/// sample its own program. Above it, `perf record` opens no events at all.
const PARANOID_MAX: i32 = 2;

pub(super) fn profile(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    // Instrumentation answers for itself: the hooks are the profiler, so the
    // kernel is not asked for anything. Otherwise, whether `perf` can sample
    // is settled before a project is compiled rather than after.
    let sampler = if spec.instrument {
        Sampler::Used(INSTRUMENTED_BACKEND.to_string())
    } else {
        sampler_status()
    };

    let tmp = TempDir::new()?;
    let bin_path = tmp.path().join(PROFILED_BIN_NAME);
    compile(&spec, &bin_path)?;
    let perf_data = tmp.path().join(PERF_DATA_FILENAME);

    let mut command = if spec.instrument {
        let mut c = Command::new(&bin_path);
        c.args(spec.program_args);
        // Where the run writes its call tree. Named rather than left to the
        // default so two profiles in one directory cannot overwrite each
        // other's.
        c.env(ENV_PROFILE_OUT, spec.dump_path);
        c
    } else {
        match &sampler {
            Sampler::Used(_) => record_command(&spec, &perf_data, &bin_path),
            Sampler::Unavailable(_) => {
                let mut c = Command::new(&bin_path);
                c.args(spec.program_args);
                c
            }
        }
    };
    let run = supervise::run_supervised(&mut command, spec.timeout)?;

    // The function table lives beside the binary, and the binary lives in a
    // scratch directory that is removed when this function returns. Copy it
    // next to the dump, which the caller owns: without it every frame in the
    // report is an id, which is a shape without an answer.
    if spec.instrument {
        let from = bin_path.with_extension(MAP_EXTENSION);
        let to = spec.dump_path.with_extension(MAP_EXTENSION);
        let _ = std::fs::copy(&from, &to);
    }

    // A run that collected nothing still has a report: the timings and the
    // peak resident set are the program's, whatever the sampler did.
    // An instrumented run's tree is folded by the driver, which owns the
    // names; nothing is rendered here.
    let (svg_path, samples, hot_list) = match &sampler {
        _ if spec.instrument => (None, 0, hot::HotList::default()),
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
        // The dump's path, not the binary's: the scratch directory holding
        // the binary is gone by the time the caller reads anything, and the
        // table was copied beside the dump for that reason.
        binary_path: spec
            .instrument
            .then(|| spec.dump_path.display().to_string()),
        dump_path: spec
            .instrument
            .then(|| spec.dump_path.display().to_string()),
    })
}

/// What the report names as the backend, when the hooks are the profiler.
const INSTRUMENTED_BACKEND: &str = "compiler instrumentation";

/// Extension of the function table the build writes beside its artefact.
const MAP_EXTENSION: &str = "axlemap";

/// Build the program, keeping its symbols.
///
/// `spec.input` is handed over as written: `axle build` already tells a
/// `.axle` file from a project directory from an omitted path, and duplicating
/// that decision here is how the two would come to disagree.
fn compile(spec: &ProfileSpec<'_>, bin_path: &Path) -> Result<(), BenchError> {
    let input = spec
        .input
        .to_str()
        .ok_or_else(|| BenchError::CompilerNotFound(msg::axle_input_not_utf8()))?;
    let out = bin_path.display().to_string();
    let mut args: Vec<String> = vec![
        AXLE_SUBCMD_BUILD.to_string(),
        input.to_string(),
        FLAG_OPT_SHORT.to_string(),
        spec.opt_level.min(3).to_string(),
        FLAG_OUTPUT_SHORT.to_string(),
        out,
    ];
    if spec.instrument {
        args.push(FLAG_PROFILE_HOOKS.to_string());
    }
    let status = Command::new(spec.axle_bin)
        // Without this the linker strips `.symtab` and every sample resolves
        // to a bare address. It is set on this build only — the artefact a
        // release produces is not this one.
        .env(ENV_AXLE_DEBUG_INFO, ENV_TRUTHY)
        .args(&args)
        .output()?;
    if !status.status.success() {
        return Err(BenchError::CompileFailed {
            lang: LANG_AXLE.to_string(),
            code: status.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&status.stderr).into_owned(),
        });
    }
    Ok(())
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
    std::fs::read_to_string(PARANOID_PATH)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn is_in_path(name: &str) -> bool {
    Command::new(name)
        .arg(FLAG_VERSION)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
