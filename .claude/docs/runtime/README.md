# runtime — the pre-loaded `.axle` modules and `libaxle_runtime.a`

Two things share this name: the `.axle` modules loaded before any `std/*`, and
the Rust crate that becomes `libaxle_runtime.a`.

## The `.axle` side

Loaded **before** any `std/*`, so the exception cascade in `axle_stdlib/axle/lang/lang.axle` can
extend `Exception` from here. Both are auto-imported via `prelude.toml` — user
code needs no `use`.

| Page | Covers |
|---|---|
| [`console.md`](console.md) | the bare `print` / `println` / `eprint` / `eprintln` vocabulary, the two typed printf families, and why `class Console` still exists |
| [`lang.md`](lang.md) | the root types `Object` / `Exception` / `Closeable`, and the failure-branch roots |

Source: `crates/4-runtime/axle_runtime/axle/`. Native shims:
`crates/4-runtime/axle_runtime/native/`.

## The Rust side

`axle_runtime` produces `libaxle_runtime.a`, statically linked into every user
binary by `axle_codegen::binary`. Sources live under
`crates/4-runtime/axle_runtime/src/`, organised by taxonomy into `mem/`,
`concurrency/`, `ffi/`, `exception/`, `simd_dispatch/` and `host/` — each mapped
to a flat module name by a `#[path]` attribute in `lib.rs` — plus top-level
`lib.rs` and `diag.rs`.

| Page | Modules |
|---|---|
| [`modules/memory.md`](modules/memory.md) | `arena`, `refcount` + `shared_obj`, `memory` (huge tier), `block_cache`, `shared_cache`, `string_cache`, `frame_pool`, `alloc_stats` |
| [`modules/concurrency.md`](modules/concurrency.md) | `thread`, `task_table`, `coro/` (incl. `scheduler` + `round`) + `io_poller`, `mutex` |
| [`modules/ffi-and-exceptions.md`](modules/ffi-and-exceptions.md) | `ffi` + `marshal/`, `fs_shims/`, `exception/`, `axle_native_lang`, `diag` |
| [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) | which hot leaves are folded into user code, and why the fold stops where it does |

`simd_dispatch/` is documented with the rest of the SIMD subsystem rather than
here: [`../simd/cpu-dispatch.md`](../simd/cpu-dispatch.md).

### `host/` — what the compiler cannot know

`host/` answers facts that belong to the machine *running* the program, where a
compile-time constant would answer with the machine that built it. Its one
occupant today is `__axle_llc_bytes()`, the size of the host's last-level
data-carrying cache, read by the gather prefetch's size test — a hint pays above
that figure and costs by a comparable margin below it, so it decides the sign of
the feature rather than refining it.

Every query here is **total** (a value or a documented "unknown" sentinel, never
a failure) and **cached** for the life of the process, and none has an init to
sequence — which is what distinguishes them from `simd_dispatch`'s tables.

`llc` walks four sources and takes the first plausible one: the `AXLE_LLC_BYTES`
override (so a host nothing else can read may still be told, and so a test can
drive both sides of the guard), `cpuid` leaves 4 / `0x8000001D` (x86_64, every
OS), the operating system's own report (`cache_query`, one arm per OS behind a
single seam — Linux sysfs, which is arch-neutral and therefore what covers
aarch64, Darwin `sysctlbyname`, Win32 `GetLogicalProcessorInformation`), and
finally `i64::MAX`. That sentinel names its direction: `table_bytes >= i64::MAX`
is false for every table, so a host that cannot be read emits no hints and
behaves exactly as it did before the feature existed — conservative against the
measured regression below the cache, forfeiting the gain above it.

### Three embedded blobs

| Blob | Contents |
|---|---|
| `RUNTIME_BITCODE` | `include_bytes!` of the bitcode `build.rs` compiles from `axle_runtime/axle/*.axle` |
| `RUNTIME_METADATA` | bincode-serialised class definitions, merged with `STDLIB_METADATA` in `axle_cli::pipeline` behind a `OnceLock` |
| `RUNTIME_NATIVE_IR` | the foldable leaves — see [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) |

## Linkage shape (R-08)

`axle_runtime` ships as `crate-type = ["staticlib", "rlib"]`.

```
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

The crate's production code names none of `std::{env, fs, io, net, process,
thread, time}`. Each of those is an entry point whose body reaches `panic!`,
and a staticlib built with LTO fuses its codegen units into one object — so a
single undefined `std` symbol here loads `std`'s own unit into **every**
compiled program, and with it the panic hook, the DWARF backtrace reader and
the symbol demangler. A `fn main() { return 0; }` pays for a clock it never
reads.

Each of those modules has its seam instead: `ffi/os_time.rs` (both clocks and
sleep), `ffi/os_env.rs` (the runtime's own tuning knobs) and
`ffi/process_env/` (the environment as the *language* exposes it),
`ffi/process_args/` (the command line), `ffi/fs_shims/` (the filesystem),
`concurrency/thread/os_thread.rs` (threads), `concurrency/sync/sys_*.rs` (parking),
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
climbing back. `axle_stdlib` is the archive the linker actually loads first
and its own list is not yet empty ([`../../roadmap/perf.md`](../../roadmap/perf.md) §6.9).

## Limits

- **The staticlib is an opaque boundary.** A call from generated code into it is
  a real `call`, never inlined, except for the handful of leaves the native-IR
  fold reaches. There is no LTO plugin at the `lld` link step.
- **An allocation made *inside* the staticlib is invisible to `--alloc-stats`.**
  The redirect renames module-level declarations, and Rust code inside the
  archive makes no such call — the arena's chunks and `Shared<T>`'s blocks stay
  uncounted.
- **The huge tier is Linux-only.** Every other platform falls back to libc.

Every `unsafe` block across `arena`, `refcount`, `memory`, `fs_shims`,
`exception`, `mutex`, `ffi`, `thread`, `marshal` and `simd_dispatch` carries an
explicit `// SAFETY:` comment naming the invariant relied on (alignment, header
presence, single-writer, …).

## See also

- [`../memory/`](../memory/) — the model this runtime provides
- [`../memory/runtime/block-cache.md`](../memory/runtime/block-cache.md) — the recycler behind two of its allocators
- [`../concurrency/`](../concurrency/) — the two-worlds model `concurrency/` implements
- [`../stdlib/`](../stdlib/) — the rest of the standard library
