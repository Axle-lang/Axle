//! Content fingerprint of the stdlib source tree — the anti-stale-embed
//! guard.
//!
//! `axle_stdlib` bakes `stdlib.bc` + `stdlib_meta.bin` into the rlib with
//! `include_bytes!`, and every driver that links the rlib (`axle.exe`,
//! `axle-lsp`, `axle-mcp`) carries that snapshot. `cargo build -p
//! axle_stdlib` refreshes the snapshot but relinks no driver, so the
//! `axle.exe` already on disk keeps answering from the *previous* stdlib.
//! Nothing about that state is visible: the metadata still decodes, its
//! schema still matches, classes still resolve — only the facts stamped on
//! them (a method's `!` throws list, a field's type) are the old ones, and
//! a `throws` list that silently shrinks turns a checked exception into a
//! swallowed one.
//!
//! This module is the mechanical detector for that window. It is included
//! twice by design, so producer and consumer can never compute a different
//! digest:
//!
//! - `build.rs` (`#[path]`) — hashes the tree it is about to compile and
//!   stamps the digest into the rlib as `AXLE_STDLIB_SOURCE_FINGERPRINT`.
//! - `axle_stdlib_drift` (`#[path]`) — re-hashes the tree at run time and
//!   compares it against the stamped digest ([`SourceDrift`]).
//!
//! The consumer is a separate crate and not `axle_stdlib`'s own `lib.rs`,
//! because the walk below names `std::fs` and `std::path`: `axle_stdlib`
//! also produces the staticlib linked into every compiled Axle program, and
//! an archive is taken all or nothing, so one such name there costs every
//! binary `std`'s panic hook and backtrace reader.
//!
//! [`SOURCE_ROOTS`] serves both the fingerprint and `build.rs`'s
//! `cargo:rerun-if-changed=` list, so cargo's rebuild trigger and this
//! guard's watch set are one declaration and cannot drift apart.
//!
//! Entry: [`fingerprint_tree`] (producer) / [`drift_against`] (consumer).
//! Pure `std` — no build-script-only or crate-local dependency, so the same
//! text compiles in both contexts.

use std::fs;
use std::path::{Path, PathBuf};

/// Every input the stdlib build pipeline reads, relative to
/// `crates/5-stdlib/axle_stdlib/`. A path may name a directory (walked
/// recursively) or a single file.
///
/// This is the single source of truth for two things that must agree: the
/// `cargo:rerun-if-changed=` set (which decides when cargo rebuilds the
/// blobs) and the fingerprint's watch set (which decides when a binary is
/// declared stale). Adding an input to one adds it to the other.
pub const SOURCE_ROOTS: &[&str] = &["axle", "native", "build.rs", "build_modules"];

/// FNV-1a 64-bit offset basis.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Framing byte between a hashed path and its contents.
const SEP_PATH: u8 = 0xff;
/// Framing byte between one hashed file and the next.
const SEP_FILE: u8 = 0xfe;

/// How the artefacts embedded in this binary relate to the stdlib sources
/// currently on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceDrift {
    /// No stdlib source tree to compare against — an installed compiler,
    /// or a tree that moved since the build. The embedded artefacts are
    /// taken at face value.
    Unavailable,
    /// The sources on disk are byte-for-byte the ones these artefacts were
    /// built from.
    Fresh,
    /// The sources on disk changed after these artefacts were built: the
    /// binary answers from a stdlib that no longer exists.
    Stale {
        /// Digest stamped in at build time.
        embedded: String,
        /// Digest of the tree as it is now.
        on_disk: String,
    },
}

/// Digest of every file under [`SOURCE_ROOTS`] within `manifest_dir`.
///
/// Content-addressed, never mtime-addressed: a `git checkout` or a `touch`
/// rewrites mtimes without changing a byte, and an mtime comparison would
/// call that stale and block a build that is in fact correct. Two trees
/// share a digest exactly when they share their bytes.
///
/// Returns `None` when a root is absent or unreadable — the caller reads
/// that as "nothing to compare", never as drift.
pub fn fingerprint_tree(manifest_dir: &Path) -> Option<String> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for root in SOURCE_ROOTS {
        let path = manifest_dir.join(root);
        let meta = fs::metadata(&path).ok()?;
        if meta.is_dir() {
            collect_files(&path, manifest_dir, &mut files)?;
        } else {
            files.push(((*root).to_string(), path));
        }
    }
    // Directory iteration order is filesystem-defined; sorting makes the
    // digest a function of the tree's contents alone.
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hash = FNV_OFFSET_BASIS;
    for (rel, path) in &files {
        let bytes = fs::read(path).ok()?;
        // Frame path and contents apart so renaming a file across a
        // boundary cannot produce the same byte stream as editing it.
        hash = fnv1a(hash, rel.as_bytes());
        hash = fnv1a(hash, &[SEP_PATH]);
        hash = fnv1a(hash, &bytes);
        hash = fnv1a(hash, &[SEP_FILE]);
    }
    Some(format!("{:016x}", hash))
}

/// Compare the tree at `manifest_dir` against a digest stamped in at build
/// time by [`fingerprint_tree`].
///
/// Every failure to read the tree degrades to [`SourceDrift::Unavailable`]
/// rather than [`SourceDrift::Stale`]: a false "stale" would reject a
/// correct binary, which costs more than the window it would close.
pub fn drift_against(manifest_dir: &Path, embedded: &str) -> SourceDrift {
    if !manifest_dir.is_dir() {
        return SourceDrift::Unavailable;
    }
    match fingerprint_tree(manifest_dir) {
        None => SourceDrift::Unavailable,
        Some(on_disk) if on_disk == embedded => SourceDrift::Fresh,
        Some(on_disk) => SourceDrift::Stale {
            embedded: embedded.to_string(),
            on_disk,
        },
    }
}

/// Push every file under `dir` as `(path relative to `base`, absolute
/// path)`. Relative paths are spelled with `/` on every platform so a
/// tree hashed on Windows and on Linux agrees.
fn collect_files(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) -> Option<()> {
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if entry.file_type().ok()?.is_dir() {
            collect_files(&path, base, out)?;
            continue;
        }
        let rel = path.strip_prefix(base).ok()?;
        let mut spelling = String::new();
        for (i, component) in rel.components().enumerate() {
            if i > 0 {
                spelling.push('/');
            }
            spelling.push_str(&component.as_os_str().to_string_lossy());
        }
        out.push((spelling, path));
    }
    Some(())
}

/// Fold `bytes` into an FNV-1a 64 accumulator.
fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}
