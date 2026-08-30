//! `axle ports` — what a project's backends are, and what each one owes.
//!
//! The port mechanism buys its invariance by hiding the backend from the
//! importing file: `use crate::sys::sys_clock::SysClock;` reads the same
//! whichever port answers it, which is the whole point and also means a
//! reader cannot tell a seam from an ordinary module without opening
//! `axle.toml`. This command is the other half of that trade — it says
//! out loud what the manifest declares and what the tree actually
//! provides.
//!
//! Three questions, in the order someone porting asks them: *which
//! backends exist and which one is this build using*, *which module paths
//! cross a port boundary*, and *which of them does each port still owe*.
//!
//! It reads and prints; it decides nothing. The seams come from the same
//! resolution a build runs and the coverage from the same function `R8`
//! refuses on, so a listing that says a port is complete is a listing of
//! a tree the build agrees about.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use colored::*;

use axle_cli::pipeline::PipelineOptions;
use axle_common::target::TargetFacts;
use axle_project::{CrateNode, PortTable, SeamCoverage};

/// List the ports of the project rooted at `project_dir`.
pub(crate) fn ports_command(project_dir: &Path, opts: PipelineOptions) -> Result<(), String> {
    let ws = axle_cli::project::load_workspace_with_features(project_dir, &opts.features)
        .map_err(|_| String::new())?;
    let facts = opts.target_facts();

    // Resolution is what discovers the seams — a seam is a path a
    // portable file reached through a port, which nothing but the walk
    // knows. It resolves for the *active* target, so the ports listed as
    // owing something are the other ones, which is exactly the question
    // being asked while a port is written.
    let sources = axle_cli::project::resolve_workspace(&ws, &facts).map_err(|_| String::new())?;

    let mut any = false;
    for node in &ws.crates {
        if node.ports.is_empty() {
            continue;
        }
        any = true;
        let seams = sources
            .iter()
            .find(|s| s.id == node.id)
            .map(|s| s.seams.clone())
            .unwrap_or_default();
        print_crate(node, &facts, &seams);
    }

    if !any {
        println!(
            "{}",
            "No port declared: every module path has one implementation, and no \
             directory belongs to a backend."
                .dimmed()
        );
    }
    Ok(())
}

/// One crate's ports, promises and seams.
fn print_crate(node: &CrateNode, facts: &TargetFacts, seams: &BTreeSet<(PathBuf, String)>) {
    println!();
    println!(
        "{} {}",
        node.name.bold(),
        format!("({})", axle_cli::project::readable(&node.manifest_dir)).dimmed()
    );

    print_promises(node);
    print_ports(node, facts);
    print_seams(&node.ports, seams);
}

/// The targets the crate says it serves — the line that turns the
/// completeness checks on.
fn print_promises(node: &CrateNode) {
    if node.targets.is_empty() {
        println!(
            "  {} {}",
            "promises".dimmed(),
            "nothing — the completeness checks are off, so a port may be half written".dimmed()
        );
        return;
    }
    let promised: Vec<&str> = node.targets.iter().map(|t| t.triple()).collect();
    println!("  {} {}", "promises".dimmed(), promised.join(", "));
}

/// Every declared port, with the one this build compiles marked.
fn print_ports(node: &CrateNode, facts: &TargetFacts) {
    let facts = facts.clone().with_features(node.features.clone());
    let active = node
        .ports
        .active(&facts)
        .ok()
        .flatten()
        .map(|p| p.name.clone());

    println!("  {}", "ports".dimmed());
    for port in node.ports.ports() {
        let mark = if active.as_deref() == Some(port.name.as_str()) {
            format!("← active for {}", facts.triple()).green()
        } else {
            "".normal()
        };
        println!(
            "    {:<10} when {{ {} }}   dirs {}   {}",
            port.name.bold(),
            port.when,
            port.dirs.join(", "),
            mark
        );
    }
}

/// The seams, one row each, with a column per port.
///
/// A seam nothing answers is not printed as a hole: it is a path that
/// resolved somewhere else entirely, and the resolver would have refused
/// it already.
fn print_seams(table: &PortTable, seams: &BTreeSet<(PathBuf, String)>) {
    let rows = table.seam_coverage(seams);
    if rows.is_empty() {
        println!(
            "  {} {}",
            "seams".dimmed(),
            "none — no portable file reaches through a port yet".dimmed()
        );
        return;
    }

    let names: Vec<&str> = table.ports().iter().map(|p| p.name.as_str()).collect();
    let width = rows
        .iter()
        .map(|r| r.module.len())
        .max()
        .unwrap_or(0)
        .max(8);

    print!("  {} {:<w$}", "seams".dimmed(), "", w = width);
    for name in &names {
        print!("  {:^9}", name);
    }
    println!();

    for row in &rows {
        print!("    {:<w$}", row.module, w = width + 4);
        for name in &names {
            let answered = row.answered_by.iter().any(|p| p == name);
            let cell = if answered { "✓".green() } else { "·".red() };
            print!("  {:^9}", cell);
        }
        println!();
    }
    print_gaps(&rows);
}

/// Where each hole could be filled — the same files the refusal names,
/// so reading this and reading the error teach the same thing.
fn print_gaps(rows: &[SeamCoverage]) {
    for row in rows {
        for gap in &row.missing_from {
            if row.answered_by.is_empty() {
                continue;
            }
            println!(
                "      {} {} {}",
                "·".red(),
                format!("port `{}` could carry {} at", gap.port, row.module).dimmed(),
                gap.candidates
                    .iter()
                    .map(|c| axle_cli::project::readable(c))
                    .collect::<Vec<_>>()
                    .join(" | ")
                    .dimmed()
            );
        }
    }
}
