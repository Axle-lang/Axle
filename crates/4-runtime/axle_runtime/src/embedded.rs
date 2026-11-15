//! The blobs `build.rs` produces and this crate carries for the compiler: the
//! bitcode and metadata of the runtime's `.axle` classes and the registry of
//! native hot leaves compiled to standalone textual IR.
//!
//! Entry: `OUT_DIR` holds `runtime.bc`, `runtime_meta.bin` and
//! `native_ir_registry.rs`. Exit: the public statics, re-exported at the crate
//! root so their paths do not depend on this file.
//!
//! The registry is textual IR, not bitcode: inkwell's `parseIR` rejects rustc's
//! bitcode encoding even at a matching LLVM version, whereas `.ll` round-trips
//! through `create_module_from_ir`. `generate_native_ir_registry` builds the arrays
//! from `NATIVE_IR_LEAVES`, so adding a leaf is a one-line edit there; an entry's
//! bytes are empty when `build.rs` could not run `rustc` for it, and that leaf's
//! fold is skipped (a performance difference, never a correctness one).
//!
//! `axle_weak_decrement` stays out deliberately; the crate docs state why.

/// Axle-IR bitcode of the runtime's user-facing classes
/// (`axle_runtime/axle/*.axle`). Built by `build.rs` and
/// `include_bytes!`'d here.
///
/// `axle_cli::pipeline` links this alongside
/// `axle_stdlib::STDLIB_BITCODE` so user code that catches
/// `Exception` resolves the class through the merged metadata.
pub static RUNTIME_BITCODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runtime.bc"));

/// Bincode-serialised metadata for the runtime classes — parallel
/// to `axle_stdlib::STDLIB_METADATA`. Same `StdlibMetadata` shape;
/// the module path field is what distinguishes runtime from stdlib
/// entries.
pub static RUNTIME_METADATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runtime_meta.bin"));

include!(concat!(env!("OUT_DIR"), "/native_ir_registry.rs"));
