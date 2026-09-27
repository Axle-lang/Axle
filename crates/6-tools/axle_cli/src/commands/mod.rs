//! CLI subcommand handlers. `main.rs` dispatches each `Commands::*`
//! variant to one of these. Every command owns its own file so the
//! per-command print formatting / error paths don't churn a single
//! `main.rs`.

mod bench;
mod build;
mod check;
mod fmt;
mod new;
mod ports;
mod profile;
mod run;

pub(crate) use bench::{bench_command, BenchRequest};
pub(crate) use build::{build_command, build_project_command, BuildCache};
pub(crate) use check::check_command;
pub(crate) use fmt::fmt_command;
pub(crate) use new::{new_command, new_workspace_command};
pub(crate) use ports::ports_command;
pub(crate) use profile::{profile_command, ProfileRequest};
pub(crate) use run::{run_command, run_project_command, RunOptions};
