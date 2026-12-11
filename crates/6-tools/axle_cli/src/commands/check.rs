//! `axle check` — run lex / parse / sema, and with `--deep` lower the program
//! to verified LLVM IR; nothing is linked or written either way.
//!
//! A directory (or no argument at all) means "check the project its
//! `axle.toml` describes", mirroring `axle build`. That is not symmetry
//! for its own sake: the questions a port table raises — a directory
//! that exists nowhere, a promised target no port serves, a seam one
//! port implements and another does not — are answered without emitting
//! anything, and this is the command whose whole job is to answer them.
//! A check that skipped them would report success on a project the next
//! build refuses.

use std::path::Path;

use colored::Colorize;

use axle_cli::pipeline::{self, CheckDepth, PipelineOptions};
use axle_cli::{port_audit, project};
use axle_project::manifest::Manifest;
use axle_project::ports::ActivePorts;
use axle_project::version_req;

use super::BuildIntent;

pub(crate) fn check_command(
    input: &Path,
    opts: PipelineOptions,
    depth: CheckDepth,
) -> Result<(), String> {
    if input.is_dir() {
        check_project(input, opts, depth)?;
    } else {
        check_file(input, opts, depth)?;
    }
    println!("{}", "✓ Check successful".green());
    Ok(())
}

/// One file and its sibling-module closure, resolved in the context of
/// whatever project owns it — see
/// [`unit_file`](axle_cli::project::unit_file). A file with no
/// manifest above it keeps the single-file behaviour it always had.
fn check_file(input: &Path, opts: PipelineOptions, depth: CheckDepth) -> Result<(), String> {
    let files = project::unit_file(input, &opts.target_facts(), &opts.features)
        .map_err(|_| String::new())?;
    check_unit(&files, opts, depth)
}

/// The one door from a resolved unit to the pipeline, so a file and a
/// single-crate project cannot take different depths.
///
/// Pipeline prints errors directly to stderr; we just propagate the failure
/// marker (empty error to suppress double-reporting).
fn check_unit(
    files: &[axle_project::unit::UnitFile],
    opts: PipelineOptions,
    depth: CheckDepth,
) -> Result<(), String> {
    match depth {
        CheckDepth::SemaOnly => pipeline::run_check_pipeline_unit(files, opts),
        CheckDepth::LoweredAndVerified => pipeline::run_deep_check_pipeline_unit(files, opts),
    }
    .map_err(|_| String::new())
}

/// A project: its crate graph, its ports, and sema over the whole thing.
///
/// The target is the build's — `--target` when given, the host
/// otherwise — because "does this project check" is a question about a
/// build, and a check run against a different port from the one the
/// build compiles would be answering about code nobody ships.
fn check_project(
    project_dir: &Path,
    mut opts: PipelineOptions,
    depth: CheckDepth,
) -> Result<(), String> {
    let manifest = Manifest::load(project_dir)?;
    // A check is a compile stopped at sema, so the version pin a build
    // refuses before parsing refuses here too — answering "does this
    // project check" with the wrong compiler would be an answer about a
    // build nobody can make.
    version_req::enforce(
        env!("AXLE_VERSION_STRING"),
        manifest.package.axle.as_deref(),
    )?;
    // The profile a plain `axle build` compiles under (`[profile.dev]`), since sema
    // reads its optimisation level and the machine's vector widths from the same
    // options the build does.
    BuildIntent::default().apply_profile(&manifest, &mut opts);
    let ws = project::load_workspace_with_features(project_dir, &opts.features)
        .map_err(|_| String::new())?;
    let facts = opts.target_facts();

    port_audit::declared_directories(&ws)?;
    port_audit::promised_coverage(&ws)?;

    let root = ws
        .crates
        .iter()
        .find(|c| c.id == ws.root)
        .ok_or_else(|| "the workspace has no root crate".to_string())?;

    // The same two shapes `axle build` takes, the same way round: one crate
    // through the local merge and the single-source front end, several through
    // the crate-aware one. Taking the other path would run a front end the
    // build does not.
    if ws.crates.len() == 1 {
        let root_facts = facts.with_features(root.features.clone());
        let ports = ActivePorts::select(root.ports.clone(), &root_facts)
            .map_err(|e| project::describe_ports(&root.manifest_dir, &e))?;
        let entry = manifest.entry_path(project_dir);
        let (files, seams) = project::unit_with_seams(&entry, &ports).map_err(|_| String::new())?;
        port_audit::completeness(root, &root.ports, &seams)?;
        return check_unit(&files, opts, depth);
    }

    let sources = project::resolve_workspace(&ws, &facts).map_err(|_| String::new())?;
    for crate_source in &sources {
        let Some(node) = ws.crates.iter().find(|c| c.id == crate_source.id) else {
            continue;
        };
        port_audit::completeness(node, &crate_source.ports, &crate_source.seams)?;
    }

    match depth {
        CheckDepth::SemaOnly => pipeline::check_workspace(&sources, ws.root, &opts),
        CheckDepth::LoweredAndVerified => pipeline::deep_check_workspace(&sources, ws.root, &opts),
    }
    .map_err(|_| String::new())
}
