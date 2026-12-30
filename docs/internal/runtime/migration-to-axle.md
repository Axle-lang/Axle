# Migrating the runtime and the native stdlib to Axle

**What.** A verdict per Rust file or group in `crates/4-runtime/` and `crates/5-stdlib/axle_stdlib/native/`: written in Axle now, in Axle once a named language feature exists, or kept in Rust and why.

**Why.** Every Rust native is a seam the compiler cannot see through and a `std` edge the linker may keep. Moving pure logic to Axle shrinks both and leaves a small OS seam.

**How to read it.** The verdicts come from each file's role and dependencies. A batch is confirmed by porting its Rust tests to compile-and-run samples before the file moves.

| Question | Section |
|---|---|
| Can this file convert? | [The rule](#the-rule-that-decides-a-verdict), [verdicts](#verdict-per-file-or-group) |
| What blocks it? | [Missing language features](#missing-language-features) |
| Which `std` edges remain? | [Reducing `std::`](#reducing-std-to-core-and-alloc) |
| What goes first? | [Order of migration](#order-of-migration) |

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
| Whole-pool arena entry points | `mem/arena/legacy.rs` | Delete after a caller check | no compiled program calls them; `axle_arena_allocate` bumps a cursor the inlined fast path never reads, so a caller mixing the two allocates over live frames |
| `string_free.rs` | `ffi/marshal/string_free.rs` | After thread-locals | touches the thread-local string recycler |
| Division magic | `strength_reduce.rs` | After widening multiply | needs the high half of a 64-bit product |
| Pure helpers | `hash.rs`, `stackfmt.rs` | Now (`hash` after wrapping `u64`) | arithmetic and buffers; `hash` keeps its dispersion test |
| Diagnostics, halt | `diag.rs`, `halt.rs`, `exception/panic.rs` | Stays | the abort path must not allocate; no "no allocation" mode in Axle |
| Process seams | `ffi/os_time.rs`, `os_sleep.rs`, `os_env.rs` and the folders `ffi/process_args`, `ffi/process_env` | After mutable global | `@link` per OS port; the env lock is an atomic |
| File system | the folder `ffi/fs_shims` | After `u16` buffers (Windows) | Unix half converts; the Windows half builds UTF-16 |
| Printf engine | `ffi/printf.rs`, `stdio_streams.rs` | After C-variadic extern | calls variadic libc |
| SIMD kernels | `simd_dispatch/fma.rs`, `fused_f32.rs`, `vmath.rs` | After per-function CPU features | selection by CPU level at run time; exactness needs a result corpus |
| CPU selection | `simd_dispatch/cpu_features.rs`, `host/` | Stays | asks the machine running the program |
| Exceptions | `exception/slot.rs`, `registry.rs`, `native_throw.rs`, `payload.rs`, `free.rs`, `stash.rs` | After thread-locals | the slot is a thread-local; the registry holds a lock |
| Recyclers, arena, refcount | the folders `mem/recycle`, `mem/arena` and `mem/shared` | After thread-locals, mutable global, atomics on `ptr`, no-allocation mode | the hottest paths; codegen already emits the atomic refcount, so one side must own the fact |
| Huge tier | `mem/heap/memory.rs`, `mmap_registry.rs`, `mapping_move.rs`, `huge_pages.rs` | Stays | syscalls and allocator bootstrap |
| Global allocator | `mem/heap/global_alloc.rs` | Stays | it is Rust's allocator, gone with the Rust it serves |
| Counters | the folder `mem/stats` | Stays | a test instrument, not a hot path |
| Context switch | the folder `concurrency/stack/switch` | Stays | inline assembly per architecture |
| Stack growth | the stack growth and block files under `concurrency/stack/` | Stays | signals, `sigaltstack`, `mprotect`, vectored handler |
| Parking | the folder `concurrency/sync/platform` | Stays | `futex` and kernel locks |
| Threads | the `os_*` files under `concurrency/thread/` | Stays | `pthread_create`, `CreateThread`; panics are caught at this boundary (see the catch boundaries below) |
| Scheduler | `concurrency/` outside the seams: wait, channel, task, carrier, coro, inbox, distribute, synchronized | After everything above, and only as one batch | shared task table and internal Rust types |
| Reactor | the `axle_reactor` crate | After thread-locals | one port per OS; the part that talks to the OS lives in the `polling` crate, not here |
| Profiling | the folder `profile` | Stays | absent from a limited build; its per-thread trees are leaked |

### Native stdlib

| Group | Files | Verdict | Blocker or reason |
|---|---|---|---|
| UUID formatting | `native/text/uuid.rs` | Now | hex loop over 16 bytes; the draw stays native behind one entropy door, which does not exist yet: `uuid.rs`, `random.rs` and the hash key each hold their own fallback |
| PRNG arithmetic | `native/numeric/random.rs` | Now for the math, after mutable global for the shared generator | wrapping `u64` |
| Decimal text | `native/text/text.rs` `__txtFormatDecimal` | Delete after rerouting | `StringBuilder._writeI64` already formats an `i64` in Axle, `i64::MIN` included, but `i64ToString`, `__i64ToString` and `__i32ToString` still call the native |
| Text formatting | `native/text/text.rs`: repeat, `parseBool` | Now | repeat wants a string build-in-place primitive to keep its copy count |
| Integer parsing | `native/text/text.rs`: `parseI32/I64/U32/U64` | After checked arithmetic | overflow refusal; the refusal text moves to one factory and echoes a bounded prefix of the input |
| Address text | `native/net/addr.rs` IPv6 group parse and format | Now | byte arithmetic over `u8[]`; the port range check converts with it, the socket calls stay |
| Property table | `native/sys/sys.rs` property table | After mutable global | a process-wide table; the surface cannot tell an unset key from an empty value |
| Float text | `native/text/text.rs` `parseF64`, `__f64ToString`, `native/text/json.rs` | Stays | correct rounding and shortest round-trip |
| Regex | `native/text/regex.rs` | Stays (engine) | the wrapper could move once a matcher owns its engine |
| Handles | `native/handles.rs` | Stays | the box-address scheme needs the generation design first |
| Logging | `native/system/log.rs` | Now for formatting, after mutable global for the level cell | one native write door |
| Atomic cells | `native/concurrent/atomics.rs` | Delete after the bound symbol is checked | codegen lowers the stdlib cells to hardware atomics |
| Locks, latch, channels, waiting | the folder `native/concurrent` | After thread-locals | parking state lives in the runtime task table |
| Net, subprocess, sys | the folders `native/net` and `native/sys` | Stays in Rust | struct and out-pointer FFI maturity; `posix_spawn` actions, Winsock setup |
| Math factory | `native/numeric/math.rs` | Stays until sema changes | sema asks for a `_new` symbol for every class it calls a static method of; dropping that demand for a static-only class deletes the file, with no Axle feature involved |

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
| A way for the runtime to call Axle code | every pure runtime leaf (decoders, injector predicates, hash fold, printf scanner, profile dump) | a Rust runtime function cannot call an Axle function, so a converted leaf is reachable only from generated code |
| `i32` bit-reverse and rotate, a float to integer bit cast, a string to pointer decay | bit tricks and byte-exact writes in the stdlib | none; each is worked around in the stdlib today |
| Checked integer arithmetic with a refusal value | integer parsing | the digit loop needs a multiply that reports overflow |
| A non-unwinding catch boundary | thread, offload and scheduler entry points | `catch_unwind` has no `core` form |

Inline assembly stays out of the language: the context switch is the minimal
OS seam.

## Reducing `std::` to `core::` and `alloc::`

The runtime's production `std` edges are mostly `core` items in disguise. Each
row is one commit; none moves the binary floor alone, which waits for the last
`std` edge to go.

The sources carry both spellings today: some files already import the `core::`
and `alloc::` form, others still name `std` for the same item (`Arc` is spelled
both ways across the runtime and the natives). A grep over production code, with
the `#[cfg(test)]` tail cut, is the live state; this table is the target. The
rows with no `core` form are the `HashMap` / `HashSet` tables, `catch_unwind`,
the one `std::sync::Mutex` in `mem/heap/mmap_registry.rs` and `Arc` in
`axle_reactor`, whose crate root has no `extern crate alloc`.

| Spelled in `std` | Becomes | Where, for example |
|---|---|---|
| `std::cell`, `std::ptr`, `std::mem`, `std::slice`, `std::str` | `core::` | `mem/heap/memory.rs`, `mem/heap/huge_pages.rs`, `concurrency/thread/os_sys_unix.rs` |
| `std::alloc::{GlobalAlloc, Layout}` | `core::alloc` | `mem/heap/global_alloc.rs`, `mem/arena/legacy.rs` |
| `std::ffi::{CStr, c_char, c_int, c_void}`, `std::os::raw` | `core::ffi` | `mem/heap/global_alloc.rs`, `native/net/sys/mod.rs`, `native/sys/subprocess/spawn/sys_unix/` |
| `std::fmt`, `std::sync::atomic`, `std::time::Duration` | `core::` | `native/net/loopback.rs` |
| `std::mem::offset_of!` | `core::mem::offset_of!` | `exception/payload.rs` |
| `std::sync::{Arc, Weak}` | `alloc::sync` | `native/concurrent/`, `native/net/` |
| `std::collections::{BTreeMap, VecDeque}` | `alloc::collections` | `native/sys/sys.rs`, `concurrency/wait/list.rs` |
| `std::borrow::Cow`, `std::ffi::CString` | `alloc::` | `native/sys/subprocess/spawn/sys_unix/` |
| `std::sync::{Mutex, OnceLock}` | the runtime's `sync::Mutex` over a `static` | `native/sys/subprocess/spawn/sys_windows.rs` |
| `std::time::Instant` | the runtime's monotonic clock seam | `native/net/sys/blocking_wait.rs`, `native/net/connect.rs` |
| `std::collections::HashMap` (diagnostic tables) | `alloc::collections::BTreeMap` where an address key is enough | `mem/stats/alloc_track.rs` |
| `std::collections::HashMap` with an explicit hasher | `hashbrown` (`no_std`), or `BTreeMap` where order is never hashed | `exception/registry.rs`, `concurrency/synchronized/registry.rs`, `concurrency/coro/io_abandon.rs`, `concurrency/distribute/loan.rs`, `axle_reactor/src/waiters.rs` |
| `std::panic::AssertUnwindSafe` | `core::panic::AssertUnwindSafe` | the three catch boundaries below |
| `std::panic::catch_unwind` | none: no `core` equivalent | thread and carrier entry points |

`axle_tls` is a leaf over `rustls` and keeps `std` by design; its handle table
still pays an entropy read and SipHash per map for keys that are sequential
ids, which the runtime's seedless hasher avoids. The panic reporter leaves a
binary only when the archives are `no_std`; that requires a decision on
thread-locals first, which is why they head the order below.

### Catch boundaries

`catch_unwind` is the one `std` edge with no substitute, and three production
sites hold it. They are the set that must move to a non-unwinding boundary
before the archives can drop `std`.

| Site | What it catches |
|---|---|
| `concurrency/thread/os_thread.rs` | a panicking thread body and its end hook |
| `concurrency/coro/offload/pool.rs` | a panicking offloaded job |
| `concurrency/coro/scheduler/capture.rs` | a panic raised while an I/O completion runs |

## Order of migration

1. **The proof harness.** Baseline benches, an IR lock on what generated code
   calls, the allocation-balance sweep, a comparison of the exported symbol
   set before and after, and the Rust tests ported to samples.
2. **Mechanical `std` to `core`/`alloc`**, one commit per row of the table
   above, plus one mutex policy for process-global state.
   Delete the duplicates first: the decimal native, the second string concat,
   the atomic natives once their bound symbol is checked, the whole-pool arena
   entry points once their callers are checked.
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
| Files with no verdict read yet | `native/net` beyond the address, read and async read paths, `native/sys/subprocess.rs`, `native/text/regex.rs`, `native/concurrent` locks and channels, `ffi/printf.rs`, `ffi/fs_shims`, `axle_reactor/src/queue.rs` | Their rows above come from the file's role; read the body before the batch |
| Linking `rustls` without `std` | Unverified | The last batch, with `ring` |
| Cost of codegen-emitted thread-locals on the exception poll | Unmeasured | Decided before the allocator batch |
