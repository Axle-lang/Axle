//! `axle toolchain status` — where a link's system libraries come from on this
//! machine, and a link to prove it.
//!
//! The two sysroots are reported as the build would read them, then the source
//! that serves a link, then a program is **linked**: a source that looks
//! complete is a prediction, and the only exact answer to "can this machine
//! link" is a link.

use std::path::{Path, PathBuf};
use std::{env, fs};

use colored::*;

use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::binary::system_libs::{
    HostPaths, Sysroot, SystemLibSource, SystemLibs, ENV_AXLE_SYSROOT,
};
use axle_codegen::TargetSpec;

use crate::commands::{build_command, create_private_dir, BuildCache};

/// The program the probe links: the smallest one that needs the whole line.
const PROBE_SOURCE: &str = "fn main() : i32 { return 0; }
";
const PROBE_SOURCE_FILE: &str = "probe.axle";
/// What the probe's private directory is named for.
const PROBE_DIR_PURPOSE: &str = "axle_toolchain_probe";
const PROBE_IMAGE_STEM: &str = "probe";

/// Report the sources of `target`'s system libraries, then link the probe.
pub(super) fn status(target: &TargetSpec, host: &HostPaths) -> Result<(), String> {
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
    let scratch = create_private_dir(&env::temp_dir(), PROBE_DIR_PURPOSE)
        .map_err(|e| format!("cannot create the probe directory: {e}"))?;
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
