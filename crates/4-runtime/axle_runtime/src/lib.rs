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

/// The huge tier's threshold, rounding and kernel hints, beneath both the
/// allocator that maps a block and the relocation that moves one.
#[allow(unsafe_code)]
#[path = "mem/heap/huge_pages.rs"]
mod huge_pages;
/// A thread-local value released on demand instead of by a destructor —
/// the carrier every per-thread cache in this crate rides. At the crate root
/// rather than under `mem/`: `concurrency/` reads it too.
#[path = "lazy_slot.rs"]
pub(crate) mod lazy_slot;
/// Grows a huge-tier mapping by moving its pages. Linux only, like the
/// registry it records into.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
#[path = "mem/heap/mapping_move.rs"]
mod mapping_move;
#[allow(unsafe_code)]
#[path = "mem/heap/memory.rs"]
pub mod memory;
/// The live `mmap` blocks of the huge tier. Private: its surface is the
/// record/take pair `memory.rs` calls, and nothing else may name a mapping.
/// Linux only: every other target serves the huge tier from libc and maps nothing.
#[cfg(target_os = "linux")]
#[path = "mem/heap/mmap_registry.rs"]
mod mmap_registry;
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
/// roots. At the crate root: every thread the runtime spawns drains it, whatever
/// it hosts.
#[path = "thread_teardown.rs"]
pub(crate) mod thread_teardown;

// concurrency/ — carriers, stackful tasks, the IO round, threads, locks.
//
// Same shape: the subfolders group by subject on disk, and the `#[path]` lines
// keep every module name flat.
/// The door a task hands a blocking foreign call through: the row it files and
/// the worker pool that runs the call. The completion comes back on the
/// carrier's [`inbox`].
///
/// `pub` because of [`blocker::hand_off_blocking`]: it is what a native of
/// `axle_stdlib` — a blocking socket call, say — reaches with its values in
/// hand, and a `pub(crate)` module would put it out of that reach.
#[path = "concurrency/blocker/mod.rs"]
pub mod blocker;
/// The thread-side loop that runs stackful tasks: what a task hands its context
/// back to, the stacks it returns, and the two entries a program calls to spawn
/// one and to await it.
#[allow(unsafe_code)]
#[path = "concurrency/carrier/mod.rs"]
pub(crate) mod carrier;
/// The rule by which a carrier leaves a published task to a less loaded peer.
#[path = "concurrency/carrier/deference.rs"]
pub(crate) mod carrier_deference;
/// Which carrier — the identity the registry, the deference rule, the peer loop,
/// the injector and a handle's owner tag all name one by, held by none of them.
#[path = "concurrency/carrier/id.rs"]
pub(crate) mod carrier_id;
/// The carriers a program runs on: which ones exist, and where to hand a task
/// so a second one runs it.
///
/// Process-global, and the only thing in this crate that is: a carrier has to
/// be findable by the peer that finished work for it, and the inbox a result is
/// posted on ([`inbox`]) is reached through this table.
#[allow(unsafe_code)]
#[path = "concurrency/carrier/registry.rs"]
pub(crate) mod carrier_registry;
/// The channel a task waits on without blocking the thread it shares: a receive
/// with nothing to take suspends the task and hands control back to its carrier,
/// and so does a send that finds a bounded channel full. Each is what makes the
/// other's parked tasks runnable again.
///
/// A task-side wait, and not a thread park: a parked OS thread stalls every task
/// sharing its carrier, which is what a task must never do.
#[allow(unsafe_code)]
#[path = "concurrency/channel/mod.rs"]
pub mod channel;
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
/// The one door a task handle is minted through, and the table that says which
/// carrier owns it.
///
/// One call, so the counter and the bind cannot come apart: a handle minted
/// without its owner would be a handle no peer could deliver a result for.
#[allow(unsafe_code)]
#[path = "concurrency/task/handle_bind.rs"]
pub(crate) mod handle_bind;
/// Each carrier's inbox: the one door everything it is woken for arrives
/// through — a handoff's completion, a loaned task's result, a wake a peer
/// carried, a nudge — and the park that ends when something does. Below every
/// module that posts to it or drains it.
#[path = "concurrency/inbox/mod.rs"]
pub(crate) mod inbox;
/// The queue a task crosses to a peer on: the block, the carrier whose row it
/// leaves behind, and the nudge to an idle carrier's inbox that wakes it for it.
#[allow(unsafe_code)]
#[path = "concurrency/distribute/injector/mod.rs"]
pub(crate) mod injector;
#[allow(unsafe_code)]
#[path = "concurrency/coro/io_poller.rs"]
pub(crate) mod io_poller;
/// The arm / rearm / disarm contract on **live** handles, driven through a real
/// socket pair — what the module above can only pin against a refused one.
#[cfg(test)]
#[path = "concurrency/coro/io_poller_contract_tests.rs"]
mod io_poller_contract;
/// What a borrowing carrier owes a task's owner: the result, delivered on the
/// owner's [`inbox`], and the settle round that files it there.
#[path = "concurrency/distribute/loan.rs"]
pub(crate) mod loan;
/// The registry behind the language's `synchronized` block — re-entrant, keyed
/// by the lock object, distinct from the `sync::mutex` primitive it sits on.
#[allow(unsafe_code)]
#[path = "concurrency/synchronized.rs"]
pub(crate) mod mutex;
/// The single seam between this runtime and the platform's thread API —
/// `std::thread::spawn` is deliberately not used (see the module header). A leaf
/// of the crate: it imports nothing from the waiting, carrier or task modules.
///
/// Public because the stdlib's natives need it for the same reason the
/// runtime does: a `std::thread::spawn` in `axle_stdlib` is a link edge into
/// `std` from the object every compiled program links, and the seam only
/// removes it if what is on the other side of the boundary can reach it.
#[allow(unsafe_code)]
#[path = "concurrency/thread/os_thread.rs"]
pub mod os_thread;
/// The refusals the concurrency runtime raises, worded once and named by the
/// construct the program wrote.
#[path = "concurrency/refusal.rs"]
pub(crate) mod refusal;
/// The two per-thread cells a coroutine resume reads and a task switch trades —
/// a leaf below both, so neither the coroutine engine nor the task layer names
/// the other for them.
#[path = "concurrency/resume_cells.rs"]
pub(crate) mod resume_cells;
/// What a carrier does with a task's block when the task leaves its stack —
/// file it here, post its result to a peer, or hand the stack back.
#[path = "concurrency/distribute/settle.rs"]
pub(crate) mod settle;
/// The sharding key the runtime's maps share, so two of them cannot disagree
/// about which shard a key belongs to.
#[path = "concurrency/shard.rs"]
pub(crate) mod shard;
/// The block a spawn's arguments and a coroutine's frame travel in — owned
/// here rather than by `thread`, because a frame never involves a thread.
#[allow(unsafe_code)]
#[path = "concurrency/thread/spawn_args.rs"]
pub(crate) mod spawn_args;
/// The single-threaded latch every thread creator announces through — read
/// by the fast paths that elide synchronisation while no second thread exists.
///
/// `pub` for its reader alone: `axle_stdlib`'s handles elide their locks on
/// the same answer. The two moves that write it stay the runtime's.
#[path = "concurrency/thread/spawn_latch.rs"]
pub mod spawn_latch;
/// The stacks a task runs on: reservation, commitment, growth, and the pool
/// that recycles a spent one.
#[allow(unsafe_code)]
#[path = "concurrency/stack/mod.rs"]
pub(crate) mod stack;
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
/// What the runtime holds about a task beyond its stack: the context a switch
/// restores, the identity a diagnostic names, the exception state it parks, and
/// what a fault on its stack means.
#[allow(unsafe_code)]
#[path = "concurrency/task/mod.rs"]
pub(crate) mod task;
/// The task side of the switch: entering a task's stack, parking on the handle
/// it waits for, and handing control back to the carrier that brought it in.
#[allow(unsafe_code)]
#[path = "concurrency/task/side.rs"]
pub(crate) mod task_side;
#[path = "concurrency/task/table.rs"]
pub(crate) mod task_table;
#[allow(unsafe_code)]
#[path = "concurrency/thread/mod.rs"]
pub mod thread;
/// An OS thread as the task table files it: the join handle plus what its end
/// owes a waiting frame and the thread that filed it.
///
/// A module of its own, above `thread` and `task_table` and importing neither:
/// the table holds the handle as a row's payload and the thread module builds it,
/// so a place in either would make the two name each other.
#[path = "concurrency/thread/finish.rs"]
pub(crate) mod thread_finish;
/// The names the runtime gives its own OS threads, each spelled once. A leaf
/// of the crate.
#[path = "concurrency/thread/thread_names.rs"]
pub(crate) mod thread_names;
/// The waiting every blocking primitive of this runtime is built on — a task
/// parks, a plain frame drives its loop — and the lock, semaphore, latch and
/// read-write lock built on it.
///
/// `pub` because `axle_stdlib`'s `ReentrantLock`, `Semaphore`,
/// `CountDownLatch` and `ReadWriteLock` are these types.
#[allow(unsafe_code)]
#[path = "concurrency/wait/mod.rs"]
pub mod wait;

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
/// Thread sleep, taken from the OS for the reason `os_time` is.
///
/// Public because `axle_stdlib`'s `std::sys` sleep native takes
/// [`os_sleep::sleep_millis`] for the reason it takes the clocks of `os_time`.
#[path = "ffi/os_sleep.rs"]
pub mod os_sleep;
/// The wall clock and the monotonic clock, taken from the OS rather than from
/// `std` — the object holding this crate's `extern "C"` entry points names what
/// it calls, and an undefined `std` symbol there is followed by the linker in
/// every program.
///
/// Public because `axle_stdlib`'s `std::sys` clock natives answer the same
/// questions: one implementation behind both surfaces, and one platform seam
/// for `check_platform_cross.sh` to hold.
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
/// The kernel32 calls and constants more than one Windows seam names, declared
/// once so the seams cannot disagree on a signature or a sentinel.
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "ffi/win32.rs"]
pub(crate) mod win32;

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

/// The standing a test thread takes so it never becomes carrier 0.
pub mod test_support;

/// The ignored concurrency fixtures, compiled into the test binary only.
#[cfg(test)]
#[path = "stress/tests.rs"]
mod stress;
