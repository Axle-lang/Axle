# Stack

The fastest allocation: LLVM `alloca` in the entry block, freed on frame pop. Zero overhead, zero fragmentation, zero syscall.

## When an object lands on the stack

Two paths:

### 1. Escape analysis (default path for `new T(...)`)

Sema produces `HirExprKind::HeapAlloc` by default. The [`escape::promote_stack_allocations`](../ownership/escape-analysis.md) pass rewrites it to `HirExprKind::StackAlloc` for any alloc that doesn't reach an **escape position**:

- Returned from the function (return / throw payload) or a block tail
- Passed to a callee that could retain it (`own` param, unknown target, or any argument of an `async` callee) — a borrow / `mut` param of a known synchronous callee does not retain
- Stored in a struct field, or moved into an enum payload (`EnumCtor`)
- Placed in a collection (`ArrayInit` / `TupleInit` / `ArrayRepeat`)
- Bound to a `try-resources`
- Materialised as a value-position branch of a conditional (`Ternary` / `If` / `Match` arm / `??`)
- Passed to `spawn` (crosses the task boundary), or consumed by `Shared::wrap(own x)`

Borrowed (default) / `mut` parameters do **not** cause escape — a `new T(...)` flowing into a read-only borrow stays on the stack.

### 2. Byte-replicable threshold for `T[N]`

The stack-alloc byte threshold lives in `axle_common::limits::STACK_ALLOC_BYTES_MAX` (32 KiB). Fixed-size arrays below it, with a byte-replicable initialiser (zero, or a pattern that repeats cleanly across element bytes), get an entry-block `alloca` + a single `@llvm.memset` instead of a `malloc` round-trip. Sema (`hir_analyses::alloc_routing`) stamps the stack-vs-heap decision on the `ArrayRepeat`'s `HirAllocStrategy` and the concrete fill byte on its `fill_byte` field; codegen reads both from the `aggregates/array/` module and never re-derives byte-replicability.

- `i32[1024]` (4 KiB, byte-rep with `0`) → stack ✅
- `i32[10_000]` (40 KiB) → heap, over threshold
- `i32[100](42)` (400 B but `42` not byte-rep) → heap

Larger or non-byte-rep arrays stay on the heap.

### Two independent stack decisions (do not conflate the thresholds)

A `T[N]` literal passes through **two** separate stages, each with its own
threshold, and only the *tier* stage decides where the storage lives:

1. **Representation** — `hir_builder::expr::mem::collections` picks the HIR
   *shape*: a small literal materialised element-by-element (`ArrayInit`,
   a value-typed `HirType::Array{elem,size}`) vs. a byte-replicable fill
   collapsed to a repeat (`ArrayRepeat`, a pointer-typed `HeapOwned<elem>`).
   Its gate is `STACK_ARRAY_BYTES_THRESHOLD` (512 B) / `STACK_ARRAY_MAX_COUNT`
   (64 elements). This is a *materialisation* choice, **not** a tier choice.
2. **Tier** — `hir_analyses::alloc_routing` stamps the allocator: an
   `ArrayRepeat`/buffer at or below `STACK_ALLOC_BYTES_MAX` (32 KiB) is
   promoted to a `StackAlloca`; above it stays heap (libc/huge). This is the
   decision that actually places the bytes on the stack.

Consequence: an `ArrayRepeat` buffer between 512 B and 32 KiB is emitted by
stage 1 as a heap-typed `HeapOwned<T>` yet promoted onto the stack by stage 2
— it reaches the same `alloca` through a *second* mechanism. The two stages
cannot be merged trivially (their HIR *types* differ), so changing
`STACK_ARRAY_BYTES_THRESHOLD` only moves the materialisation boundary, never
the real stack/heap tier — that is `STACK_ALLOC_BYTES_MAX`'s job. The
ordering `STACK_ARRAY_BYTES_THRESHOLD ≤ STACK_ALLOC_BYTES_MAX` is locked by a
const-assert in `axle_common::limits`, so a literal small enough to expand
never routes *above* the stack tier.

## ABI / codegen

```
HirExprKind::StackAlloc(...) → AllocKind::Stack → alloca in entry-block
                                                + emit_memset_zero (unless ctor_inits_all)
                                                + invoke_ctor
```

All allocas live in the function's **entry block** (not in intermediate blocks) — LLVM convention so mem2reg can promote them to registers. `llvm.lifetime.start` is emitted in the entry block right after the alloca, `llvm.lifetime.end` immediately before each function-exit terminator (return / unreachable). Granularity today is **function-scope**, not lexical-scope — LLVM stack-coloring of disjoint bindings is queued (lexical-scope lifetime emission requires per-`BlockCaches` rotation that the lifetime path doesn't do yet).

## Limits

- Dynamic-size arrays (`malloc<T>(count)` with non-const `count`) don't stack-allocate — that's `HeapAlloc::MallocArray`.
- Recursive types (struct that indirectly contains itself) can't stack-allocate.
- Classes with non-trivial destructors are less natural for the stack, but can stack-allocate if escape analysis validates.

## See also

- [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md) — the deciding algorithm
- [`heap.md`](heap.md) — the fallback path
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch
