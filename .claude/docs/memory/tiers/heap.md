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

`HirExprKind::MallocArray(HirMallocArray)` for `malloc<T>(count)`. Always heap (no stack candidate for dynamic size). A `count` of zero is a valid empty allocation: the buffer always carries the `[capacity|length]` header, so the real request is `header + 0` bytes, never a platform-dependent `malloc(0)`. For a dynamic `count` (or a negative literal), `hir_analyses::alloc_routing` stamps `MallocRuntimeCheck::RequireNonNegative` and codegen emits a runtime `count >= 0` guard (only a negative count is rejected — it would underflow to a huge unsigned size in LLVM's array malloc). A non-negative literal `count` (including `0`) carries `MallocRuntimeCheck::None` and the guard is elided. A *computed* count gets the same answer later: `alloc_routing` runs long before any interval analysis, so a literal is the only evidence in existence when it decides, and `hir_analyses::malloc_check_downgrade` re-asks the question after `range` has recorded the count's interval — write-monotone (it only ever writes `None`), so an un-run pass leaves every guard standing. The failure is not silent even if it were wrong: a negative count is read unsigned by the size computation, so the `count x sizeof(elem)` product overflows and traps. The two guards cover each other, which is why the overflow trap is not discharged on the strength of non-negativity — it needs a proven *upper* bound, and it has its own path for it: `read::proven_count_ceiling` hands codegen the ceiling `range` recorded for the count node, and `array_total_bytes` emits the bare product when `ceiling x sizeof(elem) + header` fits — the same `checked_mul` / `checked_add` the constant-count path already folds with, on the same element size, so the two cannot disagree about what fits. No ceiling, or a symbolic element size, keeps the checked pair. When the constant total byte size is ≥ 2 MiB the routing stamps `HirAllocStrategy::HugeAlloc`.

## Free path

- If the type has a destructor (the `drop()` member), it compiles to `ClassName::__dtor(self)` (mangled by `axle_hir::naming::dtor_of`). Auto-invoked before `free` at scope exit (drop elaboration partial — see [`../README.md`](../README.md) §"Known incomplete paths").
- Otherwise, plain `libc::free(ptr)`.
- For dynamic arrays (`malloc<T>(n)`), the auto-emitted `free(arr)` is shallow for POD element types ; for `Shared<U>` / dtor-bearing element types `hir_passes::drop_insertion` emits a per-slot cleanup walk before the `free`. The element-type safety matrix lives in [`dynamic-arrays.md`](dynamic-arrays.md).
- Every dynamic-array buffer is released through the one tier-correct emitter `alloc::tier_resolver::emit_buffer_free`, which reads the sema-stamped `free_size`: `Some(n)` → `__axle_runtime_huge_free(base, n)`, `None` → `libc::free(base)`. A deallocator mismatch is impossible by construction — see [`huge-alloc.md`](huge-alloc.md) §"Free path".

## String buffers do not take this path

A `string`'s backing buffer (`[ i64 len | bytes | NUL ]`) is an owned-heap
allocation that reaches neither `malloc` nor `free`. Both ends go through the
string-buffer recycler: `marshal::alloc_string_uninit` — the single owner of the
layout, which `alloc_string`, `alloc_string_raw` and `AxleString::build` all
funnel through — calls `axle_string_pool_alloc`, and `axle_string_free`, the
single drop path codegen emits, calls `axle_string_pool_free`. Codegen's inlined
clone fast path duplicates the *formula*, not the allocator, so it calls the same
pool symbol.

That is not a micro-optimisation on a rare path: measured on the bench corpus,
string buffers are this language's allocation volume — `word_freq_topk` takes
three million at a mean of 17 bytes. Detail and the reuse invariant that makes
"both ends, or neither" load-bearing:
[`../runtime/block-cache.md`](../runtime/block-cache.md).

Unlike the `Shared<T>` instance, a failed string allocation returns **null**
rather than aborting, so `AxleString::build` can raise `IllegalStateException`.

## See also

- [`../runtime/block-cache.md`](../runtime/block-cache.md) — the block recycler behind `Shared<T>` and string buffers
- [`huge-alloc.md`](huge-alloc.md) — THP path for ≥ 2 MiB
- [`stack.md`](stack.md) — when escape analysis redirects to the stack
- [`../runtime/destructors.md`](../runtime/destructors.md) — defer + drop elaboration
