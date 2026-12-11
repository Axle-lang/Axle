//! What a resolved workspace *is* — the crate graph a build walks,
//! and the ways assembling it can fail.

use std::collections::BTreeSet;
use std::path::PathBuf;

use axle_common::target::TargetFacts;
use axle_hir_core::ids::CrateId;

use crate::manifest::CrateKind;
use crate::ports::{PortError, PortTable};

/// A failure while assembling the crate graph, returned as data so the
/// caller renders it.
#[derive(Debug)]
pub enum WorkspaceError {
    /// An `axle.toml` could not be read or parsed.
    Manifest { dir: PathBuf, msg: String },
    /// A declared dependency points at a directory with no `axle.toml`.
    MissingDependency {
        /// The crate that declared the dependency.
        from: PathBuf,
        /// The dependency name (its `[dependencies]` key).
        name: String,
        /// Where the dependency was expected to live.
        dir: PathBuf,
    },
    /// The dependency edges form a cycle. `path` is the crate-name chain
    /// that closes the loop (first repeats last).
    Cycle { path: Vec<String> },
    /// A crate's `[port.*]` table does not describe a buildable project.
    PortTable {
        dir: PathBuf,
        /// Boxed for the reason [`ResolveError`](crate::graph::ResolveError)'s
        /// twin is: this is the rarest variant and the widest, and an
        /// unboxed copy would set the size of every `Result` the
        /// workspace loader returns.
        error: Box<PortError>,
    },
    /// The crate dependency chain exceeded [`MAX_DEP_GRAPH_DEPTH`]. Cycles
    /// are already caught by the colour walk, so this only fires on a
    /// pathologically deep *acyclic* chain — a guard against a
    /// stack-overflow DoS on a generated workspace.
    DepGraphTooDeep { name: String, depth: usize },
}

/// Hard cap on crate-dependency recursion depth — the workspace analogue of
/// `graph::MAX_IMPORT_DEPTH`. Far past any real workspace; exceeding it
/// surfaces `WorkspaceError::DepGraphTooDeep` instead of overflowing.
pub(super) const MAX_DEP_GRAPH_DEPTH: usize = 512;

/// One crate in the resolved graph.
#[derive(Debug, Clone)]
pub struct CrateNode {
    /// Topological id — dependencies have a smaller id than dependents.
    pub id: CrateId,
    /// The crate's package name (`[package] name`). Used as the stable
    /// identity for cross-crate symbol mangling.
    pub name: String,
    /// Directory holding the crate's `axle.toml`.
    pub manifest_dir: PathBuf,
    /// The crate's `src/` directory — the root `crate::…` resolves from.
    pub root: PathBuf,
    /// The crate's entry source file.
    pub entry: PathBuf,
    /// Whether the crate builds to a binary or a library.
    pub kind: CrateKind,
    /// This crate's direct dependencies as `(alias, target)`. The alias
    /// is the `[dependencies]` key a `use <alias>::…` names; the target
    /// is the dependency's [`CrateId`].
    pub deps: Vec<(String, CrateId)>,
    /// Native libraries this crate links (`[link] libs`).
    pub libs: Vec<String>,
    /// Native library search paths this crate adds (`[link] paths`).
    pub lib_paths: Vec<String>,
    /// The backends this crate declares (`[port.*]`). Empty for the vast
    /// majority of crates, which are not ported anywhere.
    pub ports: PortTable,
    /// Targets this crate promises to serve (`[package] targets`), as
    /// the facts a port's `when` is tested against — its own features
    /// folded in. Empty promises nothing, which is what lets a port be
    /// written one subsystem at a time.
    pub targets: Vec<TargetFacts>,
    /// The features enabled for this crate, from its own `[features]`
    /// defaults. Per crate because that is where they are declared: a
    /// dependent never learns a dependency's feature names.
    pub features: BTreeSet<String>,
}
/// A resolved workspace: every crate in the build, dependency-first.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// Crates in topological order (dependencies precede dependents).
    pub crates: Vec<CrateNode>,
    /// The build's entry crate (the root `bin`).
    pub root: CrateId,
}
