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

## Start from the question

| You ask | Open |
|---|---|
| Which tier did this allocation get, and why? | @docs/internal/memory/tiers/overview.md, then @docs/internal/memory/ownership/escape-analysis.md |
| Does the callee keep my argument, or may I release it? | @docs/internal/memory/ownership/call-retention.md |
| May the caller release what this call returned? | @docs/internal/memory/ownership/fresh-call-results.md |
| Who frees the elements of an array? | @docs/internal/memory/tiers/element-cleanup-walk.md |
| Who frees an array passed as an argument? | @docs/internal/memory/tiers/parameter-buffer-release.md |
| Freed twice, or read after its release? | @docs/internal/memory/runtime/exit-chain.md, then @docs/internal/sema/transforms/drop-insertion/ledger.md |
| Never released? | @docs/internal/memory/runtime/destructors.md, then @docs/internal/sema/transforms/drop-insertion/off-ledger.md |
| Leaked or freed twice only when something throws? | @docs/internal/memory/runtime/propagated-exception.md, then @docs/internal/memory/runtime/unwind-floor.md |
| Who releases an argument given to `spawn`, `await` or a `Thread`? | @docs/internal/memory/runtime/task-and-thread-results.md |
| What does a class without a `drop()` release? | @docs/internal/memory/runtime/synthesised-destructors.md |
| What do `drop x;` and `defer` do, and in which order? | @docs/internal/memory/runtime/explicit-drop.md, then @docs/internal/memory/runtime/defer.md |
| Who owns a struct, its copy, or an array of structs? | @docs/internal/memory/ownership/aggregates.md |

## Tiers

- @docs/internal/memory/tiers/overview.md — the four tiers side by side, and the tier decision as a stamped HIR variant.
- @docs/internal/memory/tiers/stack.md — the fastest allocation: `alloca` in the entry block, and the two paths that reach it.
- @docs/internal/memory/tiers/heap.md — the default `new T(...)` path: which allocations land here, and deterministic teardown by dtor / `free`.
- @docs/internal/memory/tiers/huge-alloc.md — why a statically ≥ 2 MiB heap allocation swaps `malloc` for the runtime huge-page allocator, and the alignment reason behind it.
- @docs/internal/memory/tiers/arena.md — the thread-local bump allocator: 64 KiB chunks, its freelist, and the reset-to-mark protocol that keeps a reset O(chunks since mark).
- @docs/internal/memory/tiers/shared-refcount.md — `Shared<T>`: atomic strong refcount, the 16-byte header, and when sema reaches for it.
- @docs/internal/memory/tiers/dynamic-arrays.md — `new T[count]` / `drop arr`: the libc-backed contiguous buffer under every dynamic array.
- @docs/internal/memory/tiers/element-cleanup-walk.md — the release each element gets before the buffer is freed, and the evidence it needs.
- @docs/internal/memory/tiers/parameter-buffer-release.md — who frees a buffer a parameter names, borrowed or `own`.
- @docs/internal/memory/tiers/inline-array-stores.md — a `T[N]` value stored into a `T[]` or `T[N]` slot: header or none.

## Ownership

- @docs/internal/memory/ownership/keywords.md — the two optional parameter prefix keywords and what the default (borrowed, read-only) means.
- @docs/internal/memory/ownership/escape-analysis.md — how the compiler decides which `new T(...)` can live on the stack, and where the pass runs in the order.
- @docs/internal/memory/ownership/arena-promotion.md — which escaping allocation joins the arena, and which stays on the heap.
- @docs/internal/memory/ownership/call-retention.md — whether the callee keeps an argument past the call.
- @docs/internal/memory/ownership/fresh-call-results.md — when a call's result is the only owner of its storage.
- @docs/internal/memory/ownership/flow-lattice.md — the branch-aware fixpoint over typed bindings that catches use-after-move, double-move and refcount imbalance (E0501–E0506).
- @docs/internal/memory/ownership/aggregates.md — one owner per struct, the written copy and transfer; partly implemented, its opening says which part.
- @docs/internal/memory/ownership/transitions.md — `own ↔ Shared<T>` crossings: why they are explicit operations with a typed HIR form rather than an implicit conversion.

## Runtime side

- @docs/internal/memory/runtime/allocator-routing.md — sema decides the tier, codegen reaches the symbol: the routing table from HIR variant to allocator.
- @docs/internal/memory/runtime/destructors.md — auto-invoked destructors, LIFO `defer`, RAII, and the synthetic `__dtor` a `drop()` member compiles to.
- @docs/internal/memory/runtime/synthesised-destructors.md — the destructor sema writes for a class that owns fields and has no `drop()`.
- @docs/internal/memory/runtime/exit-chain.md — the ordered cleanup at a `return`, at the end of a body and at a `throw` that leaves.
- @docs/internal/memory/runtime/defer.md — `defer` and `try (resource)`: a release written next to its acquisition.
- @docs/internal/memory/runtime/explicit-drop.md — `drop x;`, `drop a[i];`, `drop h.buf;`: ending a life before the scope exit.
- @docs/internal/memory/runtime/propagated-exception.md — the releases owed when an exception leaves the frame.
- @docs/internal/memory/runtime/unwind-floor.md — the bounded release when a `try` of the same function catches.
- @docs/internal/memory/runtime/task-and-thread-results.md — the arguments a launch hands over and the value it hands back.
- @docs/internal/memory/runtime/block-cache.md — the thread-local size-classed LIFO recycler that intercepts matching `alloc` / `free` pairs.
- @docs/internal/memory/runtime/abi-attributes.md — the LLVM parameter attributes (`nonnull`, `noundef`, `noalias`, `readonly`, `writeonly`, `nocapture`) sema computes and codegen stamps.

## Related

- @docs/internal/sema/analyses/lowering-stamps/allocation.md — the stamps that carry the tier decision and the fill-value shortcut.
- @docs/internal/sema/transforms/escape-promote.md — `escape::promote_stack_allocations`, the pass behind stack promotion.
- @docs/internal/codegen/lowering/memory.md — the codegen half: `HirAllocStrategy` dispatch, GEPs, lifecycle.
- @docs/internal/errors/codes/ownership-and-bounds.md — the diagnostics these rules emit.
