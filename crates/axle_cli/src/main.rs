use axle_cli::pipeline;
use axle_cli::pipeline::PipelineOptions;
use clap::{Parser, Subcommand};
use colored::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Parser)]
#[command(name = "axle")]
#[command(about = "The Axle programming language compiler", long_about = None)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Compile an Axle source file
    Build {
        /// Input source file (.axle)
        input: PathBuf,

        /// Output binary name
        #[arg(short, long)]
        output: Option<String>,

        /// Enable optimizations
        #[arg(long)]
        optimize: bool,

        /// Run the flow-sensitive ownership tracker (skeleton, off by
        /// default — known false positives on loops until the CFG
        /// fixpoint lands).
        #[arg(long)]
        check_flow_ownership: bool,
    },

    /// Compile and run an Axle source file
    Run {
        /// Input source file (.axle)
        input: PathBuf,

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

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Build {
            input,
            output,
            optimize,
            check_flow_ownership,
        }) => {
            let output_name = output.unwrap_or_else(|| {
                // Default: use input basename without extension (hello.axle → hello.exe)
                let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("a");
                if cfg!(windows) {
                    format!("{}.exe", stem)
                } else {
                    stem.to_string()
                }
            });
            let status = if optimize {
                " (optimized)".bright_green()
            } else {
                "".normal()
            };
            println!(
                "{}",
                format!("Building {} → {}{}", input.display(), output_name, status).cyan()
            );

            let opts = PipelineOptions {
                check_flow_ownership,
            };
            if let Err(e) = build_command(&input, &output_name, opts) {
                // Empty string = pipeline already printed its own
                // diagnostic to stderr; suppress the redundant
                // "error: " wrapper instead of trailing a blank line.
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                std::process::exit(1);
            }
        }
        Some(Commands::Run {
            input,
            check_flow_ownership,
        }) => {
            println!("{}", format!("Running {}", input.display()).cyan());

            let opts = PipelineOptions {
                check_flow_ownership,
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

/// Build an Axle source file to a binary.
fn build_command(input: &PathBuf, output: &str, opts: PipelineOptions) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    // Compile directly to binary (no IR string round-trip)
    pipeline::compile_to_binary_with_opts(&source, &path, output, opts)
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
    let ir =
        pipeline::run_pipeline_with_opts(&source, &path, opts).map_err(|_| String::new())?;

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
