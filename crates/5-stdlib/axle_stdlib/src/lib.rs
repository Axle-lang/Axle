//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_stdlib_macros (L3), axle_common (L1), axle_runtime (L3), axle_reactor (L3).
//!
//! Axle Standard Library — Rust Runtime
//!
//! Implementations of I/O, networking, concurrency, and collections.
//! Types are opaque handles passed between Axle code and Rust.
//!
//! Split between two trees:
//!
//! - `axle/` — `.axle` signatures consumed at build time by
//!   `axle_sema`'s stdlib loader.
//! - `native/` — Rust FFI implementations. Functions annotated with
//!   `#[axle_native]` are exported as `extern "C"` symbols matching
//!   the `__axle_stdlib_*` naming convention.

// Several group directories pair an `.axle` file with a same-named
// `.rs` sibling (`axle_stdlib::concurrent::concurrent`, `…::net::net`,
// …), which trips `module_inception`.
#![allow(clippy::module_inception)]

/// The reactor's archive, named here so every Rust executable in the workspace
/// resolves it.
///
/// `axle_runtime::io_poller` reaches the event queue across the C boundary, by
/// symbol — which is what keeps `polling`, and through it `std`, out of the
/// runtime's dependency graph. The cost is that the runtime's object carries
/// `axle_reactor_*` as undefined symbols, and rustc drops an rlib no Rust item
/// references, so a Rust binary linking that rlib would get them from nowhere.
/// An Axle program has the compiler to put `libaxle_reactor.a` on its link
/// line; a Rust one has this.
///
/// Here rather than at each of the twenty-odd binaries and test crates that
/// need it: every Rust executable in this workspace links this rlib, and an
/// incantation repeated per link point is one the next test file forgets. As
/// `_`, because nothing is imported from it.
extern crate axle_reactor as _;

// Mounting `native/` under an `extern "C"` module lets both the canonical
// `axle_stdlib::native::io::…` path and the shorter `axle_stdlib::io::…`
// re-export resolve to the same code.
#[path = "../native/mod.rs"]
pub mod native;

pub use native::concurrent;
pub use native::errors;
pub use native::net;
pub use native::sys;
pub use native::system;

pub use errors::{AxleError, AxleResult};

/// Semantic version of the embedded standard library.
pub const STDLIB_VERSION: &str = "0.1.0";

/// LLVM bitcode of every non-native Axle function in the stdlib
/// (factory fns, class method bodies) — produced by
/// `axle_stdlib/build.rs`. `axle_cli`'s user-code pipeline links
/// against this blob via `Compiler::link_with_stdlib` so every
/// `std/…` symbol a user program references is resolved
/// statically, without re-parsing any `.axle` file at user-compile
/// time.
pub const STDLIB_BITCODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stdlib.bc"));

/// `bincode`-serialized `axle_hir::stdlib_metadata::StdlibMetadata`
/// describing every stdlib module. Sema consumes this via
/// `LowerCtx::with_stdlib_metadata` to populate the prelude, resolve
/// compiler-lowered intrinsics, and enforce visibility rules.
pub const STDLIB_METADATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_meta.bin"));

/// Digest of the `.axle` + native sources [`STDLIB_BITCODE`] and
/// [`STDLIB_METADATA`] were built from, stamped by `build.rs`.
///
/// Resolved when this crate is compiled — the same moment the two blobs
/// above are `include_bytes!`'d — so the digest and the blobs are always
/// the same snapshot.
pub const STDLIB_SOURCE_FINGERPRINT: &str = env!("AXLE_STDLIB_SOURCE_FINGERPRINT");

/// Absolute path of the `crates/5-stdlib/axle_stdlib/` tree those artefacts were
/// built from. Present on a development machine; typically absent on a
/// machine that merely installed the compiler, which is what makes
/// [`source_drift`] answer [`SourceDrift::Unavailable`] there.
///
/// [`SourceDrift::Unavailable`]: fingerprint::SourceDrift::Unavailable
pub const STDLIB_SOURCE_DIR: &str = env!("AXLE_STDLIB_SOURCE_DIR");

// Whether those artefacts still describe the tree on disk is
// `axle_stdlib_drift`'s question, asked from there rather than here:
// re-hashing the tree walks a directory, and a `std::fs` name in this crate's
// object is linked into every compiled Axle program — the whole
// panic-and-backtrace unit with it, since an archive is taken all or nothing.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stdlib_available() {
        assert_eq!(STDLIB_VERSION, "0.1.0");
    }

    /// The two blobs are what every driver answers from, so an empty one is a
    /// build that produced nothing and embedded it anyway.
    #[test]
    fn test_embedded_artefacts_are_populated() {
        assert!(!STDLIB_BITCODE.is_empty(), "the bitcode blob is empty");
        assert!(!STDLIB_METADATA.is_empty(), "the metadata blob is empty");
    }
}
