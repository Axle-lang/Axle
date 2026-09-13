//! Windows profiler — `blondie` ETW kernel session + Microsoft
//! symbol-server pre-seed, folded and rendered through `inferno`.
//!
//! ETW kernel sessions require admin (or the `SeSystemProfilePrivilege`),
//! which is the common case for a developer running from an ordinary shell.
//! A refused session is therefore **not** a failed command: the program is
//! run under the supervisor instead, and the report carries its wall clock,
//! CPU split and peak working set with one line saying what the missing half
//! needs.
//!
//! One limitation is stated rather than hidden: `blondie::trace_command` runs
//! the child to completion and returns when it exits, so `--timeout` does not
//! bound a traced run on Windows. A program with a main loop must be stopped
//! by hand under ETW, or profiled without it — where the deadline does apply.

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;
use std::{env, fs};

use tempfile::TempDir;

use super::supervise::{self, Ended};
use super::{flamegraph, hot, ProfileReport, ProfileSpec, Sampler};
use crate::consts::{
    AXLE_SUBCMD_BUILD, ENV_AXLE_DEBUG_INFO, ENV_LOCALAPPDATA, ENV_NT_SYMBOL_PATH, ENV_TRUTHY,
    FLAG_OPT_SHORT, FLAG_OUTPUT_SHORT, LANG_AXLE, PROFILED_BIN_NAME_WIN, SCHEMA_VERSION,
    SYMSRV_CACHE_DIR_AXLE, SYMSRV_CACHE_DIR_SYMBOLS, SYMSRV_URL,
};
use crate::error::{msg, BenchError};

pub(super) fn profile(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    let tmp = TempDir::new()?;
    let bin_path = {
        let mut p = tmp.path().to_path_buf();
        p.push(PROFILED_BIN_NAME_WIN);
        p
    };

    // 1. Compile the input via the parent `axle` binary, asking the
    //    linker (through the `AXLE_DEBUG_INFO` sentinel) to emit a
    //    sidecar PDB so blondie can resolve sampled addresses to
    //    function names. Without this, the flamegraph shows raw 0x…
    //    addresses.
    let compile_status = Command::new(spec.axle_bin)
        .env(ENV_AXLE_DEBUG_INFO, ENV_TRUTHY)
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

    // 2. blondie traces a suspended child via an ETW kernel session.
    //    `--frequency` is not honoured by this backend (the kernel sampler
    //    runs at its own rate); the flag is kept so the two platforms take
    //    the same arguments.
    let _ = spec.frequency;
    seed_nt_symbol_path();

    let mut traced = Command::new(&bin_path);
    traced.args(spec.program_args);
    let started = Instant::now();
    let trace = match blondie::trace_command(traced, false) {
        Ok(trace) => trace,
        Err(e) => {
            // No ETW session. Run the program anyway: the timings and the
            // peak working set are answerable without one, and they are what
            // the report is mostly made of.
            let mut plain = Command::new(&bin_path);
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

    // 3. Dump dtrace-formatted samples to memory, then fold + render.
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

/// What the report names as the backend that collected the samples.
const BLONDIE_BACKEND: &str = "blondie ETW";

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
