//! `axle bench` — measure compile + run wall-clock vs C++ / Rust at
//! the requested optimisation level(s). Streams a live table on a
//! tty; emits structured JSON when `--format json`.

use std::fs;
use std::path::PathBuf;

use clap::ValueEnum;
use colored::*;

#[derive(Copy, Clone, Debug, ValueEnum)]
pub(crate) enum CliBenchFormat {
    /// Coloured human-readable table on stdout.
    Text,
    /// Structured JSON (schema_version = 1).
    Json,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bench_command(
    input: PathBuf,
    opt_level: Option<u8>,
    runs: u32,
    warmup: u32,
    min_seconds: Option<f64>,
    compare: Option<String>,
    format: CliBenchFormat,
    output: Option<PathBuf>,
) -> Result<(), String> {
    if !input.exists() {
        return Err(format!("input not found: {}", input.display()));
    }
    let compare_langs = match compare {
        Some(raw) => axle_bench::compare::parse_compare_list(&raw).map_err(|e| format!("{}", e))?,
        None => Vec::new(),
    };
    let axle_bin = std::env::current_exe()
        .map_err(|e| format!("cannot resolve current axle binary: {}", e))?;

    let opt_levels: Vec<u8> = match opt_level {
        Some(n) => vec![n.min(3)],
        None => vec![0, 1, 2, 3],
    };
    let opt_label = if opt_levels.len() == 1 {
        format!("-O{}", opt_levels[0])
    } else {
        format!(
            "-O{{{}}}",
            opt_levels
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let runs_label = match min_seconds {
        Some(secs) => format!("auto (≥{} runs, ~{}s budget per variant)", runs, secs),
        None => format!("{} runs", runs),
    };
    println!(
        "{}",
        format!(
            "Benchmarking {} ({}, {}, {} warmup)",
            input.display(),
            opt_label,
            runs_label,
            warmup
        )
        .cyan()
    );

    let spec = axle_bench::BenchSpec {
        input: input.as_path(),
        axle_bin: axle_bin.as_path(),
        opt_levels,
        runs,
        warmup,
        compare: compare_langs,
        min_seconds,
    };

    let report = match format {
        CliBenchFormat::Text => {
            // Stream the table live: print the header eagerly, then a
            // row per variant as soon as it finishes, then the footer
            // (warnings) at the end. The header needs the full host
            // snapshot, so we capture it up front.
            use std::io::Write as _;
            let host_snapshot = axle_bench::meta::Snapshot::capture(
                &axle_bench::meta::probe_axle_version(axle_bin.as_path()),
            );
            print!(
                "{}",
                axle_bench::report::format_header(&input.display().to_string(), &host_snapshot)
            );
            let _ = std::io::stdout().flush();

            // Only animate the "running …" line on an actual
            // terminal: in pipes / file redirects the carriage-return
            // wouldn't erase anything and we'd just emit junk.
            use std::io::IsTerminal as _;
            let is_tty = std::io::stdout().is_terminal();
            let mut stdout = std::io::stdout().lock();
            let r = axle_bench::run_benchmark_with_progress(spec, |event| {
                match event {
                    axle_bench::BenchEvent::VariantStarted { lang, opt_level } => {
                        if is_tty {
                            let _ = write!(
                                stdout,
                                "  {} {} -O{} ...",
                                "running".dimmed(),
                                lang.as_str(),
                                opt_level
                            );
                            let _ = stdout.flush();
                        }
                    }
                    axle_bench::BenchEvent::VariantFinished(report) => {
                        if is_tty {
                            // Wipe the "running …" placeholder with
                            // \r + padding + \r, then emit the real
                            // row (which already carries its newline).
                            let _ = write!(stdout, "\r{:<80}\r", "");
                        }
                        let _ =
                            write!(stdout, "{}", axle_bench::report::format_variant_row(report));
                        let _ = stdout.flush();
                    }
                    axle_bench::BenchEvent::VariantSkipped { lang, reason } => {
                        if is_tty {
                            let _ = write!(stdout, "\r{:<80}\r", "");
                        }
                        let _ = writeln!(
                            stdout,
                            "  {} {}: {}",
                            "skipped".yellow(),
                            lang.as_str(),
                            reason
                        );
                        let _ = stdout.flush();
                    }
                }
            })
            .map_err(|e| format!("{}", e))?;
            print!(
                "{}",
                axle_bench::report::format_footer(r.outputs_match, &r.warnings)
            );
            r
        }
        CliBenchFormat::Json => {
            // No live streaming for JSON — the report needs to be
            // self-consistent before we serialise.
            axle_bench::run_benchmark(spec).map_err(|e| format!("{}", e))?
        }
    };

    if let CliBenchFormat::Json = format {
        let json = report.to_json().map_err(|e| format!("{}", e))?;
        match output {
            Some(path) => {
                fs::write(&path, &json).map_err(|e| format!("write {}: {}", path.display(), e))?;
                println!(
                    "{}",
                    format!("✓ Report written to {}", path.display()).green()
                );
            }
            None => println!("{}", json),
        }
    }
    Ok(())
}
