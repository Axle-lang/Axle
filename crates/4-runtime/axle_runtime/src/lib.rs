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
//! Source files are grouped on disk by subject — under `mem/`, one folder per
//! tier it serves (`arena/`, `shared/`, `heap/`) beside the recyclers those
//! tiers draw from (`recycle/`) and the `--alloc-stats` instrumentation
//! (`stats/`) — then `concurrency/`, `ffi/`, `exception/` and `simd_dispatch/`.
//! A folder holding a `mod.rs` is a module; one without is a basket grouping
//! files declared here. The module **paths** stay flat
//! (`axle_runtime::refcount`, `axle_runtime::marshal`, …) via `#[path]`: those
//! names are referenced from sibling crates and mirrored by FFI symbols, so a
//! file's folder is purely organisational and changes no call site.
//!
//! Hot native leaves are not merely linked: `build.rs` compiles a handful
//! standalone to textual LLVM IR and `RUNTIME_NATIVE_IR` carries the blobs, so
//! `axle_codegen` folds each as `available_externally` and LLVM inlines it at
//! `-O ≥ 2` rather than crossing the opaque archive (host builds only). A leaf
//! stays out when its body would be identical to another's — `mergefunc` cannot
//! alias an `available_externally` definition (`axle_weak_decrement` is the one).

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

// `alloc` named explicitly, though `std` re-exports all of it: `alloc` is the
// half a compiled Axle program keeps (`Vec`, `Box`, `Arc`, on the libc
// allocator installed below), `std` the half it must not carry. The boundary
// is `axle_internal_lint`'s `std-in-runtime-leaf` rule: no module here reaches
// `std::{env, fs, io, net, process, thread, time}`, each of which links the
// panic machinery into every program. The rest of `std` (`cell`, `ptr`,
// `sync`, `collections::HashMap`) stays reachable, which is why this is a lint
// over seven modules and not a `#![no_std]` on the crate.
extern crate alloc;

// mem/ — allocation, reference counting, stack-frame pooling.
//
// The files are grouped on disk by the tier they serve; the `#[path]` below is
// what keeps the module name flat, so a file's folder says where it lives and
// nothing about how it is reached.
/// Counting stand-ins for the libc allocator, reached only when a build was
/// compiled with `--alloc-stats` (which redirects the module's allocator
/// declarations onto them). Linked into every program, called by none of the
/// ordinary ones.
#[allow(unsafe_code)]
#[path = "mem/stats/alloc_stats.rs"]
pub mod alloc_stats;

/// The address tracker the counting shims sit on — double-free detection and
/// the per-call-path memory charge. Private: its surface is the two calls
/// `alloc_stats` makes.
#[path = "mem/stats/alloc_track.rs"]
mod alloc_track;
#[allow(unsafe_code)]
#[path = "mem/arena/mod.rs"]
pub mod arena;
/// Thread-local size-classed block recycler — the mechanism behind
/// `shared_cache` and the string-buffer pool, with no user of its own.
#[allow(unsafe_code)]
#[path = "mem/recycle/block_cache.rs"]
pub(crate) mod block_cache;
/// libc's heap, installed as Rust's — one allocator for the whole
/// process, and the reason a binary's floor is what it is.
#[allow(unsafe_code)]
#[path = "mem/heap/global_alloc.rs"]
pub mod global_alloc;

/// Rust's `Box` / `Vec` / `String` go through libc like Axle's own heap.
/// Two heaps in one process is a mismatched free waiting for a block to
/// cross the FFI boundary, and the default allocator drags std's
/// allocation-failure and panic-reporting path into every binary.
#[global_allocator]
static GLOBAL: global_alloc::LibcAlloc = global_alloc::LibcAlloc;

/// A thread-local value released on demand instead of by a destructor —
/// the carrier every per-thread cache in this crate rides. At the crate root
/// rather than under `mem/`: `concurrency/` reads it too.
#[path = "lazy_slot.rs"]
pub(crate) mod lazy_slot;
#[allow(unsafe_code)]
#[path = "mem/heap/memory.rs"]
pub mod memory;
#[allow(unsafe_code)]
#[path = "mem/shared/refcount.rs"]
pub mod refcount;
/// Thread-local size-classed free-list cache the `shared_obj` alloc/free
/// leaves route through, recycling same-size blocks instead of paying
/// `malloc`/`free` on every `Shared<T>` churn.
#[allow(unsafe_code)]
#[path = "mem/recycle/shared_cache.rs"]
pub mod shared_cache;
/// Shared-object header + free/weak leaves, single-sourced here and folded
/// into user code as inlinable bitcode (see `RUNTIME_NATIVE_IR`).
#[allow(unsafe_code)]
#[path = "mem/shared/shared_obj.rs"]
pub mod shared_obj;
/// Thread-local recycler for the `[ i64 len | bytes | NUL ]` string buffer —
/// the allocation volume of this language, per `tests/bench/alloc-baseline.md`.
#[allow(unsafe_code)]
#[path = "mem/recycle/string_cache.rs"]
pub mod string_cache;
/// What a runtime-spawned thread hands back before it ends — the explicit
/// replacement for the thread-local destructors the linker turns into
/// roots. At the crate root: both execution worlds drain it.
#[path = "thread_teardown.rs"]
pub(crate) mod thread_teardown;

// concurrency/ — threads, coroutines, task handles, mutex.
//
// Same shape: `coro/` and `thread/` group the two execution worlds on disk,
// and the `#[path]` lines keep every module name flat.
#[path = "concurrency/coro/mod.rs"]
pub mod coro;
#[path = "concurrency/coro/round.rs"]
pub(crate) mod coro_round;
#[path = "concurrency/coro/scheduler.rs"]
pub(crate) mod coro_scheduler;
/// The thread-local pool for spawn arguments and coroutine frames — exact-size
/// buckets, distinct from `mem::block_cache`'s size-classed ones.
#[allow(unsafe_code)]
#[path = "concurrency/frame_pool.rs"]
pub(crate) mod frame_pool;
#[allow(unsafe_code)]
#[path = "concurrency/coro/io_poller.rs"]
pub(crate) mod io_poller;
/// The registry behind the language's `synchronized` block — re-entrant, keyed
/// by the lock object, distinct from the `sync::mutex` primitive it sits on.
#[allow(unsafe_code)]
#[path = "concurrency/synchronized.rs"]
pub mod mutex;
/// The single seam between this runtime and the platform's thread API —
/// `std::thread::spawn` is deliberately not used (see the module header).
///
/// Public because the stdlib's natives need it for the same reason the
/// runtime does: a `std::thread::spawn` in `axle_stdlib` is a link edge into
/// `std` from the object every compiled program links, and the seam only
/// removes it if what is on the other side of the boundary can reach it.
#[allow(unsafe_code)]
#[path = "concurrency/thread/os_thread.rs"]
pub mod os_thread;
/// The block a spawn's arguments and a coroutine's frame travel in — owned
/// here rather than by `thread`, because a frame never involves a thread.
#[allow(unsafe_code)]
#[path = "concurrency/thread/spawn_args.rs"]
pub mod spawn_args;
/// The single-threaded latch every thread creator announces through — read
/// by the fast paths that elide synchronisation while no second thread exists.
#[path = "concurrency/thread/spawn_latch.rs"]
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
#[path = "concurrency/thread/mod.rs"]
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
/// `axle_runtime/axle/lang.axle` (`Object` / `Exception`).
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

// `RUNTIME_NATIVE_IR` pairs each native (Rust) hot leaf's name with its
// standalone textual-LLVM-IR blob, compiled standalone by `build.rs` for the
// host target. Textual IR, not bitcode: inkwell's `parseIR` rejects rustc's
// bitcode encoding ("Invalid bitcode signature") even at a matching LLVM
// version, whereas `.ll` round-trips through `create_module_from_ir`.
// `axle_weak_decrement` deliberately stays out — the crate docs state why.
//
// `generate_native_ir_registry` builds the array from `NATIVE_IR_LEAVES`, so
// adding a leaf is a one-line edit there; an entry's bytes are empty when
// `build.rs` could not run `rustc` for it, and that leaf's fold is skipped (a
// perf difference, never a correctness one).
include!(concat!(env!("OUT_DIR"), "/native_ir_registry.rs"));

pub mod profile;
