//! Runtime library for Axle.
//!
//! Provides runtime support for concurrent programs, memory
//! management, and exception handling. Each submodule is exported
//! directly for consumption by the generated LLVM IR and by
//! `axle_stdlib`.
//!
//! Source files are grouped on disk by domain — `mem/` (arena, refcount,
//! frame-pool), `concurrency/` (threads, coroutine scheduler, task table,
//! mutex), `ffi/` (marshalling, libc/fs shims), plus `exception/` and
//! `simd_dispatch/`. The module **paths** stay flat (`axle_runtime::refcount`,
//! `axle_runtime::marshal`, …) via `#[path]`: those names are referenced from
//! sibling crates and mirrored by FFI symbols, so the folder move is purely
//! organisational and changes no call site.

// mem/ — allocation, reference counting, stack-frame pooling.
#[allow(unsafe_code)]
#[path = "mem/arena.rs"]
pub mod arena;
#[allow(unsafe_code)]
#[path = "mem/frame_pool.rs"]
pub(crate) mod frame_pool;
#[allow(unsafe_code)]
#[path = "mem/memory.rs"]
pub mod memory;
#[allow(unsafe_code)]
#[path = "mem/refcount.rs"]
pub mod refcount;
/// Shared-object header + free/weak leaves, single-sourced here and folded
/// into user code as inlinable bitcode (`RUNTIME_NATIVE_ALLOC_IR`).
#[allow(unsafe_code)]
#[path = "mem/shared_obj.rs"]
pub mod shared_obj;

// concurrency/ — threads, coroutines, task handles, mutex.
#[allow(unsafe_code)]
#[path = "concurrency/coro/mod.rs"]
pub mod coro;
#[path = "concurrency/coro_scheduler.rs"]
pub(crate) mod coro_scheduler;
#[allow(unsafe_code)]
#[path = "concurrency/mutex.rs"]
pub mod mutex;
#[path = "concurrency/task_table.rs"]
pub(crate) mod task_table;
#[allow(unsafe_code)]
#[path = "concurrency/thread.rs"]
pub mod thread;

// ffi/ — marshalling across the C-ABI boundary + libc/fs shims.
#[allow(unsafe_code)]
#[path = "ffi/ffi.rs"]
pub mod ffi;
#[allow(unsafe_code)]
#[path = "ffi/fs_shims.rs"]
pub mod fs_shims;
#[allow(unsafe_code)]
#[path = "ffi/marshal/mod.rs"]
pub mod marshal;

pub mod exception;
#[allow(unsafe_code)]
pub mod simd_dispatch;

/// `#[axle_native]` shims for the root types declared in
/// `runtime/lang.axle` (`Object` / `Throwable` / `Exception`).
#[path = "../native/lang.rs"]
pub mod axle_native_lang;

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

/// Textual LLVM IR of the **native** (Rust) shared-object hot leaves —
/// `axle_shared_free` (+ its inlined `release_weak` / `layout_for`) compiled
/// from `mem/shared_obj.rs` by `build.rs` (`rustc --emit=llvm-ir -O -C
/// panic=abort` for the host target).
///
/// `axle_codegen` folds this into the user module as `available_externally`
/// (target-features stripped) so LLVM **inlines** the `Shared<T>`-drop free
/// path at `-O ≥ 1` — the call that would otherwise cross the opaque
/// `libaxle_runtime.a` boundary on every drop. The staticlib still carries the
/// real definition, so a non-inlined call resolves against it; the
/// `available_externally` import emits no competing symbol.
///
/// Textual IR (not bitcode): inkwell's `parseIR` rejects rustc's bitcode
/// encoding ("Invalid bitcode signature") even at a matching LLVM version,
/// whereas `.ll` round-trips through `create_module_from_ir`. Empty when
/// `build.rs` could not run `rustc` (the merge is then skipped — a perf
/// difference, never a correctness one).
pub static RUNTIME_NATIVE_ALLOC_IR: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/runtime_native_alloc.ll"));

/// Textual LLVM IR of the native owned-string free leaf (`axle_string_free`,
/// from `ffi/marshal/string_free.rs`) — the string counterpart of
/// [`RUNTIME_NATIVE_ALLOC_IR`], folded in the same `available_externally` way
/// so the every-owned-string-drop free path inlines at `-O ≥ 1`. Empty when
/// `build.rs` could not run `rustc`.
pub static RUNTIME_NATIVE_STRING_IR: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/runtime_native_string.ll"));

/// Textual LLVM IR of the native string byte-length leaf
/// (`axle_string_byte_len`, from `ffi/marshal/string_len.rs`) — folded in the
/// same `available_externally` way as [`RUNTIME_NATIVE_ALLOC_IR`] so the O(1)
/// `length`/`byteAt`/`HashMap<string>` header read inlines to a `load` + mask at
/// `-O ≥ 1` instead of an opaque `libaxle_runtime.a` call. Empty when `build.rs`
/// could not run `rustc`.
pub static RUNTIME_NATIVE_STRING_LEN_IR: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/runtime_native_string_len.ll"));
