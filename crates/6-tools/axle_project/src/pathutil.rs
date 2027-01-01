//! Path + source-slice utilities shared by the import graph, the merge,
//! and the LSP unit model.
//!
//! Kept separate from `graph` so the import-graph file stays about the
//! graph: `canon` gives a stable cache key that the same file reached by
//! two spellings cannot split in two. [`readable`] is the other direction: what a
//! person is shown of a path.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Canonicalise for use as a stable cache key; on failure fall back to a
/// deterministic *lexical* normalisation (never the raw path), so the same
/// file reached once via a canonicalising path and once via a transiently
/// failing one cannot mint two divergent keys and get merged twice.
pub fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| lexical_normalize(p))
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

/// A path as a reader recognises it.
///
/// Two shapes reach a diagnostic and neither is readable. Canonicalising
/// on Windows yields the extended-length form, so the line opens with
/// four punctuation characters the reader has to parse before seeing a
/// file. And a path built by joining a dependency's relative location
/// keeps its `..` hops — `examples/hello/../../src/lib.axle` names the
/// right file and describes a walk nobody took.
///
/// Every path shown goes through here, so one printed by a command, by a refusal
/// and by a hover reads the same way.
///
/// Both are flattened for **display only**; every path the compiler acts
/// on keeps what it had. The `..` folding is lexical on purpose: it
/// touches no filesystem, so rendering a diagnostic cannot fail or
/// block, and the answer is the same on a machine where the file has
/// since moved.
pub fn readable(path: &Path) -> String {
    const EXTENDED_LENGTH_PREFIX: &str = r"\\?\";
    let mut folded = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // A `..` after a normal segment cancels it; one with nothing
            // to cancel (a relative path that climbs above its own start)
            // is kept, because dropping it would name a different file.
            Component::ParentDir
                if matches!(folded.components().next_back(), Some(Component::Normal(_))) =>
            {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    let shown = folded.display().to_string();
    shown
        .strip_prefix(EXTENDED_LENGTH_PREFIX)
        .map(str::to_string)
        .unwrap_or(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dependency's root is built by joining its relative location, so
    /// a path in a diagnostic arrives describing a walk nobody took:
    /// `examples/hello/../../src/lib.axle`. The reader has to undo it
    /// mentally to see which file is meant.
    #[test]
    fn test_readable_folds_the_hops_a_dependency_join_leaves_behind() {
        let joined = Path::new("examples")
            .join("hello")
            .join("..")
            .join("..")
            .join("src")
            .join("lib.axle");
        assert_eq!(
            readable(&joined),
            Path::new("src").join("lib.axle").display().to_string()
        );
    }

    /// A `..` with nothing to cancel names a different file if dropped,
    /// so it stays. The folding is a rendering aid, not a resolution.
    #[test]
    fn test_readable_keeps_a_hop_that_climbs_above_its_own_start() {
        let climbing = Path::new("..").join("sibling").join("src");
        assert_eq!(
            readable(&climbing),
            Path::new("..")
                .join("sibling")
                .join("src")
                .display()
                .to_string()
        );
    }

    #[test]
    fn test_readable_drops_a_no_op_current_directory_segment() {
        let noisy = Path::new(".").join("src").join("main.axle");
        assert_eq!(
            readable(&noisy),
            Path::new("src").join("main.axle").display().to_string()
        );
    }
}
