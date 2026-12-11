//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_common (L1), axle_diagnostics (L1), axle_ast (L1), axle_hir_core (L1), axle_lexer (L2), axle_parser (L2).
//!
//! Project & module resolution for the Axle compiler.
//!
//! This crate is the single source of truth for how a `.axle` entry file
//! and its imports become a compilation unit. It sits at L3 (front-end
//! support): it depends only on the lexer/parser/AST/diagnostics, so both
//! drivers — `axle_cli` and `axle_lsp` — can share it without an L4→L4
//! edge.
//!
//! Both consumers want the same shape and ask for it differently. A file
//! stays a file: [`unit`] renders each one separately, its imports and
//! alias qualifiers blanked to spaces so every byte keeps its offset, and
//! the driver lexes and parses each under its own `SourceId`. That is
//! what lets a diagnostic name the module it came from.
//!
//! - the CLI walks from an entry with the build's ports ([`unit`]);
//! - the LSP enumerates a project with the host's ([`model`]), because an
//!   editor analyses files nobody imported yet.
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
pub mod model;
mod pathutil;
pub mod ports;
mod qualifiers;
pub mod unit;
mod use_paths;
mod use_sig;
pub mod version_req;
pub mod workspace;

pub use graph::{canon, disk_read, ResolveError};
pub use manifest::{CrateKind, CrateRoot, FmtSection, Manifest};
pub use model::{
    discover, file_context, file_context_with_features, file_set, manifest_fault, Dep,
    ManifestFault, ProjectModel,
};
pub use ports::{
    ActivePorts, Port, PortError, PortResolveError, PortTable, SeamCoverage, SeamGap, SurfaceGap,
};
pub use unit::{compilation_unit, unit, unit_at, workspace_units, CrateUnit, FileUnit, UnitFile};
pub use use_paths::module_dir_for;
pub use workspace::{
    load_workspace, load_workspace_with_features, CrateNode, Workspace, WorkspaceError,
};
