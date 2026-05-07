//! `axle profile`: compile a program then sample its execution and emit a
//! flamegraph SVG.
//!
//! Linux only at MVP: relies on `perf record` + `perf script`, then folds
//! the samples in-process via `inferno::collapse::perf::Folder` and renders
//! through `inferno::flamegraph`. On Windows / macOS we return
//! [`BenchError::ProfilerUnavailable`] with an actionable message — no
//! panic, no half-baked output.

use crate::error::BenchError;
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use tempfile::TempDir;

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

#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))]
const SCHEMA_VERSION: u32 = 1;

#[cfg(target_os = "linux")]
pub fn profile_program(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    use std::process::Command;

    if !is_in_path("perf") {
        return Err(BenchError::ProfilerUnavailable(
            "`perf` is not in PATH (install `linux-tools-generic` on Debian/Ubuntu)".into(),
        ));
    }

    let tmp = TempDir::new()?;
    let bin_path = {
        let mut p = tmp.path().to_path_buf();
        p.push("profiled_bin");
        p
    };

    // 1. Compile the input.
    let compile_status = Command::new(spec.axle_bin)
        .args([
            "build",
            spec.input
                .to_str()
                .ok_or_else(|| BenchError::CompilerNotFound("axle input not utf-8".into()))?,
            "-O",
            &spec.opt_level.min(3).to_string(),
            "-o",
            bin_path.display().to_string().as_str(),
        ])
        .output()?;
    if !compile_status.status.success() {
        return Err(BenchError::CompileFailed {
            lang: "axle".into(),
            code: compile_status.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&compile_status.stderr).into_owned(),
        });
    }

    // 2. perf record.
    let perf_data: PathBuf = {
        let mut p = tmp.path().to_path_buf();
        p.push("perf.data");
        p
    };
    let record = Command::new("perf")
        .args([
            "record",
            "-F",
            &spec.frequency.to_string(),
            "-g",
            "--call-graph",
            "dwarf",
            "-o",
            perf_data.display().to_string().as_str(),
            "--",
            bin_path.display().to_string().as_str(),
        ])
        .output()?;
    if !record.status.success() {
        return Err(BenchError::ProfilerUnavailable(format!(
            "`perf record` failed: {}",
            String::from_utf8_lossy(&record.stderr).trim()
        )));
    }
    let _ = spec.timeout; // reserved for future timeout enforcement

    // 3. perf script -> stdout (the folded input source).
    let script = Command::new("perf")
        .args(["script", "-i", perf_data.display().to_string().as_str()])
        .output()?;
    if !script.status.success() {
        return Err(BenchError::ProfilerUnavailable(format!(
            "`perf script` failed: {}",
            String::from_utf8_lossy(&script.stderr).trim()
        )));
    }

    // 4. Fold + render via inferno (in-process — no extra binaries needed).
    let folded = fold_perf_script(&script.stdout)?;
    let samples_collected = folded.lines().count();
    if samples_collected == 0 {
        return Err(BenchError::FlamegraphFailed(
            "no samples collected — try a longer-running program".into(),
        ));
    }
    render_flamegraph_svg(&folded, spec.output_svg)?;

    Ok(ProfileReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        svg_path: spec.output_svg.display().to_string(),
        frequency_hz: spec.frequency,
        samples_collected,
    })
}

#[cfg(target_os = "windows")]
pub fn profile_program(spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    use std::process::Command;

    let tmp = TempDir::new()?;
    let bin_path = {
        let mut p = tmp.path().to_path_buf();
        p.push("profiled_bin.exe");
        p
    };

    // 1. Compile the input via the parent `axle` binary, asking the
    //    linker (through the `AXLE_DEBUG_INFO` sentinel) to emit a
    //    sidecar PDB so blondie can resolve sampled addresses to
    //    function names. Without this, the flamegraph shows raw 0x…
    //    addresses.
    let compile_status = Command::new(spec.axle_bin)
        .env("AXLE_DEBUG_INFO", "1")
        .args([
            "build",
            spec.input
                .to_str()
                .ok_or_else(|| BenchError::CompilerNotFound("axle input not utf-8".into()))?,
            "-O",
            &spec.opt_level.min(3).to_string(),
            "-o",
            bin_path.display().to_string().as_str(),
        ])
        .output()?;
    if !compile_status.status.success() {
        return Err(BenchError::CompileFailed {
            lang: "axle".into(),
            code: compile_status.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&compile_status.stderr).into_owned(),
        });
    }

    // 2. blondie traces a suspended child via ETW kernel session.
    //    NOTE: ETW kernel sessions require admin (or the
    //    `SeSystemProfilePrivilege`). Errors are surfaced as
    //    `ProfilerUnavailable` so the user gets an actionable message
    //    instead of a stack trace.
    //    `--frequency` and `--timeout` are not currently honoured by the
    //    blondie backend (the kernel sampler runs at its default rate);
    //    we expose the flags for forward-compatibility.
    let _ = (spec.frequency, spec.timeout);

    // Pre-seed `_NT_SYMBOL_PATH` so blondie's PDB resolver downloads
    // symbols for Microsoft system DLLs (ntdll, kernel32,
    // KERNELBASE, …) on demand. Without this, every frame inside a
    // system DLL falls back to a raw `0x…` address. The cache lives
    // under `%LOCALAPPDATA%\axle\symbols` to avoid re-downloading
    // across runs. Skipped if the user already set the variable.
    if std::env::var_os("_NT_SYMBOL_PATH").is_none() {
        let cache_dir = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("axle")
            .join("symbols");
        let _ = std::fs::create_dir_all(&cache_dir);
        let symbol_path = format!(
            "srv*{}*https://msdl.microsoft.com/download/symbols",
            cache_dir.display()
        );
        // SAFETY: setting an env var in a single-threaded section
        // before spawning blondie's child. No other thread reads the
        // variable concurrently.
        unsafe { std::env::set_var("_NT_SYMBOL_PATH", &symbol_path) };
    }

    let cmd = Command::new(&bin_path);
    let trace = blondie::trace_command(cmd, false).map_err(|e| {
        BenchError::ProfilerUnavailable(format!(
            "blondie ETW session failed (run from an Administrator shell): {:?}",
            e
        ))
    })?;

    // 3. Dump dtrace-formatted samples to memory, then fold + render.
    let mut dtrace_buf: Vec<u8> = Vec::new();
    trace
        .write_dtrace(&mut dtrace_buf)
        .map_err(|e| BenchError::FlamegraphFailed(format!("blondie dtrace dump: {:?}", e)))?;
    if dtrace_buf.is_empty() {
        return Err(BenchError::FlamegraphFailed(
            "no samples collected — try a longer-running program".into(),
        ));
    }

    let folded = fold_dtrace(&dtrace_buf)?;
    let samples_collected = folded.lines().count();
    if samples_collected == 0 {
        return Err(BenchError::FlamegraphFailed(
            "no stacks survived folding — try increasing program runtime".into(),
        ));
    }
    render_flamegraph_svg(&folded, spec.output_svg)?;

    Ok(ProfileReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        svg_path: spec.output_svg.display().to_string(),
        frequency_hz: spec.frequency,
        samples_collected,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn profile_program(_spec: ProfileSpec<'_>) -> Result<ProfileReport, BenchError> {
    Err(BenchError::ProfilerUnavailable(
        "`axle profile` currently supports Linux (perf) and Windows (ETW) — macOS support is not yet implemented"
            .into(),
    ))
}

#[cfg(target_os = "linux")]
fn fold_perf_script(perf_output: &[u8]) -> Result<String, BenchError> {
    use inferno::collapse::perf::Folder;
    use inferno::collapse::Collapse;

    let mut folder = Folder::default();
    let mut out = Vec::new();
    folder
        .collapse(perf_output, &mut out)
        .map_err(|e| BenchError::FlamegraphFailed(format!("perf-folder: {}", e)))?;
    String::from_utf8(out).map_err(|e| BenchError::FlamegraphFailed(e.to_string()))
}

#[cfg(target_os = "windows")]
fn fold_dtrace(dtrace_output: &[u8]) -> Result<String, BenchError> {
    use inferno::collapse::dtrace::Folder;
    use inferno::collapse::Collapse;

    let mut folder = Folder::default();
    let mut out = Vec::new();
    folder
        .collapse(dtrace_output, &mut out)
        .map_err(|e| BenchError::FlamegraphFailed(format!("dtrace-folder: {}", e)))?;
    String::from_utf8(out).map_err(|e| BenchError::FlamegraphFailed(e.to_string()))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn render_flamegraph_svg(folded: &str, out: &Path) -> Result<(), BenchError> {
    use inferno::flamegraph::{from_lines, Options};

    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = std::fs::File::create(out)?;
    let mut opts = Options::default();
    opts.title = "axle profile".to_string();
    let lines = folded.lines();
    from_lines(&mut opts, lines, file)
        .map_err(|e| BenchError::FlamegraphFailed(format!("inferno: {}", e)))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn is_in_path(name: &str) -> bool {
    std::process::Command::new(name)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
