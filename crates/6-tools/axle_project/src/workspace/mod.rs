//! Workspace resolution — the crate dependency graph behind a build.
//!
//! A build starts at one root `axle.toml` (a `bin`) and reaches every
//! crate it transitively depends on through `[dependencies]` path edges,
//! plus any `[workspace] members` the root lists. This module loads each
//! crate's manifest once, records the `(alias, target)` edges that a
//! `use <alias>::…` resolves against, rejects dependency cycles, and
//! emits the crates in dependency-first (topological) order.
//!
//! The order **is** the [`CrateId`] assignment: a crate's id is its
//! position in the returned list, so dependencies always carry a smaller
//! id than their dependents and the root crate's id is stable. Sema
//! reuses these ids verbatim when it stamps `HirFunction::crate_id`, so
//! the project graph and the HIR never disagree on crate identity.
//!
//! Entry/exit: pure over the filesystem (reads `axle.toml` files);
//! failures surface as [`WorkspaceError`] data, never printed here.

mod builder;
mod model;

use std::path::Path;

pub use model::{CrateNode, Workspace, WorkspaceError};

/// Load the crate dependency graph rooted at `root_dir` (the directory
/// holding the entry crate's `axle.toml`).
///
/// Follows `[dependencies]` path edges transitively and includes any
/// `[workspace] members`, loading each crate's manifest once. Returns the
/// crates in dependency-first order with their [`CrateId`]s assigned.
///
/// # Errors
/// [`WorkspaceError`] when a manifest is unreadable, a dependency
/// directory has no manifest, or the dependency edges form a cycle.
pub fn load_workspace(root_dir: &Path) -> Result<Workspace, WorkspaceError> {
    load_workspace_with_features(root_dir, &[])
}

/// The same, with `enable` turned on in the **root** crate.
///
/// What `--features` hands down. It reaches the root and no further, for
/// the reason a dependency's features are asked for in the edge that
/// names it: a flag that enabled a feature everywhere would turn one on
/// in a crate that declares a different feature by that name, and the
/// two would have nothing to do with each other.
///
/// A name the root does not declare is ignored rather than refused —
/// [`fold_features`](crate::ports::fold_features) folds the request over what the manifest
/// declares, so an unknown name enables nothing and the port table's own
/// R1 is what catches a `when` naming a feature that does not exist.
///
/// # Errors
/// [`WorkspaceError`] when a manifest is unreadable, a dependency
/// directory has no manifest, or the dependency edges form a cycle.
pub fn load_workspace_with_features(
    root_dir: &Path,
    enable: &[String],
) -> Result<Workspace, WorkspaceError> {
    builder::assemble(root_dir, enable)
}
