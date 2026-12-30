# runtime — the pre-loaded `.axle` modules and `libaxle_runtime.a`

**What.** "The runtime" names two things: the `.axle` modules loaded before any `std/*` module, and the Rust crate that becomes `libaxle_runtime.a`.

**Why.** A compiled program needs allocators, reference counts, a carrier pool, exception dispatch and FFI marshalling at run time, without dragging in the whole `std` of the build host.

**How to read it.** Start from the question below. Codegen emits calls to `__axle_*` symbols and the linker resolves them against the static libraries.

## Start from the question

| Question | Page |
|---|---|
| What are `print`, `println`, `eprintln`, `class Console`? | [`console.md`](console.md) |
| Where do `Object`, `Exception`, `Closeable` come from? | [`lang.md`](lang.md) |
| Which runtime module allocates or frees (arena, `Shared<T>`, strings, huge buffers)? | [`modules/memory.md`](modules/memory.md) |
| How do tasks, carriers, threads, waits and locks work? | [`modules/concurrency.md`](modules/concurrency.md) |
| How do a string cross the C boundary and an exception travel? | [`modules/ffi-and-exceptions.md`](modules/ffi-and-exceptions.md) |
| Why is a runtime leaf inlined into user code, or not? | [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) |
| Which Rust files can become Axle, and what blocks the rest? | [`migration-to-axle.md`](migration-to-axle.md) |
| How is a SIMD kernel picked for the running CPU? | [`../simd/cpu-dispatch.md`](../simd/cpu-dispatch.md) |

## In the code

| Step or question | File | Entry point |
|---|---|---|
| Module wiring, flat module names | `crates/4-runtime/axle_runtime/src/lib.rs` | the `#[path]` lines |
| Blobs handed to the compiler | `crates/4-runtime/axle_runtime/src/embedded.rs` | `RUNTIME_BITCODE`, `RUNTIME_METADATA` |
| The pre-loaded `.axle` classes | `crates/4-runtime/axle_runtime/axle/` | `lang.axle`, `console.axle` |
| Symbol names the compiler calls | `crates/0-base/axle_common/src/abi/` | one submodule per family |
| Host probes | `crates/4-runtime/axle_runtime/src/host/` | `llc.rs`, `cpu_count.rs` (helpers `cache_query.rs`, `largest_cache.rs`) |

## The `.axle` side of the runtime

| Fact | Detail |
|---|---|
| Source | `crates/4-runtime/axle_runtime/axle/` |
| Load order | **before** any `std/*`, so the exception subclasses in `crates/5-stdlib/axle_stdlib/axle/lang/lang.axle` can extend `Exception` |
| Import | auto-imported through `crates/5-stdlib/axle_stdlib/axle/prelude.toml`; user code needs no `use` |

## The Rust side: `libaxle_runtime.a`

`axle_runtime` produces `libaxle_runtime.a`, statically linked into every user binary by `axle_link`.

```text
crates/4-runtime/axle_runtime/src/
├── lib.rs           wiring; #[path] maps mem/, concurrency/ and ffi/ to flat names
├── embedded.rs      the runtime bitcode, its metadata and the native-IR leaf registries
├── mem/             arena, shared (refcount), heap (huge tier), recycle, stats
├── concurrency/     carrier, stack, task, thread, coro, sync, wait, channel, ...
├── ffi/             printf, marshal, the os_* seams, process_*, fs_shims
├── exception/       slot, registry, native_throw, payload, free, stash, panic, verbose
├── host/            cpu_count, llc, cache_query, largest_cache
├── profile/         the call tree, its per-thread registry, the hooks, the dump,
│                    the interrupt and stop-signal plumbing
├── simd_dispatch/   CPU multi-version kernels
└── diag, halt, hash, lazy_slot, stackfmt, strength_reduce, thread_teardown
```

`stress/` and `test_support.rs` serve the test binaries only.

| Page | Modules it documents |
|---|---|
| [`modules/memory.md`](modules/memory.md) | `arena`, `refcount` + `shared_obj`, `memory` (huge tier), `block_cache`, `shared_cache`, `string_cache`, `frame_pool`, `alloc_stats` |
| [`modules/concurrency.md`](modules/concurrency.md) | `carrier` + `carrier_registry`, `carrier_deference`, `injector`, `loan`, `settle`; `stack/`, `task/`, `task_side`, `task_table`; `thread`, `inbox/`, `blocker/`, `wait/`, `channel/`; `coro/` (with `scheduler`, `round`), `io_poller`, `mutex` (`synchronized`), `sync/` |
| [`modules/ffi-and-exceptions.md`](modules/ffi-and-exceptions.md) | `ffi` + `marshal/`, `fs_shims/`, `exception/`, `diag` |
| [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) | which hot leaves are folded into user code, and why the fold stops where it does |

`simd_dispatch/` belongs to the SIMD pages ([`../simd/cpu-dispatch.md`](../simd/cpu-dispatch.md)).

## `host/`: facts about the machine running the program

**A fact about the running machine is asked at run time.** A compile-time constant would describe the machine that built the program.

| Probe | Entry | Used for |
|---|---|---|
| Last-level cache size | `__axle_llc_bytes()` (`host/llc.rs`) | the size test guarding a gather prefetch |
| Usable CPU threads | `cpu_count` (`host/cpu_count.rs`) | the width of the carrier pool |

Both queries are **total** (a value or a documented "unknown" answer, never a failure), **cached** for the life of the process, and need no init call.

The environment reads are primed from `os_thread::spawn` before it creates a thread, while the process is single-threaded: the cache override, the carrier count, `AXLE_VERBOSE` and the profile destination (`ffi/os_env.rs`).

### How the carrier count is chosen

The **carrier pool** is the set of threads a spawned task runs on (`concurrency/carrier/registry.rs`). It is built once, on the first `spawn` from a frame, and never resized.

| Step | Unix | Windows |
|---|---|---|
| The machine's count | `_SC_NPROCESSORS_ONLN` | `GetActiveProcessorCount`, which covers every processor group |
| Narrowed to what the process may run on | `sched_getaffinity` (Linux only) | `GetProcessAffinityMask`, on a single-group host |

From that count:

- The default is the count **less one**, leaving one core outside the pool.
- The default is held between **2 and 64**.
- `AXLE_CARRIERS` replaces the default. It is held to the ceiling of 64 and not to the floor, so one carrier is a valid configuration.
- An unset, unparsable or zero value of `AXLE_CARRIERS` is ignored.

The variable's name lives in `axle_common::abi::runtime_env`, so the runtime that reads it and the driver that sets it share one constant. The same holds for `AXLE_PROFILE_OUT`.

### How the last-level cache size is found

A gather prefetch pays above the last-level cache and costs below it, so the threshold decides the sign of the optimisation. `llc` takes the first plausible answer of four sources:

1. the `AXLE_LLC_BYTES` override, so a test can drive both sides of the guard;
2. `cpuid` leaves 4 / `0x8000001D` (x86_64, every OS);
3. the operating system's report (`cache_query`: Linux sysfs, Darwin `sysctlbyname`, Win32 `GetLogicalProcessorInformation`);
4. `i64::MAX`, the "unknown" answer.

With `i64::MAX`, `table_bytes >= llc` is false for every table, so an unreadable host gets **no hint**: safe below the cache, at the price of the gain above it.

## Embedded blobs

`embedded.rs` carries what `build.rs` produces; the compiler hands each blob to codegen.

| Blob | Contents |
|---|---|
| `RUNTIME_BITCODE` | `include_bytes!` of the bitcode `build.rs` compiles from `axle_runtime/axle/*.axle` |
| `RUNTIME_METADATA` | bincode-serialised class definitions, merged with `STDLIB_METADATA` in `axle_cli::pipeline` behind a `OnceLock` |
| `RUNTIME_NATIVE_IR`, `RUNTIME_LINKONCE_IR`, `RUNTIME_VECTOR_KERNEL_IR` | the foldable leaves, one registry per folding mode ([`modules/native-ir-leaves.md`](modules/native-ir-leaves.md)) |

## Linkage shape (R-08)

`axle_runtime` ships as `crate-type = ["staticlib", "rlib"]`.

```text
                  ┌─ staticlib (libaxle_runtime.a) ──► linked into every user
axle_runtime ─────┤                                    binary by axle_link (lld)
                  └─ rlib ───────────────────────────► axle_cli, axle_lsp, axle_stdlib
                                                       (shared type definitions)
```

- The sema and codegen crates depend on the `rlib` for their **tests** only.
- The `rlib` exists for shared definitions: `AxleException`, `marshal::*`, the class-name constants `axle_hir_exports` consumes.
- **R-08 forbids spelling a runtime symbol as a string literal on the compiler side.** Every such name goes through `axle_common::abi::*`.

## No `std` entry point in the leaf

**The crate's production code names none of `std::{env, fs, io, net, process, thread, time}`.**

**Why.** Each of those reaches `panic!`. A staticlib built with LTO fuses its codegen units into one object, so one undefined `std` symbol loads `std`'s unit, the panic hook, the backtrace reader and the demangler into **every** compiled program.

Each need has a seam instead:

| Need | Seam |
|---|---|
| Clocks and sleep | `ffi/os_time.rs`, `ffi/os_sleep.rs` |
| The runtime's own tuning variables | `ffi/os_env.rs` |
| The environment the language exposes | `ffi/process_env/` |
| The command line | `ffi/process_args/` |
| The filesystem | `ffi/fs_shims/` |
| Threads | `concurrency/thread/os_thread.rs` |
| Parking | `concurrency/sync/platform/*.rs` |
| Stderr and the two early stops | `diag.rs`, `halt.rs` |

A new need extends a seam. `Duration` is spelled `core::time::Duration`: it is pure arithmetic from `core`.

Guard: the `std-in-runtime-leaf` rule of `axle_internal_lint`, which carries no allowlist.

The property is all-or-nothing: the binary only shrinks when the **last** edge goes, so a size check cannot see a re-introduced one. [`std_edges.sh`](/tools/perf/std_edges.sh) counts the `std` symbols an archive still names.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Natives in `axle_stdlib` that name a `std` entry point (e.g. `std::time::Instant`) | Present. The linker loads that archive first, so a program does not get the floor this crate keeps | Route each call through the `ffi/` seam; `tools/perf/std_edges.sh` counts what remains |
| Calls into the staticlib | A real `call`, never inlined, except for the leaves the native-IR fold reaches. No LTO plugin at the `lld` link step | [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) |
| Allocations made inside the staticlib (arena chunks, `Shared<T>` blocks, frame-pool blocks, task stacks) | Not counted by `--alloc-stats`: the redirect renames module-level declarations only | [`modules/memory.md`](modules/memory.md#what-the-tally-counts) |
| Huge tier on non-Linux targets | Falls back to libc | A Windows `VirtualAlloc(MEM_LARGE_PAGES)` path (needs a privilege token), or a macOS hint |

Every `unsafe` block carries a `// SAFETY:` comment naming the invariant it relies on.

## See also

- [`../memory/`](../memory/) — the memory model this runtime provides
- [`../memory/runtime/block-cache.md`](../memory/runtime/block-cache.md) — the recycler behind two of its allocators
- [`../concurrency/`](../concurrency/) — the concurrency model `concurrency/` implements
- [`../stdlib/`](../stdlib/) — the rest of the standard library
