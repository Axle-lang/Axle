//! Runtime library for Axle.
//!
//! Provides runtime support for concurrent programs, memory
//! management, and exception handling. Each submodule is exported
//! directly for consumption by the generated LLVM IR and by
//! `axle_stdlib`.

#[allow(unsafe_code)]
pub mod arena;
#[allow(unsafe_code)]
pub mod exception;
#[allow(unsafe_code)]
pub mod ffi;
#[allow(unsafe_code)]
pub mod marshal;
#[allow(unsafe_code)]
pub mod memory;
#[allow(unsafe_code)]
pub mod mutex;
#[allow(unsafe_code)]
pub mod refcount;
#[allow(unsafe_code)]
pub mod simd_dispatch;
#[allow(unsafe_code)]
pub mod thread;

/// `#[axle_native]` shims for the root types declared in
/// `runtime/lang.axle` (`Object` / `Throwable` / `Exception`).
#[path = "../native/lang.rs"]
pub mod axle_native_lang;

/// `#[axle_native]` shims for `Console` (`runtime/console.axle`).
/// Stdio is process-global state, so the class lives next to the
/// rest of the OS-interface primitives.
#[path = "../native/console.rs"]
pub mod axle_native_console;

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
