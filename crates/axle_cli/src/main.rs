use clap::{Parser, Subcommand};
use colored::*;
use std::path::PathBuf;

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
        /// Input source file (.nx)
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
        /// Input source file (.nx)
        input: PathBuf,
    },

    /// Check syntax and semantics without generating code
    Check {
        /// Input source file (.nx)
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
            // TODO: Call compilation pipeline
        }
        Some(Commands::Run { input }) => {
            println!("{}", format!("Running {}", input.display()).cyan());
            // TODO: Build + execute
        }
        Some(Commands::Check { input }) => {
            println!("{}", format!("Checking {}", input.display()).cyan());
            // TODO: Run semantic analysis without codegen
        }
        None => {
            println!("{}", "Usage: axle <COMMAND>".yellow());
            println!("Run 'axle --help' for more information.");
        }
    }
}
