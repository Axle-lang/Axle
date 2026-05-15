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

// `module_inception` is allowed because several group directories
// still pair an `.axle` file with a same-named `.rs` sibling
// (`axle_stdlib::concurrent::concurrent`, `…::net::net`, …). The
// `io` group has been split into per-class submodules (audit V2
// phase 1 #5) but the lint allowance is kept for the remaining
// groups until they're split too.
#![allow(clippy::module_inception)]

// Mount the native/ tree as an internal `native` module so both
// `axle_stdlib::native::io::…` and the shorter `axle_stdlib::io::…`
// paths resolve to the same code.
#[path = "../native/mod.rs"]
pub mod native;

pub use native::collections;
pub use native::concurrent;
pub use native::errors;
pub use native::io;
pub use native::net;
pub use native::system;

pub use errors::{AxleError, AxleResult};

/// Print a value to stdout — temporary compatibility helper used
/// by legacy integration tests. The real `print` / `println` FFI
/// symbols arrive in S.3 once `#[axle_native]` is applied.
pub fn print(value: &str) {
    println!("{}", value);
}

pub const STDLIB_VERSION: &str = "0.1.0";

/// LLVM bitcode of every non-native Axle function in the stdlib
/// (factory fns, class method bodies) — produced by
/// `axle_stdlib/build.rs`. `axle_cli`'s user-code pipeline links
/// against this blob via `Compiler::link_with_stdlib` so every
/// `std/…` symbol a user program references is resolved
/// statically, without re-parsing any `.axle` file at user-compile
/// time.
pub const STDLIB_BITCODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stdlib.bc"));

/// `bincode`-serialized [`axle_hir::stdlib_metadata::StdlibMetadata`]
/// describing every stdlib module. Sema consumes this via
/// `LowerCtx::with_stdlib_metadata` to populate the prelude, resolve
/// compiler-lowered intrinsics, and enforce visibility rules.
pub const STDLIB_METADATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_meta.bin"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stdlib_available() {
        assert_eq!(STDLIB_VERSION, "0.1.0");
    }
}
