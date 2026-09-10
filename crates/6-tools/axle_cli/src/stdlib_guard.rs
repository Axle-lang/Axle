//! Startup guard: is the standard library compiled into this `axle` still
//! the one on disk?
//!
//! `axle.exe` embeds `stdlib.bc` + `stdlib_meta.bin` at link time (through
//! `axle_stdlib`'s `include_bytes!` constants). `cargo build -p axle_stdlib`
//! rebuilds those blobs but relinks no binary, so the `axle.exe` sitting in
//! `target/` keeps compiling against the stdlib as it was *before* the edit.
//! That state is invisible from the outside — the metadata decodes, its
//! schema matches, `Socket` and friends still resolve — but the facts
//! stamped on them are the previous ones. A method whose `!` throws list
//! grew is compiled as if it still threw nothing: sema raises no E0005 and
//! codegen emits no post-call poll, so a checked exception is silently
//! swallowed. Schema versioning cannot see this: the shape never changed,
//! only the content.
//!
//! [`ensure_fresh_stdlib`] compares a content digest of the stdlib sources
//! against the digest stamped into this binary when it was linked, and
//! returns [`StaleStdlib`] on a mismatch so the driver can say so and stop.
//! Outside a source checkout (an installed compiler) there is nothing to
//! compare and the guard passes.
//!
//! Entry: [`ensure_fresh_stdlib`], called once per process before any
//! command that consumes stdlib metadata.

use std::fmt;

use axle_stdlib_drift::fingerprint::SourceDrift;

/// The stdlib sources on disk changed after this binary was linked, so its
/// embedded copy — and every contract read off it — is out of date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleStdlib {
    /// The `crates/5-stdlib/axle_stdlib/` tree this binary was built from.
    pub source_dir: String,
    /// Digest of the sources at link time.
    pub embedded: String,
    /// Digest of the sources as they are now.
    pub on_disk: String,
}

/// Command that relinks `axle.exe` against the rebuilt stdlib. Naming the
/// package rather than the workspace keeps the suggestion to the one
/// binary the user is running.
const REBUILD_COMMAND: &str = "cargo build -p axle_cli";

/// Headline. States the consequence, not the mechanism: the reader needs
/// to know their compiler is answering from an older stdlib.
const HEADLINE: &str = "this axle was built from an older standard library";

/// Why it matters, wrapped to fit a default terminal. The `throws` case is
/// named explicitly: it is the one that degrades in silence instead of
/// failing to link.
const EXPLANATION: &[&str] = &[
    "so your code is being checked against the previous standard library —",
    "including which functions can raise which exceptions, so an error that",
    "should be reported may be missed.",
];

/// What to do about it.
const HELP: &str = "help: rebuild the compiler, then run this again:";

impl fmt::Display for StaleStdlib {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", HEADLINE)?;
        writeln!(
            f,
            "  the sources under {} changed since this axle was linked,",
            self.source_dir,
        )?;
        for line in EXPLANATION {
            writeln!(f, "  {}", line)?;
        }
        writeln!(f)?;
        writeln!(f, "  {}", HELP)?;
        write!(f, "      {}", REBUILD_COMMAND)
    }
}

impl std::error::Error for StaleStdlib {}

/// Fail when this binary's embedded stdlib no longer matches the sources
/// on disk.
///
/// # Errors
///
/// [`StaleStdlib`] when the stdlib source tree is present and its contents
/// differ from what this binary was built from. An absent or unreadable
/// tree — the installed-compiler case — is `Ok`: there is nothing to
/// compare against, and rejecting a binary on that basis would block every
/// user who never had the sources.
pub fn ensure_fresh_stdlib() -> Result<(), StaleStdlib> {
    match axle_stdlib_drift::source_drift() {
        SourceDrift::Fresh | SourceDrift::Unavailable => Ok(()),
        SourceDrift::Stale { embedded, on_disk } => Err(StaleStdlib {
            source_dir: axle_stdlib::STDLIB_SOURCE_DIR.to_string(),
            embedded,
            on_disk,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The false-positive guard. These tests run against the same tree the
    /// linked `axle_stdlib` was built from, so the guard must pass. If it
    /// ever fails here it would be failing for every developer on a clean
    /// checkout.
    #[test]
    fn test_ensure_fresh_stdlib_on_a_clean_tree_passes() {
        assert_eq!(ensure_fresh_stdlib(), Ok(()));
    }

    /// The message must name the fix. A user who hits this needs the
    /// command, not a description of the embedding scheme.
    #[test]
    fn test_stale_stdlib_message_states_the_rebuild_command() {
        let rendered = StaleStdlib {
            source_dir: "/repo/crates/5-stdlib/axle_stdlib".to_string(),
            embedded: "aaaaaaaaaaaaaaaa".to_string(),
            on_disk: "bbbbbbbbbbbbbbbb".to_string(),
        }
        .to_string();
        assert!(rendered.contains(REBUILD_COMMAND), "{rendered}");
        assert!(
            rendered.contains("/repo/crates/5-stdlib/axle_stdlib"),
            "{rendered}"
        );
        assert!(rendered.contains("help:"), "{rendered}");
    }
}
