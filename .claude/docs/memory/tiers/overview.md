# The four tiers — overview

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local by escape analysis | LLVM `alloca` | Frame pop | none |
| **Arena** | Request-scoped, ≥1 lifetime crossing | inlined bump pointer (`axle_arena_alloc_slow(size, …)` on chunk exhaustion) | `axle_arena_reset_to_mark` (O(chunks-since-mark); the whole-pool `axle_arena_reset` is never codegen-emitted) | none |
| **Heap (owned)** | `new T(...)` that's neither stack nor arena | `malloc` (single objects; large `T[]` buffers use the huge tier — see [`huge-alloc.md`](huge-alloc.md)) | explicit `free` / dtor | none |
| **Shared** | Long-lived collections, cross-thread `spawn`, ctor return | `axle_shared_alloc(size)` | atomic refcount → `axle_shared_free(ptr)` | 16 B (strong + weak `AtomicU32` + payload `size`) |

The HIR carries one variant per tier:

```
HirExprKind::StackAlloc(HirAllocation)
HirExprKind::ArenaAlloc(HirArenaAllocation)
HirExprKind::HeapAlloc(HirAllocation)
HirExprKind::SharedAlloc(HirAllocation)
```

Codegen dispatches via [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) (`alloc/heap.rs::lower_alloc` over `AllocKind`).

## How the tier is picked

1. The user writes `let x = new Foo()` — sema emits `HirExprKind::HeapAlloc` by default.
2. The user writes `let x = new shared Foo()` (sugar) or `let x : Shared<Foo> = new shared Foo()` (annotated) — sema emits `HirExprKind::SharedAlloc` typed `HeapShared<Foo>`.
3. The [`escape::promote_stack_allocations`](../ownership/escape-analysis.md) pass rewrites `HeapAlloc`s that don't escape into `StackAlloc`.
4. The compiler emits `HirExprKind::ArenaAlloc` when context (request lifetime, frame) justifies.
5. *Not implemented:* long-lived containers auto-promoting their elements to `Shared<T>`. The user opts in with `Shared<T>` or `new shared T(...)`.

```
                       new T(...)  /  T[N]  /  malloc<T>(n)
                                │
                new shared T(...)?  ── yes ──▶ HirExprKind::SharedAlloc
                                │                (HeapShared<T>, step 2)
                                │ no (default: HirExprKind::HeapAlloc, step 1)
                                ▼
        escape::EscapeCollector — does the alloc reach an escape
        position (return/throw, retaining callee, field, enum
        payload, collection, spawn, …)?
                                │
                ┌───────────────┴───────────────┐
                │ no                             │ yes — stays HeapAlloc
                ▼                                 (step 3 declines)
        StackPromoter: HeapAlloc → StackAlloc
                                │
        arena/ sub-pass — frame-escape fixpoint: does the value
        escape only to scope-only positions, on a class whose
        non-trivial teardown (if any) has a registered dtor?
                                │
                ┌───────────────┴───────────────┐
                │ yes                            │ no — stays StackAlloc
                ▼
        StackAlloc → ArenaAlloc (step 4)
```

`malloc<T>(n)` (dynamic-size arrays) never enters this diagram — it is
always heap, see [`dynamic-arrays.md`](dynamic-arrays.md). Full detail on
each arrow: [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md).

## Per-tier detail

- [`stack.md`](stack.md) — `alloca` + 32 KiB byte-replicable threshold
- [`heap.md`](heap.md) — `malloc` + ctor + dtor
- [`huge-alloc.md`](huge-alloc.md) — `__axle_runtime_huge_alloc` THP (Linux ≥ 2 MiB)
- [`arena.md`](arena.md) — bump + freelist + 64 KiB chunks + reset
- [`shared-refcount.md`](shared-refcount.md) — 16 B header (strong + weak `AtomicU32` + `u64` payload size)
- [`dynamic-arrays.md`](dynamic-arrays.md) — `malloc<T>(n)` / `free(arr)` element-type safety matrix + per-element cleanup walk

## See also

- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch on the codegen side
- [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md) — how stack is selected
- [`../ownership/keywords.md`](../ownership/keywords.md) — `own`/`shared`/`mut`/`borrow` parametrise auto-promotion
