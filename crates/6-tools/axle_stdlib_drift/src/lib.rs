//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_stdlib (L3).
//!
//! `axle_stdlib_drift` — is the stdlib embedded in this binary still the
//! stdlib on disk?
//!
//! # Pipeline role
//!
//! Nothing in the compile pipeline reads this. It is what a driver calls at
//! startup — `axle`'s guard, `axle-mcp`'s health report, `axle-lsp`'s warning
//! to the editor — to turn a silent degradation into a diagnostic:
//! `cargo build -p axle_stdlib` refreshes the blobs the drivers embed without
//! relinking any of them, so the binary on disk keeps answering from the
//! previous standard library. The metadata
//! still decodes and the classes still resolve; only the facts stamped on
//! them are the old ones, and a `throws` list that silently shrinks turns a
//! checked exception into a swallowed one.
//!
//! # Why this is not in `axle_stdlib`
//!
//! `axle_stdlib` produces a **staticlib** as well as an rlib, and that
//! archive is linked into every program the compiler emits. An archive fuses
//! its codegen units into one object, so the linker takes all of it or none:
//! the tree walk below names `std::fs` and `std::path`, and one such name in
//! that object drags `std`'s own unit — the panic hook, the DWARF backtrace
//! reader, the symbol demangler — into a program that never calls any of it.
//! Moving the walk out of that crate is what removes the edge; a cargo
//! feature would not, because features unify across the build graph and any
//! command that also builds a driver would switch it back on with nothing
//! going red.
//!
//! # Entry / exit invariants
//!
//! Entry: nothing — the two facts being compared are compiled in.
//!
//! Exit: [`SourceDrift`], which distinguishes *stale* from *not knowable*.
//! A machine that installed the compiler has no source tree, and reporting
//! that as staleness would warn every such user on every run.

// The digest is computed by `axle_stdlib`'s build tree and included here
// rather than reimplemented: `build.rs` stamps a digest into the rlib and
// this crate re-computes one to compare against it, so the two must hash the
// tree the same way. One text, two includers is what makes that structural
// instead of a convention.
#[path = "../../../5-stdlib/axle_stdlib/build_modules/fingerprint.rs"]
pub mod fingerprint;

use std::path::Path;

use axle_stdlib::{STDLIB_SOURCE_DIR, STDLIB_SOURCE_FINGERPRINT};

/// Do the artefacts embedded in this binary still describe the stdlib on
/// disk?
pub fn source_drift() -> fingerprint::SourceDrift {
    fingerprint::drift_against(Path::new(STDLIB_SOURCE_DIR), STDLIB_SOURCE_FINGERPRINT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fingerprint::SourceDrift;

    /// The stamp must be a real digest, not an empty or placeholder string —
    /// an empty stamp would compare equal to nothing and make every build
    /// look stale.
    #[test]
    fn test_source_fingerprint_is_a_populated_digest() {
        assert_eq!(
            STDLIB_SOURCE_FINGERPRINT.len(),
            16,
            "the stamp is a 16-hex-digit FNV-1a 64 digest",
        );
        assert!(STDLIB_SOURCE_FINGERPRINT
            .chars()
            .all(|c| c.is_ascii_hexdigit()));
    }

    /// The guard against blocking a correct build: this test runs against a
    /// freshly-compiled `axle_stdlib`, so the tree on disk is by construction
    /// the one the stamp describes. Anything but `Fresh` here is a false
    /// positive that would reject every developer's binary.
    #[test]
    fn test_source_drift_on_a_clean_build_is_fresh() {
        assert_eq!(
            source_drift(),
            SourceDrift::Fresh,
            "a build whose sources are untouched since compile must not report drift",
        );
    }

    /// An absent source tree is the installed-compiler case: report
    /// `Unavailable`, never `Stale`.
    #[test]
    fn test_source_drift_without_a_source_tree_is_unavailable() {
        let missing = Path::new(STDLIB_SOURCE_DIR).join("no-such-checkout");
        assert_eq!(
            fingerprint::drift_against(&missing, STDLIB_SOURCE_FINGERPRINT),
            SourceDrift::Unavailable,
        );
    }

    /// The red case the mechanism exists for: a stamp that does not describe
    /// the tree is drift, and the report names both digests.
    #[test]
    fn test_source_drift_against_a_foreign_stamp_is_stale() {
        match fingerprint::drift_against(Path::new(STDLIB_SOURCE_DIR), "0000000000000000") {
            SourceDrift::Stale { embedded, on_disk } => {
                assert_eq!(embedded, "0000000000000000");
                assert_eq!(on_disk, STDLIB_SOURCE_FINGERPRINT);
            }
            other => panic!("expected Stale, got {other:?}"),
        }
    }
}
