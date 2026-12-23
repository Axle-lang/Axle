# WebAssembly 🌐

> A separate workstream, like [`cleanup.md`](cleanup.md). The `§N.M` numbers are
> **stable identifiers**; the table that says which file each id lives in is in
> [`README.md`](README.md). The umbrella of this workstream is
> [`§334`](tooling.md) (no playground, no wasm target): the detail of what the target
> needs in order to exist lives here.

*What `axle build --target wasm…` needs in order to produce a valid module. Nothing
below is wired up: the state described is that of the code as of 12 November 2026, read
and not compiled to wasm.*

---

## Index

| id | Title | Cost | What blocks |
|---|---|---|---|
| `§585` | The runtime refuses every 32-bit pointer: choose `wasm64` or `wasm32` | L | everything else |
| `§586` | No wasm back-end: no target axis, no LLVM, no linker driver | M | §585 |
| `§587` | The runtime assumes an OS: allocator, console, clock, exit | L | §585, §586 |
| `§588` | Nothing refuses `spawn`, networking or TLS in limited mode, with a named diagnostic | L | §587 |
| `§589` | `async fn` has no single-threaded event loop | ? | §588 |
| `§590` | The embedded stdlib and the inlined native leaves are built for the host only | M | §586 |
| `§591` | The runtime's pure logic could be written in Axle, to reduce the OS seam | M | a one-hour test |

The reading order is the dependency order: §585 is settled before a single line is written.

---

## §585 — The runtime refuses every 32-bit pointer: choose `wasm64` or `wasm32` 🟠

That is the wall the first survey had missed. `crates/4-runtime/axle_runtime/src/exception/payload.rs`
carries

```rust
#[cfg(not(target_pointer_width = "64"))]
compile_error!("axle_runtime requires a 64-bit (LP64) target");
```

Wasm32 is ILP32: **the runtime does not compile for it, by construction**. The whole layout
assumes 64 bits:

- the exception object is `{ptr, i32}` at offsets 0 and 8, locked by `assert!`s on
  `offset_of!`;
- the task context has fixed offsets (8, 16, 24, 32) in
  `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/context.rs`;
- the array and refcount headers are constants of `axle_common`
  (`crates/0-base/axle_common/src/limits.rs`, `ARRAY_CAP_OFFSET`, `ARRAY_HEADER_SIZE`…) that the
  compiler and the runtime both read;
- about twenty `offset_of!` spread between `axle_common` and the runtime hold this layout.

The generated code and the runtime must agree byte for byte: moving to 32 bits touches the
compiler **and** the runtime together.

**Two routes, to be settled before anything else.**

| Route | For | Against |
|---|---|---|
| `wasm64` (64-bit memory) | 64-bit pointers: the layout does not change | recent browser support, **not verified**; the Rust target is tier 3 (`-Zbuild-std`) |
| `wasm32` | the target every browser runs | shared compiler/runtime ABI to rewrite: pointer sizes, headers, offsets, vtables, the `i64` lengths |

**What blocks**: the decision, which depends on the goal (§334: a playground can do without
wasm on the execution side by compiling on a server).

**Guard**: a test that compiles the runtime for the chosen target, and the `offset_of!` going red on
the other pointer width until the route is taken.

---

## §586 — No wasm back-end: no target axis, no LLVM, no linker 🟡

Three things are missing, and the second and third depend on **which route produces the
module**. The route is not chosen.

**Missing on either route.**

- **Target axes.** `Platform` only knows Windows, macOS and Linux, and `Arch` only x86_64 and
  aarch64 (`crates/0-base/axle_common/src/target/identity.rs`). The ports predicate (`os`, `arch`) will need to
  gain a value, and `triple_for` / `axes_of_triple` a line.
- **One resolved target.** `Target` is one value, but `Compiler` and `AnalyzeOptions` still
  take it as optional and each falls back on the host, and the CPU, the feature string and the
  native tuning travel beside it as separate fields: the CLI builds a throwaway `Compiler` to
  learn the SIMD capabilities sema plans against. A third kind of target is added once only if
  the driver resolves one value and every layer is handed it.
- **Rust tooling.** No Rust wasm target is installed on the development machine: whatever
  part of the four archives (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`) survives
  §587 and §588 has to be rebuilt for wasm with the recipe in `tools/scripts/build-libs.sh`.

**The two routes.**

| | Route A — through LLVM | Route B — a native module writer |
|---|---|---|
| What writes the module | LLVM's WebAssembly back end, from the IR `axle_codegen` already builds | a second back end reading the HIR, with no LLVM |
| Back end to wire | `Target::initialize_webassembly` beside `initialize_x86` / `initialize_aarch64` (`crates/3-codegen/axle_codegen_llvm_kernel/src/machine/host.rs`); a wasm triple fails with `UnknownTriple` until then | a new crate beside `axle_codegen` |
| Linker | a second LLD flavour: `lldWasm` in `LLD_LIBS` (`axle_codegen_llvm_kernel/build.rs`), one `LLD_HAS_DRIVER` in `lld_shim.cpp`, one `Flavor` variant in `src/lld.rs`. The LLVM 21 install holds `liblldWasm.a`; **the driver is not verified as wired in** | none if the writer emits one final module; the runtime's Rust objects still need one otherwise |
| Reuses | every lowerer, every stamp, the embedded stdlib bitcode (rebuilt per target, §590) | sema and the HIR only |
| Costs | the compiler carries LLVM wherever it runs, so a compiler running *in* a browser stays out of reach | every decision `axle_codegen` still takes from a type's shape is written a second time |
| Precondition | none beyond this entry | the sema → codegen boundary is closed first: §552, §553, §559, §563, §617, §619–§626, §632, §633, §648, §649 |

Route A answers "produce a `.wasm`" at the lowest cost. Route B answers "a compiler with no
LLVM", which only §334's in-browser playground asks for.

**What blocks**: the choice of route, which is the goal of §334 restated.

**Guard**: a `compile_pass` sample that produces a valid module (`wasm-validate`).

---

## §587 — The runtime assumes an OS: allocator, console, clock, exit 🟡

`axle_runtime` weighs about 29 500 lines of production code (tests excluded; `axle_reactor` adds 1 250). Where each piece goes:

| Piece | Lines | For wasm |
|---|---|---|
| `concurrency/` | 15 100 | **gets cut**: see §588 |
| `ffi/` (files, env, time, stdio) | 5 400 | partly through WASI: `malloc`, `write`, `exit`, `clock_gettime`, `getenv`, `open` exist in wasi-libc |
| `mem/` (tiered allocator) | 3 800 | the "huge" tier relies on `mmap`, `mremap`, `madvise` (`mem/heap/memory.rs`, `huge_pages.rs`, `mmap_registry.rs`, `mapping_move.rs`): to be replaced by `malloc`; stack, arena, heap and `Shared` depend little on the OS |
| `exception/` | 1 400 | **passes as is**: exceptions are a poll after each call, with no `setjmp`, no `invoke`, no unwinding; the thread-local slot becomes a global in single-threaded mode |
| `simd_dispatch/`, `host/` | 1 840 | CPU detection and caches: to be neutralised |
| `profile/` | 970 | to be cut |

The libc functions actually called fall into three families: what wasi-libc provides (allocation,
files, clock, `exit`), what gets replaced (`mmap` and its neighbours, by
`malloc`), and what has no equivalent (`sigaction`, `sigaltstack`, `pthread_*`, `futex`,
CPU affinity), which is the domain of §588.

**Where**: `crates/4-runtime/axle_runtime/src/mem/heap/`, `ffi/`, `host/`.
**Docs**: `docs/internal/overview/ports.md` (the per-target seam).

**Guard**: a `fn main` program that allocates, writes to the console, reads the clock, then exits
with the requested `exit` code.

---

## §588 — Nothing refuses `spawn`, networking or TLS in limited mode, with a named diagnostic 🟡

What has no equivalent in wasm:

- **Stacked tasks (`spawn`).** They switch stacks through an assembly routine specific to each
  architecture (`concurrency/stack/switch/`: `x86_64_unix.rs`, `x86_64_win64.rs`,
  `aarch64_aapcs64.rs`, `aarch64_win64.rs`). Axle has no `asm`, and wasm has no usable stack
  switch today. Task stacks also rely on `mmap`, `sigaltstack` and `SIGSEGV` to detect an
  overflow. **Verdict: refused in limited mode.**
- **Threads** (`Thread`, `pthread_*`, `futex`, affinity): refused, unless a choice of shared memory
  and atomics is made, which is outside the scope here.
- **Networking and TLS**: `axle_reactor` relies on the `polling` crate; `native/net/` weighs
  about 6 200 lines; `axle_tls` makes no sense without a socket.
- **The native stdlib** (about 13 500 lines): `net/` and `concurrent/` to refuse (8 100
  lines), `sys/` (3 400) to sort through, `text/`, `numeric/` and `system/` (about 1 600)
  probably portable.

The ledger of §334 requires it: limited mode refuses through **a list of named diagnostics**, not
through a failure at link time.

**Guard**: a `compile_fail` per refused construction.

---

## §589 — `async fn` has no single-threaded event loop 🟡

Lowering an `async fn` into a state machine is in sema (`machine_lowering`), so it is plausible in wasm.
But the coroutine runtime assumes carrier threads
(`crates/4-runtime/axle_runtime/src/concurrency/carrier/`, with a pool, a registry and a scheduler per thread)
and an I/O reactor.
It would take a single-threaded loop that resumes the ready tasks, and a reactor reduced to the clock.

**What blocks**: **I have not read the coroutine runtime**. It is the largest unknown on the concurrency side.
To be read before estimating.

---

## §590 — The embedded stdlib and the inlined native leaves are built for the host only 🟡

- The compiler embeds the stdlib bitcode, with its triple and data layout frozen
  (`crates/3-codegen/axle_codegen_llvm_kernel/src/module/fold/link.rs`). It has to be rebuilt **per target**.
  This is the same finding as §204 for cross builds.
- The hot native leaves are compiled to textual IR by the runtime's `build.rs`
  (`RUNTIME_NATIVE_IR`) and inlined as `available_externally`, for **host builds only**.
  On wasm they would disappear: no blocker, a loss of performance to be measured.

**Depends on**: §204.

---

## §591 — The runtime's pure logic could be written in Axle, to reduce the OS seam 🟡

The precedent exists: the stdlib counts 54 `.axle` modules (about 18 500 lines) that already use
`ptr<T>`, `unsafe` blocks and the FFI, and the runtime already has `lang.axle` and `console.axle`
(215 lines, in `crates/4-runtime/axle_runtime/axle/`). Axle code is compiled by the compiler itself
for any triple: what lives there is portable without rebuilding a Rust
archive. It is also visible to LTO, where the runtime archive is opaque.

**What fits**: the pure allocation logic (bump arena, block recycler, headers),
`hash`, `strength_reduce`, `stackfmt`, formatting.

**What stays in Rust or in the seam**: the stack switch (assembly), signals,
`pthread`, `futex`, `mmap`.

**What is uncertain** (not verified):

- **Ordered atomics.** `docs/internal/stdlib/concurrent.md` says that the ordered variants
  "stay native": the refcount of `Shared` and the locks depend on them.
- **The lowest-level allocator is circular**: Axle code that allocates in order to found the allocator
  would go through the ownership and `drop` passes that assume it. A verified "no allocation" mode
  would be needed.
- **Thread-locals**: the exception slot is one, and I do not know whether Axle can
  declare them.
- **Importing a host function** (`memory.grow`, `fd_write`): an equivalent of `@import` is
  not verified.
- **Does not settle §585**: the layout constants live in `axle_common` and in the compiler.

**Detail of the conversion**, file by file: [`runtime-conversion.md`](runtime-conversion.md).

**First test (about an hour)**: write in the stdlib an "arena bump" module in pure Axle (pointers and `unsafe`)
and note where the compiler refuses.
That measures whether Axle holds up as allocation code.

---

## First test for the whole workstream

Force the triple `wasm64-unknown-unknown` onto `fn main() : i32 { return 0; }` and note **where it
breaks first**. It replaces the estimate with a measurement, and it says whether §586 is as small
as announced.

## What has not been verified

- That no compilation to wasm has been attempted; everything above is read from the code.
- The wasm driver of the embedded LLD.
- Browser support for `wasm64`.
- The coroutine runtime (§589).
- The feasibility of an allocator in Axle (§591).
