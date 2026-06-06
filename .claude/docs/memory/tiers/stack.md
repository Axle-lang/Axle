# Stack

The fastest allocation: LLVM `alloca` in the entry block, freed on frame pop. Zero overhead, zero fragmentation, zero syscall.

## When an object lands on the stack

Two paths:

### 1. Escape analysis (default path for `new T(...)`)

Sema produces `HirExprKind::HeapAlloc` by default. The [`escape::promote_stack_allocations`](../ownership/escape-analysis.md) pass rewrites it to `HirExprKind::StackAlloc` for any alloc that doesn't reach an **escape position**:

- Returned from the function (return / throw payload)
- Passed to a callee that could retain it (`own` param, `Shared<T>` arg, unknown parameter)
- Stored in a struct field
- Placed in a collection
- Bound to a `try-resources`
- Materialised as a `Ternary` / `If` branch
- Passed to `spawn` (auto-promoted to shared)

Borrowed (default) / `mut` parameters do **not** cause escape — a `new T(...)` flowing into a read-only borrow stays on the stack.

### 2. Byte-replicable threshold for `T[N]`

The stack-alloc byte threshold lives in `axle_common::limits::STACK_ALLOC_BYTES_MAX` (32 KiB). Fixed-size arrays below it, with a byte-replicable initialiser (zero, or a pattern that repeats cleanly across element bytes), get an entry-block `alloca` + a single `@llvm.memset` instead of a `malloc` round-trip. Sema (`hir_analyses::alloc_routing`) stamps the stack-vs-heap decision; codegen emits it from the `aggregates/array/` module.

- `i32[1024]` (4 KiB, byte-rep with `0`) → stack ✅
- `i32[10_000]` (40 KiB) → heap, over threshold
- `i32[100](42)` (400 B but `42` not byte-rep) → heap

Larger or non-byte-rep arrays stay on the heap.

## ABI / codegen

```
HirExprKind::StackAlloc(...) → AllocKind::Stack → alloca in entry-block
                                                + emit_memset_zero (unless uninit_ok)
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
