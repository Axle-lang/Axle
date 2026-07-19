//! Windows profiler — `blondie` ETW kernel session + Microsoft
//! symbol-server pre-seed, folded and rendered through `inferno`.
//!
//! ETW kernel sessions require admin (or the
//! `SeSystemProfilePrivilege`); the failure surface is mapped to
//! [`BenchError::ProfilerUnavailable`] with an actionable message.

use super::flamegraph;
use super::{ProfileReport, ProfileSpec};
use crate::consts::{
    AXLE_SUBCMD_BUILD, ENV_AXLE_DEBUG_INFO, ENV_LOCALAPPDATA, ENV_NT_SYMBOL_PATH, ENV_TRUTHY,
    FLAG_OPT_SHORT, FLAG_OUTPUT_SHORT, LANG_AXLE, PROFILED_BIN_NAME_WIN, SCHEMA_VERSION,
    SYMSRV_CACHE_DIR_AXLE, SYMSRV_CACHE_DIR_SYMBOLS, SYMSRV_URL,
};
use crate::error::msg;
use crate::error::BenchError;
use std::process::Command;
use tempfile::TempDir;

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

    // 2. blondie traces a suspended child via ETW kernel session.
    //    `--frequency` and `--timeout` are not currently honoured by
    //    the blondie backend (the kernel sampler runs at its default
    //    rate); we expose the flags for forward-compatibility.
    let _ = (spec.frequency, spec.timeout);

    seed_nt_symbol_path();

    let cmd = Command::new(&bin_path);
    let trace = blondie::trace_command(cmd, false)
        .map_err(|e| BenchError::ProfilerUnavailable(msg::blondie_etw_failed(e)))?;

    // 3. Dump dtrace-formatted samples to memory, then fold + render.
    let mut dtrace_buf: Vec<u8> = Vec::new();
    trace
        .write_dtrace(&mut dtrace_buf)
        .map_err(|e| BenchError::FlamegraphFailed(msg::blondie_dtrace_dump_failed(e)))?;
    if dtrace_buf.is_empty() {
        return Err(BenchError::FlamegraphFailed(msg::no_samples_too_short()));
    }

    let folded = flamegraph::fold_dtrace(&dtrace_buf)?;
    let samples_collected = folded.lines().count();
    if samples_collected == 0 {
        return Err(BenchError::FlamegraphFailed(msg::no_stacks_after_folding()));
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

/// Pre-seed `_NT_SYMBOL_PATH` so blondie's PDB resolver downloads
/// symbols for Microsoft system DLLs (ntdll, kernel32, KERNELBASE,
/// …) on demand. Without this, every frame inside a system DLL
/// falls back to a raw `0x…` address. The cache lives under
/// `%LOCALAPPDATA%\axle\symbols` to avoid re-downloading across
/// runs. No-op when the user already set the variable.
fn seed_nt_symbol_path() {
    if std::env::var_os(ENV_NT_SYMBOL_PATH).is_some() {
        return;
    }
    let cache_dir = std::env::var_os(ENV_LOCALAPPDATA)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(SYMSRV_CACHE_DIR_AXLE)
        .join(SYMSRV_CACHE_DIR_SYMBOLS);
    let _ = std::fs::create_dir_all(&cache_dir);
    let symbol_path = format!("srv*{}*{}", cache_dir.display(), SYMSRV_URL);
    // SAFETY: setting an env var in a single-threaded section before
    // spawning blondie's child. No other thread reads the variable
    // concurrently.
    unsafe { std::env::set_var(ENV_NT_SYMBOL_PATH, &symbol_path) };
}
