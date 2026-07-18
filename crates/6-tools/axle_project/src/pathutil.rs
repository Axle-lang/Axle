//! Path + source-slice utilities shared by the import graph, the merge,
//! and the LSP unit model.
//!
//! Kept separate from `graph` so the import-graph file stays about the
//! graph: `canon` gives a stable cache key, and `clamp_to_char_boundary`
//! keeps a `use`-span slice valid on a stale/overrun span.

use std::path::{Component, Path, PathBuf};

/// Canonicalise for use as a stable cache key; on failure fall back to a
/// deterministic *lexical* normalisation (never the raw path), so the same
/// file reached once via a canonicalising path and once via a transiently
/// failing one cannot mint two divergent keys and get merged twice.
pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| lexical_normalize(p))
}

/// Deterministic lexical path normalisation used only on the
/// `canonicalize`-failed fallback: collapse `.` components and fold `..`
/// against a preceding normal component, normalising separators. Symlinks
/// are not resolved here (a successful `canonicalize` would have), but the
/// mapping is stable — the point is a single cache key per file.
fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                _ => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Snap `i` down to the nearest UTF-8 char boundary at or below it, also
/// clamping to `s.len()`. A `use`-span byte index restored from a stale or
/// overrun edit could otherwise fall mid-character and panic a `&s[..i]`
/// slice; snapping keeps the slice valid. Spans normally land on ASCII
/// `use`…`;` boundaries, so this is a no-op on well-formed input.
pub(crate) fn clamp_to_char_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
