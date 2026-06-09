//! Local-module resolution — thin CLI wrapper over `axle_project::merge`.
//!
//! The pure resolution + import-discovery graph live in `axle_project`
//! (shared with the LSP so neither driver depends on the other). This
//! wrapper keeps the CLI's public API and renders any [`ResolveError`]
//! against the offending file's own source, exactly as before.

use std::path::{Path, PathBuf};

use axle_project::ResolveError;

use crate::errors;

/// Render a resolve error against the offending file. Returns `()` so the
/// callers keep their `Result<_, ()>` shape.
fn report(e: ResolveError) {
    match e {
        ResolveError::Read { path, msg } => {
            eprintln!("error: cannot read module `{}`: {}", path.display(), msg)
        }
        ResolveError::Lex {
            path,
            source,
            errors,
        } => errors::print_lex_errors(&path.to_string_lossy(), &source, &errors),
        ResolveError::Parse {
            path,
            source,
            errors,
        } => errors::print_parse_errors(&path.to_string_lossy(), &source, &errors),
    }
}

/// Resolve `entry` and its local sibling modules into one source string.
/// Returns the entry's own source unchanged when it imports no local
/// modules. Lex / parse failures are printed and surface as `Err(())`.
#[allow(clippy::result_unit_err)]
pub fn resolve(entry: &Path) -> Result<String, ()> {
    axle_project::merge::resolve(entry).map_err(report)
}

/// Resolve a project (entry + path dependencies) into one source string.
/// Dependency trees are merged first, then the entry's local closure.
#[allow(clippy::result_unit_err)]
pub fn resolve_project(entry: &Path, deps: &[(String, PathBuf)]) -> Result<String, ()> {
    axle_project::merge::resolve_project(entry, deps).map_err(report)
}
