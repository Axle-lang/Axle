//! `axle` CLI entry point. Parses clap subcommands and dispatches
//! to the per-command handlers in [`commands`]. The handlers own all
//! per-command formatting, error paths, and external-tool spawns;
//! this file wires arguments, computes the default output path and answers
//! the `help` value of a target option before any compilation starts.

mod cli_args;
mod commands;
mod target_help;

use std::path::{Path, PathBuf};
use std::process;

use clap::Parser;
use colored::*;

use axle_cli::pipeline::{CheckDepth, EmitKind, PipelineOptions};
use axle_common::target::{self, Target, OPTION_HELP_VALUE};

use axle_codegen::{NativeLeaves, OptLevel};

use cli_args::{Cli, Commands};
use commands::{
    bench_command, build_command, build_project_command, check_command, fmt_command, new_command,
    new_workspace_command, ports_command, profile_command, run_command, run_project_command,
    toolchain_command, BuildCache, BuildIntent, CrateKind, FmtFlags, FmtMode, RunOptions,
    DEFAULT_OPT_LEVEL,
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
        EmitKind::LlvmRaw => format!("{}.raw.ll", stem),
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
        EmitKind::Header => format!("{}.h", stem),
        EmitKind::Decisions => format!("{}.decisions", stem),
        EmitKind::Checks => format!("{}.checks", stem),
    }
}

/// Does this command compile Axle source, and therefore read the stdlib
/// contracts embedded in this binary?
///
/// `new` scaffolds a project and `fmt` stops at the parser: neither reads
/// stdlib metadata, so neither is worth blocking on its freshness.
fn reads_stdlib_contracts(command: &Commands) -> bool {
    match command {
        Commands::Build { .. }
        | Commands::Run { .. }
        | Commands::Check { .. }
        | Commands::Bench(_)
        | Commands::Profile { .. } => true,
        // `ports` resolves the crate graph — it reads the same units a
        // build does, so it reads the same stdlib contracts.
        Commands::Ports { .. } => true,
        Commands::New { .. } | Commands::Fmt { .. } => false,
        // The status report links a program; printing a path compiles nothing.
        Commands::Toolchain { command } => command.compiles(),
    }
}

/// The target a `--target` triple names, or `None` for the host.
///
/// Every command that takes the flag comes through here, so `build` and
/// `check` cannot disagree about which triples exist. The refusal lists
/// them from the axes rather than from a sentence, because a seventh
/// triple must not be addable and leavable out of the message.
fn target_or_exit(triple: Option<&str>) -> Option<Target> {
    let triple = triple?;
    if triple == OPTION_HELP_VALUE {
        target_help::print_and_exit(&target_help::triples_listing());
    }

    match Target::from_triple(triple) {
        Some(target) => Some(target),
        None => {
            eprintln!(
                "{}",
                format!(
                    "error: unknown target triple `{}` — supported: {}",
                    triple,
                    target::all_triples().join(", ")
                )
                .red()
            );
            process::exit(1);
        }
    }
}

fn main() {
    let cli = Cli::parse();

    // An axle linked before the last stdlib edit still answers from the
    // stdlib it embedded — silently, since nothing about the older copy is
    // malformed. Refuse to compile against it rather than report contracts
    // that do not hold.
    if cli.command.as_ref().is_some_and(reads_stdlib_contracts) {
        if let Err(e) = axle_cli::stdlib_guard::ensure_fresh_stdlib() {
            eprintln!("{}", format!("error: {}", e).red());
            process::exit(1);
        }
    }

    match cli.command {
        Some(Commands::New {
            name,
            lib,
            workspace,
        }) => {
            let result = if workspace {
                new_workspace_command(&name)
            } else {
                let kind = match lib {
                    true => CrateKind::Library,
                    false => CrateKind::Binary,
                };
                new_command(&name, kind)
            };
            if let Err(e) = result {
                eprintln!("{}", format!("error: {}", e).red());
                process::exit(1);
            }
        }
        Some(Commands::Build {
            input,
            output,
            link_lib,
            lib_path,
            optimize,
            release,
            opt_level,
            emit,
            timings,
            verbose,
            target,
            target_cpu,
            target_features,
            pie,
            alloc_stats,
            profile_hooks,
            codegen_units,
            incremental,
            features,
        }) => {
            let emit: EmitKind = emit.into();
            // An explicit `-O` always wins; `--optimize` only fills
            // in a level the user did not name. A build that names none
            // follows the project's `[profile]` table, resolved where the
            // manifest is in hand; a single file has no profile and
            // compiles at the mode's default.
            let explicit_level = opt_level.or(optimize.then_some(2));
            let intent = BuildIntent {
                cli_opt: explicit_level,
                release,
                extra_libs: link_lib.clone(),
                extra_paths: lib_path.clone(),
            };
            let opt = OptLevel::from_u8(intent.cli_level());
            // Tagged only when the tag cannot contradict what the build
            // resolves: the project path is governed by its `[profile]`
            // table unless the user named a level, so only that is shown;
            // a single file has no profile, so the level it compiles at is
            // the one to print.
            let project_tag = match explicit_level {
                Some(l) if l != DEFAULT_OPT_LEVEL => format!(" -O{}", l).bright_green(),
                _ => "".normal(),
            };
            let file_tag = if intent.cli_level() == DEFAULT_OPT_LEVEL {
                "".normal()
            } else {
                format!(" -O{}", intent.cli_level()).bright_green()
            };

            let target_spec = target_or_exit(target.as_deref());
            target_help::answer_and_exit(
                target_spec,
                target_cpu.as_deref(),
                target_features.as_deref(),
            );

            // A directory (or no input at all) means "build the project
            // described by its axle.toml"; a file means single-file build.
            let is_project = input.as_ref().map(|p| p.is_dir()).unwrap_or(true);
            if is_project {
                let dir = input.unwrap_or_else(|| PathBuf::from("."));
                println!(
                    "{}",
                    format!("Building project {}{}", dir.display(), project_tag).cyan()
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
                    alloc_stats,
                    native_leaves: NativeLeaves::Folded,
                    profile: profile_hooks,
                    features: features.clone(),
                    codegen_units,
                };
                let cache = BuildCache::of_flag(incremental);
                if let Err(e) = build_project_command(&dir, output, emit, opts, cache, &intent) {
                    if !e.is_empty() {
                        eprintln!("{}", format!("error: {}", e).red());
                    }
                    process::exit(1);
                }
            } else if let Some(input) = input {
                let output_name = output.unwrap_or_else(|| default_output_for(&input, emit));
                println!(
                    "{}",
                    format!("Building {} → {}{}", input.display(), output_name, file_tag).cyan()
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
                    alloc_stats,
                    native_leaves: NativeLeaves::Folded,
                    profile: profile_hooks,
                    features: features.clone(),
                    codegen_units,
                };
                let cache = BuildCache::of_flag(incremental);
                if let Err(e) = build_command(&input, &output_name, emit, opts, cache) {
                    if !e.is_empty() {
                        eprintln!("{}", format!("error: {}", e).red());
                    }
                    process::exit(1);
                }
            }
        }
        Some(Commands::Run {
            input,
            opt_level,
            release,
            link_lib,
            lib_path,
            pie,
            features,
            args,
        }) => {
            let options = RunOptions {
                intent: BuildIntent {
                    cli_opt: opt_level,
                    release,
                    extra_libs: link_lib,
                    extra_paths: lib_path,
                },
                pie,
                features,
            };
            let outcome = match input {
                Some(file) if !file.is_dir() => {
                    println!("{}", format!("Running {}", file.display()).cyan());
                    run_command(&file, options, &args)
                }
                dir => {
                    run_project_command(&dir.unwrap_or_else(|| PathBuf::from(".")), options, &args)
                }
            };
            if let Err(e) = outcome {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                process::exit(1);
            }
        }
        Some(Commands::Check {
            input,
            target,
            features,
            deep,
        }) => {
            let input = input.unwrap_or_else(|| PathBuf::from("."));
            println!("{}", format!("Checking {}", input.display()).cyan());

            // The target and features decide which port's source is analysed.
            // Nothing is generated either way, so a cross `check` needs no
            // toolchain for that target — only its sources, which is what makes
            // it the way to find out whether the other backend still compiles.
            let opts = PipelineOptions {
                target: target_or_exit(target.as_deref()),
                features,
                ..PipelineOptions::default()
            };
            let depth = if deep {
                CheckDepth::LoweredAndVerified
            } else {
                CheckDepth::SemaOnly
            };
            if let Err(e) = check_command(&input, opts, depth) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                process::exit(1);
            }
        }
        Some(Commands::Ports {
            input,
            target,
            features,
        }) => {
            let dir = input.unwrap_or_else(|| PathBuf::from("."));
            let opts = PipelineOptions {
                target: target_or_exit(target.as_deref()),
                features,
                ..PipelineOptions::default()
            };
            if let Err(e) = ports_command(&dir, opts) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                process::exit(1);
            }
        }
        Some(Commands::Fmt {
            files,
            check,
            diff,
            json,
        }) => {
            if let Err(e) = fmt_command(files, FmtMode::of_flags(FmtFlags { check, diff, json })) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                process::exit(1);
            }
        }
        Some(Commands::Toolchain { command }) => {
            let target_of =
                |triple: Option<&str>| target_or_exit(triple).unwrap_or_else(Target::host);
            if let Err(e) = toolchain_command(command, target_of) {
                eprintln!("{}", format!("error: {}", e).red());
                process::exit(1);
            }
        }
        Some(Commands::Bench(request)) => {
            if let Err(e) = bench_command(request) {
                eprintln!("{}", format!("error: {}", e).red());
                process::exit(1);
            }
        }
        Some(Commands::Profile {
            input,
            opt_level,
            frequency,
            output,
            timeout,
            top,
            features,
            sample,
            args,
        }) => {
            // The same three cases `build` and `run` read: a file, a
            // directory, or nothing — and nothing means the project here.
            // Decided once, at the dispatch, so a profile and a build never
            // disagree about what "." names.
            let input = input.unwrap_or_else(|| PathBuf::from("."));
            let spec = commands::ProfileRequest {
                input,
                opt_level,
                frequency,
                output,
                timeout,
                top,
                features,
                args,
                sample,
            };
            if let Err(e) = profile_command(spec) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                process::exit(1);
            }
        }
        None => {
            println!("{}", "Usage: axle <COMMAND>".yellow());
            println!("Run 'axle --help' for more information.");
        }
    }
}
