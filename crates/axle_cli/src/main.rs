//! `axle` CLI entry point. Parses clap subcommands and dispatches
//! to the per-command handlers in [`commands`]. The handlers own all
//! per-command formatting, error paths, and external-tool spawns;
//! this file only wires arguments and computes the default output
//! path.

mod cli_args;
mod commands;

use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::OptLevel;
use clap::Parser;
use cli_args::{Cli, Commands};
use colored::*;
use std::path::{Path, PathBuf};

use commands::{
    bench_command, build_command, build_project_command, check_command, fmt_command, new_command,
    new_workspace_command, profile_command, run_command,
};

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
        Some(Commands::New {
            name,
            lib,
            workspace,
        }) => {
            let result = if workspace {
                new_workspace_command(&name)
            } else {
                new_command(&name, lib)
            };
            if let Err(e) = result {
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
            target_cpu,
            target_features,
            pie,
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
                    target_cpu,
                    target_features,
                    pie,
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
                    target_cpu,
                    target_features,
                    pie,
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
            pie,
            args,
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
                    target_cpu: None,
                    target_features: None,
                    pie,
                };
                match build_project_command(&dir, None, EmitKind::Binary, opts, link_lib, lib_path)
                {
                    Ok(bin) => {
                        println!("{}", format!("Running {}", bin).cyan());
                        // argv forwarded verbatim; env + stdio inherited.
                        match std::process::Command::new(&bin).args(&args).status() {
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
                    target_cpu: None,
                    target_features: None,
                    pie,
                };
                if let Err(e) = run_command(&input, opts, &args) {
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
        Some(Commands::Fmt { files, check }) => {
            if let Err(e) = fmt_command(files, check) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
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
