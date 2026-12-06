# runtime — the pre-loaded `.axle` modules and `libaxle_runtime.a`

**What this page covers.** The runtime's two halves, the host probes, the
embedded blobs and the linkage shape; the per-module pages hang off the tables
below.

**What.** Two things share this name. One is the set of `.axle` modules loaded
before any `std/*` page, which give the language its root types. The other is
the Rust crate that becomes `libaxle_runtime.a`, the native code every compiled
program links against.

**Why.** A compiled program needs its allocators, refcounts, carrier pool, exception
dispatch and FFI marshalling at run time, and it must not drag in the whole
`std` of the build host. The runtime is therefore a small staticlib with its own
seams.

**How.** Codegen emits calls to `__axle_*` symbols, and the linker resolves them
against `libaxle_runtime.a`. The sections below cover the `.axle` side, the Rust
side, the host probes and the linkage shape.

## The `.axle` side

Loaded **before** any `std/*`, so the exception cascade in
`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle` can extend `Exception` from
here. Both are auto-imported through `crates/5-stdlib/axle_stdlib/axle/prelude.toml`,
so user code needs no `use`.

| Page | Covers |
|---|---|
| [`console.md`](console.md) | the bare `print` / `println` / `eprint` / `eprintln` vocabulary, the two typed printf families, and why `class Console` still exists |
| [`lang.md`](lang.md) | the root types `Object` / `Exception` / `Closeable`, and the failure-branch roots |

Source: `crates/4-runtime/axle_runtime/axle/`.

## The Rust side

`axle_runtime` produces `libaxle_runtime.a`, statically linked into every user
binary by `axle_codegen::binary`. Sources live under
`crates/4-runtime/axle_runtime/src/`, organised by taxonomy into `mem/`,
`concurrency/`, `ffi/`, `exception/`, `simd_dispatch/`, `profile/` and `host/` —
the files under `mem/`, `concurrency/` and `ffi/` mapped to flat module names by
`#[path]` attributes in `lib.rs` — plus a handful of top-level files: `lib.rs`,
`embedded.rs`, `diag.rs`, `halt.rs`, `hash.rs`, `lazy_slot.rs`, `stackfmt.rs`,
`strength_reduce.rs` and `thread_teardown.rs`.

```text
crates/4-runtime/axle_runtime/src/
├── lib.rs           wiring; #[path] maps mem/, concurrency/ and ffi/ to flat names
├── embedded.rs      the runtime bitcode, its metadata and the native-IR leaf registries
├── mem/             arena, refcount + shared_obj, heap (huge tier), recycle, stats
├── concurrency/     carrier, stack, task, thread, coro, sync, wait, channel, ...
├── ffi/             printf, marshal, the os_* seams, process_*, fs_shims
├── exception/       slot, registry, native_throw, payload, free, stash, panic, verbose
├── host/            cpu_count, llc, cache_query, largest_cache
├── profile/         the call tree (tree), its per-thread registry, the hooks, the dump,
│                    the interrupt and stop-signal plumbing
├── simd_dispatch/   CPU multi-version kernels
└── diag, halt, hash, lazy_slot, stackfmt, strength_reduce, thread_teardown
```

| Page | Modules |
|---|---|
| [`modules/memory.md`](modules/memory.md) | `arena`, `refcount` + `shared_obj`, `memory` (huge tier), `block_cache`, `shared_cache`, `string_cache`, `frame_pool`, `alloc_stats` |
| [`modules/concurrency.md`](modules/concurrency.md) | `carrier` + `carrier_registry` / `carrier_deference` / `injector` / `loan` / `settle` (the carrier pool), `stack/` (blocks, pool, growth, the four switch arms) + `task/` (TCB) + `task_side`, `thread`, `task_table`, `inbox/`, `blocker/`, `wait/`, `channel/`, `coro/` (incl. `scheduler` + `round`) + `io_poller`, `mutex` (`synchronized`), `sync/` |
| [`modules/ffi-and-exceptions.md`](modules/ffi-and-exceptions.md) | `ffi` + `marshal/`, `fs_shims/`, `exception/`, `diag` |
| [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) | which hot leaves are folded into user code, and why the fold stops where it does |

`simd_dispatch/` is documented with the rest of the SIMD subsystem rather than
here: [`../simd/cpu-dispatch.md`](../simd/cpu-dispatch.md).

### `host/` — what the compiler cannot know

`host/` answers facts that belong to the machine *running* the program, where a
compile-time constant would answer with the machine that built it. It has two
occupants, `llc.rs` and `cpu_count.rs`; `cache_query.rs` and `largest_cache.rs`
are the cache probe's helpers.

`__axle_llc_bytes()` is the size of the host's last-level data-carrying cache,
read by the gather prefetch's size test — a hint pays above that figure and
costs by a comparable margin below it, so it decides the sign of the feature
rather than refining it.

`cpu_count` (`host/cpu_count.rs`) is how many threads the machine can run at
once, and it sizes the **carrier pool**: the threads a spawned task runs on
(`concurrency/carrier/registry.rs`). A written-in constant would be the machine
of whoever wrote it, so the runtime asks:

| Step | Unix | Windows |
|---|---|---|
| the machine's count | `_SC_NPROCESSORS_ONLN` | `GetActiveProcessorCount` — not `GetSystemInfo`, which caps at 64 and ignores processor groups |
| narrowed to what the *process* may run on | the affinity mask, `sched_getaffinity` (Linux) | `GetProcessAffinityMask`, on a single-group host |

The narrowing matters because a process pinned to fewer cores than the machine
has would otherwise oversubscribe them.

From that answer:

- **The pool takes one fewer.** `default_count` (`host/cpu_count.rs`) takes the
  count of the process's cores less one, so one core is left outside the pool.
- **It is held to two at the bottom and sixty-four at the top** — a bound on
  what a program pays for rather than a core anything reserves.
- **`AXLE_CARRIERS` replaces the count outright**, which is what a benchmark
  sweeps to separate the pool's width from everything else. It is held to the
  ceiling and not to the floor: naming a width answers the question the floor
  exists to answer, and one carrier is a configuration worth weighing rather
  than a typo. The name lives in `axle_common::abi::runtime_env`, beside
  `AXLE_PROFILE_OUT`, so the runtime that reads a variable and the harness or
  driver that sets it spell it from one constant.
- **The pool is built once**, on the first frame-level `spawn`, and never
  resized.

Every query here is **total** (a value or a documented "unknown" sentinel, never
a failure) and **cached** for the life of the process, and none has an init to
sequence — which is what distinguishes them from `simd_dispatch`'s tables.

The environment reads happen while the process is still single-threaded: the
cache override, the carrier count, `AXLE_VERBOSE` and the profile destination
are all primed from `os_thread::spawn` before it creates a thread, because a
thread creation is the last moment at which reading the environment is
unambiguously this thread's own act (`ffi/os_env.rs`).

`llc` walks four sources and takes the first plausible one: the `AXLE_LLC_BYTES`
override (so a host nothing else can read may still be told, and so a test can
drive both sides of the guard), `cpuid` leaves 4 / `0x8000001D` (x86_64, every
OS), the operating system's own report (`cache_query`, one arm per OS behind a
single seam — Linux sysfs, which is arch-neutral and therefore what covers
aarch64, Darwin `sysctlbyname`, Win32 `GetLogicalProcessorInformation`), and
finally `i64::MAX`. That sentinel names its direction: `table_bytes >= i64::MAX`
is false for every table, so a host that cannot be read emits no hints, as if
the feature were absent — conservative against the regression below the cache,
forfeiting the gain above it.

### Embedded blobs

`embedded.rs` carries what `build.rs` produces and re-exports it at the crate
root; the compiler hands each to codegen.

| Blob | Contents |
|---|---|
| `RUNTIME_BITCODE` | `include_bytes!` of the bitcode `build.rs` compiles from `axle_runtime/axle/*.axle` |
| `RUNTIME_METADATA` | bincode-serialised class definitions, merged with `STDLIB_METADATA` in `axle_cli::pipeline` behind a `OnceLock` |
| `RUNTIME_NATIVE_IR`, `RUNTIME_LINKONCE_IR`, `RUNTIME_VECTOR_KERNEL_IR` | the foldable leaves, one registry per folding mode — see [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) |

## Linkage shape (R-08)

`axle_runtime` ships as `crate-type = ["staticlib", "rlib"]`.

```text
                      ┌─ staticlib (libaxle_runtime.a) ─▶ linked into every user
axle_runtime ─────────┤                                   binary by axle_codegen::binary (lld)
                      └─ rlib ─▶ axle_sema, axle_codegen, axle_cli, axle_stdlib
                                 (shared type definitions only)
```

The `rlib` half exists for shared definitions — `AxleException`, `marshal::*`,
the class-name constants `axle_hir::stdlib_metadata` consumes.

What R-08 forbids is *string-literaling runtime symbol names on the compiler
side*: every such name flows through `axle_common::abi::*`.

## No `std` entry point in the leaf

The crate's production code names none of
`std::{env, fs, io, net, process, thread, time}`. Each of those is an entry point whose body reaches `panic!`,
and a staticlib built with LTO fuses its codegen units into one object — so a
single undefined `std` symbol here loads `std`'s own unit into **every**
compiled program, and with it the panic hook, the DWARF backtrace reader and
the symbol demangler. A `fn main() { return 0; }` pays for a clock it never
reads.

Each of those modules has its seam instead: `ffi/os_time.rs` and `ffi/os_sleep.rs` (both clocks and
sleep), `ffi/os_env.rs` (the runtime's own tuning knobs) and
`ffi/process_env/` (the environment as the *language* exposes it),
`ffi/process_args/` (the command line), `ffi/fs_shims/` (the filesystem),
`concurrency/thread/os_thread.rs` (threads), `concurrency/sync/platform/*.rs` (parking),
`diag.rs` and `halt.rs` (stderr and the two early stops). A new need extends a
seam; there is no exception to grant, which is why
`axle_internal_lint` `std-in-runtime-leaf` carries no allowlist. `Duration` is the one
name from that list that costs nothing — it is `core`'s, pure arithmetic over
two integers — and it is spelled `core::time::Duration` here so the gate does
not have to say so.

The property is a ratchet, not a measurement: nothing about the binary moves
until the *last* edge goes, so a re-introduced `std::fs::read` restores the
whole floor while every size check stays green. [the edge counter under `tools/perf/`](../../../tools/perf/std_edges.sh)
counts what an archive still names; the gate is what stops the count from
climbing back. `axle_stdlib` is the archive the linker actually loads first,
and its own list is not yet empty: some of its natives still name a `std`
entry point, so the floor this crate keeps is not yet the floor a program gets.

## Limits

- **The staticlib is an opaque boundary.** A call from generated code into it is
  a real `call`, never inlined, except for the handful of leaves the native-IR
  fold reaches. There is no LTO plugin at the `lld` link step.
- **An allocation made *inside* the staticlib is invisible to `--alloc-stats`.**
  The redirect renames module-level declarations, and Rust code inside the
  archive makes no such call — the arena's chunks, `Shared<T>`'s blocks, the
  frame pool's blocks and task stacks stay uncounted, and a program made only
  of them reports a zero tally.
- **The huge tier is Linux-only.** Every other platform falls back to libc.

Every `unsafe` block across `arena`, `refcount`, `memory`, `fs_shims`,
`exception`, `mutex`, `ffi`, `thread`, `marshal` and `simd_dispatch` carries an
explicit `// SAFETY:` comment naming the invariant relied on (alignment, header
presence, single-writer, …).

## See also

- [`migration-to-axle.md`](migration-to-axle.md) — which Rust files convert to Axle, what blocks the rest, and the `std` to `core` reduction
- [`../memory/`](../memory/) — the model this runtime provides
- [`../memory/runtime/block-cache.md`](../memory/runtime/block-cache.md) — the recycler behind two of its allocators
- [`../concurrency/`](../concurrency/) — the two-worlds model `concurrency/` implements
- [`../stdlib/`](../stdlib/) — the rest of the standard library

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Natives in `axle_stdlib` that still name a `std` entry point | Present. The floor this crate keeps is therefore not yet the floor a program gets. | Extend the `ffi/` seams that replace each `std` call. The edge counter in `tools/perf/std_edges.sh` tracks what remains. |
| Huge tier on non-Linux targets | Not provided. Falls back to libc. | A Windows `VirtualAlloc(MEM_LARGE_PAGES)` path, which needs a privilege token, or a macOS hint. |
