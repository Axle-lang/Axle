# `__axle_runtime_huge_alloc` — Linux Transparent Huge Pages

For heap allocations whose static size is ≥ 2 MiB, codegen swaps `malloc` for `__axle_runtime_huge_alloc` (defined in `axle_runtime/src/mem/heap/memory.rs`).

## Why a custom allocator

`libc::malloc` returns 16-byte aligned pointers. The Linux kernel only promotes to 2 MiB pages for regions whose *start* is aligned on a 2 MiB page boundary. A `madvise(MADV_HUGEPAGE)` after `malloc` silently no-ops in practice.

`mmap` solves the problem by construction: it returns page-aligned memory (4 KiB by default), sufficient for the subsequent `madvise`.

## Runtime path

### Linux ≥ 2 MiB
```
1. mmap(MAP_ANONYMOUS, MAP_PRIVATE)    → page-aligned region
2. madvise(ptr, size, MADV_HUGEPAGE)   → kernel backs it with 2 MiB pages
                                          on first touch (eager THP)
```

Not the lazy `khugepaged` path — this is eager THP, so pages are 2 MiB-allocated from the first access.

### Linux < 2 MiB or non-Linux
Falls through to `libc::malloc` / `calloc`. Below 2 MiB an `mmap` allocation rounds up to a 4 KiB page — pure waste.

## When the huge allocator is used

The huge allocator backs large **array** allocations, not single-object
`new T(...)` class allocations (those always `libc::malloc`).

Criterion: constant total byte size **≥ 2 MiB** (`axle_common::limits::HUGE_PAGE_MIN_BYTES`).

- **`T[N](v)` array repeats** — `hir_analyses::alloc_routing` stamps
  `HirAllocStrategy::HugeAlloc` / `HugeCalloc` when the constant
  `N × sizeof(T)` is ≥ 2 MiB ; `aggregates/array/repeat.rs` reads the
  stamped strategy and emits the matching call.
- **`malloc<T>(N)` arrays** — the same `alloc_routing` stamp decides the tier;
  `mem/malloc_array.rs` and `aggregates/array/alloc.rs` resolve the allocator
  symbol from it through the single `alloc::tier_resolver::resolve_tier` table
  and never recompute the `count × sizeof` product to re-derive huge-vs-libc
  (CONV-001).

Sub-2-MiB array allocations and all single-object class allocations
stay on `malloc` / `calloc`.

## Free path

The deallocator is chosen statically: *sema decides, codegen transcribes*.

**Sema phase (phase 5)**: `hir_analyses::alloc_routing` stamps each scope-exit `HirStmtKind::DropArray`:
- `free_size: Some(byte_size)` for `HugeAlloc` / `HugeCalloc` strategies
- `free_size: None` for libc tier

**Codegen** (`alloc::free::lower_drop_array`):
- `Some(n)` → emit `__axle_runtime_huge_free(base, n)` (self-routes `munmap` vs `free`)
- `None` → emit `libc::free(base)`

Deallocator mismatches (freeing mmap with `libc::free`) are impossible by construction. The huge tier only triggers on constant counts, so `byte_size` is always a compile-time constant.

### The mismatch in the other direction — the mapping registry

The size the caller hands back is not evidence of which allocator served the
request. A huge *size* reaches `__axle_runtime_huge_free` holding a libc pointer
in two ordinary situations: a dynamic-count `T[]`, whose tier no stamp could
carry, is released at whatever total its header records; and an `mmap` that
failed under memory pressure fell back to `libc::malloc` inside the alloc path
itself. `munmap`ping such a block hands the kernel a length it never mapped.

The family is not a property of the pointer either: libc can serve a 2 MiB-sized
block on a 2 MiB-aligned base, which no alignment test separates from a mapping.
So the allocator records what it mapped — `axle_runtime::mmap_registry`, one
entry per live block, base → mapped length — and the release asks it. A recorded
base is `munmap`ped with the length it was mapped with; anything else is
`libc::free`d. The record is what keeps a second release from `munmap`ping a
region the kernel already unmapped.

## Growing a buffer that may be a mapping

The `realloc_idiom` rewrite deletes the explicit copy and free of a hand-grown
buffer, so the allocation it leaves behind has to carry the old contents. A bare
`libc::realloc` cannot do it: the buffer may be a mapping of this tier, whose
base libc never issued, and `realloc` on it aborts (`realloc(): invalid
pointer`) or corrupts the allocator's bookkeeping. Which tier a buffer holds at
run time is not a stamp — a `T[]` slot may hold a libc buffer or a mapping
depending on the size of the value last stored.

So the grow is one runtime call, `__axle_runtime_buffer_realloc(base, new_size)`
(`mem::malloc_array::emit_buffer_realloc`): `libc::realloc` when the base is
libc's, allocate-copy-release through the registry when it is a mapping. A null
base is a first growth and allocates.

## ABI symbols

| Symbol | Runtime impl | `axle_common::abi::symbol` const |
|---|---|---|
| `__axle_runtime_huge_alloc` | `axle_runtime::memory` | `HUGE_ALLOC` |
| `__axle_runtime_huge_calloc` | `axle_runtime::memory` | `HUGE_CALLOC` |
| `__axle_runtime_huge_free` | `axle_runtime::memory` | `HUGE_FREE` |
| `__axle_runtime_buffer_realloc` | `axle_runtime::memory` | `BUFFER_REALLOC` |

All three symbols are declared in `axle_common::abi::symbol::*` (the role name `fn_name::HUGE_FREE` resolves to the symbol via `abi_resolver`). See [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md).

## See also

- [`heap.md`](heap.md) — general heap path
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch
