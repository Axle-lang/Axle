//! `axle toolchain` — what a link on this machine needs, and whether it is
//! there.
//!
//! A Windows image links import libraries that ship with neither Axle nor
//! Windows. On a machine with Visual Studio the linker finds them by itself;
//! on any other, the first build fails, and the question a user has is not
//! "what did the linker say" but "what is this machine missing". This command
//! answers it.
//!
//! It prints the three sources a link is served from, in the order the build
//! asks them, and then **links a program**: the report of a source that looks
//! complete is a prediction, and the only exact answer to "can this machine
//! link" is a link.

use std::path::{Path, PathBuf};
use std::{env, fs, process};

use colored::*;

use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::binary::system_libs::{
    HostPaths, Sysroot, SystemLibSource, SystemLibs, ENV_AXLE_SYSROOT,
};
use axle_codegen::TargetSpec;

use super::{build_command, BuildCache};

/// The program the probe links: the smallest one that needs the whole line.
const PROBE_SOURCE: &str = "fn main() : i32 { return 0; }\n";
const PROBE_SOURCE_FILE: &str = "probe.axle";
const PROBE_IMAGE_STEM: &str = "probe";

/// What `axle toolchain` is asked.
#[derive(clap::Subcommand)]
pub(crate) enum ToolchainCommand {
    /// Report where the system libraries of a link come from on this machine,
    /// then link a program to prove it
    Status {
        /// Report for this target rather than the host.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,
    },
    /// Print the directory of the sysroot Axle manages for this user
    Path,
}

/// Run one `axle toolchain` request.
pub(crate) fn toolchain_command(
    command: ToolchainCommand,
    target_of: impl Fn(Option<&str>) -> TargetSpec,
) -> Result<(), String> {
    let host = HostPaths::from_environment();
    match command {
        ToolchainCommand::Status { target } => status(&target_of(target.as_deref()), &host),
        ToolchainCommand::Path => managed_path(&host),
    }
}

/// Print the managed sysroot's directory, the one line a script reads.
fn managed_path(host: &HostPaths) -> Result<(), String> {
    let root = host
        .managed_sysroot
        .as_ref()
        .ok_or("this host has no per-user directory for a sysroot")?;
    println!("{}", root.display());
    Ok(())
}

fn status(target: &TargetSpec, host: &HostPaths) -> Result<(), String> {
    println!("{} {}", "Target".bold(), target.triple());
    if !target.is_windows() {
        println!(
            "  System libraries come from the C compiler driver and the system's own \
             library paths; Axle adds none."
        );
        return probe_link(target);
    }

    report_sysroot(
        &format!("{ENV_AXLE_SYSROOT} sysroot"),
        host.sysroot_override.as_deref(),
        target,
    );
    report_sysroot("Axle sysroot", host.managed_sysroot.as_deref(), target);

    let served_by = match SystemLibs::locate(target, host) {
        Ok(libs) => libs.source,
        Err(refusal) => return Err(refusal.to_string()),
    };
    println!(
        "{} {}",
        "Served by".bold(),
        match served_by {
            SystemLibSource::Override => ENV_AXLE_SYSROOT,
            SystemLibSource::Managed => "the Axle sysroot",
            SystemLibSource::Linker =>
                "the linker's own search (%LIB%, then an installed Visual Studio)",
        }
    );
    probe_link(target)
}

/// One line for a sysroot: unset, absent, complete, or what it lacks.
fn report_sysroot(label: &str, root: Option<&Path>, target: &TargetSpec) {
    let Some(root) = root else {
        println!("  {label}: not set");
        return;
    };
    if !root.exists() {
        println!("  {label}: nothing at {}", root.display());
        return;
    }
    let missing = Sysroot::at(root, target.arch).missing();
    match missing.is_empty() {
        true => println!("  {label}: {} ({})", root.display(), "complete".green()),
        false => println!(
            "  {label}: {} ({} {})",
            root.display(),
            "missing".yellow(),
            missing.join(", ")
        ),
    }
}

/// Compile and link the probe for `target`, and say which way it went. The
/// build prints its own diagnostics, so a failure here is already explained.
fn probe_link(target: &TargetSpec) -> Result<(), String> {
    let scratch = env::temp_dir().join(format!("axle_toolchain_probe_{}", process::id()));
    fs::create_dir_all(&scratch)
        .map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
    let outcome = link_probe_in(&scratch, target);
    // Best-effort: a scratch directory left behind is not the user's problem.
    let _ = fs::remove_dir_all(&scratch);
    match outcome {
        Ok(()) => {
            println!("{} {}", "Link probe".bold(), "ok".green());
            Ok(())
        }
        Err(_) => Err("the link probe failed: this machine cannot link a program yet".into()),
    }
}

fn link_probe_in(scratch: &Path, target: &TargetSpec) -> Result<(), String> {
    let source: PathBuf = scratch.join(PROBE_SOURCE_FILE);
    fs::write(&source, PROBE_SOURCE).map_err(|e| format!("cannot write the probe: {e}"))?;
    let image = scratch.join(PROBE_IMAGE_STEM);
    let opts = PipelineOptions {
        target: Some(target.clone()),
        ..PipelineOptions::default()
    };
    build_command(
        &source,
        &image.display().to_string(),
        EmitKind::Binary,
        opts,
        BuildCache::Rebuild,
    )
}
