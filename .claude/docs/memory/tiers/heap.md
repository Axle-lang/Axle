# Heap (owned)

The default path for `new T(...)` that's neither stack-promoted nor arena-scoped. Deterministic cleanup via dtor / `free`.

## When an object lands on the owned heap

- Sema emits `HirExprKind::HeapAlloc` by default for any `new T(...)`.
- If escape analysis doesn't re-route it to `StackAlloc`, and context is neither arena nor shared, it stays `HeapAlloc`.

If static size is known and ≥ 2 MiB → routes to [`huge-alloc.md`](huge-alloc.md).

## Codegen pipeline

```
HirExprKind::HeapAlloc(...) → AllocKind::Heap → build_malloc
                                              + emit_memset_zero (unless uninit_ok)
                                              + invoke_ctor
```

`HirAllocBuilder` ([`../runtime/allocator-routing.md`](../runtime/allocator-routing.md)) funnels the 4 variants; for Heap it calls `libc::malloc(sizeof T)`.

## `uninit_alloc` — skip the zero-fill

When sema's [`transforms::uninit_alloc`](../../sema/transforms/structural.md) proves that a `let arr = T[N];` is immediately overwritten in full by a fill loop, it flips `uninit_ok` on `HirExprKind::ArrayRepeat`. Codegen drops the zero-init memset and emits plain `malloc` — saves a 40 MB memset on an `i32[10_000_000]`.

The matching is intentionally narrow: top-level `local[idx] = expr` inside the canonical `for (idx of 0..N)` head, no aliasing of `local`, no nested conditional store. One false positive would expose uninitialised memory.

## `MallocArray` — dynamic-size arrays

`HirExprKind::MallocArray(HirMallocArray)` for `malloc<T>(count)` with non-const `count`. Always heap (no stack candidate for dynamic size). The `count` is validated at runtime against `i32::MAX / sizeof T` to avoid allocation overflow.

## Free path

- If the type has a destructor (`~ClassName()`), it compiles to `ClassName::__dtor(self)` (mangled by `axle_hir::naming::dtor_of`). Auto-invoked before `free` at scope exit (drop elaboration partial — see [`../README.md`](../README.md) §"Known incomplete paths").
- Otherwise, plain `libc::free(ptr)`.
- For dynamic arrays (`malloc<T>(n)`), the auto-emitted `free(arr)` is shallow — the `T` slots are never visited. The element-type safety matrix and the `E0512` gate for refcounted element types live in [`dynamic-arrays.md`](dynamic-arrays.md).
- `axle_runtime` also exposes `__axle_runtime_huge_free`; codegen wiring (allocator-origin tracking) is tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md).

## See also

- [`huge-alloc.md`](huge-alloc.md) — THP path for ≥ 2 MiB
- [`stack.md`](stack.md) — when escape analysis redirects to the stack
- [`../runtime/destructors.md`](../runtime/destructors.md) — defer + drop elaboration
