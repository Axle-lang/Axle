//! The Windows profiler — the compiler's own instrumentation by default
//! ([`super::instrumented`]), a `blondie` ETW kernel session when sampling is
//! asked for.
//!
//! Entry: a [`ProfileSpec`]. Exit: a [`ProfileReport`], and an SVG beside it
//! when samples were collected.
//!
//! ETW kernel sessions require admin or `SeSystemProfilePrivilege`, which an
//! ordinary shell does not have — the reason sampling is not the default. A
//! refused session is **not** a failed command: the program is run under the
//! supervisor instead, and the report carries its wall clock, CPU split and peak
//! working set with one line saying what the missing half needs.
//!
//! One limitation is stated rather than hidden: `blondie::trace_command` runs
//! the child to completion and returns when it exits, so `--timeout` does not
//! bound a sampled run on Windows. A program with a main loop must be stopped
//! by hand under ETW, or profiled with the hooks — where the deadline applies.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use std::{env, fs};

use tempfile::TempDir;

use super::compile::compile;
use super::supervise::{self, Ended};
use super::{flamegraph, hot, instrumented, ProfileReport, ProfileSpec, Sampler};
use crate::consts::{
    ENV_LOCALAPPDATA, ENV_NT_SYMBOL_PATH, PROFILED_BIN_NAME_WIN, SCHEMA_VERSION,
    SYMSRV_CACHE_DIR_AXLE, SYMSRV_CACHE_DIR_SYMBOLS, SYMSRV_URL,
};
use crate::error::{msg, BenchError};

/// What the report names as the backend that collected the samples.
const BLONDIE_BACKEND: &str = "blondie ETW";

pub(super) fn profile(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    let tmp = TempDir::new()?;
    let bin_path = tmp.path().join(PROFILED_BIN_NAME_WIN);
    compile(&spec, &bin_path)?;
    if spec.instrument {
        instrumented::profile(&spec, &bin_path)
    } else {
        sampled(&spec, &bin_path)
    }
}

/// Trace the build through an ETW kernel session, and fall back to a supervised
/// run with timings when the session is refused.
fn sampled(spec: &ProfileSpec<'_>, bin_path: &Path) -> Result<ProfileReport, BenchError> {
    // `--frequency` is not honoured by this backend (the kernel sampler runs at
    // its own rate); the flag is kept so the two platforms take the same
    // arguments.
    let _ = spec.frequency;
    seed_nt_symbol_path();

    let mut traced = Command::new(bin_path);
    traced.args(spec.program_args);
    let started = Instant::now();
    let trace = match blondie::trace_command(traced, false) {
        Ok(trace) => trace,
        Err(e) => {
            // No ETW session. Run the program anyway: the timings and the peak
            // working set are answerable without one, and they are what the
            // report is mostly made of.
            let mut plain = Command::new(bin_path);
            plain.args(spec.program_args);
            let run = supervise::run_supervised(&mut plain, spec.timeout)?;
            return Ok(ProfileReport {
                schema_version: SCHEMA_VERSION,
                input: spec.input.display().to_string(),
                svg_path: None,
                frequency_hz: spec.frequency,
                samples_collected: 0,
                sampler: Sampler::Unavailable(msg::blondie_etw_failed(e)),
                ended: run.ended,
                exit_code: run.status.and_then(|s| s.code()),
                elapsed_ms: run.elapsed_ms,
                user_ms: run.user_ms,
                system_ms: run.system_ms,
                max_rss_kb: run.max_rss_kb,
                hot: Vec::new(),
                binary_path: Some(bin_path.display().to_string()),
                dump_path: None,
            });
        }
    };
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    // Dump dtrace-formatted samples to memory, then fold + render.
    let mut dtrace_buf: Vec<u8> = Vec::new();
    trace
        .write_dtrace(&mut dtrace_buf)
        .map_err(|e| BenchError::FlamegraphFailed(msg::blondie_dtrace_dump_failed(e)))?;

    let folded = flamegraph::fold_dtrace(&dtrace_buf)?;
    let samples_collected = folded.lines().count();
    let (svg_path, hot_list) = if samples_collected == 0 {
        (None, hot::HotList::default())
    } else {
        flamegraph::render_svg(&folded, spec.output_svg)?;
        (
            Some(spec.output_svg.display().to_string()),
            hot::hot_functions(&folded, spec.top),
        )
    };

    Ok(ProfileReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        svg_path,
        frequency_hz: spec.frequency,
        samples_collected,
        sampler: Sampler::Used(BLONDIE_BACKEND.to_string()),
        // `trace_command` returns when the child exits, so a traced run has
        // no other ending to report.
        ended: Ended::Exited,
        exit_code: None,
        elapsed_ms,
        // The ETW path gives no rusage: the child was traced, not waited on
        // by this process. Reported absent rather than guessed.
        user_ms: None,
        system_ms: None,
        max_rss_kb: None,
        hot: hot_list.functions,
        binary_path: Some(bin_path.display().to_string()),
        dump_path: None,
    })
}

/// Pre-seed `_NT_SYMBOL_PATH` so blondie's PDB resolver downloads
/// symbols for Microsoft system DLLs (ntdll, kernel32, KERNELBASE,
/// …) on demand. Without this, every frame inside a system DLL
/// falls back to a raw `0x…` address. The cache lives under
/// `%LOCALAPPDATA%\axle\symbols` to avoid re-downloading across
/// runs. No-op when the user already set the variable.
fn seed_nt_symbol_path() {
    if env::var_os(ENV_NT_SYMBOL_PATH).is_some() {
        return;
    }
    let cache_dir = env::var_os(ENV_LOCALAPPDATA)
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join(SYMSRV_CACHE_DIR_AXLE)
        .join(SYMSRV_CACHE_DIR_SYMBOLS);
    let _ = fs::create_dir_all(&cache_dir);
    let symbol_path = format!("srv*{}*{}", cache_dir.display(), SYMSRV_URL);
    // SAFETY: setting an env var in a single-threaded section before
    // spawning blondie's child. No other thread reads the variable
    // concurrently.
    unsafe { env::set_var(ENV_NT_SYMBOL_PATH, &symbol_path) };
}
