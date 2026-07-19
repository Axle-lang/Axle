//! Span-preserving compilation unit for the LSP.
//!
//! The CLI [`merge`](crate::merge) concatenates the import closure into a
//! fresh string and re-parses it — fine for `axle build`, but it loses
//! the per-file spans the editor needs. This module instead returns each
//! file separately with two forms:
//!
//! - `original` — the file's exact text, fed to the
//!   [`SourceMap`](axle_diagnostics::SourceMap) so diagnostics and
//!   navigation map onto what the user sees;
//! - `sema_source` — the **same length** as `original`, with local `use`
//!   lines, duplicate stdlib `use` lines, and module-alias qualifiers
//!   blanked to spaces (newlines kept). Because the blanks preserve every
//!   following byte offset, tokens parsed from `sema_source` carry spans
//!   that line up exactly with `original`.
//!
//! The LSP lexes/parses each `sema_source` under its own `SourceId`,
//! concatenates the declarations into one `Program`, and runs sema once —
//! a single namespace across the project, with real cross-file spans.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::graph::{canon, FileInfo, ReadFn, ResolveError};
use crate::model::ProjectModel;
use crate::qualifiers::blank_qualifiers;

/// One file of the compilation unit, in dependency-first order.
pub struct UnitFile {
    /// Canonical path (also the `SourceMap` entry path).
    pub path: PathBuf,
    /// Exact file text — for the `SourceMap` (display / ranges).
    pub original: String,
    /// Same-length text with imports + alias qualifiers blanked — for
    /// the lexer/parser feeding sema.
    pub sema_source: String,
}

/// Build the project's compilation unit reachable from the entry, its
/// dependency trees, and each `extra_root` (such as the active buffer).
/// `read` lets the caller serve the active file from its unsaved rope.
/// Dependency-first, canonical, de-duplicated.
pub fn compilation_unit(
    model: &ProjectModel,
    extra_roots: &[PathBuf],
    read: &ReadFn<'_>,
) -> Result<Vec<UnitFile>, ResolveError> {
    let (order, cache) = crate::model::build_unit(model, extra_roots, read)?;

    let mut seen_use: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(order.len());
    for path in order {
        let Some(info) = cache.get(&canon(&path)) else {
            continue;
        };
        let sema_source = blank_qualifiers(
            &blank_uses(&info.source, info, &mut seen_use),
            &info.aliases,
        );
        out.push(UnitFile {
            path,
            original: info.source.clone(),
            sema_source,
        });
    }
    Ok(out)
}

/// Replace local `use` lines and duplicate stdlib `use` lines with
/// equal-length blanks (spaces, newlines preserved). The first occurrence
/// of each stdlib import survives so the merged program imports each
/// stdlib symbol once.
fn blank_uses(src: &str, info: &FileInfo, seen: &mut HashSet<String>) -> String {
    // The LSP per-file model does not yet do cross-crate resolution, so
    // it folds cross-crate imports in like the legacy merge
    // (`keep_cross_crate = false`); span-preserving cross-crate support
    // is a later step.
    let blank = crate::graph::suppressed_use_ranges(&info.uses, seen, false);
    if blank.is_empty() {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut pos = 0usize;
    for (start, end) in blank {
        // Snap to char boundaries (and clamp to length) so a stale/overrun
        // span can neither slice mid-character nor out of bounds.
        let start = crate::graph::clamp_to_char_boundary(src, start);
        let end = crate::graph::clamp_to_char_boundary(src, end);
        if start > pos {
            out.push_str(&src[pos..start]);
        }
        // Guard the blank-fill range: an overlapping/nested later span can
        // leave `end < start.max(pos)`, and an unguarded `bytes[from..end]`
        // would panic (`slice starts at N but ends at M`). Mirror the copy
        // guard above — only fill when the range is non-empty.
        let from = start.max(pos);
        if end > from {
            for &b in &bytes[from..end] {
                out.push(if b == b'\n' { '\n' } else { ' ' });
            }
        }
        pos = end.max(pos);
    }
    if pos < src.len() {
        out.push_str(&src[pos..]);
    }
    out
}
