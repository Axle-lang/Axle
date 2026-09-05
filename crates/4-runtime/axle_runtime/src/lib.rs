//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_stdlib_macros (L3), axle_common (L1).
//!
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

/// The IO reactor, linked into this crate's **test binary** only.
///
/// Production reaches it by C symbol (see [`io_poller`]), which is what keeps
/// `polling` — and through it `std` — out of this crate's dependency graph and
/// out of every program the compiler links. A test binary has no compiler to
/// put the archive on its link line, so it names the crate here instead: as
/// `_`, because nothing is imported from it, and without this line rustc drops
/// an rlib no Rust item references and the `axle_reactor_*` symbols go
/// undefined.
#[cfg(test)]
extern crate axle_reactor as _;

// `alloc` named explicitly, though `std` re-exports all of it today. The
// distinction is the whole trajectory of this crate: `alloc` is the half a
// compiled Axle program keeps — `Vec`, `Box`, `Arc`, on the libc allocator
// installed below — and `std` is the half it must not carry. Spelling the
// paths `alloc::` now means the eventual `#![no_std]` is a line in this file
// and not a sweep over every module.
extern crate alloc;

// mem/ — allocation, reference counting, stack-frame pooling.
/// Counting stand-ins for the libc allocator, reached only when a build was
/// compiled with `--alloc-stats` (which redirects the module's allocator
/// declarations onto them). Linked into every program, called by none of the
/// ordinary ones.
#[allow(unsafe_code)]
#[path = "mem/alloc_stats.rs"]
pub mod alloc_stats;

/// The address tracker the counting shims sit on — double-free detection and
/// the per-call-path memory charge. Private: its surface is the two calls
/// `alloc_stats` makes.
#[path = "mem/alloc_track.rs"]
mod alloc_track;
#[allow(unsafe_code)]
#[path = "mem/arena/mod.rs"]
pub mod arena;
/// Thread-local size-classed block recycler — the mechanism behind
/// `shared_cache` and the string-buffer pool, with no user of its own.
#[allow(unsafe_code)]
#[path = "mem/block_cache.rs"]
pub(crate) mod block_cache;
#[allow(unsafe_code)]
#[path = "mem/frame_pool.rs"]
pub(crate) mod frame_pool;
/// libc's heap, installed as Rust's — one allocator for the whole
/// process, and the reason a binary's floor is what it is.
#[allow(unsafe_code)]
#[path = "mem/global_alloc.rs"]
pub mod global_alloc;

/// Rust's `Box` / `Vec` / `String` go through libc like Axle's own heap.
/// Two heaps in one process is a mismatched free waiting for a block to
/// cross the FFI boundary, and the default allocator drags std's
/// allocation-failure and panic-reporting path into every binary.
#[global_allocator]
static GLOBAL: global_alloc::LibcAlloc = global_alloc::LibcAlloc;

/// A thread-local value released on demand instead of by a destructor —
/// the carrier every per-thread cache in this crate rides.
#[path = "mem/lazy_slot.rs"]
pub(crate) mod lazy_slot;
#[allow(unsafe_code)]
#[path = "mem/memory.rs"]
pub mod memory;
#[allow(unsafe_code)]
#[path = "mem/refcount.rs"]
pub mod refcount;
/// Thread-local size-classed free-list cache the `shared_obj` alloc/free
/// leaves route through, recycling same-size blocks instead of paying
/// `malloc`/`free` on every `Shared<T>` churn.
#[allow(unsafe_code)]
#[path = "mem/shared_cache.rs"]
pub mod shared_cache;
/// Shared-object header + free/weak leaves, single-sourced here and folded
/// into user code as inlinable bitcode (see `RUNTIME_NATIVE_IR`).
#[allow(unsafe_code)]
#[path = "mem/shared_obj.rs"]
pub mod shared_obj;
/// Thread-local recycler for the `[ i64 len | bytes | NUL ]` string buffer —
/// the allocation volume of this language, per `tests/bench/alloc-baseline.md`.
#[allow(unsafe_code)]
#[path = "mem/string_cache.rs"]
pub mod string_cache;
/// What a runtime-spawned thread hands back before it ends — the explicit
/// replacement for the thread-local destructors the linker turns into
/// roots.
#[path = "mem/thread_teardown.rs"]
pub(crate) mod thread_teardown;

// concurrency/ — threads, coroutines, task handles, mutex.
#[path = "concurrency/coro/mod.rs"]
pub mod coro;
#[path = "concurrency/coro_round.rs"]
pub(crate) mod coro_round;
#[path = "concurrency/coro_scheduler.rs"]
pub(crate) mod coro_scheduler;
#[allow(unsafe_code)]
#[path = "concurrency/io_poller.rs"]
pub(crate) mod io_poller;
#[allow(unsafe_code)]
#[path = "concurrency/mutex.rs"]
pub mod mutex;
/// The single seam between this runtime and the platform's thread API —
/// `std::thread::spawn` is deliberately not used (see the module header).
///
/// Public because the stdlib's natives need it for the same reason the
/// runtime does: a `std::thread::spawn` in `axle_stdlib` is a link edge into
/// `std` from the object every compiled program links, and the seam only
/// removes it if what is on the other side of the boundary can reach it.
#[allow(unsafe_code)]
#[path = "concurrency/os_thread.rs"]
pub mod os_thread;
/// The block a spawn's arguments and a coroutine's frame travel in — owned
/// here rather than by `thread`, because a frame never involves a thread.
#[allow(unsafe_code)]
#[path = "concurrency/spawn_args.rs"]
pub mod spawn_args;
/// The single-threaded latch every thread creator announces through — read
/// by the fast paths that elide synchronisation while no second thread exists.
#[path = "concurrency/spawn_latch.rs"]
pub(crate) mod spawn_latch;
/// The locks this runtime and the stdlib are built on — a futex on unix, an
/// `SRWLOCK` on Windows, and const-constructible, so a registry can be a
/// `static` with no first-use gate.
///
/// `pub` because `axle_stdlib`'s natives take them too. That is not a
/// convenience: a second lock implementation in the archive set means a second
/// crate reaching `std`, and `std`'s own `Mutex` is reached through a
/// first-use gate that drags its `Once`, its poisoning path and the panic
/// printer behind it into every compiled program.
#[allow(unsafe_code)]
#[path = "concurrency/sync/mod.rs"]
pub mod sync;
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
#[path = "ffi/fs_shims/mod.rs"]
pub mod fs_shims;
#[allow(unsafe_code)]
#[path = "ffi/marshal/mod.rs"]
pub mod marshal;
/// Environment-variable lookup, taken from the OS rather than from `std` —
/// one seam for the whole crate, for the same reason `os_time` is one.
#[path = "ffi/os_env.rs"]
pub(crate) mod os_env;
/// The wall clock, the monotonic clock and the thread sleep, taken from the
/// OS rather than from `std` — the object holding this crate's `extern "C"`
/// entry points names what it calls, and an undefined `std` symbol there is
/// followed by the linker in every program.
///
/// Public because `axle_stdlib`'s `std::sys` clock natives answer the same
/// three questions: one implementation behind both surfaces, and one platform
/// seam for `check_platform_cross.sh` to hold.
#[path = "ffi/os_time.rs"]
pub mod os_time;
/// The `printf` / `eprintf` families and the format interpolation
/// behind them — the destination of every compiled `println`.
#[path = "ffi/printf.rs"]
pub mod printf;
/// The command line this process was started with, taken from the platform
/// rather than from `std::env::args` — one seam for the whole workspace, for
/// the same reason `os_time` is one.
#[allow(unsafe_code)]
#[path = "ffi/process_args/mod.rs"]
pub mod process_args;
/// The process environment as the *language* exposes it — arbitrary names, a
/// reader and a writer, for `axle_stdlib`'s `std/sys/process` env surface.
///
/// Separate from [`os_env`], whose bounded, primed contract is what makes it
/// sound without a lock; this one earns the same property from the write
/// latch instead. The module header argues both.
#[allow(unsafe_code)]
#[path = "ffi/process_env/mod.rs"]
pub mod process_env;

/// Shared "stderr-then-abort" diagnostic primitives for `extern "C"` entry
/// points — see [`diag::diag_eprint`] / [`diag::abort_with_diag`].
///
/// `pub` for [`diag::eprint_bytes`] alone: it is the crate's one write to
/// libc's stderr, and `axle_stdlib`'s logger takes it rather than
/// `std::io::stderr()`, whose thread-local destructor the linker keeps as a
/// root into `std`'s panic printer.
pub mod diag;

/// The two early stops, `abort` and `exit`, spelled on libc so that neither
/// links `std`'s panic printer into every compiled program.
#[allow(unsafe_code)]
pub(crate) mod halt;
/// The hasher every `HashMap` in this crate is built on — seedless, and the
/// module says under what condition that stays sound.
pub(crate) mod hash;
/// Formatting into a fixed stack buffer — what this crate reaches for instead
/// of `format!`, whose symbol the linker follows into `alloc` and `std`.
pub(crate) mod stackfmt;

pub mod exception;
/// Facts about the machine running the program — the ones a compile-time
/// constant would get wrong because they belong to the host, not the build.
#[allow(unsafe_code)]
pub mod host;
#[allow(unsafe_code)]
pub mod simd_dispatch;
pub mod strength_reduce;

/// `#[axle_native]` shims for the root types declared in
/// `runtime/lang.axle` (`Object` / `Exception`).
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

// `RUNTIME_NATIVE_IR` (the doc comment on the generated item below covers its
// contract) pairs each native (Rust) hot leaf's name with its standalone
// textual-LLVM-IR blob: `axle_shared_free` / `axle_shared_downgrade` /
// `axle_weak_upgrade` (`mem/shared_obj.rs`), `axle_string_free`
// (`ffi/marshal/string_free.rs`), `axle_string_byte_len`
// (`ffi/marshal/string_len.rs`) and `axle_string_byte_at`
// (`ffi/marshal/byte_at.rs`) — each compiled standalone by `build.rs`
// (`rustc --emit=llvm-ir -O -C panic=abort` for the host target).
// `axle_weak_decrement` (`mem/refcount.rs`) deliberately stays out: stripped
// of debug assertions its body is byte-identical to `axle_shared_free`'s, and
// folding both in would let `-O ≥ 2`'s `mergefunc` pass try to alias one to
// the other — invalid IR, since `available_externally` is not an alias-able
// definition (see `shared_obj`'s module doc).
//
// `axle_codegen` folds every entry into the user module as
// `available_externally` (target-features stripped) in **one**
// `Compiler::with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)` call, so
// LLVM **inlines** each leaf at `-O ≥ 1` instead of crossing the opaque
// `libaxle_runtime.a` boundary. The staticlib still carries the real
// definitions, so a non-inlined call resolves against it; the
// `available_externally` import emits no competing symbol.
//
// Textual IR (not bitcode): inkwell's `parseIR` rejects rustc's bitcode
// encoding ("Invalid bitcode signature") even at a matching LLVM version,
// whereas `.ll` round-trips through `create_module_from_ir`. An entry's bytes
// are empty when `build.rs` could not run `rustc` for it (that one leaf's
// fold is then skipped — a perf difference, never a correctness one).
//
// Generated by `build.rs` (`generate_native_ir_registry`) from its
// `NATIVE_IR_LEAVES` list — adding a leaf is a one-line edit there; this
// array and its `include_bytes!`s follow without a second edit here.
include!(concat!(env!("OUT_DIR"), "/native_ir_registry.rs"));

pub mod profile;
