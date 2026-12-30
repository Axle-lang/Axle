# Heap (owned)

**What.** The default tier for `new T(...)` that is neither stack-promoted nor arena-scoped, with deterministic cleanup by destructor and `free`.

**Why.** An object that escapes its frame and is not shared needs storage outliving the call: a block owned by one binding, freed exactly once at its scope exit.

**How to read it.** The route table first, then codegen, the zero-fill elision, dynamic arrays and the free path.

## In the code

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Strategy | `2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/` | `decide_new_array` |
| Emission | `3-codegen/axle_codegen_lowering/src/alloc/heap.rs` | `allocate_storage`, `emit_struct_malloc` |
| Array guards | `3-codegen/axle_codegen_lowering/src/mem/` (`new_array.rs`, `array_alloc_guards.rs`, `array_size.rs`) | `emit_checked_alloc`, `CountBound` |
| Buffer release | `3-codegen/axle_codegen_lowering/src/alloc/` (`tier_resolver.rs`, `array_free.rs`) | `emit_buffer_free`, `free_dynamic_array_buffer` |

## When an object lands on the owned heap

- Sema emits `HirExprKind::HeapAlloc` by default for any `new T(...)`.
- If escape analysis doesn't re-route it to `StackAlloc`, and context is neither arena nor shared, it stays `HeapAlloc`.

A single-object `new T(...)` lowers to `libc::malloc`, except for a stdlib handle class.

- A stdlib handle class is an `i64` registry handle returned by its native `_new`. No struct is allocated.
- The huge-page allocator ([`huge-alloc.md`](huge-alloc.md)) is reached only for large **array** allocations (`T[N]` repeats and `new T[N]`) whose constant total size is ≥ 2 MiB. The `HirAllocStrategy` stamped by `hir_analyses::alloc_routing` selects it.

**Routes at a glance.** The heap tier covers single objects and several kinds of
buffer. Each row names the decider and the release that pairs with the allocator.

| Object or buffer | Who decides | Allocator | Released by |
|---|---|---|---|
| `new T(...)` (`HeapAlloc`) | sema default; escape analysis left it on the heap | `malloc` through `emit_struct_malloc` (never the huge tier) | `T::__dtor` if the class has one, then `free` |
| `new T(...)` of a stdlib handle class | codegen, by type (`alloc/heap.rs::heap_alloc`) | the class's native `_new`, an `i64` registry handle, no struct | depends on the class |
| `T[N](v)` below 2 MiB, not stack-stamped | `alloc_routing` (`LibcUnzeroed` / `LibcZeroed`) | `malloc` / `calloc` | `free` (`DropArray` with `free_size: None`) |
| `T[N](v)` at or above 2 MiB | `alloc_routing` (`HugeUnzeroed` / `HugeZeroed`) | `__axle_runtime_huge_alloc` / `_calloc` | `__axle_runtime_huge_free(base, size)` |
| `new T[n]` on the heap | `decide_new_array` plus `DataInit` | `malloc` / `calloc`, or the huge pair above 2 MiB; `[capacity \| length]` header | `free` or huge free; a dynamic `T[]` binding goes through `free_dynamic_array_buffer` |
| `new T[n]` frame-confined scalars | `decide_new_array`: `StackAlloca`, or `ArenaBump` when the count is dynamic or past the frame cap | entry-block slot, or arena bump | none: frame pop or arena rewind (no release is filed; never grown) |
| string buffer | the string recycler, not `HirAllocStrategy` | `axle_string_pool_alloc` | `axle_string_free` → `axle_string_pool_free` |

```text
 new T(...) ──► sema: HeapAlloc (default, escape left it heap)
      │
      ▼ codegen: alloc/heap.rs::allocate_storage(Heap)
 emit_struct_malloc ──► libc malloc ──► emit_memset_zero (unless ctor_inits_all)
      │                                  └─► constructor call, RTTI tag
      ▼ scope exit: drop_insertion
 DropOwnedObject ──► T::__dtor(self) if the class has one ──► libc free
```

## Codegen pipeline

```text
HirExprKind::HeapAlloc(...) → AllocKind::Heap → emit_struct_malloc (libc::malloc)
                                              + emit_memset_zero (unless ctor_inits_all)
                                              + construct_into (constructor call and RTTI tag)
```

`lower_alloc` ([`../runtime/allocator-routing.md`](../runtime/allocator-routing.md)) funnels the 4 variants. For Heap it calls `emit_struct_malloc(st)`, the shared choke point onto `libc::malloc`, unconditionally. Single-object class allocations are not routed to the huge-page allocator.

The signature comes from `malloc`'s `abi::runtime_fn` row rather than from the site. The choke point is also what makes the struct allocation carry the same alignment and byte-count claims the array path attaches. A pointer with neither is a pointer LLVM will not hoist a load through.

## `unzeroed_alloc` — skip the zero-fill

When sema's [`hir_passes::memory::unzeroed_alloc`](../../sema/transforms/structural.md) proves that a `let arr = T[N];` is immediately overwritten in full by a fill loop — a `for-of` over `0..N` or a counted `while (i < N) { …; i++ }` whose counter starts at `0` — it flips `fill_elision` on `HirExprKind::ArrayRepeat`. Codegen drops the zero-init memset and emits plain `malloc` — removing a write of the whole buffer's bytes (element count × element size), which on a large array dwarfs the allocation bookkeeping.

The matching is intentionally narrow. The store must be all of the following:

- a top-level `local[idx] = expr` inside the canonical `for (idx of 0..N)` head;
- on a `local` that nothing else aliases;
- not a nested conditional store;
- a store whose value's calls are all direct calls to functions that cannot raise or suspend.

One false positive would expose uninitialised memory.

The same pass reaches `let arr = new T[n];` over a plain scalar. The count must be a literal, or a local or parameter nothing writes before the loop. The pass then stamps `DataInit::Unzeroed` on the `NewArray`, and the clearing pass disappears (see [`dynamic-arrays.md`](dynamic-arrays.md#skipping-the-clearing-pass)).

## `NewArray` — dynamic-size arrays

`HirExprKind::NewArray(HirNewArray)` for `new T[count]`.

- Heap, by default.
- A buffer of plain scalars that only its own frame reaches leaves this tier: the frame when the count is constant and small ([frame-resident](dynamic-arrays.md#the-frame-resident-buffer)), else the arena ([arena-resident](dynamic-arrays.md#the-arena-resident-buffer)).

Everything below describes the heap buffer.

A `count` of zero is a valid empty allocation. The buffer always carries the `[capacity|length]` header, so the real request is `header + 0` bytes, never a platform-dependent `malloc(0)`.

### Size and overflow guards

A heap array carries three guards, and they answer three different questions. The first two are about the size computation `count x sizeof(elem) + header`; the third is about the answer the allocator gave:

| Check | Condition | Stamped by | Who emits | Reason |
|---|---|---|---|---|
| Non-negativity | `count >= 0` | `alloc_routing` on a dynamic or negative-literal count | codegen | An unsigned read of a negative count is a huge size |
| Bounds | `count x sizeof(elem) + header <= u64::MAX` | the interval `range` records for the count node, read as a `CountBound` | codegen | A wrapped product under-allocates a buffer whose header still records the full count |
| Allocation refused | the returned pointer is not null | nothing — unconditional | codegen (`axle_codegen_lowering::mem::array_alloc_guards::emit_checked_alloc`) | Without it, the header write goes to `ptr - 8`. Through a null pointer that is a store near the top of the address space, so a refusal would fault with no message. The guard aborts with a message instead |

The third is unconditional because there is no fact to stamp: a machine can refuse any request. It is emitted once per **emitter**, in front of the three allocator tiers rather than inside them:

- `new T[n]` guards in `mem::new_array`;
- `T[N](v)` guards in `aggregates::array::alloc` (`try_calloc_buffer`).

Both message with `ARRAY_ALLOC_OUT_OF_MEMORY_MSG` and exit 1. That is what separates it, at an abort site, from the two above: those name a request the program should never have made, and this one names a request the machine could not honour.

Sema's `alloc_routing` runs before interval analysis, so only literal counts are known then.

- A dynamic `count` gets `ArrayCountCheck::RequireNonNegative` conservatively.
- `array_count_check_downgrade` re-asks after `range` proves the ceiling, and can downgrade to `None` (eliminating the guard). It does the same for the headered `T[n](v)`. Both allocations hold the one `count_proof`, so codegen decides neither guard.
- The pass is write-monotone: it only ever writes `None`. An un-run pass therefore leaves every guard standing.
- A non-negative literal (including `0`) carries `None` from the start.

The overflow guard is never elided on the strength of non-negativity: non-negativity is what makes the product's *unsigned* reading meaningful, not what bounds it. What discharges it is stated by `CountBound` (`axle_codegen_lowering::mem::array_size`), one variant per reason a caller has for knowing the total fits:

| `CountBound` | Held by | Discharges the trap when |
|---|---|---|
| `Unproven` | any count nothing was proven about, and every un-run analysis | never — the cost of not knowing is two intrinsics and a branch |
| `AtMost(hi)` | `new_array`, from the `CountCeiling` that `array_count_check_downgrade` stamped on the allocation from the interval `range` recorded for the count node (a node-id-keyed table is never read by codegen) | `hi x sizeof(elem) + header` fits, decided by the same `checked_mul` / `checked_add` on the same element size the request is built from, and only when that size is statically known to the HIR |
| `HeaderRoundTrip` | the teardown (`array_free::free_dynamic_array_buffer`), whose count is a capacity read back out of a live header | always — the header holds that capacity because an allocation put it there, and that allocation computed this same total through this same function and trapped rather than wrap |

A constant count folds through `checked_mul` / `checked_add` ahead of all three: LLVM rejects `mul` / `add` constant *expressions* in bitcode, so a const-count allocation must not emit one.

When the constant total byte size is >= 2 MiB, routing stamps `HirAllocStrategy::HugeUnzeroed`, or `HugeZeroed` while a `new T[n]` must start zeroed (see [`huge-alloc.md`](huge-alloc.md)).

## Free path

- If the type has a destructor (the `drop()` member), it compiles to `ClassName::__dtor(self)` (mangled by `axle_hir_core::naming::dtor_of`). Auto-invoked before `free` at scope exit (the cleanup placement is described in [`../runtime/destructors.md`](../runtime/destructors.md)).
- Otherwise, plain `libc::free(ptr)`.
- For dynamic arrays (`new T[n]`), the auto-emitted `drop arr` is shallow for POD element types ; for `Shared<U>` / dtor-bearing element types `hir_passes::drop_insertion` emits a per-slot cleanup walk before the `free`. The element-type safety matrix lives in [`dynamic-arrays.md`](dynamic-arrays.md).
- A buffer whose tier sema **knows** — a `DropArray` on a `new T[n]` or `T[N](v)` local — is released through the one tier-correct emitter `alloc::tier_resolver::emit_buffer_free`, which reads the sema-stamped `free_size`: `Some(n)` → `__axle_runtime_huge_free(base, n)`, `None` → `libc::free(base)`.
- A dynamic `T[]` **binding or field** carries no such stamp, and cannot: the tier depends on the size of the value last stored, so the same slot may hold a libc buffer on one path and an mmap'd one on another. Both its releases — the scope-exit `FreeArray` and a hand-written `drop arr` — go through `array_free::free_dynamic_array_buffer`, which recovers the exact original byte size from the `[capacity|length]` header (`array_total_bytes` with `CountBound::HeaderRoundTrip`) and hands it to `__axle_runtime_huge_free`. That entry point asks the runtime's mapping registry whether the pointer is a live mapping, and calls `libc::free` otherwise. The size argument plays no part, so a huge-*sized* libc buffer is still `libc::free`d.
- The two paths share the helper deliberately: an author who writes the release the compiler would otherwise have inserted must get the same release. Freeing a `T[]` as a plain libc buffer because the `free` was spelled rather than inserted would `free` an mmap'd region — a deallocator mismatch with nothing to report it.

## String buffers do not take this path

A `string`'s backing buffer (`[ i64 len | bytes | NUL ]`) is an owned-heap allocation that reaches neither `malloc` nor `free`.

Both ends go through the string-buffer recycler: `marshal::alloc_string_uninit` — the single owner of the layout, which `alloc_string`, `alloc_string_raw` and `AxleString::build` all funnel through — calls `axle_string_pool_alloc`, and `axle_string_free`, the single drop path codegen emits, calls `axle_string_pool_free`.

Codegen's inlined clone fast path duplicates the *formula*, not the allocator, so it calls the same pool symbol.

That is not a micro-optimisation on a rare path: string buffers are this
language's allocation volume, and they are small and short-lived, so the pool
is hit constantly. Detail and the reuse invariant that makes
"both ends, or neither" load-bearing:
[`../runtime/block-cache.md`](../runtime/block-cache.md).

Unlike the `Shared<T>` instance, a failed string allocation returns **null**
rather than aborting, so `AxleString::build` can raise `IllegalStateException`.

## See also

- [`overview.md`](overview.md) — the four tiers and the decision path
- [`../runtime/block-cache.md`](../runtime/block-cache.md) — the block recycler behind `Shared<T>` and string buffers
- [`huge-alloc.md`](huge-alloc.md) — THP path for ≥ 2 MiB
- [`arena.md`](arena.md) — the sibling tier for objects that escape their block but not their frame
- [`stack.md`](stack.md) — when escape analysis redirects to the stack
- [`../runtime/destructors.md`](../runtime/destructors.md) — defer + drop elaboration

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Dynamic `T[]` binding or field released by a per-value tier | The release recovers the size from the header and asks the mapping registry at run time. No static stamp can say which allocator served the buffer. | Kept as is. A per-value tier would need the registry consulted at every store. |
| Overflow trap on a dynamic count with no proven ceiling | Kept. The checked arithmetic costs two intrinsics and a branch. | A `range` ceiling recorded for the count node, which `CountBound::AtMost` then reads. |

