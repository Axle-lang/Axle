//! CLI subcommand handlers. `main.rs` dispatches each `Commands::*`
//! variant to one of these. Every command owns its own file so the
//! per-command print formatting / error paths don't churn a single
//! `main.rs`.

mod bench;
mod build;
mod check;
mod fmt;
mod new;
mod output_path;
mod ports;
mod private_dir;
mod profile;
mod profile_units;
mod run;
mod toolchain;

pub(crate) use bench::{bench_command, BenchRequest};
pub(crate) use build::{build_command, build_project_command, BuildCache, BuildIntent};
pub(crate) use check::check_command;
pub(crate) use fmt::{fmt_command, FmtFlags, FmtMode};
pub(crate) use new::{new_command, new_workspace_command, CrateKind};
pub(crate) use ports::ports_command;
pub(crate) use private_dir::create_private_dir;
pub(crate) use profile::{profile_command, ProfileRequest};
pub(crate) use run::{run_command, run_project_command, RunOptions};
pub(crate) use toolchain::{toolchain_command, ToolchainCommand};

/// Optimisation level a plain build compiles at when neither the command
/// line nor `[profile.dev]` named one: `1`, every HIR transform with only
/// LLVM's canonicalisation pipeline behind them — the level Axle builds at
/// by default.
pub(crate) const DEFAULT_OPT_LEVEL: u8 = 1;

/// Optimisation level a `--release` build compiles at when neither the
/// command line nor `[profile.release]` named one: LLVM's own optimiser,
/// the mode a project ships at. A project that tunes release writes the
/// level once in `[profile.release]` instead of remembering `-O 3` on
/// every invocation.
pub(crate) const DEFAULT_RELEASE_OPT_LEVEL: u8 = 3;
