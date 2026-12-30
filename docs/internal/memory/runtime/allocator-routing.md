# Allocator routing — tier picked by HIR variant

**What.** Every allocation, whatever its tier, is one of four
`HirExprKind::*Alloc` variants. The variant names the tier, and the tier names
the allocator that serves it.

**Why.** The tier is a sema decision (see
[`../ownership/escape-analysis.md`](../ownership/escape-analysis.md)). Codegen
only transcribes it. Routing by variant keeps one owner for the decision and one
lowering per tier.

**How to read it.** Sema rewrites the variant, codegen dispatches on it to a lowering site, and each lowering emits a runtime symbol.

| Question | Section |
|---|---|
| Which variant goes to which symbol? | [Codegen dispatch](#codegen-dispatch) |
| Which allocator serves a buffer? | [Array allocation strategy](#array-allocation-strategy--hirallocstrategy) |
| Who zero-fills and runs the constructor? | [The common tail](#the-common-tail-of-lower_alloc) |

## In the code

| Step | File |
|---|---|
| Array strategy stamp | `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/` (`strategy.rs`, `router.rs`) |
| Variant dispatch | `crates/3-codegen/axle_codegen_lowering/src/alloc/heap.rs` (`lower_alloc`) |
| Per-tier lowering | `crates/3-codegen/axle_codegen_lowering/src/alloc/` (`stack.rs`, `arena_alloc.rs`, `arena_inline.rs`) |

```text
HirExprKind::StackAlloc  ─► alloca in the entry block         (frame pop)
HirExprKind::ArenaAlloc  ─► inlined bump, axle_arena_alloc_slow (function reset)
HirExprKind::HeapAlloc   ─► malloc, huge_alloc for big arrays  (free / dtor)
HirExprKind::SharedAlloc ─► axle_shared_alloc, 16 B header     (refcount to 0)
```

## The four HIR variants

The variant alone tells codegen the tier. `SlotClass` does **not** carry it: it describes whether a binding lives as SSA value or alloca ([`slot-class.md`](../../sema/transforms/slot-class.md)).

## Array allocation strategy — `HirAllocStrategy`

For the array sites (`HeapAlloc`, `StackAlloc`, `SharedAlloc`, `ArenaAlloc`, `NewArray`, `ArrayRepeat`), `hir_analyses::alloc_routing` stamps a `HirAllocStrategy`, so codegen reads the routing instead of recomputing it.

| Strategy | Chosen when |
|---|---|
| `StackAlloca` | a byte-replicable fill within `STACK_ALLOC_BYTES_MAX`; or a confined `NewArray` of plain scalars with a constant count within that bound |
| `LibcZeroed` | a zero fill below `HUGE_PAGE_MIN_BYTES`; a zeroed `new T[n]` of any count on the libc tier |
| `HugeZeroed` | a zero fill, constant total at or above `HUGE_PAGE_MIN_BYTES` |
| `LibcUnzeroed` / `HugeUnzeroed` | otherwise (huge at or above `HUGE_PAGE_MIN_BYTES`) |
| `ArenaBump` | a frame-confined `NewArray` no frame slot holds (run-time count, or a region past the stack bound) |
| `SharedAlloc` | a `NewArray` held by `Shared<T[]>`, whatever its size |
| `StdlibFfiHandle` | never: no pass stamps it, and `resolve_tier` refuses it |

A stdlib handle class's `new` carries no strategy: codegen recognises the class by type (`alloc/heap.rs::heap_alloc`) and calls its native `_new`.

Thresholds come from `axle_common::limits`; the classifier is `alloc_routing/strategy.rs` (`decide_new_array`).

**A stack-placed buffer** reserves an entry-block slot for its `[capacity|length]` header and data (`mem/frame_buffer.rs`). `drop_insertion` asks the same classifier and files no release.

**Zeroing.** Above the huge threshold a `NewArray` takes `HugeZeroed` while its `data_init` is `Zeroed` and `HugeUnzeroed` once `unzeroed_alloc` stamped it `Unzeroed`. Codegen clears the data itself only when the tier does not (`HirAllocStrategy::zeroes_on_allocation`).

**Count check.** `NewArray` also gets an `ArrayCountCheck`: `None` for a count proven non-negative (a literal, or an interval read later by `array_count_check_downgrade`), else `RequireNonNegative`. The runtime guard rejects only negative counts: zero is a valid empty buffer.

**Fill byte.** For `ArrayRepeat` the pass also stamps `fill_byte : Option<u8>` (`byte_replicable_fill_byte`), `None` for an `Elided` `fill_elision` buffer. Codegen reads it (`aggregates/array/{repeat,fill}.rs`) to choose memset or loop.

Single-object class `*Alloc` variants default to `LibcUnzeroed` / `SharedAlloc` / `ArenaBump`.

## Codegen dispatch

`axle_codegen_lowering/src/alloc/` dispatches on the variant:

| HIR variant | Lowering site | Runtime symbol |
|---|---|---|
| `StackAlloc` | `alloc/stack.rs` | `alloca` in entry block + `@llvm.lifetime.{start,end}` |
| `ArenaAlloc` | `alloc/arena_alloc.rs` (the globals plus mark / reset live in the sibling `alloc/arena_inline.rs`) | inlined fast-path against `@axle_arena_cursor` / `@axle_arena_chunk_*`, slow-path `axle_arena_alloc_slow(size, &cursor, &base, &end, &chunks_len, &bigs_len)` — the last two are written back with the live counts so the inlined mark / reset read them without a call |
| `SharedAlloc` | `alloc/heap.rs` (`lower_alloc(AllocKind::Shared)` → `emit_shared_alloc`) | `axle_shared_alloc` (returns payload ptr; 16 B header is runtime-internal) |
| `HeapAlloc` | `alloc/heap.rs` | `malloc` (single-object class); large array allocations route to `__axle_runtime_huge_alloc` via the stamped `HirAllocStrategy`, see "Array allocation strategy" above |

### The common tail of `lower_alloc`

All four tiers share it (`alloc/heap.rs::lower_alloc`):

1. Allocate storage.
2. `emit_memset_zero`, skipped when `read::class::needs_zero_init` is false.
3. `construct_into` runs the constructor (`call_ctor`) and stamps the RTTI `TypeId`.

**Zero-fill** (`read/class/policy.rs`) reads `HirProgram::requires_zero_init`, stamped by `hir_analyses::zero_init` from each constructor's `HirFunction.ctor_inits_all`; an absent key means memset. Arrays use a separate `fill_elision` (`ArrayRepeat`) or `data_init` (`NewArray`) stamp, flipped by [`unzeroed_alloc`](../../sema/transforms/overview.md) when a following loop overwrites every element.

**The constructor call is skipped** when the node carries [`CtorDisposition::InlinedAtSite`](/crates/0-base/axle_hir_core/src/verdict/class/ctor.rs): `ctor_inline` already spliced the body in, and re-invoking would double-construct. Allocation, zero-fill and RTTI stamp still run. An arena site reads it off `HirArenaAllocation::ctor`.

## Per-variant detail

### Stack

```text
alloca [T x 1] in entry-block
  → @llvm.lifetime.start right after the alloca
  → @llvm.lifetime.end on each clean function exit
```

Allocas live in the entry block so LLVM's `mem2reg` can promote them. The lifetime markers (`alloc/stack.rs`) cover the whole function, not the binding's block.

### Arena

```text
inline fast-path:
   cursor = load @axle_arena_cursor
   if cursor + size <= load @axle_arena_chunk_end:
       store cursor + size → @axle_arena_cursor
       return @axle_arena_chunk_base + cursor
   else:
       p = call axle_arena_alloc_slow(size, &cursor, &base, &end,
                                      &chunks_len, &bigs_len)   ; slow path
       if p == null: (abort: "arena allocation: out of memory")
```

The slow call goes through the same checked-allocation door as `malloc`, so a refused chunk aborts instead of handing the constructor a null. The rewind happens at the function's exit, and per iteration of a loop whose body proves its arena values stay inside it ([`arena.md`](../tiers/arena.md)).

### Shared

```text
axle_shared_alloc(sizeof T)
  → 16 B header (strong=1, size=sizeof T) written by the runtime
  → returned ptr points at the payload, not the header
  → matching free is axle_shared_free(ptr); size recovered from
    the header so the call site doesn't have to remember it
```

See [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

### Heap

```text
emit_struct_malloc(T)         ; the shared choke point: malloc's abi::runtime_fn row, plus align + dereferenceable_or_null
```

A single-object `new T(...)` is never routed to the huge-page
allocator — that path is taken only by large **array** allocations
(see the "Array allocation strategy" section above and [`../tiers/huge-alloc.md`](../tiers/huge-alloc.md)).

## Sema → codegen contract

[`hir_passes::escape`](../../sema/transforms/escape-promote.md) picks the tier by rewriting the variant: `HeapAlloc` becomes `StackAlloc` when the value does not escape, or `ArenaAlloc` when it leaves its block but not its frame. Codegen reads the variant and never re-derives it.

The orthogonal binding-storage axis (does the **binding** live as an
SSA value or as an entry-block alloca?) is decided by
[`hir_passes::slot_class`](../../sema/transforms/slot-class.md) and
stored on `HirParameter.slot_class` / `HirLocal.slot_class`.

## Below the routing — the recycler

A symbol is not always the global allocator: a `Shared<T>` block (`axle_shared_cache_alloc` / `_free`) and a string buffer (`axle_string_pool_alloc` / `_free`) go through a thread-local, size-classed LIFO first. That is not a routing decision: sema stamped the tier, and the recycler only changes where its blocks come from ([`block-cache.md`](block-cache.md)).

## Centralisation

- All runtime calls go through `axle_codegen_lowering/src/runtime/call_builder.rs::RuntimeCall`.
  The runtime function is declared once through `ProgramCodegen::declare_runtime`.
- ABI names come from `axle_common::abi::symbol::*` — never
  hand-typed string literals on the codegen side.

## See also

- [`../tiers/overview.md`](../tiers/overview.md) — the 4 tiers
- [`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md) — codegen detail
- [`destructors.md`](destructors.md) — defer / drop elaboration at cleanup
- [`abi-attributes.md`](abi-attributes.md) — sister pattern: sema decides `nonnull` / `noundef` / `noalias`, codegen stamps

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Storage-only strategies on a heap-buffer site | Refused by `resolve_tier` with a typed internal error, not routed to libc. | Sema stamping the right tier at the site. |
| Dynamic `T[]` literal tier | The router stamps `LibcUnzeroed` unconditionally, since a literal is always a header-bearing libc buffer. A spread or concatenation is stamped by `strategy::decide_array_concat`, and the libc-or-huge split of that buffer is chosen at run time. | the `HeapArrayInit` and `ArrayConcat` arms of `alloc_routing/router.rs` |
| Arena rewind per iteration | Only for a loop body that proves its arena values stay inside the iteration. | `loop_arena_scope`'s qualification rule in `hir_analyses`. |
