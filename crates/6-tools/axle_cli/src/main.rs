//! `axle` CLI entry point. Parses clap subcommands and dispatches
//! to the per-command handlers in [`commands`]. The handlers own all
//! per-command formatting, error paths, and external-tool spawns;
//! this file only wires arguments and computes the default output
//! path.

mod cli_args;
mod commands;

use std::path::{Path, PathBuf};

use clap::Parser;
use cli_args::{Cli, Commands};
use colored::*;

use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::OptLevel;

/// The level a build with no `-O` compiles at: every HIR transform, no LLVM IR
/// pipeline — where a default build has always sat. Named rather than spelled
/// `1` at three sites, because it is also what decides whether the level tag is
/// printed, and the two must agree.
const DEFAULT_OPT_LEVEL: u8 = 1;

use commands::{
    bench_command, build_command, build_project_command, check_command, fmt_command, new_command,
    new_workspace_command, ports_command, profile_command, run_command,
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
        | Commands::Bench { .. }
        | Commands::Profile { .. } => true,
        // `ports` resolves the crate graph — it reads the same units a
        // build does, so it reads the same stdlib contracts.
        Commands::Ports { .. } => true,
        Commands::New { .. } | Commands::Fmt { .. } => false,
    }
}

/// The `--target` triple as a spec, or `None` for the host.
///
/// Every command that takes the flag comes through here, so `build` and
/// `check` cannot disagree about which triples exist. The refusal lists
/// them from the axes rather than from a sentence, because a seventh
/// triple must not be addable and leavable out of the message.
fn target_spec_or_exit(triple: Option<&str>) -> Option<axle_codegen::TargetSpec> {
    let triple = triple?;
    match axle_codegen::TargetSpec::from_triple_str(triple) {
        Some(spec) => Some(spec),
        None => {
            eprintln!(
                "{}",
                format!(
                    "error: unknown target triple `{}` — supported: {}",
                    triple,
                    axle_common::target::all_triples().join(", ")
                )
                .red()
            );
            std::process::exit(1);
        }
    }
}

fn main() {
    let cli = Cli::parse();

    // An axle linked before the last stdlib edit still answers from the
    // stdlib it embedded — silently, since nothing about the older copy is
    // malformed. Refuse to compile against it rather than report contracts
    // that no longer hold.
    if cli.command.as_ref().is_some_and(reads_stdlib_contracts) {
        if let Err(e) = axle_cli::stdlib_guard::ensure_fresh_stdlib() {
            eprintln!("{}", format!("error: {}", e).red());
            std::process::exit(1);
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
            alloc_stats,
            profile_hooks,
            codegen_units,
            incremental,
            features,
        }) => {
            let emit: EmitKind = emit.into();
            // An explicit `-O` always wins; the legacy `--optimize` only fills
            // in a level the user did not name.
            let effective_level = opt_level.unwrap_or(if optimize { 2 } else { DEFAULT_OPT_LEVEL });
            let opt = OptLevel::from_u8(effective_level);
            // Tagged only when the level is not the default, so an ordinary
            // build reads as it always has and a departure from the default —
            // in either direction, including the `-O0` floor — is called out.
            let level_tag = if effective_level == DEFAULT_OPT_LEVEL {
                "".normal()
            } else {
                format!(" -O{}", effective_level).bright_green()
            };

            let target_spec = target_spec_or_exit(target.as_deref());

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
                    alloc_stats,
                    profile: profile_hooks,
                    features: features.clone(),
                    codegen_units,
                };
                if let Err(e) =
                    build_project_command(&dir, output, emit, opts, link_lib, lib_path, incremental)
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
                    alloc_stats,
                    profile: profile_hooks,
                    features: features.clone(),
                    codegen_units,
                };
                if let Err(e) = build_command(&input, &output_name, emit, opts, incremental) {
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
            features,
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
                    // `run` has no `--alloc-stats`: the tally goes to the
                    // program's stderr, which `run` interleaves with its own
                    // output. Build it, then run the binary.
                    alloc_stats: false,
                    // `run` and `check` never carry the profiler's hooks:
                    // `axle profile` is the one command that asks for them,
                    // and it asks through `build`.
                    profile: false,
                    features: features.clone(),
                    // `run` has no `--codegen-units` either: it builds to run,
                    // so the default — sized from the program — is the answer.
                    codegen_units: None,
                };
                // `run` always builds fresh — the incremental cache is a
                // `build`-only opt-in, so a stale-looking binary is never
                // executed off a cache hit here.
                match build_project_command(
                    &dir,
                    None,
                    EmitKind::Binary,
                    opts,
                    link_lib,
                    lib_path,
                    false,
                ) {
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
                    // `run` has no `--alloc-stats`: the tally goes to the
                    // program's stderr, which `run` interleaves with its own
                    // output. Build it, then run the binary.
                    alloc_stats: false,
                    // `run` and `check` never carry the profiler's hooks:
                    // `axle profile` is the one command that asks for them,
                    // and it asks through `build`.
                    profile: false,
                    features: features.clone(),
                    // `run` has no `--codegen-units` either: it builds to run,
                    // so the default — sized from the program — is the answer.
                    codegen_units: None,
                };
                if let Err(e) = run_command(&input, opts, &args) {
                    eprintln!("{}", format!("error: {}", e).red());
                    std::process::exit(1);
                }
            }
        }
        Some(Commands::Check {
            input,
            target,
            features,
        }) => {
            let input = input.unwrap_or_else(|| PathBuf::from("."));
            println!("{}", format!("Checking {}", input.display()).cyan());

            // The target and the features decide which port's source is
            // analysed. Nothing is generated either way, so a cross
            // `check` needs no toolchain for that target — only its
            // sources, which is what makes it the way to find out
            // whether the other backend still compiles.
            let opts = PipelineOptions {
                target: target_spec_or_exit(target.as_deref()),
                features,
                ..PipelineOptions::default()
            };
            if let Err(e) = check_command(&input, opts) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
                std::process::exit(1);
            }
        }
        Some(Commands::Ports {
            input,
            target,
            features,
        }) => {
            let dir = input.unwrap_or_else(|| PathBuf::from("."));
            let opts = PipelineOptions {
                target: target_spec_or_exit(target.as_deref()),
                features,
                ..PipelineOptions::default()
            };
            if let Err(e) = ports_command(&dir, opts) {
                if !e.is_empty() {
                    eprintln!("{}", format!("error: {}", e).red());
                }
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
                std::process::exit(1);
            }
        }
        None => {
            println!("{}", "Usage: axle <COMMAND>".yellow());
            println!("Run 'axle --help' for more information.");
        }
    }
}
