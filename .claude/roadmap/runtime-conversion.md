# Conversion of the runtime to Axle 🔁

> A separate workstream, like [`cleanup.md`](cleanup.md) and [`wasm.md`](wasm.md). The `§N.M`
> numbers are **stable identifiers**; the table that says which file each id lives in is
> in [`README.md`](README.md).

*Everything in the Rust runtime that could be written in Axle: what it requires, what it yields,
what must stay in Rust. State as read in the code on 12 November 2026; nothing below is
wired.*

**What this page is.** A file-by-file inventory of the runtime (212 production files,
tests excluded), classified by what each piece requires. It does not say "everything must be
converted": it says what is *possible*, in which order, and under which condition.

---

## What was read, and how

- **Measured, for the 212 production files**: size (lines before the first
  `#[cfg(test)]`), and per file the number of references to libc, to assembly, to
  thread-locals, to atomics, to `mmap`/`VirtualAlloc`, to signals, to threads, to platform
  `cfg`s and to exported symbols.
- **Read**, for each file: the first line of its `//!`, which states its role.
- **Not read in detail**: the body of most files. A "convertible" classification is
  therefore a hypothesis drawn from the role and the dependencies, to be confirmed by the test of each batch.

**Size correction.** `wasm.md` announced about 52,000 lines, of which 29,000 concurrency: that
total counted the tests. In production, `axle_runtime` is **about 29,500
lines** (concurrency: 15,100, i.e. half), plus 1,250 for `axle_reactor`. It exports
**136 symbols** `#[no_mangle]` that the generated code and the other archives call by name.

---

## Index

| id | title | lines | What blocks |
|---|---|---|---|
| `§592` | Axle has no modifiable global state | — | a language decision |
| `§593` | Axle has no thread-local variable | — | a language decision |
| `§594` | Axle's atomics cover only the stdlib cells | — | §592 |
| `§595` | No "no allocation" mode for Axle code that underpins the allocator | — | §592 |
| `§596` | No import of a host function outside libc (`memory.grow`, `fd_write`) | — | wasm §586 |
| `§597` | A layout shared between Axle and the runtime has no single source for its structs | — | none |
| `§598` | The proof harness for a conversion is not written | — | none |
| `§599` | The string and division leaves: six files, replacing the `rustc → .ll` workaround | ≈ 530 | §593 for `string_free` |
| `§600` | Pure functions: `hash`, `stackfmt`, diagnostic formatting | ≈ 570 | none |
| `§601` | The file system (`fs_shims`) in Axle FFI, one port per OS | 2,355 | none |
| `§602` | Arguments, environment, time, sleep, console output in Axle FFI | ≈ 2,050 | §594 for the env lock |
| `§603` | The SIMD kernels (`fma`, `reduce`, `vmath`) on Axle's `vec<T,N>` | 737 | none |
| `§604` | Exceptions: registry, release, stash | 1,417 | §593, §594 |
| `§605` | Tiered allocation: arena, recyclers, `Shared` refcount | ≈ 2,400 | §592 to §595 |
| `§606` | The heap: the "huge" tier and the global allocator | 706 | one port per OS |
| `§607` | The task scheduler (waiting, channels, table, carriers) | ≈ 12,100 | everything above |
| `§608` | What must stay in Rust: assembly, signals, `futex`, threads | ≈ 3,000 | none, by construction |
| `§609` | What is cut rather than converted | ≈ 2,850 | none |
| `§610` | The I/O reactor in Axle: one port per OS, symbols unchanged | 1,246 | §593 (or a workaround) |
| `§757` | The archives shipped without `std`: `no_std` on the stable toolchain, Windows parity | ≈ 30,000 | §593 (or option A) |

A `§592`–`§598` is **a language or tooling prerequisite**, not a conversion. The batches
`§599`–`§607` are ordered by what they require, from the least demanding to the most demanding.

---

## What Axle already does (verified)

| Capability | Status | Source |
|---|---|---|
| Raw pointers `ptr<T>` and `ptr`, dereference inside `unsafe { }`, casts `i64 ↔ ptr<T>` | present | `docs/public/interop/ffi.md` |
| Unchecked accesses (`getUnchecked`, `setUnchecked`, words `getU32LE`…) | present | same |
| `extern "C" fn` imported (`@link(symbol = …)`) and **exported** (with body), under a chosen name | present | `docs/public/interop/exporting.md` |
| `extern "C" struct` / `class`: a fixed imposed layout | present | `docs/public/interop/ffi.md` |
| Atomics `atomicrmw`/`cmpxchg` | **only** the methods of the stdlib cells `AtomicI32`, `AtomicI64`, `AtomicBoolean`, via `hir_analyses::atomic_lowering` | `crates/3-codegen/axle_codegen_lowering/src/ops/atomic.rs` |
| A runtime module written in Axle, shipped as bitcode and merged into the program | present for `lang.axle` and `console.axle` (215 lines); `build.rs` compiles them into `runtime.bc`, `axle_cli` links them with the stdlib bitcode | `crates/4-runtime/axle_runtime/src/embedded.rs`, `build/pipeline.rs` |
| A module portable per target: one path, one implementation | present | `docs/internal/overview/ports.md` |
| Vector types `vec<T,N>` and their builtins | present | `docs/internal/simd/` |

**What Axle cannot do (or has not been verified)**: see §592 to §597.

---

## Language and tooling prerequisites

### §592 — Axle has no modifiable global state 🟠

The allocator, the recyclers, the registries and the counters live in modifiable Rust `static`s.
On the Axle side, a `static` field is a **class constant**:
`docs/internal/language/declarations.md` notes that no form of writing into a `static` is known
(**Unverified**). Without modifiable global state, no piece holding process-wide state converts.

**What blocks**: a language decision (a modifiable `static`, atomic by default?).

**Guard**: a sample that increments a global counter from two threads.

### §593 — Axle has no thread-local variable 🟠

The runtime uses `thread_local!` in some forty places: the current context's arena, the
block recyclers, the exception slot, the thread's task table, the mailbox of the
carrier, the resume cells of coroutines. I found **no** Axle form for declaring one;
this must be checked in the grammar before concluding it is absent.

Without it, everything "per thread" stays in Rust: arena, recyclers, exceptions, scheduler.

Moving to `no_std` (§757) makes the question urgent: `thread_local!` disappears with `std`. One
way out asks nothing of the language: codegen emits the `thread_local` globals and the runtime
reaches them by address (option A of §757).

**What blocks**: a language decision. On single-threaded wasm, a global is enough (`wasm.md` §587).

### §594 — Axle's atomics cover only the stdlib cells 🟡

The `Shared` refcount, the locks, the mailbox (`inbox`, 14 atomic sites), the
carrier registry (`carrier/registry.rs`) and the `publish_once` lock need atomics on an
**arbitrary address**, with ordering (`acquire`, `release`, `seq_cst`), compare-exchange
and barrier. Codegen already knows how to emit the atomic refcount
(`axle_codegen_lowering/src/alloc/refcount/count.rs`); what is missing is the **surface**: a way to write
them from Axle on a `ptr<T>`.
`docs/internal/stdlib/concurrent.md` also notes that the ordered variants "stay native".

**Guard**: a multi-thread sample that increments by compare-and-swap.

### §595 — No "no allocation" mode for Axle code that underpins the allocator 🟡

An allocator written in Axle that allocates is circular: the ownership and `drop` passes
(`drop_insertion`) apply to the code that underpins them. A verified mode is needed in which a
runtime module **can neither allocate nor free**, refused by a named diagnostic, and where
ownership semantics apply only to raw pointers.

**Guard**: a `compile_fail` that allocates in a module marked as allocation-free.

### §596 — No import of a host function outside libc 🟡

For wasm, the seam is `memory.grow`, `fd_write`, `clock_time_get`, `proc_exit`: imports
from a named module (`wasi_snapshot_preview1`), not libc symbols. `@link(symbol = …)` names a
symbol; I have not checked that it can name a wasm import module. Depends on
[`wasm.md`](wasm.md) §586.

### §597 — A layout shared between Axle and the runtime has no single source for its structs 🟡

The headers (array, `Shared`, exception object, task context) are locked on both sides by
`offset_of!` (about twenty) and by `axle_common` constants. A struct declared in Axle
(`extern "C" struct`) then read by Rust duplicates the source of truth. The guard needed: **a test
that compares the Axle layout with Rust's**, like the "TRIPWIRE" already written by hand in
`lang.axle`, but mechanical.

### §598 — The proof harness for a conversion is not written 🟡

A conversion is not committed on "it compiles". The harness to put in place **before** the first batch:

1. **A baseline per converted function**: `axle bench` on `arena_micro` and the closest bench,
   before and after.
2. **An IR lock** (the `ir-lock` recipe: `emit_ir_raw`, a corpus, a non-vacuity floor) on what the
   generated program calls.
3. **The `alloc_balanced` sweep** (`-- --ignored`): a conversion that changes who frees turns red
   there.
4. **Stability of the 136 exported symbols**: a test that compares the set of symbols in
   `libaxle_runtime.a` before and after, so that a vanished symbol breaks at compilation and not
   at link.
5. **The existing contract tests as the specification**: before translating a file, its Rust tests
   are ported to compile-and-run `.axle` samples, and they must stay green afterwards (for example
   `coro/io_poller_contract_tests.rs` for §610).
6. **`check_staticlib_set_is_complete.sh`** and `axle_stdlib_drift`: the two guards that state that
   a set of archives stays coherent.

---

## Conversion batches

### §599 — The string and division leaves: replace the `rustc → .ll` workaround 🟡

**Where**: `ffi/marshal/{byte_at,char_count,string_clone,string_concat,string_free,string_len}.rs`
(387 lines), `strength_reduce.rs` (138), `simd_dispatch/vmath.rs` (251, see §603),
`mem/shared/shared_obj.rs` (348, see §605).

Six files are already **compiled separately to textual IR** by `build.rs` (`NATIVE_IR_LEAVES`) for
inlining into the program. This is the workaround for the archive's opacity. Written in Axle,
these leaves would live directly in the runtime's bitcode, without the `rustc` step.

**What it yields**: the removal of a mechanism (the registry, the `build.rs` step, the
forced `panic=abort`) and of the "host only" restriction. This is the batch where the gain in
simplicity is the clearest.

**Risks**: `string_free` touches the string recycler, which is thread-local (§593);
`strength_reduce` is the function whose "magic divisor" cost four fixes so that it can be
hoisted by LICM: the memory attribute that `build.rs` puts on it must be kept.

**Guard**: IR lock on `len`, `byte_at`, `string_concat`; baseline on a string bench.

### §600 — Pure functions: `hash`, `stackfmt`, diagnostic formatting 🟢

**Where**: `hash.rs` (91 lines, a `HashMap` hasher with a documented final folding step),
`stackfmt.rs` (115), the formatting of `diag.rs` (184) and of `exception/panic.rs` (184).

Arithmetic and buffers, without process state. The difficulty is the hasher: its dispersion
quality (the aligned keys of the `synchronized` registry) is a property that only a distribution
test guards. **A batch with no prerequisite**, the right first step to test §598.

### §601 — The file system (`fs_shims`) in Axle FFI, one port per OS 🟡

**Where**: `ffi/fs_shims/` (2,355 lines): `sys_unix/` (553, 46 libc calls), `sys_windows/`
(1,149, including 258 of UTF-8 ↔ UTF-16 conversion), `abi.rs`, `path.rs`, `tree.rs`.

It is **glue around system calls**: opening, listing, creating, deleting, `stat`. The stdlib
already has the precedent: `axle_rt_file_open` and the libc bindings `fread` / `fwrite` **with no
associated native** (`docs/internal/stdlib/README.md`). With `[port.*]`, the same import module
would choose `posix/`, `win32/` or `wasi/`.

**What it yields**: **portability** (the WASI port is a third implementation, not a rewrite in
Rust) and the disappearance of the Windows half of the Rust runtime (1,149 lines). No speed gain
is expected: these calls are dominated by the kernel.

**Risks**: the shape of `struct stat` and `dirent` per platform (`extern "C" struct`), access to
`errno`, and the path semantics on Windows (code page, `\\?\`).

### §602 — Arguments, environment, time, sleep, console output in Axle FFI 🟡

**Where**: `ffi/process_args/` (508), `ffi/process_env/` (485),
`ffi/os_env.rs`, `ffi/os_time.rs` (298), `ffi/os_sleep.rs` (224), `ffi/printf.rs` (367),
`ffi/stdio_streams.rs` (83).

Same nature as §601. Console output is already half in Axle (`console.axle` binds `puts` and
`fputs`). **Hard point**: `setEnv`/`unsetEnv` refuse once a second thread exists; this lock is
`concurrency/thread/spawn_latch.rs`, an atomic (§594), and the native side only reports it
(`docs/internal/stdlib/sys.md`).

### §603 — The SIMD kernels on Axle's `vec<T,N>` 🟡

**Where**: `simd_dispatch/{fma,reduce,vmath}.rs` (737 lines); CPU selection (`cpu_features.rs`,
149) and `mod.rs` (85) stay apart.

Loops over fixed lanes, which Axle's `vec<T,N>` and their builtins can express. Written in Axle,
the kernels are visible to LLVM, which can fold them into the caller (this is already what `vmath`
obtains, through `NATIVE_IR_LEAVES`).

**What it yields**: for wasm, the selection is made at compile time (`simd128` enabled or not),
without runtime CPU detection.

**Risk**: **numerical exactness**. `sin` and `cos` on four lanes are polynomials whose every
output bit counts; the IR lock must compare results on a corpus,
not only the shape of the code.

### §604 — Exceptions: registry, release, stash 🟡

**Where**: `exception/` (1,417 lines): `registry.rs` (143), `free.rs`, `stash.rs`, `context.rs`,
`payload.rs` (342), `native_throw.rs` (299), `slot.rs` (135), `panic.rs`, `verbose.rs`.

The model is a **poll after each call**: a slot `(ptr, class_id)` and three functions
(`__axle_throw`, `axle_has_exception`, `axle_take_exception`). There is no `setjmp`, no
`invoke`, no unwinding, which makes it the simplest piece of the runtime to convert *in
principle*.

**What blocks**: the slot is thread-local (§593) and the class registry holds an
`RwLock` (§594). Once these two prerequisites are lifted, `slot` and `registry` are direct
candidates. `payload.rs` carries the `compile_error!` of §585 of `wasm.md`: converting it to Axle
would make its layout an `extern "C" struct` declaration checked by §597.

### §605 — Tiered allocation: arena, recyclers, `Shared` refcount 🟠

**Where**: `mem/arena/` (1,423 lines: `bump.rs`, `chunk.rs`, `finalizers.rs`, `slot.rs`,
`state.rs`), `mem/recycle/` (434), `mem/shared/` (539: `refcount.rs`, `shared_obj.rs`).

This is **the batch that yields the most in speed**: these are the hottest paths of the
program, and today they are function calls in an archive. The `arena_micro` regression at 70 ms
came from non-inlined `axle_arena_mark` / `reset` calls. Written in Axle, the bump and the
headers fold into the calling code, with the facts sema establishes (known sizes,
non-null).

**What blocks, in order**: §592 (the arena's state), §593 (one arena per execution context,
parked on task switch), §594 (the atomic refcount), §595 (the recycler allocates). It is
therefore the heaviest batch in prerequisites.

**What is already done on the compiler side**: the atomic refcount is emitted by codegen
(`alloc/refcount/count.rs`), and the header offsets are `axle_common` constants with kernel
accessors. Writing it in Axle **would not recreate** what codegen already knows how to do: one
must decide who owns the truth, on pain of having two writers of the same fact (the repository
rule).

**Dominant risk**: measurements. Rust has `noalias` on its references and omits bounds checks; a
bump written in Axle that keeps its `panic_oob` would lose out. Unchecked `unsafe` accesses are
needed everywhere, plus an IR comparison before and after.

**Guard**: `arena_micro` and `alloc_balanced`. **Out of the batch**: `mem/arena/legacy.rs` (160)
is documented as never called by a compiled program: to delete, not to convert.

### §606 — The heap: the "huge" tier and the global allocator 🟡

**Where**: `mem/heap/` (706 lines): `global_alloc.rs` (185), `memory.rs` (306),
`huge_pages.rs`, `mapping_move.rs`, `mmap_registry.rs`.

- `global_alloc.rs` is only **Rust's** allocator (`GlobalAlloc` on libc): it disappears with
  the Rust it serves.
- `memory.rs` (the "huge" tier: `mmap`, `mremap`, `madvise`) is where a **port** makes
  sense: `mmap` on unix, `VirtualAlloc` on Windows, `memory.grow` on wasm. In Axle, these are
  three port files behind a single module path.

### §607 — The task scheduler 🟡

**Where**: `concurrency/` outside the seams, about 12,100 lines of logic: `wait/` (1,030: lists,
reentrant lock, rwlock, semaphore, latch), `channel/` (322), `task/` (1,688: table, control
block), `carrier/` (1,560), `coro/` (3,073 with `offload/` and `scheduler/`), `inbox/` (636),
`distribute/` (853), `synchronized/` (230), and a dozen top-level files (`frame_pool`, `refusal`,
`blocker/`, …).

These are data structures and policies, not system calls. **Convertible in
principle**, but only all together, because they share the task table and
deal in internal Rust types. It would require §592, §593, §594 **and** a solution for
the stack switch (§608).

**I do not recommend it now**: the speed gain is small (the cost of a scheduling is not the
function call), the risk is maximal (this is the code that produced the double-free bugs
documented in the repository's memory notes), and on wasm this batch
is cut (`wasm.md` §588).

### §608 — What must stay in Rust 🟢

By construction, Axle has no `asm`, no access to signals, and no thread primitives:

| Piece | Lines | Why |
|---|---|---|
| `stack/switch/` (`x86_64_unix`, `x86_64_win64`, `aarch64_aapcs64`, `aarch64_win64`, `context`, `teb`, `activation_*`) | 824 | assembly per architecture |
| `stack/grow*`, `stack/block*` | 1,240 | `SIGSEGV`/`SIGBUS`, `sigaltstack`, `mprotect`, Windows vectored handler |
| `sync/platform/` (`unix_futex`, `unix`, `windows`, `thread_id`) | 742 | `futex`, kernel locks |
| `thread/os_sys_*`, `os_thread.rs` | 210 | `pthread_create`, `CreateThread` |

These files are the **minimal OS seam** of the runtime after conversion. The I/O reactor is no longer among them: see §610. Reducing it further
would presuppose an inline `asm` surface in the language, which is not proposed here.

### §609 — What is cut rather than converted 🟢

| Piece | Lines | Decision |
|---|---|---|
| `profile/` (call-context profiling, stop signals) | 970 | stays Rust, absent from a limited build |
| `host/` (CPU count, cache sizes, LLC) | 865 | stays Rust; not applicable on wasm |
| `mem/stats/` (`--alloc-stats` counters) | 701 | stays Rust: it is a test instrument, not a hot path |
| `mem/arena/legacy.rs` | 160 | to delete (never called) |
| `simd_dispatch/cpu_features.rs` | 149 | stays Rust, replaced by a compile-time choice on wasm |

---

### §610 — The I/O reactor in Axle: one port per OS, symbols unchanged 🟡

**Where**: `crates/4-runtime/axle_reactor/src/` (1,246 lines: `lib.rs` 270, `queue.rs` 396,
`waiters.rs` 309, `platform.rs` 96, `slot.rs` 79, `poller.rs` 63, `ids.rs` 33), and its caller
`concurrency/coro/io_poller.rs` (252) with its contract tests
`io_poller_contract_tests.rs`.

**What it is today.** A separate crate that wraps `polling::Poller`, called **by C symbol**
(the names of `axle_common::abi::reactor_symbol`). It is not a separate crate for convenience:
a `polling` in the runtime's dependency graph would bring into every program the part of `std`
that carries the panic hook and the backtrace reader. The doc of `lib.rs` also says that
replacing `polling` with a hand-written `epoll` / `kqueue` / IOCP
changes **only this crate**.

**The conversion.** One module per OS, like the window library under `tests/programs/` (whose `axle.toml`
declares `[port.win32]`, `[port.x11]`, `[port.wayland]`, and whose backends call the system
through `extern "C" from "…"` and `extern "C" struct`):

| Port | Calls | Note |
|---|---|---|
| Linux | `epoll_create1`, `epoll_ctl`, `epoll_wait` | the simplest |
| macOS | `kqueue`, `kevent` | of the same order |
| Windows | `CreateIoCompletionPort`, `GetQueuedCompletionStatusEx` | **the hardest**: IOCP answers by *completion*, the reactor by *readiness*; `polling` does this adaptation, to be redone |
| WASI | `poll_oneoff` | clocks and file descriptors only, no sockets: this is the most reduced target |

The reactor is exported under the **same C symbols** through `extern "C" fn` with body
(`docs/public/interop/exporting.md`): the Rust runtime and `io_poller` do not change. The
`std`-exclusion pattern disappears, since Axle code has none.

**What must be translated, and from where.**

- `queue.rs` and `waiters.rs` (about 700 lines): the logic of the reactor. It is in the
  repository.
- **The part that talks to the OS is not there**: it is in the `polling` crate. It must be
  translated from its (public) sources or written from the manual pages. Giving only the 1,246
  lines of `axle_reactor` translates only the glue.

**What blocks.**

- **One event queue per thread.** The reactor keeps one in thread-locals (4 sites: `poller.rs`,
  `queue.rs`, `slot.rs`). Either §593, or a workaround: the queue lives in a
  structure that the caller supplies at each call. **To check against `io_poller`**: the
  workaround changes the design, it is no longer a translation.
- The state shared between threads (closing a socket must be posted to each event-loop thread)
  requires §594.
- The layout of `struct epoll_event` (packed on x86-64) and of `struct kevent`: an
  `extern "C" struct` per platform, with the test of §597.

**What it yields.** Wasm portability (one more port, not a rewrite), the disappearance of the
`polling` dependency, and the removal of one archive from the set of four (`check_staticlib_set_is_complete.sh`
and `tools/scripts/build-libs.sh` to be kept in line). **No speed gain expected**: the time is spent
waiting on the kernel.

**Not verified**: the contents of `queue.rs` and `waiters.rs`, the exact behaviour of `polling`
on IOCP, and whether the reactor archive can be removed without breaking an existing link.

**Guard**: the contract tests of `io_poller` ported to `.axle` samples, red before the conversion;
an `alloc_balanced` sweep; the comparison of the `axle_reactor_*` symbols before and after (13
names in `axle_common`).

---

## The runtime without `std`

### §757 — The archives shipped without `std`: `no_std` on the stable toolchain, Windows parity 🔴

> Catch-boundary inventory: `catch_unwind` has three production sites, `concurrency/thread/os_thread.rs`, `concurrency/coro/offload/pool.rs` and `concurrency/coro/scheduler/capture.rs`. They are the exact set that must move to a non-unwinding boundary before the archives drop `std`; the list is kept in `docs/internal/runtime/migration-to-axle.md`.

**The invariant.** The runtime, the native stdlib, TLS and the reactor **never** emit a Rust
panic: no binary produced by Axle contains the `std` panic reporter, its backtrace (`gimli`,
`addr2line`) or the demangler (`rustc_demangle`). An impossible case leaves through Axle's door,
`axle_panic_msg` / `axle_panic_oob` (`exception/panic.rs`): `diag::report`, then
`libc::exit(1)`.

**The measured state (20 November 2026).** The invariant holds only for the archives of
`tools/scripts/build-libs.sh` (`std` recompiled, `-Cpanic=immediate-abort`, nightly). Those that a
`cargo build` produces, and that `./target/release/axle` links, violate it for **every** program:

| Program (`-O 2`, archives from `target/release`) | Size | `rustc-demangle` |
|---|---|---|
| `fn main() : i32 { return 0; }` | 303,880 bytes | present |
| `println(42)` | 309,448 bytes | present |
| string concatenation | 309,448 bytes | present |
| `ArrayList<i64>` + `add` + `size` | 315,320 bytes | present |

**The root cause, proven by bisection.** It is not our code: `return 0` only runs `main` →
`__axle_exit` → `halt::exit` → `libc::exit`. It is `.eh_frame`:

1. The link pulls in an object from `std`, `core` or `alloc` as soon as **one** loaded object
   references one of their symbols, even from dead code: archive extraction precedes garbage collection.
2. These objects are precompiled with unwinding: their CIEs name `rust_eh_personality`.
3. `lld`, `bfd` and `gold` keep the personality of a CIE even when no FDE is live. The personality
   reaches `core::panicking::panic_fmt`, then `rust_begin_unwind`, the default hook, the backtrace
   and the demangler.

| Link of `return 0` on the minimal set (13 objects out of 363) | Size | Demangler |
|---|---|---|
| as is | 304,000 bytes | yes |
| `.eh_frame` removed from all objects | 4,064 bytes | no |
| the table of a single `std` / `core` / `alloc` / `gimli` / `object` / `addr2line` object restored | 270,216 to 293,752 bytes | yes |
| the table of our runtime alone restored | 4,096 bytes | no |
| `.init_array` of `std` removed | unchanged | yes |
| `p0.o` + the single `axle_runtime` object (without `std`) | 4,096 bytes, exit 0 | no |

**Repro.** `ar x` of `target/release/libaxle_runtime.a` in a folder, then
`clang-21 -fuse-ld=lld -no-pie -Wl,--gc-sections -Wl,-s p0.o -Wl,--start-lib <objets> -Wl,--end-lib -lpthread -ldl -lm -lrt -lutil`,
and `objcopy --remove-section=.eh_frame --remove-section=.rela.eh_frame` on the objects. The
`--why-live` of `lld` 21 crashes on these archives (crash in `markLive`, whatever the symbol):
bisection per object, then per section, is the method that decides.

**Consequence.** Removing our own panic calls is necessary and **is not sufficient**:
as soon as an object of `core` or `std` is pulled in, its table brings everything back. Two
sources, both to be closed.

**Source 1 — our panic calls.** Undefined symbols of the `axle_*` objects of `target/release`
(`nm -u` survey):

| Archive | `axle_*` objects with at least one panic edge |
|---|---|
| `libaxle_runtime.a` | 16 |
| `libaxle_stdlib.a` (embeds the runtime) | 27 |
| `libaxle_tls.a` | 12 |
| `libaxle_reactor.a` | 10 |

| Rust form | Symbol pulled in | Replacement |
|---|---|---|
| `v[i]`, `&s[a..b]` | `panic_bounds_check`, `slice_index_fail` | proven index, or `get` then Axle's door |
| `Vec::push` / `reserve`, `String` | `RawVec::grow_one`, `raw_vec::handle_error`, `handle_alloc_error` | fallible growth (`try_reserve`) that exits through Axle's door |
| `unwrap()`, `expect()` | `option::unwrap_failed`, `expect_failed`, `result::unwrap_failed` | explicit `match`, refusal as a value |
| `format!` | `alloc::fmt::format::format_inner` | writing into a fixed buffer (`diag`) |
| `RefCell` | `panic_already_borrowed` | `Cell` / `UnsafeCell` under a documented invariant |
| `thread_local!` with niche | `thread::local::panic_access_error` | accessor returning `Option<R>` (see `perf.md` §6.9) |
| `HashMap` | `hashbrown::raw::Fallibility::capacity_overflow` | fallible table |
| `assert!`, `%` on a variable divisor | `assert_failed`, `panic_const_rem_by_zero` | explicit test towards Axle's door |

**Source 2 — `std` itself.** It closes only by no longer linking `std`: the shipped crates move to
`#![no_std]` + `alloc` + `libc` (and Win32), with:

- our `#[panic_handler]`, which calls `axle_panic_msg`;
- our empty `rust_eh_personality`: the CIEs of `core` / `alloc` name it, and ours pulls in
  nothing;
- the shipped crates compiled with `panic = "abort"` (already in `[profile.release]`).

**The blocking point: per-thread variables.** `thread_local!` exists only in `std`, and
`#[thread_local]` is reserved for nightly. 57 sites in 43 files (arena, recyclers, exception slot,
task table, carrier mailbox, reactor queue), including hot paths (the exception poll after each
call). Three ways out, to decide before batch 3:

| Option | Mechanism | Cost | Relation to the conversion |
|---|---|---|---|
| A | codegen emits the LLVM `thread_local` globals; the runtime accesses them by address | compiler workstream; no runtime cost | "sema decides, codegen transcribes": the compiler already knows the runtime's ABI |
| B | the modules carrying per-thread state move to Axle | depends on §593 | advances the conversion |
| C | `pthread_getspecific` / `TlsGetValue` | one call per access, unacceptable on the exception poll | none |

**Windows parity from the first commit.** 27 files have a Windows variant. Each module
is rewritten on libc **and** on Win32 in the same commit; no mixed regime, the cross-platform
seam stays true at every step (`check_windows_cross.sh`).

**What moves to Axle instead of being rewritten in `no_std` Rust.** Everything this file already
classifies as convertible: pure functions (§600), files (§601), arguments / environment / time /
console (§602), SIMD kernels (§603), then the reactor (§610) once §593 is decided. What stays in
Rust is the OS seam of §608, rewritten in `no_std`.

**The batches, in order, one tested commit per batch:**

1. **The guard, red first.** An integration test that links Axle programs (empty,
   console, strings, collections, exceptions, async) with the ordinary archives and refuses any
   symbol or string from `rustc_demangle`, `gimli`, `std::panicking`. It tightens batch by batch;
   a program that passes never turns red again.
2. **`axle_common`**: the part the runtime reads becomes `core` + `alloc`; the compiler keeps
   `std` (`cfg_attr(not(feature = "std"), no_std)`).
3. **`axle_runtime`**: `no_std`, panic handler, personality, libc / Win32, the chosen solution
   for per-thread variables. At its end, a program without networking no longer links `std` at all.
4. **The native stdlib**: what can be written in `.axle` goes there (§600 to §603), the rest in
   `no_std` on libc / Win32.
5. **`axle_reactor` and `axle_tls`** last: they are linked only by programs that do
   networking. `polling` has no `std`-less mode (replaced, §610); `rustls` has one, to check
   with `ring`.
6. **An `axle_internal_lint` pass** that forbids, in the shipped crates, `std::`,
   `unwrap`, `expect`, `format!`, unproven indexing and `RefCell` (a Rust rule, not a `check_*.sh`).

**What it yields.** The floor of a binary goes from ~300 KB to a few KB **without nightly**;
`tools/scripts/build-libs.sh` and its nightly become useless (and `llvm21-rust-pin` is simplified).

**Not verified.** That `rustls` + `ring` link without `std` in our configuration; the real cost of
option A on the exception poll; that `-Cpanic=abort` suffices to remove the CIEs of our own
objects.

**Guard**: the test of batch 1; the pass of batch 6; `perf.md` §6.9 (the floor) closes with this
one.

---

## What would remain in Rust at the end

If §599 to §606 succeed: the **OS seam** of §608 (about 3,000 lines), the scheduler of
§607 (about 12,100 lines, as long as it is not converted), profiling, counters and the host
detection (about 2,700). That is a bit **less than two thirds** of the current runtime. What
leaves for Axle is the pure logic, the allocation, the OS shims and the reactor (§599 to §606 and
§610, about 11,000 lines), not the scheduler: it is the heaviest, and the one that is
converted last, or never.

## Proposed order

1. **§598** (the harness) and **§600** (pure functions): test the method with no prerequisite.
2. **§599** (the `rustc → .ll` leaves): the clearest simplicity gain.
3. **§601** and **§602** (OS shims in FFI with ports): the portability gain, useful to
   `wasm.md`.
4. **§592**, **§593**, **§594** (language decisions): to be settled together, they unblock the rest.
5. **§603** (SIMD), then **§604** (exceptions).
6. **§605** (allocation): the speed gain, once the prerequisites are in place and measured on
   `arena_micro`.
7. **§606** (heap) with the ports of `wasm.md`, and **§610** (reactor): `epoll` and `kqueue`
   first, IOCP last.
8. **§607**: only if a reason appears.

**§757** (the runtime without `std`) is pursued in parallel: its batch 1 (the guard) and the removal
of our panic calls depend on nothing; its batch 3 waits for the decision on per-thread variables
(§593 or option A).

## What is not verified

- That Axle cannot declare a thread-local or a modifiable global state (§592, §593): to be
  confirmed in the grammar.
- That Axle code written with raw pointers reaches Rust's performance on an arena bump
  (§605): no measurement.
- The shape of the `build.rs` → `runtime.bc` link for code that has state (today, 215
  lines with no state).
- That `@link(symbol = …)` can name a wasm import module (§596).
- The contents of most files: the classification comes from the dependencies and the role.
