# `__axle_runtime_huge_alloc` — Linux Transparent Huge Pages

For heap allocations whose static size is ≥ 2 MiB, codegen swaps `malloc` for `__axle_runtime_huge_alloc` (defined in `axle_runtime/src/memory.rs`).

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

## When codegen routes through huge_alloc

Criterion: static size known **and** ≥ 2 MiB.

```
HeapAlloc(class_with_known_size ≥ 2 MiB) → __axle_runtime_huge_alloc
HeapAlloc(class_with_unknown_or_small)   → malloc
```

Detected during codegen lowering via `HirType::size_of` when the computation is constant. The decision doesn't need to tag the HIR (pure lowering).

## Free path

`axle_runtime` exposes `__axle_runtime_huge_free(ptr, size)`. Codegen must track the allocator origin per binding to know whether to call `munmap` or `free` at release time. This tracking is on the roadmap (see [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md)) — today's "allocate once, never free" pattern is safe because the kernel reclaims mmap regions at process exit.

## ABI symbols

| Symbol | Crate / file |
|---|---|
| `__axle_runtime_huge_alloc` | `axle_runtime::memory` |
| `__axle_runtime_huge_calloc` | `axle_runtime::memory` |
| `__axle_runtime_huge_free` | `axle_runtime::memory` |

Declared in `axle_common::abi::symbol::*`. See [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md).

## See also

- [`heap.md`](heap.md) — general heap path
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — HirAllocBuilder dispatch
