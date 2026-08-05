# Heap (owned)

The default path for `new T(...)` that's neither stack-promoted nor arena-scoped. Deterministic cleanup via dtor / `free`.

## When an object lands on the owned heap

- Sema emits `HirExprKind::HeapAlloc` by default for any `new T(...)`.
- If escape analysis doesn't re-route it to `StackAlloc`, and context is neither arena nor shared, it stays `HeapAlloc`.

A single-object `new T(...)` always lowers to `libc::malloc`. The huge-page allocator ([`huge-alloc.md`](huge-alloc.md)) is reached only for large **array** allocations (`T[N]` repeats and `malloc<T>(N)`) whose constant total size is ≥ 2 MiB, via the `HirAllocStrategy` stamped by `hir_analyses::alloc_routing`.

## Codegen pipeline

```
HirExprKind::HeapAlloc(...) → AllocKind::Heap → emit_struct_malloc (libc::malloc)
                                              + emit_memset_zero (unless ctor_inits_all)
                                              + invoke_ctor
```

`lower_alloc` ([`../runtime/allocator-routing.md`](../runtime/allocator-routing.md)) funnels the 4 variants; for Heap it calls `emit_struct_malloc(st)` — the shared `malloc(i64)` choke point, not inkwell's `build_malloc` (which would auto-declare `malloc` with a divergent 32-bit size type colliding with the array path's i64 call) — (`libc::malloc`), unconditionally: single-object class allocations are not routed to the huge-page allocator.

## `uninit_alloc` — skip the zero-fill

When sema's [`hir_passes::uninit_alloc`](../../sema/transforms/structural.md) proves that a `let arr = T[N];` is immediately overwritten in full by a fill loop, it flips `uninit_ok` on `HirExprKind::ArrayRepeat`. Codegen drops the zero-init memset and emits plain `malloc` — saves a 40 MB memset on an `i32[10_000_000]`.

The matching is intentionally narrow: top-level `local[idx] = expr` inside the canonical `for (idx of 0..N)` head, no aliasing of `local`, no nested conditional store. One false positive would expose uninitialised memory.

## `MallocArray` — dynamic-size arrays

`HirExprKind::MallocArray(HirMallocArray)` for `malloc<T>(count)`. Always heap (no stack candidate for dynamic size). A `count` of zero is a valid empty allocation: the buffer always carries the `[capacity|length]` header, so the real request is `header + 0` bytes, never a platform-dependent `malloc(0)`. For a dynamic `count` (or a negative literal), `hir_analyses::alloc_routing` stamps `MallocRuntimeCheck::RequireNonNegative` and codegen emits a runtime `count >= 0` guard (only a negative count is rejected — it would underflow to a huge unsigned size in LLVM's array malloc). A non-negative literal `count` (including `0`) carries `MallocRuntimeCheck::None` and the guard is elided. When the constant total byte size is ≥ 2 MiB the routing stamps `HirAllocStrategy::HugeAlloc`.

## Free path

- If the type has a destructor (the `drop()` member), it compiles to `ClassName::__dtor(self)` (mangled by `axle_hir::naming::dtor_of`). Auto-invoked before `free` at scope exit (drop elaboration partial — see [`../README.md`](../README.md) §"Known incomplete paths").
- Otherwise, plain `libc::free(ptr)`.
- For dynamic arrays (`malloc<T>(n)`), the auto-emitted `free(arr)` is shallow for POD element types ; for `Shared<U>` / dtor-bearing element types `hir_passes::drop_insertion` emits a per-slot cleanup walk before the `free`. The element-type safety matrix lives in [`dynamic-arrays.md`](dynamic-arrays.md).
- Every dynamic-array buffer is released through the one tier-correct emitter `alloc::tier_resolver::emit_buffer_free`, which reads the sema-stamped `free_size`: `Some(n)` → `__axle_runtime_huge_free(base, n)`, `None` → `libc::free(base)`. A deallocator mismatch is impossible by construction — see [`huge-alloc.md`](huge-alloc.md) §"Free path".

## See also

- [`huge-alloc.md`](huge-alloc.md) — THP path for ≥ 2 MiB
- [`stack.md`](stack.md) — when escape analysis redirects to the stack
- [`../runtime/destructors.md`](../runtime/destructors.md) — defer + drop elaboration
