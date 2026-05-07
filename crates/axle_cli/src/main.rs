use axle_cli::pipeline;
use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::OptLevel;
use clap::{Parser, Subcommand, ValueEnum};
use colored::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Parser)]
#[command(name = "axle")]
#[command(about = "The Axle programming language compiler", long_about = None)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliEmitKind {
    /// Native executable (default).
    Binary,
    /// Textual LLVM IR (`.ll`).
    Llvm,
    /// LLVM bitcode (`.bc`).
    Bitcode,
    /// Native assembly text (`.s`).
    Asm,
    /// Native object file (`.o` / `.obj`), pre-link.
    Object,
    /// HIR debug dump (provisional `{:#?}` until a real pretty-printer lands).
    Hir,
    /// AST debug dump (provisional `{:#?}` — same shape as `hir`).
    Ast,
}

impl From<CliEmitKind> for EmitKind {
    fn from(value: CliEmitKind) -> Self {
        match value {
            CliEmitKind::Binary => EmitKind::Binary,
            CliEmitKind::Llvm => EmitKind::Llvm,
            CliEmitKind::Bitcode => EmitKind::Bitcode,
            CliEmitKind::Asm => EmitKind::Asm,
            CliEmitKind::Object => EmitKind::Object,
            CliEmitKind::Hir => EmitKind::Hir,
            CliEmitKind::Ast => EmitKind::Ast,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Compile an Axle source file
    Build {
        /// Input source file (.axle)
        input: PathBuf,

        /// Output artefact path
        #[arg(short, long)]
        output: Option<String>,

        /// Legacy boolean shortcut for `-O 2`. Kept for backwards
        /// compatibility; prefer `-O <0..3>`.
        #[arg(long)]
        optimize: bool,

        /// IR optimization level (0 = off, 3 = aggressive).
        #[arg(short = 'O', value_name = "LEVEL", default_value_t = 0)]
        opt_level: u8,

        /// What artefact to produce.
        #[arg(long, value_enum, default_value_t = CliEmitKind::Binary)]
        emit: CliEmitKind,

        /// Print per-phase timings to stderr (lex / parse / sema).
        /// Same shape as `-v`; explicit flag for users who only want
        /// the timings without the rest of the verbose output.
        #[arg(long)]
        timings: bool,

        /// Verbosity level. `-v` prints per-phase timings (same as
        /// `--timings`); higher counts reserved for future use.
        #[arg(short = 'v', long, action = clap::ArgAction::Count)]
        verbose: u8,

        /// Cross-compilation target triple (e.g.
        /// `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`).
        /// Defaults to the host. Unrecognised triples are rejected
        /// before codegen runs.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,
    },

    /// Compile and run an Axle source file
    Run {
        /// Input source file (.axle)
        input: PathBuf,

        /// IR optimization level (0 = off, 3 = aggressive).
        #[arg(short = 'O', value_name = "LEVEL", default_value_t = 0)]
        opt_level: u8,
    },

    /// Check syntax and semantics without generating code
    Check {
        /// Input source file (.axle)
        input: PathBuf,
    },

    /// Compile and benchmark an Axle program (and optionally compare with C++/Rust)
    Bench {
        /// Input source file (.axle)
        input: PathBuf,

        /// IR optimization level (0 = off, 3 = aggressive). Omit to
        /// sweep the full O0..O3 range in a single invocation.
        #[arg(short = 'O', value_name = "LEVEL")]
        opt_level: Option<u8>,

        /// Number of measured runs (after warmup). Becomes the floor
        /// when `--min-seconds` is set.
        #[arg(long, default_value_t = 10)]
        runs: u32,

        /// Number of warmup runs (discarded from stats; their average
        /// calibrates `--min-seconds`).
        #[arg(long, default_value_t = 3)]
        warmup: u32,

        /// Auto-size the measured run count from warmup timings so the
        /// total wall-clock spent measuring stays close to this budget
        /// (in seconds). Short programs get more runs, long programs
        /// fewer. Capped at 5000 runs to avoid runaway loops on
        /// sub-millisecond programs.
        #[arg(long, value_name = "SECS")]
        min_seconds: Option<f64>,

        /// Comma-separated languages to compare against (e.g. `cpp,rust`).
        /// Sources are read from `<stem>.cpp` and `<stem>.rs` next to the
        /// `.axle` input. Skipped with a warning if compiler/source missing.
        #[arg(long, value_name = "LANGS")]
        compare: Option<String>,

        /// Output format. `json` writes the structured report to `--output`
        /// (or stdout if `--output` is omitted).
        #[arg(long, value_enum, default_value_t = CliBenchFormat::Text)]
        format: CliBenchFormat,

        /// JSON output file path (only used with `--format json`).
        #[arg(long)]
        output: Option<PathBuf>,
    },

    /// Profile an Axle program and emit a flamegraph SVG (Linux + perf only)
    Profile {
        /// Input source file (.axle)
        input: PathBuf,

        /// IR optimization level (0 = off, 3 = aggressive).
        #[arg(short = 'O', value_name = "LEVEL", default_value_t = 3)]
        opt_level: u8,

        /// Sampling frequency in Hz.
        #[arg(long, default_value_t = 999)]
        frequency: u32,

        /// Output SVG path (default: `<stem>.svg`).
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,

        /// Hard timeout in seconds for the profiled process.
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliBenchFormat {
    /// Coloured human-readable table on stdout.
    Text,
    /// Structured JSON (schema_version = 1).
    Json,
}

fn default_output_for(input: &Path, emit: EmitKind) -> String {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("a");
    match emit {
        EmitKind::Binary => {
            if cfg!(windows) {
                format!("{}.exe", stem)
            } else {
                stem.to_string()
            }
        }
        EmitKind::Llvm => format!("{}.ll", stem),
        EmitKind::Bitcode => format!("{}.bc", stem),
        EmitKind::Asm => format!("{}.s", stem),
        EmitKind::Object => {
            if cfg!(windows) {
                format!("{}.obj", stem)
            } else {
                format!("{}.o", stem)
            }
        }
        EmitKind::Hir => format!("{}.hir", stem),
        EmitKind::Ast => format!("{}.ast", stem),
    }
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Build {
            input,
            output,
            optimize,
            opt_level,
            emit,
            timings,
            verbose,
            target,
        }) => {
            let emit: EmitKind = emit.into();
            let output_name = output.unwrap_or_else(|| default_output_for(&input, emit));
            let effective_level = if opt_level > 0 {
                opt_level
            } else if optimize {
                2
            } else {
                0
            };
            let opt = OptLevel::from_u8(effective_level);
            let level_tag = if effective_level > 0 {
                format!(" -O{}", effective_level).bright_green()
            } else {
                "".normal()
            };
            println!(
                "{}",
                format!(
                    "Building {} → {}{}",
                    input.display(),
                    output_name,
                    level_tag
                )
                .cyan()
            );

            let target_spec = match target.as_deref() {
                None => None,
                Some(triple) => match axle_codegen::TargetSpec::from_triple_str(triple) {
                    Some(spec) => Some(spec),
                    None => {
                        eprintln!(
                            "{}",
                            format!(
                                "error: unknown target triple `{}` — supported: \
                                 x86_64-pc-windows-msvc, aarch64-pc-windows-msvc, \
                                 x86_64-apple-darwin, aarch64-apple-darwin, \
                                 x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu",
                                triple
                            )
                            .red()
                        );
                        std::process::exit(1);
                    }
                },
            };

            let opts = PipelineOptions {
                opt_level: opt,
                verbose,
                timings,
                target: target_spec,
            };
            if let Err(e) = build_command(&input, &output_name, emit, opts) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                std::process::exit(1);
            }
        }
        Some(Commands::Run { input, opt_level }) => {
            println!("{}", format!("Running {}", input.display()).cyan());

            let opts = PipelineOptions {
                opt_level: OptLevel::from_u8(opt_level),
                verbose: 0,
                timings: false,
                target: None,
            };
            if let Err(e) = run_command(&input, opts) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        Some(Commands::Check { input }) => {
            println!("{}", format!("Checking {}", input.display()).cyan());

            let opts = PipelineOptions::default();
            if let Err(e) = check_command(&input, opts) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        Some(Commands::Bench {
            input,
            opt_level,
            runs,
            warmup,
            min_seconds,
            compare,
            format,
            output,
        }) => {
            if let Err(e) = bench_command(
                input,
                opt_level,
                runs,
                warmup,
                min_seconds,
                compare,
                format,
                output,
            ) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        Some(Commands::Profile {
            input,
            opt_level,
            frequency,
            output,
            timeout,
        }) => {
            if let Err(e) = profile_command(input, opt_level, frequency, output, timeout) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        None => {
            println!("{}", "Usage: axle <COMMAND>".yellow());
            println!("Run 'axle --help' for more information.");
        }
    }
}

/// Run `axle bench` and either print a coloured table or emit JSON.
#[allow(clippy::too_many_arguments)]
fn bench_command(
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

/// Run `axle profile` (Linux + perf only) and emit a flamegraph SVG.
fn profile_command(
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

/// Build an Axle source file to the requested artefact.
fn build_command(
    input: &PathBuf,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    pipeline::compile_emit_with_opts(&source, &path, output, emit, opts)
        .map_err(|_| String::new())?;

    println!("{}", "✓ Build successful".green());
    Ok(())
}

/// Check syntax and semantics without generating code.
fn check_command(input: &PathBuf, opts: PipelineOptions) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    // Run check pipeline (lexer → parser → sema → safety, no codegen)
    // Pipeline prints errors directly to stderr; we just propagate the failure
    pipeline::run_check_pipeline_with_opts(&source, &path, opts).map_err(|_| String::new())?;

    println!("{}", "✓ Check successful".green());
    Ok(())
}

/// Build and run an Axle source file.
fn run_command(input: &PathBuf, opts: PipelineOptions) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    // Run compilation pipeline to get LLVM IR
    // Pipeline prints errors directly to stderr; we just propagate the failure
    let ir = pipeline::run_pipeline_with_opts(&source, &path, opts).map_err(|_| String::new())?;

    // Execute IR directly using lli (LLVM JIT)
    execute_ir_with_lli(&ir)
}

/// Execute LLVM IR directly using the LLVM JIT (lli).
fn execute_ir_with_lli(ir: &str) -> Result<(), String> {
    // Write IR to a temporary file
    let temp_dir = std::env::temp_dir().join("axle_run");
    fs::create_dir_all(&temp_dir).map_err(|e| format!("Failed to create temp directory: {}", e))?;

    let ll_file = temp_dir.join("module.ll");
    fs::write(&ll_file, ir).map_err(|e| format!("Failed to write IR file: {}", e))?;

    // Execute with lli
    let output = Command::new("lli")
        .arg(&ll_file)
        .output()
        .map_err(|e| format!("Failed to run lli: {}", e))?;

    // Print stdout and stderr
    if !output.stdout.is_empty() {
        print!("{}", String::from_utf8_lossy(&output.stdout));
    }
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }

    // Clean up temp directory; log any failures but don't stop execution
    if let Err(e) = fs::remove_dir_all(&temp_dir) {
        eprintln!(
            "warning: failed to clean up temp directory {}: {}",
            temp_dir.display(),
            e
        );
    }

    // Exit with the same code as lli, or 1 if the process was killed by a
    // signal (Unix) / exited abnormally (Windows).
    let exit_code = output.status.code().unwrap_or_else(|| {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            match output.status.signal() {
                Some(sig) => eprintln!("error: lli was killed by signal {}", sig),
                None => eprintln!("error: lli exited abnormally"),
            }
        }
        #[cfg(not(unix))]
        {
            eprintln!("error: lli exited abnormally");
        }
        1
    });
    std::process::exit(exit_code);
}
