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

        /// Run the flow-sensitive ownership tracker (skeleton, off by
        /// default — known false positives on loops until the CFG
        /// fixpoint lands).
        #[arg(long)]
        check_flow_ownership: bool,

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

        /// See `build --check-flow-ownership`.
        #[arg(long)]
        check_flow_ownership: bool,
    },

    /// Check syntax and semantics without generating code
    Check {
        /// Input source file (.axle)
        input: PathBuf,

        /// See `build --check-flow-ownership`.
        #[arg(long)]
        check_flow_ownership: bool,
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
        Some(Commands::Build {
            input,
            output,
            optimize,
            opt_level,
            emit,
            check_flow_ownership,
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
                check_flow_ownership,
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
        Some(Commands::Run {
            input,
            opt_level,
            check_flow_ownership,
        }) => {
            println!("{}", format!("Running {}", input.display()).cyan());

            let opts = PipelineOptions {
                check_flow_ownership,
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
        Some(Commands::Check {
            input,
            check_flow_ownership,
        }) => {
            println!("{}", format!("Checking {}", input.display()).cyan());

            let opts = PipelineOptions {
                check_flow_ownership,
                ..PipelineOptions::default()
            };
            if let Err(e) = check_command(&input, opts) {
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
