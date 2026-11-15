# `__axle_runtime_huge_alloc` — Linux Transparent Huge Pages

**What.** A large-array allocator that maps memory with `mmap` and asks the kernel
for huge pages on it. Codegen uses it in place of `malloc` for array buffers whose
constant size is at least 2 MiB. It is defined in `axle_runtime/src/mem/heap/memory.rs`.

**Why.** A huge page cuts the number of TLB misses across a large buffer. The
kernel only promotes a region that starts on a 2 MiB boundary, and `malloc` does
not give one, so the allocator has to be custom.

**How.** Size and tier are stamped by sema. Codegen emits one call per allocation,
and the release asks a registry which allocator served the block.

**Routes at a glance.** Only constant-size array buffers reach this tier; single
objects never do. The stamp chooses the tier and the release side reads the same stamp.

| Buffer | Decided by | Allocator | Released by |
|---|---|---|---|
| `T[N](v)` with `N × sizeof(T)` ≥ 2 MiB, non-zero fill | `alloc_routing` → `HugeAlloc` | `__axle_runtime_huge_alloc` | `__axle_runtime_huge_free(base, n)` |
| `T[N](0)` ≥ 2 MiB | `alloc_routing` → `HugeCalloc` | `__axle_runtime_huge_calloc` | `__axle_runtime_huge_free(base, n)` |
| `new T[N]` ≥ 2 MiB, zeroed | `alloc_routing` plus `DataInit::Zeroed` → `HugeCalloc` | `__axle_runtime_huge_calloc` | `__axle_runtime_huge_free(base, n)` |
| `new T[N]` ≥ 2 MiB, overwritten (`Unzeroed`) | `unzeroed_alloc` → `HugeAlloc` | `__axle_runtime_huge_alloc` | `__axle_runtime_huge_free(base, n)` |
| dynamic `T[]` binding or field | no static stamp (tier depends on the last stored value) | libc or mapping, whichever served it | `free_dynamic_array_buffer` → mapping registry |

```
 array site, constant total ≥ HUGE_PAGE_MIN_BYTES (2 MiB)
      │ sema: alloc_routing stamps HugeAlloc / HugeCalloc
      ▼ codegen: tier_resolver::resolve_tier ──► __axle_runtime_huge_{alloc,calloc}
      │          (the runtime mmaps 2 MiB-aligned, hints THP, records the mapping)
      ▼ scope exit / hand drop: DropArray { free_size: Some(total) }
 tier_resolver::emit_buffer_free ──► __axle_runtime_huge_free(base, total)
      │          (registry hit: munmap with the recorded length; miss: libc free)
```

## Why a custom allocator

`libc::malloc` returns 16-byte aligned pointers. The Linux kernel only promotes to 2 MiB pages for regions whose *start* is aligned on a 2 MiB page boundary. A `madvise(MADV_HUGEPAGE)` after `malloc` silently no-ops in practice.

`mmap` solves the problem by construction: it returns page-aligned memory (4 KiB by default), sufficient for the subsequent `madvise`.

## Runtime path

### Linux, at or above the threshold

```
1. mmap(MAP_ANONYMOUS, MAP_PRIVATE)    → page-aligned region
2. hint chain on the 2 MiB-aligned span:
     madvise(MADV_HUGEPAGE)            → huge pages requested
     madvise(MADV_POPULATE_WRITE)      → pages faulted in eagerly
     manual prefault                   → fallback if the advice is refused
```

Each step is best-effort: a refusal degrades to the next one, never to a
failure of the allocation. The prefault keeps the first touch from paying a
4 KiB fault per page. If the `mmap` itself fails, the request is served by libc
instead (zeroed explicitly for a `calloc`-style request), so a huge-sized request
can return a libc block; the release side tells the two apart through the mapping
registry (see the section on the mismatch below).

When the kernel returns a base that is not 2 MiB aligned, the runtime reissues
the mapping with 2 MiB of slack and trims the front and back. The trim costs
transient address space only.

### Linux below the threshold, or non-Linux

Falls through to `libc::malloc` / `calloc`. Below 2 MiB an `mmap` allocation
rounds up to a 4 KiB page, which is pure waste.

## When the huge allocator is used

The huge allocator backs large **array** allocations, not single-object
`new T(...)` class allocations (those always `libc::malloc`).

Criterion: constant total byte size **≥ 2 MiB** (`axle_common::limits::HUGE_PAGE_MIN_BYTES`).

- **`T[N](v)` array repeats** — `hir_analyses::alloc_routing` stamps
  `HirAllocStrategy::HugeAlloc` / `HugeCalloc` when the constant
  `N × sizeof(T)` is ≥ 2 MiB ; `aggregates/array/repeat.rs` reads the
  stamped strategy and emits the matching call.
- **`new T[N]` arrays** — the same `alloc_routing` stamp decides the tier, and
  the buffer's `DataInit` picks the flavour: `HugeCalloc` while the slots must
  start zeroed (the kernel's fresh pages are the zeros, so no `memset` faults
  them in), `HugeAlloc` once `unzeroed_alloc` proved them overwritten;
  `mem/new_array.rs` and `aggregates/array/alloc.rs` resolve the allocator
  symbol from it through the single `alloc::tier_resolver::resolve_tier` table
  and never recompute the `count × sizeof` product to re-derive huge-vs-libc
  (CONV-001).

Sub-2-MiB array allocations and all single-object class allocations
stay on `malloc` / `calloc`.

## Free path

The deallocator is chosen statically: *sema decides, codegen transcribes*.

The scope-exit `HirStmtKind::DropArray` carries a `free_size` that the free side reads:
- `free_size: Some(byte_size)` for a huge-tier buffer (the `is_huge_tier_alloc` test in `axle_hir_facts::ownership::reclaim`)
- `free_size: None` for libc tier

Drop insertion writes the field: `hir_passes::memory::drop_insertion` copies
the plan's `huge_size` into `free_size` on the `DropArray` it emits, both in
the scope-exit path and in the hand-`drop` path.

**Codegen** (`alloc::free::lower_drop_array`):
- `Some(n)` → emit `__axle_runtime_huge_free(base, n)` (self-routes `munmap` vs `free`)
- `None` → emit `libc::free(base)`

For a constant-count array the stamp picks the deallocator, and the byte size
is always a compile-time constant. The stamp cannot carry every case, though,
and the next section covers the ones it misses.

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

**Alignment fast reject.** Every recorded base is on a 2 MiB boundary
(`HUGE_PAGE_MIN_BYTES`): the allocator keeps only a span it carved onto one. So
`take` answers `None` for an address off that boundary without locking, which is
nearly every release — the teardown of any dynamic array reaches the registry,
and a small libc block is 16-byte aligned. The test is necessary, not
sufficient: a libc block that happens to sit on a 2 MiB boundary passes it and
still takes the lock and the scan, which is what tells it from a mapping.
`record` asserts the boundary in debug builds, so a future caller recording an
unaligned base fails loudly instead of becoming unfindable.

## Growing a buffer that may be a mapping

The `realloc_idiom` rewrite deletes the explicit copy and free of a hand-grown
buffer, so the allocation it leaves behind has to carry the old contents. A bare
`libc::realloc` cannot do it: the buffer may be a mapping of this tier, whose
base libc never issued, and `realloc` on it aborts (`realloc(): invalid
pointer`) or corrupts the allocator's bookkeeping. Which tier a buffer holds at
run time is not a stamp — a `T[]` slot may hold a libc buffer or a mapping
depending on the size of the value last stored.

So the grow is one runtime call, `__axle_runtime_buffer_realloc(base, new_size)`
(`mem::new_array::emit_buffer_realloc`): `libc::realloc` when the base is
libc's, and a registry lookup when it is a mapping. A null base is a first
growth and allocates.

A mapping that is asked to grow to a huge size is grown by moving pages, not
bytes (Linux, `axle_runtime/src/mem/heap/mapping_move.rs`):

1. If the request, rounded up to 2 MiB, fits the mapped length, the base is
   returned unchanged and re-recorded.
2. Otherwise a 2 MiB-aligned destination of the target length is reserved the
   way the allocator's slow path carves one, and
   `mremap(old, mapped, target, MREMAP_MAYMOVE | MREMAP_FIXED, destination)`
   re-homes the page tables. Source and destination are both 2 MiB-aligned, so
   huge PMDs stay huge and no byte is copied. The hint chain then runs on the
   new tail only, and the result is recorded under its new base.
   In-place growth without `MAYMOVE` is not attempted: new mappings are placed
   just below earlier ones, so the range above a mapping is normally occupied.
3. If the reservation or the `mremap` fails, the reservation is released (the
   old mapping is untouched, because `MREMAP_FIXED` clears the destination
   before moving anything) and the grow falls back to allocate-copy-release.
   That path re-records the old mapping when the new allocation fails, so a
   failed grow leaves the old block live, as `realloc` does.

A grow to a sub-huge size, or on a target without the mapping tier, takes the
allocate-copy-release path directly.

## ABI symbols

| Symbol | Runtime impl | `axle_common::abi::symbol` const |
|---|---|---|
| `__axle_runtime_huge_alloc` | `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs` | `HUGE_ALLOC` |
| `__axle_runtime_huge_calloc` | `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs` | `HUGE_CALLOC` |
| `__axle_runtime_huge_free` | `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs` | `HUGE_FREE` |
| `__axle_runtime_buffer_realloc` | `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs` | `BUFFER_REALLOC` |

All four symbols are declared in `axle_common::abi::symbol::*` (the role name `fn_name::HUGE_FREE` resolves to the symbol via `abi_resolver`). See [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md).

## See also

- [`overview.md`](overview.md) — the four tiers and the decision path
- [`heap.md`](heap.md) — general heap path, and the libc tier this one falls back to
- [`dynamic-arrays.md`](dynamic-arrays.md) — the `new T[n]` buffer whose tier a stamp cannot carry
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Huge tier below 2 MiB | Not used. A sub-threshold buffer is served by libc, since a mapping rounds up to a page. | `HUGE_PAGE_MIN_BYTES` in `axle_common::limits`. |
| Huge tier on Windows and macOS | Not used. Those targets fall through to libc. | A platform branch in the runtime allocator, once the large-page privilege is available. |
| Huge tier for non-constant counts | Not used. A dynamic count routes to libc, so the release side must find the block in the mapping registry. | A runtime size check at allocation, with the registry already in place. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Routes table: a `new T[N]` of at least 2 MiB is `HugeCalloc` or `HugeAlloc` | A frame-confined plain-scalar `new T[N]` is decided first: it takes a frame slot or `ArenaBump` even at or above the threshold, so the huge tier is never reached | missing | `crates/2-sema/axle_sema/src/tests/tier_decisions_arrays.rs` (`test_tier_array_huge_constant_confined_is_arena_bumped`) |
