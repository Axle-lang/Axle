//! Axle Standard Library — Rust Runtime
//!
//! Implementations of I/O, networking, concurrency, and collections.
//! Types are opaque handles passed between Axle code and Rust.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §4.2 split this crate in two:
//!
//! - `axle/` — `.axle` signatures (consumed at build time by
//!   `axle_sema`'s stdlib loader and, in a follow-up phase, by a
//!   stdlib-local `build.rs` that validates them).
//! - `native/` — Rust FFI implementations. Functions annotated
//!   with `#[axle_native]` are exported as `extern "C"` symbols
//!   matching the `__axle_stdlib_*` naming convention (§7).
//!
//! This file is a thin re-export shim so pre-existing callers
//! (other crates, integration tests) keep compiling during the
//! transition.

// Mount the native/ tree as an internal `native` module so both
// `axle_stdlib::native::io::…` and the shorter `axle_stdlib::io::…`
// paths resolve to the same code.
#[path = "../native/mod.rs"]
pub mod native;

pub use native::collections;
pub use native::concurrent;
pub use native::errors;
pub use native::io;
pub use native::marshal;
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
/// `axle_stdlib/build.rs` per audit `AXLE_STDLIB_REFONTE.md` §5.6
/// and §6.4. `axle_cli`'s user-code pipeline links against this
/// blob via `Compiler::link_with_stdlib` so every `std/…` symbol a
/// user program references is resolved statically, without
/// re-parsing any `.axle` file at user-compile time.
pub const STDLIB_BITCODE: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/stdlib.bc"));

/// `bincode`-serialized [`axle_hir::stdlib_metadata::StdlibMetadata`]
/// describing every stdlib module (audit §6.1). Sema consumes this
/// via `SemaCtx::with_stdlib_metadata` to populate the prelude,
/// resolve compiler-lowered intrinsics, and enforce visibility
/// rules.
pub const STDLIB_METADATA: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_meta.bin"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stdlib_available() {
        assert_eq!(STDLIB_VERSION, "0.1.0");
    }
}
