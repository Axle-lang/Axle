//! `axle bench` — measure compile + run wall-clock at the requested
//! optimisation level(s), against C++ / Rust sources and against another
//! `axle` binary. Prints a table on a tty, emits structured JSON with
//! `--format json`.

use std::io::{self, IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::{env, fs};

use clap::{Args, ValueEnum};
use colored::*;

use axle_bench::meta::{self, Snapshot};
use axle_bench::{compare, report, BenchEvent, CompileTiming, Lang, Phase, Pinning};

#[derive(Copy, Clone, Debug, ValueEnum)]
pub(crate) enum CliBenchFormat {
    /// Coloured human-readable table on stdout.
    Text,
    /// Structured JSON (schema_version = 2).
    Json,
}

/// Everything `axle bench` was asked, as parsed from the command line.
#[derive(Args)]
pub(crate) struct BenchRequest {
    /// Input source file (.axle)
    pub(crate) input: PathBuf,

    /// Optimisation level (see `build -O`). Omit to sweep the full O0..O3
    /// range in a single invocation.
    #[arg(short = 'O', value_name = "LEVEL")]
    pub(crate) opt_level: Option<u8>,

    /// Number of measured rounds — every variant runs once per round, in
    /// interleaved order. Becomes the floor when `--min-seconds` is set.
    #[arg(long, default_value_t = 30)]
    pub(crate) runs: u32,

    /// Number of warmup rounds (discarded from stats; their medians
    /// calibrate `--min-seconds`).
    #[arg(long, default_value_t = 10)]
    pub(crate) warmup: u32,

    /// Auto-size the measured round count from the warmup so each
    /// variant is measured for about this many seconds. Capped at 5000
    /// rounds to avoid runaway loops on sub-millisecond programs.
    #[arg(long, value_name = "SECS")]
    pub(crate) min_seconds: Option<f64>,

    /// Comma-separated languages to compare against (e.g. `cpp,rust`).
    /// Sources are `<stem>.cpp` / `<stem>.rs` next to the `.axle` input
    /// unless `--cpp-source` / `--rust-source` names them. Skipped with a
    /// warning if the compiler or the source is missing.
    #[arg(long, value_name = "LANGS")]
    pub(crate) compare: Option<String>,

    /// The C++ source to compare against, wherever it lives. Implies
    /// `--compare cpp`.
    #[arg(long, value_name = "FILE")]
    pub(crate) cpp_source: Option<PathBuf>,

    /// The Rust source to compare against, wherever it lives. Implies
    /// `--compare rust`.
    #[arg(long, value_name = "FILE")]
    pub(crate) rust_source: Option<PathBuf>,

    /// Another `axle` binary to build the same input with, measured
    /// interleaved beside this one; the report gives the speed ratio and
    /// whether it is significant.
    #[arg(long, value_name = "AXLE")]
    pub(crate) baseline: Option<PathBuf>,

    /// Build each variant once instead of once per round; the compile
    /// column reports that single build.
    #[arg(long, conflicts_with = "no_compile_timing")]
    pub(crate) build_once: bool,

    /// Build each variant once and do not report compile times.
    #[arg(long)]
    pub(crate) no_compile_timing: bool,

    /// Run the measured programs on one core at raised priority, to cut
    /// the noise the scheduler adds.
    #[arg(long)]
    pub(crate) pin: bool,

    /// Target CPU of every Axle build, as `axle build --target-cpu` (`native`
    /// for this machine). C++ and Rust are always built for the host, so pass
    /// it to compare like with like.
    #[arg(long, value_name = "CPU")]
    pub(crate) target_cpu: Option<String>,

    /// Output format. `json` writes the structured report to `--output`
    /// (or stdout if `--output` is omitted).
    #[arg(long, value_enum, default_value_t = CliBenchFormat::Text)]
    pub(crate) format: CliBenchFormat,

    /// JSON output file path (only used with `--format json`).
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
}

/// `axle bench`: build every variant, measure them in interleaved rounds, and
/// print or write the report.
pub(crate) fn bench_command(req: BenchRequest) -> Result<(), String> {
    if !req.input.exists() {
        return Err(format!("input not found: {}", req.input.display()));
    }
    if let Some(baseline) = &req.baseline {
        if !baseline.exists() {
            return Err(format!(
                "baseline compiler not found: {}",
                baseline.display()
            ));
        }
    }
    let comparisons = comparisons(&req)?;
    let axle_bin =
        env::current_exe().map_err(|e| format!("cannot resolve current axle binary: {}", e))?;

    let opt_levels: Vec<u8> = match req.opt_level {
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
    let runs_label = match req.min_seconds {
        Some(secs) => format!("auto (≥{} runs, ~{}s budget per variant)", req.runs, secs),
        None => format!("{} runs", req.runs),
    };
    println!(
        "{}",
        format!(
            "Benchmarking {} ({}, {}, {} warmup)",
            req.input.display(),
            opt_label,
            runs_label,
            req.warmup
        )
        .cyan()
    );

    let spec = axle_bench::BenchSpec {
        input: req.input.as_path(),
        axle_bin: axle_bin.as_path(),
        opt_levels,
        runs: req.runs,
        warmup: req.warmup,
        compare: comparisons,
        baseline: req.baseline.as_deref(),
        min_seconds: req.min_seconds,
        compile_timing: if req.no_compile_timing {
            CompileTiming::Untimed
        } else if req.build_once {
            CompileTiming::Once
        } else {
            CompileTiming::EveryRound
        },
        pinning: if req.pin { Pinning::On } else { Pinning::Off },
        target_cpu: req.target_cpu.as_deref(),
    };

    let report = match req.format {
        CliBenchFormat::Text => {
            // The header needs the host snapshot, captured up front so it is
            // on screen while the rounds run.
            let host_snapshot = Snapshot::capture(&meta::probe_axle_version(axle_bin.as_path()));
            print!(
                "{}",
                report::format_header(&req.input.display().to_string(), &host_snapshot)
            );
            let _ = io::stdout().flush();

            // Only animate the progress line on an actual terminal: in pipes /
            // file redirects the carriage return would erase nothing.
            let is_tty = io::stdout().is_terminal();
            let mut stdout = io::stdout().lock();
            let r = axle_bench::run_benchmark_with_progress(spec, |event| match event {
                BenchEvent::Progress {
                    phase,
                    round,
                    rounds,
                } => {
                    if is_tty {
                        let _ = write!(
                            stdout,
                            "\r  {} {}/{} ...",
                            phase_label(phase).dimmed(),
                            round,
                            rounds
                        );
                        let _ = stdout.flush();
                    }
                }
                BenchEvent::VariantFinished(report) => {
                    if is_tty {
                        // Wipe the progress line, then emit the row (which
                        // already carries its newline).
                        let _ = write!(stdout, "\r{:<80}\r", "");
                    }
                    let _ = write!(stdout, "{}", report::format_variant_row(report));
                    let _ = stdout.flush();
                }
                BenchEvent::VariantSkipped { reason } => {
                    if is_tty {
                        let _ = write!(stdout, "\r{:<80}\r", "");
                    }
                    let _ = writeln!(stdout, "  {} {}", "skipped".yellow(), reason);
                    let _ = stdout.flush();
                }
            })
            .map_err(|e| format!("{}", e))?;
            print!(
                "{}",
                report::format_footer(r.outputs_match, &r.comparisons, &r.warnings)
            );
            r
        }
        // No live output for JSON — the report must be whole before it is
        // serialised.
        CliBenchFormat::Json => axle_bench::run_benchmark(spec).map_err(|e| format!("{}", e))?,
    };

    if let CliBenchFormat::Json = req.format {
        let json = report.to_json().map_err(|e| format!("{}", e))?;
        match req.output {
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

/// The comparison languages, each with the source named for it or `None` for
/// the sibling of the input: `--compare` lists languages, and a
/// `--cpp-source` / `--rust-source` both names a source and adds its language.
fn comparisons(req: &BenchRequest) -> Result<Vec<(Lang, Option<PathBuf>)>, String> {
    let mut langs = match &req.compare {
        Some(raw) => compare::parse_compare_list(raw).map_err(|e| format!("{}", e))?,
        None => Vec::new(),
    };
    for (lang, source) in [(Lang::Cpp, &req.cpp_source), (Lang::Rust, &req.rust_source)] {
        if let Some(path) = source {
            if !path.exists() {
                return Err(format!(
                    "{} source not found: {}",
                    lang.as_str(),
                    path.display()
                ));
            }
            if !langs.contains(&lang) {
                langs.push(lang);
            }
        }
    }
    Ok(langs
        .into_iter()
        .map(|lang| {
            let explicit = match lang {
                Lang::Cpp => req.cpp_source.clone(),
                Lang::Rust => req.rust_source.clone(),
                Lang::Axle => None,
            };
            (lang, explicit)
        })
        .collect())
}

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Build => "building",
        Phase::Warmup => "warming up",
        Phase::Measure => "measuring",
    }
}
