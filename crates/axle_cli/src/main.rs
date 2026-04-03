use axle_cli::{errors, emit, pipeline};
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
        #[arg(short, long, default_value = "a.out")]
        output: String,

        /// Enable optimizations
        #[arg(long)]
        optimize: bool,
    },

    /// Compile and run an Axle source file
    Run {
        /// Input source file (.axle)
        input: PathBuf,
    },

    /// Check syntax and semantics without generating code
    Check {
        /// Input source file (.axle)
        input: PathBuf,
    },
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Build {
            input,
            output,
            optimize,
        }) => {
            let status = if optimize {
                format!(" (optimized)").bright_green()
            } else {
                "".normal()
            };
            println!(
                "{}",
                format!("Building {} → {}{}", input.display(), output, status).cyan()
            );

            if let Err(e) = build_command(&input, &output) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        Some(Commands::Run { input }) => {
            println!("{}", format!("Running {}", input.display()).cyan());

            if let Err(e) = run_command(&input) {
                eprintln!("{}", format!("error: {}", e).red());
                std::process::exit(1);
            }
        }
        Some(Commands::Check { input }) => {
            println!("{}", format!("Checking {}", input.display()).cyan());

            if let Err(e) = check_command(&input) {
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
fn build_command(input: &PathBuf, output: &str) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input.to_string_lossy().to_string();

    // Run compilation pipeline (lexer → parser → sema → safety → codegen)
    let ir = pipeline::run_pipeline(&source, &path).map_err(|_| "Compilation failed")?;

    // Emit to binary
    let output_path = PathBuf::from(output);
    emit::ir_to_binary(&ir, &output_path)?;

    println!("{}", "✓ Build successful".green());
    Ok(())
}

/// Check syntax and semantics without generating code.
fn check_command(input: &PathBuf) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input.to_string_lossy().to_string();

    // Run check pipeline (lexer → parser → sema → safety, no codegen)
    pipeline::run_check_pipeline(&source, &path).map_err(|_| "Check failed")?;

    println!("{}", "✓ Check successful".green());
    Ok(())
}

/// Build and run an Axle source file.
fn run_command(input: &PathBuf) -> Result<(), String> {
    // Read source file
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input.to_string_lossy().to_string();

    // Run compilation pipeline to get LLVM IR
    let ir = pipeline::run_pipeline(&source, &path)
        .map_err(|_| "Compilation failed".to_string())?;

    // Execute IR directly using lli (LLVM JIT)
    execute_ir_with_lli(&ir)
}

/// Execute LLVM IR directly using the LLVM JIT (lli).
fn execute_ir_with_lli(ir: &str) -> Result<(), String> {
    // Write IR to a temporary file
    let temp_dir = std::env::temp_dir().join("axle_run");
    fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temp directory: {}", e))?;

    let ll_file = temp_dir.join("module.ll");
    fs::write(&ll_file, ir)
        .map_err(|e| format!("Failed to write IR file: {}", e))?;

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

    // Clean up
    let _ = fs::remove_dir_all(&temp_dir);

    // Exit with the same code as lli
    std::process::exit(output.status.code().unwrap_or(1));
}
