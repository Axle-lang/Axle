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
//! for the stdlib). Diagnostics are returned as data ([`ResolveError`]);
//! rendering them is the caller's job.

pub mod graph;
pub mod manifest;
pub mod merge;
pub mod model;
mod qualifiers;
pub mod unit;

pub use graph::{canon, disk_read, module_dir_for, ResolveError};
pub use manifest::Manifest;
pub use model::{discover, file_set, ProjectModel};
pub use unit::{compilation_unit, UnitFile};
