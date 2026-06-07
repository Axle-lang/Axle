//! `axle` CLI entry point. Parses clap subcommands and dispatches
//! to the per-command handlers in [`commands`]. The handlers own all
//! per-command formatting, error paths, and external-tool spawns;
//! this file only wires arguments and computes the default output
//! path.

mod commands;

use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::OptLevel;
use clap::{Parser, Subcommand, ValueEnum};
use colored::*;
use std::path::{Path, PathBuf};

use commands::{
    bench_command, build_command, build_project_command, check_command, new_command,
    profile_command, run_command, CliBenchFormat,
};

#[derive(Parser)]
#[command(name = "axle")]
#[command(about = "The Axle programming language compiler", long_about = None)]
#[command(version = env!("AXLE_VERSION_STRING"))]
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
    /// Create a new project (manifest + src/main.axle)
    New {
        /// Project name (a directory of this name is created)
        name: String,
    },

    /// Compile an Axle source file, or a project (a directory, or the
    /// current directory, containing `axle.toml`)
    Build {
        /// Input `.axle` file or project directory. Omitted = the
        /// current directory as a project.
        input: Option<PathBuf>,

        /// Output artefact path
        #[arg(short, long)]
        output: Option<String>,

        /// Link an external library, e.g. `--link-lib SDL2` (repeatable).
        #[arg(long = "link-lib", value_name = "NAME")]
        link_lib: Vec<String>,

        /// Add a library search directory (repeatable).
        #[arg(long = "lib-path", value_name = "DIR")]
        lib_path: Vec<String>,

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

    /// Compile and run an Axle source file or project
    Run {
        /// Input `.axle` file or project directory. Omitted = the
        /// current directory as a project.
        input: Option<PathBuf>,

        /// IR optimization level (0 = off, 3 = aggressive).
        #[arg(short = 'O', value_name = "LEVEL", default_value_t = 0)]
        opt_level: u8,

        /// Link an external library, e.g. `--link-lib SDL2` (repeatable).
        #[arg(long = "link-lib", value_name = "NAME")]
        link_lib: Vec<String>,

        /// Add a library search directory (repeatable).
        #[arg(long = "lib-path", value_name = "DIR")]
        lib_path: Vec<String>,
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
        Some(Commands::New { name }) => {
            if let Err(e) = new_command(&name) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        Some(Commands::Build {
            input,
            output,
            link_lib,
            lib_path,
            optimize,
            opt_level,
            emit,
            timings,
            verbose,
            target,
        }) => {
            let emit: EmitKind = emit.into();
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

            // A directory (or no input at all) means "build the project
            // described by its axle.toml"; a file means single-file build.
            let is_project = input.as_ref().map(|p| p.is_dir()).unwrap_or(true);
            if is_project {
                let dir = input.unwrap_or_else(|| PathBuf::from("."));
                println!(
                    "{}",
                    format!("Building project {}{}", dir.display(), level_tag).cyan()
                );
                let opts = PipelineOptions {
                    opt_level: opt,
                    verbose,
                    timings,
                    target: target_spec,
                    link_libs: Vec::new(),
                    lib_paths: Vec::new(),
                };
                if let Err(e) = build_project_command(&dir, output, emit, opts, link_lib, lib_path)
                {
                    if !e.is_empty() {
                        eprintln!("{}", format!("error: {}", e).red());
                    }
                    std::process::exit(1);
                }
            } else if let Some(input) = input {
                let output_name = output.unwrap_or_else(|| default_output_for(&input, emit));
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
                let opts = PipelineOptions {
                    opt_level: opt,
                    verbose,
                    timings,
                    target: target_spec,
                    link_libs: link_lib,
                    lib_paths: lib_path,
                };
                if let Err(e) = build_command(&input, &output_name, emit, opts) {
                    if !e.is_empty() {
                        eprintln!("{}", format!("error: {}", e).red());
                    }
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Run {
            input,
            opt_level,
            link_lib,
            lib_path,
        }) => {
            let opt = OptLevel::from_u8(opt_level);
            let is_project = input.as_ref().map(|p| p.is_dir()).unwrap_or(true);
            if is_project {
                // Build an AOT binary (so native libs link), then run it.
                let dir = input.unwrap_or_else(|| PathBuf::from("."));
                let opts = PipelineOptions {
                    opt_level: opt,
                    verbose: 0,
                    timings: false,
                    target: None,
                    link_libs: Vec::new(),
                    lib_paths: Vec::new(),
                };
                match build_project_command(&dir, None, EmitKind::Binary, opts, link_lib, lib_path)
                {
                    Ok(bin) => {
                        println!("{}", format!("Running {}", bin).cyan());
                        match std::process::Command::new(&bin).status() {
                            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
                            Err(e) => {
                                eprintln!(
                                    "{}",
                                    format!("error: failed to run {}: {}", bin, e).red()
                                );
                                std::process::exit(1);
                            }
                        }
                    }
                    Err(e) => {
                        if !e.is_empty() {
                            eprintln!("{}", format!("error: {}", e).red());
                        }
                        std::process::exit(1);
                    }
                }
            } else if let Some(input) = input {
                println!("{}", format!("Running {}", input.display()).cyan());
                let opts = PipelineOptions {
                    opt_level: opt,
                    verbose: 0,
                    timings: false,
                    target: None,
                    link_libs: link_lib,
                    lib_paths: lib_path,
                };
                if let Err(e) = run_command(&input, opts) {
                    eprintln!("{}", format!("error: {}", e).red());
                    std::process::exit(1);
                }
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
