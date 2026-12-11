//! What a build asks of a crate's ports, beyond compiling one of them.
//!
//! Selecting the active port is resolution's job and happens on the way
//! to a translation unit. These three checks are the other half — the
//! questions whose answer is the same whether or not this machine can
//! build the other target, and which therefore belong to every command
//! that reads a project, not only to the one that emits an object.
//!
//! * **R7**, [`declared_directories`] — a `dirs` entry matching no
//!   directory on disk.
//! * **R2 / R3 per promise**, [`promised_coverage`] — every target in
//!   `[package] targets` has exactly one port.
//! * **R8** and **R9**, [`completeness`] — a seam one port implements and
//!   another does not, and a seam two ports implement with different
//!   surfaces. The second is the one a file listing cannot see: both
//!   files are there, and one of them is missing a method its callers
//!   use.
//!
//! They run over **every** crate of the build, because the crate that
//! declares the ports is usually a dependency: a game's manifest names
//! none, and the platform library it uses names them all.
//!
//! Entry/exit: pure over a resolved [`Workspace`] plus (`R7`, `R8`)
//! `is_file` / `read_dir` probes; each failure is rendered by
//! [`project::describe_ports`](crate::project::describe_ports) so a
//! caller only has to print it.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use axle_project::ports::PortTable;
use axle_project::workspace::{CrateNode, Workspace};

use crate::project;

/// R7 — a declared directory that exists nowhere is a typo or dead
/// configuration, and both make a port silently smaller than it reads.
pub fn declared_directories(ws: &Workspace) -> Result<(), String> {
    for node in &ws.crates {
        if node.ports.is_empty() {
            continue;
        }
        if let Some(first) = node.ports.unused_directories(&node.root).first() {
            return Err(project::describe_ports(&node.manifest_dir, first));
        }
    }
    Ok(())
}

/// R2 / R3 for every target a crate promises, not only the one being
/// built.
///
/// The build's own target is checked on the way to compiling it, which
/// says nothing about the others: a project that promises Linux and
/// whose ports all pin Windows has a hole, and a Windows build would
/// never meet it. Deciding it needs no Linux box — a predicate is a
/// rectangle, and containment is arithmetic.
pub fn promised_coverage(ws: &Workspace) -> Result<(), String> {
    for node in &ws.crates {
        if let Some(first) = node.ports.coverage(&node.targets).first() {
            return Err(project::describe_ports(&node.manifest_dir, first));
        }
    }
    Ok(())
}

/// R8 — a seam one port implements and another does not.
///
/// Opt-in by promise: a crate that declares no `[package] targets` has
/// promised nothing and may carry a half-written port while it is being
/// written, which is the only way to write one. Declaring a target is
/// the promise this check enforces.
///
/// It needs no build for the other target either — it compares the files
/// each port provides on disk — so a Windows box says what the Linux
/// port is missing.
pub fn completeness(
    node: &CrateNode,
    ports: &PortTable,
    seams: &BTreeSet<(PathBuf, String)>,
) -> Result<(), String> {
    if node.targets.is_empty() || ports.is_empty() {
        return Ok(());
    }
    if let Some(first) = ports.missing_seam_files(seams).first() {
        return Err(project::describe_ports(&node.manifest_dir, first));
    }
    // R9 — the file being there is not the same question as the file
    // having what its callers use. Checked after R8 because a port with
    // no file at all has already been named, and saying the same absence
    // twice in two vocabularies helps nobody.
    if let Some(first) = ports
        .seam_surface_gaps(seams, &|path| fs::read_to_string(path).ok())
        .first()
    {
        return Err(project::describe_ports(&node.manifest_dir, first));
    }
    Ok(())
}
