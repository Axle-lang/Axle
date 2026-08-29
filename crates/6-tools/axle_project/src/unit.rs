//! Span-preserving compilation unit — one file at a time.
//!
//! [`merge`](crate::merge) concatenates the import closure into a fresh
//! string and re-parses it, which loses the file a declaration came from:
//! removing an import shifts every byte after it, so a span addresses the
//! merged text and nothing maps it back. This module keeps each file
//! separate and returns two forms of it:
//!
//! - `original` — the exact text, for the
//!   [`SourceMap`](axle_diagnostics::SourceMap), so a diagnostic names the
//!   file its reader has open;
//! - `sema_source` — the **same length**, with local `use` lines,
//!   duplicate stdlib `use` lines and module-alias qualifiers blanked
//!   ([`redact`](axle_common::redact)). Preserving every byte offset is
//!   what keeps a token's span aligned with `original`.
//!
//! The caller lexes and parses each `sema_source` under its own
//! `SourceId` and appends the declarations into one `Program`: one
//! namespace, real per-file spans. Parsing is deliberately left to the
//! caller — a build wants the first failure, an editor wants to recover.
//!
//! Entry/exit: reads through the caller's `read`; failures surface as
//! [`ResolveError`] data.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use axle_common::redact::{redact, Redaction};

use crate::graph::{disk_read, parse_file, visit, FileInfo, ReadFn, ResolveError};
use crate::ports::ActivePorts;
use crate::qualifiers::blank_qualifiers;

/// One file of the compilation unit, in dependency-first order.
#[derive(Debug)]
pub struct UnitFile {
    /// Canonical path (also the `SourceMap` entry path).
    pub path: PathBuf,
    /// Exact file text — for the `SourceMap` (display / ranges).
    pub original: String,
    /// Same-length text with imports + alias qualifiers blanked — for
    /// the lexer/parser feeding sema.
    pub sema_source: String,
}

/// One translation unit: its files dependency-first, and the seams the
/// port checks compare every port against.
#[derive(Debug)]
pub struct FileUnit {
    pub files: Vec<UnitFile>,
    /// Module paths portable code reached **through a port**, as
    /// `(parent directory, stem)` — see [`crate::use_paths`].
    pub seams: BTreeSet<(PathBuf, String)>,
}

/// What becomes of a `use <dep>::…` line when a file is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CrossCrateUse {
    /// Kept in the text: sema resolves it across the crate boundary.
    Kept,
    /// Blanked like a local import — there is one namespace to fold into.
    Folded,
}

/// Render `order` into per-file sources.
///
/// `seen_use` is threaded across files in walk order, so the first
/// occurrence of a repeated stdlib import survives and the rest are
/// blanked. It is a parameter rather than a local because its scope is
/// the caller's: one crate of a workspace is its own namespace, and a set
/// shared across crates would blank an import the second crate needs.
fn render(
    order: &[PathBuf],
    cache: &HashMap<PathBuf, FileInfo>,
    seen_use: &mut HashSet<String>,
    cross_crate: CrossCrateUse,
) -> Vec<UnitFile> {
    let mut out = Vec::with_capacity(order.len());
    for path in order {
        // `order` and the cache are both keyed by the canonical path the
        // walk minted, so re-canonicalising here would be a filesystem
        // call per file for the answer already in hand.
        let Some(info) = cache.get(path) else {
            continue;
        };
        let blank = crate::graph::suppressed_use_ranges(
            &info.uses,
            seen_use,
            cross_crate == CrossCrateUse::Kept,
        );
        let sema_source = blank_qualifiers(
            &redact(&info.source, blank, Redaction::Blanked),
            &info.aliases,
        );
        out.push(UnitFile {
            path: path.clone(),
            original: info.source.clone(),
            sema_source,
        });
    }
    out
}

/// The unit reachable from `entry`, with the crate root taken to be the
/// entry's own directory.
pub fn unit(entry: &Path, ports: &ActivePorts) -> Result<FileUnit, ResolveError> {
    let dir = entry
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    unit_at(entry, &dir, ports)
}

/// [`unit`] with the crate root given rather than assumed.
///
/// A `crate::`-rooted path resolves from `root`, which for a file inside
/// a project is the package's source directory and not the file's own
/// folder — the two differ as soon as the file is nested.
///
/// # Errors
/// [`ResolveError`] when a module cannot be lexed / parsed / read, or
/// when a path resolves to the wrong number of files.
pub fn unit_at(entry: &Path, root: &Path, ports: &ActivePorts) -> Result<FileUnit, ResolveError> {
    walk(entry, root, &HashSet::new(), ports, CrossCrateUse::Folded)
}

/// Parse the import closure from `entry` and render it.
fn walk(
    entry: &Path,
    root: &Path,
    dep_names: &HashSet<String>,
    ports: &ActivePorts,
    cross_crate: CrossCrateUse,
) -> Result<FileUnit, ResolveError> {
    let mut cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    parse_file(entry, root, &mut cache, dep_names, ports, &disk_read)?;

    let mut order: Vec<PathBuf> = Vec::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut on_stack: HashSet<PathBuf> = HashSet::new();
    visit(entry, &cache, &mut order, &mut done, &mut on_stack);

    let seams = cache
        .values()
        .flat_map(|f| f.seams.iter().cloned())
        .collect();

    // Fresh per crate: one crate is one namespace, and a set carried
    // across them would blank an import the second crate needs.
    let mut seen_use: HashSet<String> = HashSet::new();
    Ok(FileUnit {
        files: render(&order, &cache, &mut seen_use, cross_crate),
        seams,
    })
}

/// One crate of a workspace build, ready for sema's crate-aware front
/// end: its files rendered separately, cross-crate `use` lines kept, plus
/// the metadata sema needs to namespace and mangle it.
pub struct CrateUnit {
    /// Topological crate id (dependencies carry smaller ids).
    pub id: axle_hir::CrateId,
    /// Package name — the stable identity for symbol mangling.
    pub name: String,
    /// Whether the crate builds to a binary or a library.
    pub kind: crate::manifest::CrateKind,
    /// `(alias, target)` for each direct dependency.
    pub deps: Vec<(String, axle_hir::CrateId)>,
    /// The crate's files, dependency-first.
    pub files: Vec<UnitFile>,
    /// Native libraries this crate links.
    pub libs: Vec<String>,
    /// Native library search paths this crate adds.
    pub lib_paths: Vec<String>,
    /// The ports this crate declares, for the completeness check.
    pub ports: crate::ports::PortTable,
    /// The seams this crate's portable code reached through its active
    /// port — what R8 compares every port against.
    pub seams: BTreeSet<(PathBuf, String)>,
}

/// Every crate of `ws`, dependency-first.
///
/// # Errors
/// [`ResolveError`] when a crate's port table cannot be selected for
/// `facts`, or when one of its modules cannot be lexed / parsed / read.
pub fn workspace_units(
    ws: &crate::workspace::Workspace,
    facts: &axle_common::target::TargetFacts,
) -> Result<Vec<CrateUnit>, ResolveError> {
    ws.crates
        .iter()
        .map(|node| {
            let dep_names: HashSet<String> = node.deps.iter().map(|(n, _)| n.clone()).collect();
            // Each crate selects its own port from its own features: both
            // are declared in *its* manifest, and a dependent never learns
            // either. Only the target axes come from the build.
            let facts = facts.clone().with_features(node.features.clone());
            let ports = ActivePorts::select(node.ports.clone(), &facts).map_err(|error| {
                ResolveError::PortTable {
                    dir: node.manifest_dir.clone(),
                    error: Box::new(error),
                }
            })?;
            // A dependency's `use <dep>::…` stays in the text: sema
            // resolves it across the crate boundary, which is the whole
            // difference between a workspace member and a lone file.
            let unit = walk(
                &node.entry,
                &node.root,
                &dep_names,
                &ports,
                CrossCrateUse::Kept,
            )?;
            Ok(CrateUnit {
                id: node.id,
                name: node.name.clone(),
                kind: node.kind,
                deps: node.deps.clone(),
                files: unit.files,
                libs: node.libs.clone(),
                lib_paths: node.lib_paths.clone(),
                ports: node.ports.clone(),
                seams: unit.seams,
            })
        })
        .collect()
}

/// Build the project's compilation unit reachable from the entry, its
/// dependency trees, and each `extra_root` (such as the active buffer).
/// `read` lets the caller serve the active file from its unsaved rope.
/// Dependency-first, canonical, de-duplicated.
pub fn compilation_unit(
    model: &crate::model::ProjectModel,
    extra_roots: &[PathBuf],
    read: &ReadFn<'_>,
) -> Result<Vec<UnitFile>, ResolveError> {
    let (order, cache) = crate::model::build_unit(model, extra_roots, read)?;
    let mut seen_use: HashSet<String> = HashSet::new();
    // Cross-crate imports fold in like locals here: the editor's model
    // holds every crate in one namespace, so `use <dep>::…` has nothing
    // to resolve against.
    Ok(render(&order, &cache, &mut seen_use, CrossCrateUse::Folded))
}
