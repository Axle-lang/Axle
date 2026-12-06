# Migrating the runtime and the native stdlib to Axle

**What.** A verdict per Rust file or group in `crates/4-runtime/` and
`crates/5-stdlib/axle_stdlib/native/`: written in Axle now, in Axle once a named
language feature exists, or kept in Rust and why. **Why.** Every Rust native is
a seam the compiler cannot see through and a `std` edge the linker may keep;
moving pure logic to Axle shrinks both, and leaves a small OS seam. **How.** The
verdicts below are read from each file's role and dependencies; a batch is
confirmed by the test that ports its Rust tests to compile-and-run samples
before the file moves.

## The rule that decides a verdict

A file converts when it needs none of: `unsafe` beyond raw-pointer reads and
writes, an atomic on an arbitrary address, a thread-local, a mutable global, a
syscall with no `@link` binding, inline assembly, or a runtime-private type.
Anything else waits for the feature that removes the need, or stays.

What Axle already offers is what the first column of the table below relies on:
`ptr<T>` with `unsafe` reads and writes, `extern "C"` import and export, a
module shipped as bitcode (`lang.axle`, `console.axle`), per-OS ports, and
`vec<T,N>`. See [`README.md`](README.md) for the archives, and
[`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) for the fold that
inlines the hot leaves today.

## Verdict per file or group

| Verdict | Meaning |
|---|---|
| **Now** | no blocking feature; port the tests first |
| **After X** | blocked by the feature named in the last column |
| **Stays** | Rust by construction, reason given |

### Runtime

| Group | Files | Verdict | Blocker or reason |
|---|---|---|---|
| String leaves | `ffi/marshal/string_len.rs`, `byte_at.rs`, `char_count.rs`, `string_clone.rs` | Now | raw header reads; the leaf fold already ships Axle bitcode |
| `string_concat.rs` | `ffi/marshal/string_concat.rs` | Now | codegen owns the symbol; the stdlib native duplicating it goes instead |
| `string_free.rs` | `ffi/marshal/string_free.rs` | After thread-locals | touches the thread-local string recycler |
| Division magic | `strength_reduce.rs` | After widening multiply | needs the high half of a 64-bit product |
| Pure helpers | `hash.rs`, `stackfmt.rs` | Now (`hash` after wrapping `u64`) | arithmetic and buffers; `hash` keeps its dispersion test |
| Diagnostics, halt | `diag.rs`, `halt.rs`, `exception/panic.rs` | Stays | the abort path must not allocate; no "no allocation" mode in Axle |
| Process seams | `ffi/os_time.rs`, `os_sleep.rs`, `os_env.rs` and the folders `ffi/process_args`, `ffi/process_env` | After mutable global | `@link` per OS port; the env lock is an atomic |
| File system | the folder `ffi/fs_shims` | After `u16` buffers (Windows) | Unix half converts; the Windows half builds UTF-16 |
| Printf engine | `ffi/printf.rs`, `stdio_streams.rs` | After C-variadic extern | calls variadic libc |
| SIMD kernels | `simd_dispatch/fma.rs`, `reduce.rs`, `vmath.rs` | After per-function CPU features | selection by CPU level at run time; exactness needs a result corpus |
| CPU selection | `simd_dispatch/cpu_features.rs`, `host/` | Stays | asks the machine running the program |
| Exceptions | `exception/slot.rs`, `registry.rs`, `native_throw.rs`, `payload.rs`, `free.rs`, `stash.rs` | After thread-locals | the slot is a thread-local; the registry holds a lock |
| Recyclers, arena, refcount | the folders `mem/recycle`, `mem/arena` and `mem/shared` | After thread-locals, mutable global, atomics on `ptr`, no-allocation mode | the hottest paths; codegen already emits the atomic refcount, so one side must own the fact |
| Huge tier | `mem/heap/memory.rs`, `mmap_registry.rs`, `mapping_move.rs`, `huge_pages.rs` | Stays | syscalls and allocator bootstrap |
| Global allocator | `mem/heap/global_alloc.rs` | Stays | it is Rust's allocator, gone with the Rust it serves |
| Counters | the folder `mem/stats` | Stays | a test instrument, not a hot path |
| Context switch | the folder `concurrency/stack/switch` | Stays | inline assembly per architecture |
| Stack growth | the stack growth and block files under `concurrency/stack/` | Stays | signals, `sigaltstack`, `mprotect`, vectored handler |
| Parking | the folder `concurrency/sync/platform` | Stays | `futex` and kernel locks |
| Threads | the `os_*` files under `concurrency/thread/` | Stays | `pthread_create`, `CreateThread`; panics are caught at this boundary |
| Scheduler | `concurrency/` outside the seams: wait, channel, task, carrier, coro, inbox, distribute, synchronized | After everything above, and only as one batch | shared task table and internal Rust types |
| Reactor | the `axle_reactor` crate | After thread-locals | one port per OS; the part that talks to the OS lives in the `polling` crate, not here |
| Profiling | the folder `profile` | Stays | absent from a limited build; its per-thread trees are leaked |

### Native stdlib

| Group | Files | Verdict | Blocker or reason |
|---|---|---|---|
| UUID formatting | `native/text/uuid.rs` | Now | hex loop over 16 bytes; the draw stays native behind one entropy door |
| PRNG arithmetic | `native/numeric/random.rs` | Now for the math, after mutable global for the shared generator | wrapping `u64` |
| Text formatting | `native/text/text.rs`: decimal, repeat, `parseBool` | Now | repeat wants a string build-in-place primitive to keep its copy count |
| Integer parsing | `native/text/text.rs`: `parseI32/I64/U32/U64` | After checked arithmetic | overflow refusal |
| Float text | `native/text/text.rs` `parseF64`, `__f64ToString`, `native/text/json.rs` | Stays | correct rounding and shortest round-trip |
| Regex | `native/text/regex.rs` | Stays (engine) | the wrapper could move once a matcher owns its engine |
| Handles | `native/handles.rs` | Stays | the box-address scheme needs the generation design first |
| Logging | `native/system/log.rs` | Now for formatting, after mutable global for the level cell | one native write door |
| Atomic cells | `native/concurrent/atomics.rs` | Delete after the bound symbol is checked | codegen lowers the stdlib cells to hardware atomics |
| Locks, latch, channels, waiting | the folder `native/concurrent` | After thread-locals | parking state lives in the runtime task table |
| Net, subprocess, sys | the folders `native/net` and `native/sys` | Stays for now | struct and out-pointer FFI maturity; `posix_spawn` actions, Winsock setup |
| Math factory | `native/numeric/math.rs` | Stays | four-line constructor factory the symbol table requires |

## Missing language features

Each row blocks at least one verdict above and has a ledger entry.

| Feature | Blocks | State |
|---|---|---|
| Mutable global state | PRNG cell, log level, every registry and counter | no write form for a `static` field |
| Thread-local variable | exception slot, recyclers, arena, scheduler, reactor queue, `no_std` | none; codegen-emitted thread-local globals reached by address is the alternative |
| Atomics on an arbitrary `ptr<T>` with ordering | refcount, locks, mailbox, registries | only the stdlib cell methods lower to atomics |
| No-allocation mode for allocator code | arena, recyclers | ownership passes apply to the code under the allocator |
| Widening multiply or `u128` | `strength_reduce.rs` | none |
| String build-in-place | repeat, formatting | none |
| C-variadic `extern` | printf engine | not found in the interop docs |
| `u16` raw buffers | Windows file system | none |
| Per-function CPU feature set | SIMD kernels | none |
| Host import outside libc | wasm port | `@link(symbol)` names a symbol only |
| Single source for a shared struct layout | any struct read by both sides | hand-written `offset_of!` checks |

Inline assembly stays out of the language: the context switch is the minimal
OS seam.

## Reducing `std::` to `core::` and `alloc::`

The runtime's production `std` edges are mostly `core` items in disguise. Each
row is one commit; none moves the binary floor alone, which waits for the last
`std` edge to go.

The `axle_runtime` and `axle_reactor` sources already spell the `core::` rows and
the `alloc::` rows for `Arc`, `Weak`, `VecDeque`, `BTreeMap` and `Vec` that way,
where the use is a whole-line import. What they still name from `std` is the
rest of the table: the `HashMap` / `HashSet` tables, `catch_unwind`, the one
`std::sync::Mutex` in `mem/heap/mmap_registry.rs`, the
`std::alloc::{alloc, dealloc, handle_alloc_error}` calls of the arena and the
block caches, and `Arc` in `axle_reactor`, whose crate root has no
`extern crate alloc`.

| Spelled in `std` | Becomes | Where, for example |
|---|---|---|
| `std::cell`, `std::ptr`, `std::mem`, `std::slice`, `std::str` | `core::` | `lazy_slot.rs`, `mem/heap/global_alloc.rs`, `ffi/marshal/mod.rs`, `exception/slot.rs` |
| `std::alloc::{GlobalAlloc, Layout}` | `core::alloc` | `mem/heap/global_alloc.rs`, `mem/shared/shared_obj.rs` |
| `std::ffi::{CStr, c_char, c_int, c_void}`, `std::os::raw` | `core::ffi` | `exception/native_throw.rs`, `ffi/printf.rs` |
| `std::fmt`, `std::sync::atomic`, `std::time::Duration` | `core::` | `native/handles.rs`, `native/net/async_ops.rs`, `native/net/connect.rs` |
| `std::mem::offset_of!` | `core::mem::offset_of!` | `exception/payload.rs` |
| `std::sync::{Arc, Weak}` | `alloc::sync` | `native/concurrent/`, `native/net/`, `concurrency/synchronized/registry.rs` |
| `std::collections::{BTreeMap, VecDeque}` | `alloc::collections` | `native/sys/sys.rs`, `concurrency/wait/list.rs` |
| `std::borrow::Cow`, `std::ffi::CString` | `alloc::` | `ffi/printf.rs`, `native/sys/subprocess/spawn/` |
| `std::sync::{Mutex, OnceLock}` | the runtime's `sync::Mutex` over a `static` | `native/sys/subprocess/spawn/sys_windows.rs` |
| `std::time::Instant` | the runtime's monotonic clock seam | `native/net/sys/blocking_wait.rs` |
| `std::collections::HashMap` (diagnostic tables) | `alloc::collections::BTreeMap` where an address key is enough | `mem/stats/alloc_track.rs` |
| `std::panic::catch_unwind` | none: no `core` equivalent | thread and carrier entry points |
| `std::sync::RwLock` | a runtime read-write lock over `sync::Mutex` | `exception/registry.rs` |

`axle_tls` is a leaf over `rustls` and keeps `std` by design. The panic
reporter leaves a binary only when the archives are `no_std`; that requires a
decision on thread-locals first, which is why they head the order below.

## Order of migration

1. **The proof harness.** Baseline benches, an IR lock on what generated code
   calls, the allocation-balance sweep, a comparison of the exported symbol
   set before and after, and the Rust tests ported to samples.
2. **Mechanical `std` to `core`/`alloc`**, one commit per row of the table
   above, plus one mutex policy for process-global state.
3. **Pure leaves in Axle**: string header reads, UUID and decimal formatting,
   the PRNG arithmetic, `hash` once wrapping `u64` is checked.
4. **Language decisions, settled together**: mutable global, thread-local,
   atomics on `ptr<T>`, no-allocation mode. They unblock everything below.
5. **OS shims over `@link`**, one port per OS: process seams, file system,
   then the printf engine.
6. **SIMD kernels, then exceptions.**
7. **Allocation** (arena, recyclers, refcount), measured against the arena
   micro-benchmark.
8. **The reactor**, epoll and kqueue first, completion ports last.
9. **The scheduler**, only if a reason appears.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Per-file verdicts | Read from roles and dependencies, not from every body | The test of each batch confirms or reverses a verdict |
| Whether the stdlib atomic natives are reachable | Unchecked | Read the bound symbol at `-O 0` and `-O 2` before deleting |
| Linking `rustls` without `std` | Unverified | The last batch, with `ring` |
| Cost of codegen-emitted thread-locals on the exception poll | Unmeasured | Decided before the allocator batch |
