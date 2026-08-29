//! Project & module resolution for the Axle compiler.
//!
//! This crate is the single source of truth for how a `.axle` entry file
//! and its imports become a compilation unit. It sits at L3 (front-end
//! support): it depends only on the lexer/parser/AST/diagnostics, so both
//! drivers — `axle_cli` and `axle_lsp` — can share it without an L4→L4
//! edge.
//!
//! Two consumers, two shapes:
//! - the CLI compiles **one source string**, so it uses [`merge`] to
//!   concatenate the import closure into a single translation unit;
//! - the LSP keeps **per-file spans** for cross-file navigation, so it
//!   uses [`model`] to discover the project and enumerate its files, then
//!   lexes/parses each one itself.
//!
//! Both share the import-discovery [`graph`]: which file imports which,
//! resolved against the new file structure (`<a>::<b>` → a sibling
//! `<dir>/a/b.axle`, `crate::<a>::<b>` → `<root>/a/b.axle`, `std::…` left
//! for the stdlib). A module whose implementation depends on the target
//! resolves through [`ports`] instead — `<root>/a/<port-dir>/b.axle`
//! behind the same path, so a portable file's imports never name a
//! backend. Diagnostics are returned as data ([`ResolveError`]);
//! rendering them is the caller's job.

/// Canonical package-layout and `use`-path spellings, shared by the
/// CLI and the LSP so module resolution can never drift between them.
pub mod layout {
    /// Source-file extension (without the dot).
    pub const AXLE_EXT: &str = "axle";
    /// Package source directory under the manifest's directory.
    pub const SRC_DIR: &str = "src";
    /// Default entry file inside [`SRC_DIR`] for a `bin` crate.
    pub const ENTRY_FILE: &str = "main.axle";
    /// Default entry file inside [`SRC_DIR`] for a `lib` crate — the
    /// crate's public root, the analogue of Rust's `src/lib.rs`.
    pub const LIB_ENTRY_FILE: &str = "lib.axle";
    /// `use` path root that resolves from the package root.
    pub const SEG_CRATE: &str = "crate";
    /// `use` path root owned by the stdlib (never a local file).
    pub const SEG_STD: &str = "std";
}

pub mod graph;
pub mod manifest;
pub mod merge;
pub mod model;
mod pathutil;
pub mod ports;
mod qualifiers;
pub mod unit;
mod use_paths;
mod use_sig;
pub mod workspace;

pub use graph::{canon, disk_read, ResolveError};
pub use manifest::{CrateKind, FmtSection, Manifest};
pub use merge::{resolve_workspace, CrateSource};
pub use model::{discover, file_context, file_set, Dep, ProjectModel};
pub use ports::{
    ActivePorts, Port, PortError, PortResolveError, PortTable, SeamCoverage, SeamGap, SurfaceGap,
};
pub use unit::{compilation_unit, unit, unit_at, workspace_units, CrateUnit, FileUnit, UnitFile};
pub use use_paths::module_dir_for;
pub use workspace::{
    load_workspace, load_workspace_with_features, CrateNode, Workspace, WorkspaceError,
};
