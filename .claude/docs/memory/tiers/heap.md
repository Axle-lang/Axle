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

`HirExprKind::MallocArray(HirMallocArray)` for `malloc<T>(count)`. Always heap (no stack candidate for dynamic size). A `count` of zero is a valid empty allocation: the buffer always carries the `[capacity|length]` header, so the real request is `header + 0` bytes, never a platform-dependent `malloc(0)`.

### Size and overflow guards

The size computation `count x sizeof(elem) + header` carries two guards:

| Check | Condition | Stamped by | Who emits | Reason |
|---|---|---|---|---|
| Non-negativity | `count >= 0` | `alloc_routing` on a dynamic or negative-literal count | codegen | Unsigned read would overflow to huge size |
| Bounds | `result <= SIZE_MAX` | `malloc_check_downgrade` after `range` interval analysis | codegen | Proven ceiling `x sizeof(elem) + header` fits in i64 |

Sema's `alloc_routing` runs before interval analysis, so only literal counts are known then. A dynamic `count` gets `MallocRuntimeCheck::RequireNonNegative` conservatively; `malloc_check_downgrade` re-asks after `range` proves the ceiling and can downgrade to `None` (eliminating the guard). A non-negative literal (including `0`) carries `None` from the start.

The overflow guard is never elided based on non-negativity alone — it needs a proven upper bound. Codegen reads the sema-stamped ceiling via `read::proven_count_ceiling` and `array_total_bytes` emits the bare product only when it fits; otherwise both `checked_mul` and `checked_add` are kept.

The **teardown** computes the same total, from the capacity it reads back out of the buffer's own header, because the huge tier's `munmap` needs the exact original size. It emits the bare product unconditionally (`CountBound::HeaderRoundTrip`): a capacity is in a header only because a completed allocation put it there, and that allocation computed this same total with this same formula and trapped rather than wrap — so recomputing it cannot overflow. The three answers a caller can give are `Unproven` (keep the pair), `Ceiling(n)` (drop it if `n x sizeof(elem) + header` fits) and `HeaderRoundTrip` (drop it), and the decision is `CountBound`'s alone.

When the constant total byte size ≥ 2 MiB, routing stamps `HirAllocStrategy::HugeAlloc` (see [`huge-alloc.md`](huge-alloc.md)).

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
