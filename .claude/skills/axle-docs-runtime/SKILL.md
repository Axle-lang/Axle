---
name: axle-docs-runtime
description: "The Axle runtime — the pre-loaded `.axle` modules (console, lang root types) and the `libaxle_runtime.a` Rust crate (allocators, refcount, recyclers, FFI marshalling, exception dispatch, concurrency, SIMD dispatch, diagnostic primitives), including the native-IR-leaf fold that inlines hot Rust leaves into user code. Load when editing `crates/4-runtime/`, touching an `__axle_*`/`axle_*` symbol's implementation, or debugging a link-time or marshalling failure."
---

# Axle — runtime

Two things share the name: the `.axle` modules loaded before any `std/*`, and
the Rust crate that becomes `libaxle_runtime.a`.

## Read first

- @docs/internal/runtime/README.md — both halves: the auto-imported `.axle` prelude, the `src/` taxonomy (`mem/`, `concurrency/`, `ffi/`, `exception/`, `simd_dispatch/`, `profile/`, `host/`) and the `#[path]` mapping to flat module names.

## Start from the question

| You ask | Open |
|---|---|
| What does a carrier do on each turn, and what happens at a `spawn` or an `await`? | @docs/internal/runtime/modules/concurrency/carrier-loop.md |
| How does a task reach another thread, and how does its result come back? | @docs/internal/runtime/modules/concurrency/injector-and-loans.md |
| Which carrier owns this handle, and how does the pool boot? | @docs/internal/runtime/modules/concurrency/carrier-registry.md |
| How is a coroutine resumed, and where does a blocking call go? | @docs/internal/runtime/modules/concurrency/coroutines-and-blocking.md |
| Why does this wait not wake, or hold its thread? | @docs/internal/runtime/modules/concurrency/waits-and-parking.md |
| Who switches stacks, and what does a stack overflow report? | @docs/internal/runtime/modules/concurrency/stackful-tasks.md |
| What runs when a thread ends, and what is a `synchronized` lock? | @docs/internal/runtime/modules/concurrency/threads-and-locks.md |
| Which run-time limit did the program meet? | @docs/internal/runtime/modules/concurrency/limits.md |
| Should this Rust native be written in Axle? | @docs/internal/runtime/migration-to-axle.md |

## The `.axle` side

- @docs/internal/runtime/console.md — the bare `print` / `println` / `eprint` / `eprintln` vocabulary, the typed printf families, and why `class Console` still exists.
- @docs/internal/runtime/lang.md — the root types `Object` / `Exception` / `Closeable` and the failure-branch roots.

## The Rust side

- @docs/internal/runtime/modules/memory.md — every allocator the runtime owns; sema picks the tier, codegen calls the symbol, nothing here decides placement.
- @docs/internal/runtime/modules/concurrency.md — the stackful-task and coroutine backings behind `Future<T>`, the OS-thread backing behind `Thread`, the carrier pool and its injector, the stack substrate and its fault path, the wait primitives, the handle table, and a thread's teardown order.
- @docs/internal/runtime/modules/concurrency/carrier-loop.md — the turn of a carrier, the entries a program reaches, the task table.
- @docs/internal/runtime/modules/concurrency/carrier-registry.md — which carriers exist, handle ownership, the boot of the pool.
- @docs/internal/runtime/modules/concurrency/injector-and-loans.md — a task or a frame crossing to a peer, the wake, the loan and its return.
- @docs/internal/runtime/modules/concurrency/coroutines-and-blocking.md — the resume round, the reactor park, the offload of a blocking call.
- @docs/internal/runtime/modules/concurrency/waits-and-parking.md — which waits park, channels, inboxes, and where a wake goes.
- @docs/internal/runtime/modules/concurrency/stackful-tasks.md — the reserved stack, the hand-written switch, growth and faults.
- @docs/internal/runtime/modules/concurrency/threads-and-locks.md — OS threads, the `synchronized` registry, platform locks, teardown order.
- @docs/internal/runtime/modules/concurrency/limits.md — stack, carrier count, offload cap, and what has no route in the code.
- @docs/internal/runtime/modules/ffi-and-exceptions.md — how a `string` and an exception cross the C boundary, the filesystem shims, class-table exception dispatch.
- @docs/internal/runtime/modules/native-ir-leaves.md — how a few hot Rust leaves cross the opaque staticlib boundary and get inlined into generated code, and why the fold stops where it does.

## Moving code out of Rust

- @docs/internal/runtime/migration-to-axle.md — a verdict per Rust file: Axle now, Axle once a named feature exists, or Rust and why.

## Related

- @docs/internal/memory/runtime/allocator-routing.md — the routing table from HIR allocation variant to allocator symbol.
- @docs/internal/memory/runtime/block-cache.md — the recycler implementation, in `mem/recycle/block_cache.rs`.
- @docs/internal/memory/tiers/huge-alloc.md — the huge-page allocator defined in `mem/heap/memory.rs`.
- @docs/internal/simd/cpu-dispatch.md — `axle_runtime::simd_dispatch`, the multi-versioned SIMD kernels selected at startup.
- @docs/internal/codegen/runtime-interface/ffi-resolver.md — how codegen resolves an internal role to the symbol this crate defines.
