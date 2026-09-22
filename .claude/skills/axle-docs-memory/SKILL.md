---
name: axle-docs-memory
description: "Axle memory model — the storage tiers (stack, arena, heap, huge-alloc, Shared refcount), ownership keywords (`mut` / `own` / borrowed), escape analysis and stack promotion, the E0501–E0508 flow lattice, `own ↔ Shared<T>` transitions, destructors / `defer` / RAII, allocator routing, the thread-local block recycler, and sema-computed parameter ABI attributes. Load before any question about allocation, teardown, leaks, double-free, refcounting, or which tier a site got."
---

# Axle — memory model

No GC, no user-facing borrow checker: ownership is two prefix keywords plus
`Shared<T>`, and the **tier** is picked by the compiler via escape analysis.

## Read first

- @.claude/docs/memory/README.md — the model on one page: the four tiers table, the one HIR variant per tier, and the navigation into `tiers/`, `ownership/`, `runtime/`.
- @.claude/docs/memory/philosophy.md — why no GC (p99 tail latency) and why no borrow checker, with what replaces each.

## Tiers

- @.claude/docs/memory/tiers/overview.md — the four tiers side by side, and the tier decision as a stamped HIR variant.
- @.claude/docs/memory/tiers/stack.md — the fastest allocation: `alloca` in the entry block, and the two paths that reach it.
- @.claude/docs/memory/tiers/heap.md — the default `new T(...)` path: which allocations land here, and deterministic teardown by dtor / `free`.
- @.claude/docs/memory/tiers/huge-alloc.md — why a statically ≥ 2 MiB heap allocation swaps `malloc` for the runtime huge-page allocator, and the alignment reason behind it.
- @.claude/docs/memory/tiers/arena.md — the thread-local bump allocator: 64 KiB chunks, its freelist, and the reset-to-mark protocol that keeps a reset O(chunks since mark).
- @.claude/docs/memory/tiers/shared-refcount.md — `Shared<T>`: atomic strong refcount, the 16-byte header, and when sema reaches for it.
- @.claude/docs/memory/tiers/dynamic-arrays.md — `malloc<T>(count)` / `Free(arr)`: the libc-backed contiguous buffer under every dynamic array.

## Ownership

- @.claude/docs/memory/ownership/keywords.md — the two optional parameter prefix keywords and what the default (borrowed, read-only) means.
- @.claude/docs/memory/ownership/escape-analysis.md — how the compiler decides which `new T(...)` can live on the stack, and where the pass runs in the order.
- @.claude/docs/memory/ownership/flow-lattice.md — the branch-aware fixpoint over typed bindings that catches use-after-move, double-move and refcount imbalance (E0501–E0508).
- @.claude/docs/memory/ownership/transitions.md — `own ↔ Shared<T>` crossings: why they are explicit operations with a typed HIR form rather than an implicit conversion.

## Runtime side

- @.claude/docs/memory/runtime/allocator-routing.md — sema decides the tier, codegen reaches the symbol: the routing table from HIR variant to allocator.
- @.claude/docs/memory/runtime/destructors.md — auto-invoked destructors, LIFO `defer`, RAII, and the synthetic `__dtor` a `drop()` member compiles to.
- @.claude/docs/memory/runtime/block-cache.md — the thread-local size-classed LIFO recycler that intercepts matching `alloc` / `free` pairs.
- @.claude/docs/memory/runtime/abi-attributes.md — the LLVM parameter attributes (`nonnull`, `noundef`, `noalias`, `readonly`, `writeonly`, `nocapture`) sema computes and codegen stamps.

## Related

- @.claude/docs/sema/analyses/lowering-stamps/allocation.md — the stamps that carry the tier decision and the fill-value shortcut.
- @.claude/docs/sema/transforms/escape-promote.md — `escape::promote_stack_allocations`, the pass behind stack promotion.
- @.claude/docs/codegen/lowering/memory.md — the codegen half: `HirAllocStrategy` dispatch, GEPs, lifecycle.
- @.claude/docs/errors/codes/ownership-and-bounds.md — the diagnostics these rules emit.
