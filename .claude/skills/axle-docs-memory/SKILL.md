---
name: axle-docs-memory
description: "Axle memory model — the storage tiers (stack, arena, heap, huge-alloc, Shared refcount), ownership keywords (`mut` / `own` / borrowed), escape analysis and stack promotion, the E0501–E0506 flow lattice, `own ↔ Shared<T>` transitions, destructors / `defer` / RAII, allocator routing, the thread-local block recycler, and sema-computed parameter ABI attributes. Load before any question about allocation, teardown, leaks, double-free, refcounting, or which tier a site got."
---

# Axle — memory model

No GC, no user-facing borrow checker: ownership is two prefix keywords plus
`Shared<T>`, and the **tier** is picked by the compiler via escape analysis.

## Read first

- @docs/internal/memory/README.md — the model on one page: the four tiers table, the one HIR variant per tier, and the navigation into `tiers/`, `ownership/`, `runtime/`.
- @docs/internal/memory/philosophy.md — why no GC (p99 tail latency) and why no borrow checker, with what replaces each.

## Tiers

- @docs/internal/memory/tiers/overview.md — the four tiers side by side, and the tier decision as a stamped HIR variant.
- @docs/internal/memory/tiers/stack.md — the fastest allocation: `alloca` in the entry block, and the two paths that reach it.
- @docs/internal/memory/tiers/heap.md — the default `new T(...)` path: which allocations land here, and deterministic teardown by dtor / `free`.
- @docs/internal/memory/tiers/huge-alloc.md — why a statically ≥ 2 MiB heap allocation swaps `malloc` for the runtime huge-page allocator, and the alignment reason behind it.
- @docs/internal/memory/tiers/arena.md — the thread-local bump allocator: 64 KiB chunks, its freelist, and the reset-to-mark protocol that keeps a reset O(chunks since mark).
- @docs/internal/memory/tiers/shared-refcount.md — `Shared<T>`: atomic strong refcount, the 16-byte header, and when sema reaches for it.
- @docs/internal/memory/tiers/dynamic-arrays.md — `new T[count]` / `drop arr`: the libc-backed contiguous buffer under every dynamic array.

## Ownership

- @docs/internal/memory/ownership/keywords.md — the two optional parameter prefix keywords and what the default (borrowed, read-only) means.
- @docs/internal/memory/ownership/escape-analysis.md — how the compiler decides which `new T(...)` can live on the stack, and where the pass runs in the order.
- @docs/internal/memory/ownership/flow-lattice.md — the branch-aware fixpoint over typed bindings that catches use-after-move, double-move and refcount imbalance (E0501–E0506).
- @docs/internal/memory/ownership/transitions.md — `own ↔ Shared<T>` crossings: why they are explicit operations with a typed HIR form rather than an implicit conversion.

## Runtime side

- @docs/internal/memory/runtime/allocator-routing.md — sema decides the tier, codegen reaches the symbol: the routing table from HIR variant to allocator.
- @docs/internal/memory/runtime/destructors.md — auto-invoked destructors, LIFO `defer`, RAII, and the synthetic `__dtor` a `drop()` member compiles to.
- @docs/internal/memory/runtime/block-cache.md — the thread-local size-classed LIFO recycler that intercepts matching `alloc` / `free` pairs.
- @docs/internal/memory/runtime/abi-attributes.md — the LLVM parameter attributes (`nonnull`, `noundef`, `noalias`, `readonly`, `writeonly`, `nocapture`) sema computes and codegen stamps.

## Related

- @docs/internal/sema/analyses/lowering-stamps/allocation.md — the stamps that carry the tier decision and the fill-value shortcut.
- @docs/internal/sema/transforms/escape-promote.md — `escape::promote_stack_allocations`, the pass behind stack promotion.
- @docs/internal/codegen/lowering/memory.md — the codegen half: `HirAllocStrategy` dispatch, GEPs, lifecycle.
- @docs/internal/errors/codes/ownership-and-bounds.md — the diagnostics these rules emit.
