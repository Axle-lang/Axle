---
name: axle-hunt-runtime
description: "Bug-hunt map of the native runtime — `axle_runtime` (memory tiers: shared refcount blocks, per-thread block caches, frame pool, global and huge allocators, arena; stackful task context switch per platform; coroutines and the event loop; exception slot; FFI marshalling; profile; SIMD dispatch), `axle_reactor` and `axle_tls`. Pervasive `unsafe`: headers read from raw pointers, thread-local state, hand-written assembly, allocator size classes, panics that must not cross `extern \"C\"`. Use when auditing or changing anything under `crates/4-runtime` or a runtime symbol the compiler links."
---

# Hunting in the runtime

Part of `axle-guide-bug-hunt`. The runtime is **the most `unsafe`-dense region** and every
generated binary links it. Be maximally suspicious: each block is a proof obligation, and where a
safe formulation exists it must replace the pointer arithmetic.

## The region

`axle_runtime/src/{mem, concurrency, exception, ffi, host, profile, simd_dispatch, stress}`:

- `mem/`: `shared/` (the `Shared<T>` block `[strong | weak | size]` header and `axle_shared_alloc`/`free`, atomic and plain refcount), `recycle/` (`BlockCache<ALIGN, STEP, N>` per-thread free-lists, `shared_cache`), `heap/` (global allocator with a platform seam, huge-page tier, `memory.rs` zeroing), arena, `alloc_stats`.
- `concurrency/`: `stack/switch/` (hand-written context switch per ABI: `x86_64_unix`, `x86_64_win64`, `aarch64_*`, the `TaskContext` record), `coro/` (join, handle arrays), `frame_pool`, thread and handle space, carrier pool, event loop.
- `exception/slot.rs` (thread-local pending exception, `axle_has_exception`, throw/take), `ffi/marshal/` (strings, byte lengths, the string header), `host`, `profile`, `simd_dispatch`; plus `axle_reactor` (IO reactor) and `axle_tls`.

The compiler links **four static archives** (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`) and refuses to run without any of them.

## Read first

- @docs/internal/runtime/README.md, @docs/internal/runtime/modules/{memory,concurrency,ffi-and-exceptions,native-ir-leaves}.md
- @docs/internal/memory/runtime/{allocator-routing,block-cache,destructors,abi-attributes}.md, @docs/internal/memory/tiers/{shared-refcount,huge-alloc,arena}.md
- @docs/internal/concurrency/{handle-space,io-reactor,thread-world,async-world,frame-teardown}.md
- @crates/4-runtime/axle_runtime/README.md if present, and the module `//!` of the file you audit (entry/exit invariants).

## Relations worth knowing (discovered, not assumed)

- **Header layouts are shared constants** in `axle_common::limits` (`SHARED_HEADER_SIZE`, `ARRAY_HEADER_SIZE`, `ARRAY_HEADER_KIND`, offsets, `const` asserts). The runtime must read headers through them; a test that builds a header **independently of the producer** (as `coro/tests.rs` does with `i64_array_with_header`) is the right shape.
- **Two OOM policies on purpose**: a `Shared<T>` block aborts (like `Rc::new`), a string buffer returns null so the runtime can raise `IllegalStateException`. `BlockCache::alloc` vs `try_alloc` express it; a caller on the wrong one turns a recoverable error into an abort or a null deref.
- **Blocks cross threads**: the frame pool parks a block minted on another thread; the shared block cache is per-thread free-lists. A free with the wrong `size`/class, or to a different cache than the allocator, corrupts a free list.
- **Atomicity is per class and elected by sema** (`RefcountAtomicity` stamped on the node). The runtime's entry points must be correct for both disciplines when called through the same symbol; a plain count on a block reachable from two threads is a torn count and a double free.
- **Context switch**: `TaskContext` is `repr(C)` with `sp` first; the Windows arms take field offsets as `const` operands (`offset_of!`) and must move the **TIB stack bounds** with `sp` or the OS stops describing the stack the thread is on (no guard page, no overflow detection). Callee-saved sets differ per ABI (`rsi`/`rdi` on Win64). Every arm needs its own switch test.
- **Exceptions**: the slot is thread-local; the generated code polls `axle_has_exception` after calls and takes the exception before running `finally`. A panic must **never unwind across `extern "C"`**.
- **Platform seam in the allocator**: Windows over-aligned blocks come from `_aligned_malloc` and **must** be freed with the matching `_aligned_free`; mixing the pairs is heap corruption.

## How a bug is born here

- Reading a header before checking the pointer is non-null and the block is the right kind; trusting a length from a header a caller could have corrupted.
- `offset`/`add`/`sub` past the allocation; a `size` rounded differently on alloc and free (size classes); `align` not a power of two or smaller than the header.
- Data races: a `Send`/`Sync` impl nobody checked, a non-atomic counter reachable cross-thread, a thread-local accessed after its destructor ran, a free-list used during teardown.
- Reentrancy: an allocator call from a signal or a coroutine switch; a callback invoked while a lock or free-list is held.
- Integer edge cases in size computation (`count * size + header`), `usize`↔`i64` casts, `isize::MAX` clamps.
- A destructor or `drop` of a runtime type running **twice**.

## Census

- `Grep` `unsafe` — every block: is the `// SAFETY:` true against its callers?
- `Grep` `\.(add|sub|offset|offset_from)\(|from_raw_parts|transmute|as \*(const|mut)` — pointer arithmetic and reinterpretation.
- `Grep` `unsafe impl (Send|Sync)`; `Grep` `static mut|thread_local!`.
- `Grep` `extern "C" fn` — must not panic: `catch_unwind` or no panicking operation inside.
- `Grep` `Ordering::Relaxed` — each needs a reason.
- `Grep` `as (u32|i32|usize|isize)` in size paths.

## Tests and tools

Runtime unit tests beside each module; `stress/` (refcount drop races across threads, barriers); platform-arm switch tests; the fuzz targets `fuzz_runtime_arena`, `fuzz_runtime_refcount`, `fuzz_runtime_exception`; the compile-and-run corpus (a double free shows as a wrong exit code or a SIGSEGV); `--alloc-stats` for balance. **Build traps**: the staticlibs are separate targets that nothing builds for you; a stale `target/debug/deps/axle_runtime.lib` shadows the fresh archive; shipped archives are built by `tools/scripts/build-libs.sh` (dated nightly, `-Zbuild-std`) and differ from dev archives — use them before quoting a size.

## Reports

`.claude/audit/runtime/RUNTIME_<subfolder>_<subject>_<date>.md` (`mem_shared`, `mem_recycle`, `mem_heap`, `concurrency_stack_switch`, `concurrency_coro`, `exception`, `ffi_marshal`, `reactor`, `tls`).
