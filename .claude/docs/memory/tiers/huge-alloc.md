# `__axle_runtime_huge_alloc` — Linux Transparent Huge Pages

For heap allocations whose static size is ≥ 2 MiB, codegen swaps `malloc` for `__axle_runtime_huge_alloc` (defined in `axle_runtime/src/mem/memory.rs`).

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

`axle_runtime` exposes `__axle_runtime_huge_free(ptr, size)` (self-routes `munmap` vs `free`). The deallocator is chosen statically — *sema decides, codegen transcribes* (CONV-001): `hir_analyses::alloc_routing` (phase 5) stamps each scope-exit `HirStmtKind::DropArray` with `free_size: Option<u64>` — `Some(byte_size)` when the buffer's alloc strategy is `HugeAlloc` / `HugeCalloc`, `None` for the libc tier. Codegen's `alloc::free::lower_drop_array` (`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/free.rs`) reads that field: `Some(n)` → `__axle_runtime_huge_free(base, n)`, `None` → `libc::free(base)`. Freeing an mmap buffer with `libc::free` (the deallocator-mismatch UB) is thus impossible by construction. The huge tier only fires on constant counts, so `byte_size = count * elem_size` is a compile-time constant.

## ABI symbols

| Symbol | Runtime impl | `axle_common::abi::symbol` const |
|---|---|---|
| `__axle_runtime_huge_alloc` | `axle_runtime::memory` | `HUGE_ALLOC` |
| `__axle_runtime_huge_calloc` | `axle_runtime::memory` | `HUGE_CALLOC` |
| `__axle_runtime_huge_free` | `axle_runtime::memory` | `HUGE_FREE` |

All three symbols are declared in `axle_common::abi::symbol::*` (the role name `fn_name::HUGE_FREE` resolves to the symbol via `abi_resolver`). See [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md).

## See also

- [`heap.md`](heap.md) — general heap path
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch
