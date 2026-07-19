//! `axle profile` — Linux + perf only. Runs the program under
//! `perf record` and emits a folded flamegraph SVG.

use colored::*;
use std::path::PathBuf;

pub(crate) fn profile_command(
    input: PathBuf,
    opt_level: u8,
    frequency: u32,
    output: Option<PathBuf>,
    timeout: u64,
) -> Result<(), String> {
    if !input.exists() {
        return Err(format!("input not found: {}", input.display()));
    }
    let axle_bin = std::env::current_exe()
        .map_err(|e| format!("cannot resolve current axle binary: {}", e))?;
    let svg_path = output.unwrap_or_else(|| {
        let stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("profile");
        PathBuf::from(format!("{}.svg", stem))
    });

    println!(
        "{}",
        format!(
            "Profiling {} (-O{}, {} Hz)",
            input.display(),
            opt_level,
            frequency
        )
        .cyan()
    );

    let spec = axle_bench::ProfileSpec {
        input: input.as_path(),
        axle_bin: axle_bin.as_path(),
        opt_level,
        frequency,
        output_svg: svg_path.as_path(),
        timeout: std::time::Duration::from_secs(timeout),
    };
    let report = axle_bench::profile_program(spec).map_err(|e| format!("{}", e))?;
    println!(
        "{}",
        format!(
            "✓ Flamegraph written to {} ({} samples)",
            report.svg_path, report.samples_collected
        )
        .green()
    );
    Ok(())
}
