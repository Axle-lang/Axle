# Allocator routing — tier picked by HIR variant

**What.** Every allocation, whatever its tier, is one of four
`HirExprKind::*Alloc` variants. The variant names the tier, and the tier names
the allocator that serves it.

**Why.** The tier is a sema decision (see
[`../ownership/escape-analysis.md`](../ownership/escape-analysis.md)). Codegen
only transcribes it. Routing by variant keeps one owner for the decision and one
lowering per tier.

**How.** Sema rewrites the variant. Codegen dispatches on it to a lowering site,
and each lowering emits a runtime symbol.

```
HirExprKind::StackAlloc  ─► alloca in the entry block         (frame pop)
HirExprKind::ArenaAlloc  ─► inlined bump, axle_arena_alloc_slow (function reset)
HirExprKind::HeapAlloc   ─► malloc, huge_alloc for big arrays  (free / dtor)
HirExprKind::SharedAlloc ─► axle_shared_alloc, 16 B header     (refcount to 0)
```

## The four HIR variants

```rust
// crates/0-base/axle_hir/src/expr/...
HirExprKind::StackAlloc(_)   // entry-block alloca
HirExprKind::ArenaAlloc(_)   // inlined bump; axle_arena_alloc_slow on exhaustion
HirExprKind::SharedAlloc(_)  // axle_shared_alloc (refcount header)
HirExprKind::HeapAlloc(_)    // malloc / huge_alloc
```

The variant alone tells codegen the tier. There is no separate
`SlotClass` enum carrying the tier (see
[`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md):
`SlotClass` describes binding storage SSA-vs-alloca, **not** the
allocator tier).

## Array allocation strategy — `HirAllocStrategy`

For the **array** allocation sites (`HeapAlloc` / `StackAlloc` /
`SharedAlloc` / `ArenaAlloc` / `NewArray` / `ArrayRepeat`), the
`hir_analyses::alloc_routing` pass (an `impl HirVisitMut` in
`crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/`) stamps a
`HirAllocStrategy` so codegen reads the routing instead of recomputing
it. The variants are :

`StackAlloca`, `LibcMalloc`, `LibcCalloc`, `HugeAlloc`, `HugeCalloc`,
`SharedAlloc`, `ArenaBump`, `StdlibFfiHandle`.

The classifier (`alloc_routing/strategy.rs`) decides on a constant
element size × count and the shared thresholds
`axle_common::limits::{STACK_ALLOC_BYTES_MAX, HUGE_PAGE_MIN_BYTES}`:
a byte-replicable fill within `STACK_ALLOC_BYTES_MAX` → `StackAlloca` ; a zero fill →
`LibcCalloc` / `HugeCalloc` ; otherwise `LibcMalloc` / `HugeAlloc`
(huge at or above `HUGE_PAGE_MIN_BYTES`). A `NewArray` the escape stamp confined to its frame
(`HirNewArray::confinement`) with a constant count of plain scalars within the
same `STACK_ALLOC_BYTES_MAX` is `StackAlloca` too: codegen reserves an entry-block
slot for its `[capacity|length]` header and data (`mem/frame_buffer.rs`) instead
of calling an allocator, and `drop_insertion` asks the same classifier
(`decide_new_array`) and files no release. Above the huge threshold a `NewArray`
takes `HugeCalloc` while its `data_init` is `Zeroed` and `HugeAlloc` once
`unzeroed_alloc` stamped it `Unzeroed`; codegen clears the data region itself
only when the tier does not (`HirAllocStrategy::zeroes_on_allocation`). For `NewArray` it also stamps a
`ArrayCountCheck` (`None` for a count proven non-negative — a literal here, or an interval `hir_analyses::array_count_check_downgrade` reads later;
`RequireNonNegative` otherwise — the runtime guard rejects only a
negative count; a zero count is a valid empty buffer). For `ArrayRepeat` the pass **also** stamps
the byte-replicable fill byte alongside the tier —
`fill_byte : Option<u8>`, `Some(b)` when the lowered fill value is
byte-replicable (via `strategy::byte_replicable_fill_byte`), `None` for a
`uninit_ok` buffer that skips the fill entirely. Codegen reads that field
(`aggregates/array/{repeat,fill}.rs`) to pick the memset-vs-loop fill path
instead of re-deriving byte-replicability from the value — the array
counterpart of the CONV-001 stamp discipline. The `ArrayRepeat` path is
dispatched on the stamped strategy in `aggregates/array/repeat.rs`. The
single-object class `*Alloc` variants default to `LibcMalloc` /
`SharedAlloc` / `ArenaBump` and lower through `lower_alloc` as
described below.

## Codegen dispatch

`hir_codegen/alloc/` dispatches on the variant:

| HIR variant | Lowering site | Runtime symbol |
|---|---|---|
| `StackAlloc` | `alloc/stack.rs` | `alloca` in entry block + `@llvm.lifetime.{start,end}` |
| `ArenaAlloc` | `alloc/arena_alloc.rs` (the globals plus mark / reset live in the sibling `alloc/arena_inline.rs`) | inlined fast-path against `@axle_arena_cursor` / `@axle_arena_chunk_*`, slow-path `axle_arena_alloc_slow(size, &cursor, &base, &end, &chunks_len, &bigs_len)` — the last two are written back with the live counts so the inlined mark / reset read them without a call |
| `SharedAlloc` | `alloc/heap.rs` (`lower_alloc(AllocKind::Shared)` → `emit_shared_alloc`) | `axle_shared_alloc` (returns payload ptr; 16 B header is runtime-internal) |
| `HeapAlloc` | `alloc/heap.rs` | `malloc` (single-object class); large array allocations route to `__axle_runtime_huge_alloc` via the stamped `HirAllocStrategy`, see "Array allocation strategy" above |

All four share a common tail (`alloc/heap.rs::lower_alloc`):

1. Allocate storage
2. `emit_memset_zero` — skipped when `read::class::needs_zero_init` is false
   (`hir_codegen/read/class/policy.rs`). That function reads sema's
   `HirProgram::requires_zero_init` map, keyed by the allocated `TypeId` and
   stamped by the `hir_analyses::zero_init` pass from each constructor's
   `HirFunction.ctor_inits_all`; an absent key reads as `true` (memset required). The array-allocation paths
   use a separate `uninit_ok` flag (`ArrayRepeat`) or `data_init` stamp
   (`NewArray`) flipped by
   [`hir_passes::unzeroed_alloc`](../../sema/transforms/overview.md) when a
   following loop overwrites every element.
3. `construct_into` runs the constructor and stamps the RTTI `TypeId`. It
   calls `call_ctor` (user-defined constructor or default). The call is
   **skipped** when the node carries
   [`CtorDisposition::InlinedAtSite`](../../../../crates/0-base/axle_hir/src/verdict/ctor.rs)
   — sema's `ctor_inline` pass already spliced the constructor body in as
   explicit statements at the site (the owned-graph arena promotion), so
   re-invoking it would double-construct; the alloca / zero-init / RTTI
   stamp still run. An arena site reads the same disposition off
   `HirArenaAllocation::ctor`, which the promotion copies from the heap node.

## Per-variant detail

### Stack

```
alloca [T x 1] in entry-block
  → @llvm.lifetime.start right after the alloca
  → @llvm.lifetime.end on each clean function exit
```

Allocas always live in the entry block, not in intermediate blocks, so that
LLVM's `mem2reg` can promote them to registers. The lifetime markers are emitted
in `alloc/stack.rs`. Their scope is the whole function, not the binding's block.

### Arena

```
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

The slow call goes through the same checked-allocation door as `malloc`, so a
refused chunk aborts instead of handing the constructor a null to store
through.

The rewind happens at the enclosing function's exit, and at each iteration of a
loop whose body proves its arena values stay inside the iteration. See
[`../tiers/arena.md`](../tiers/arena.md).

### Shared

```
axle_shared_alloc(sizeof T)
  → 16 B header (strong=1, size=sizeof T) written by the runtime
  → returned ptr points at the payload, not the header
  → matching free is axle_shared_free(ptr); size recovered from
    the header so the call site doesn't have to remember it
```

See [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

### Heap

```
emit_struct_malloc(T)         ; the shared choke point: malloc's abi::runtime_fn row, plus align + dereferenceable_or_null
```

A single-object `new T(...)` is never routed to the huge-page
allocator — that path is taken only by large **array** allocations
(see the "Array allocation strategy" section above and [`../tiers/huge-alloc.md`](../tiers/huge-alloc.md)).

## Sema → codegen contract

Sema's [`hir_passes::escape`](../../sema/transforms/escape-promote.md)
pass picks the tier by rewriting the `HirExprKind` variant
(`HeapAlloc` → `StackAlloc` when the value doesn't escape;
`HeapAlloc` → `ArenaAlloc` for a value that still escapes its block but
stays confined to the frame). Codegen never re-derives the decision — it
reads the variant and emits the matching allocation site.

The orthogonal binding-storage axis (does the **binding** live as an
SSA value or as an entry-block alloca?) is decided by
[`hir_passes::slot_class`](../../sema/transforms/slot-class.md) and
stored on `HirParameter.slot_class` / `HirLocal.slot_class`.

## Below the routing — the recycler

Routing ends at a symbol; the symbol is not always the global allocator. Two of
the destinations above interpose a thread-local, size-classed LIFO before it: a
`Shared<T>` block (`axle_shared_cache_alloc` / `_free`) and a string buffer
(`axle_string_pool_alloc` / `_free`). Neither is a routing decision — sema
stamped the tier, and the recycler only changes where that tier's blocks come
from. See [`block-cache.md`](block-cache.md).

## Centralisation

- All runtime calls go through `hir_codegen/runtime/call_builder.rs::RuntimeCall`.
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
| Dynamic `T[]` literal tier | The router stamps `LibcMalloc` unconditionally, since a literal is always a header-bearing libc buffer. A spread or concatenation is stamped by `strategy::decide_array_concat`, and the libc-or-huge split of that buffer is chosen at run time. | the `HeapArrayInit` and `ArrayConcat` arms of `alloc_routing/router.rs` |
| Arena rewind per iteration | Only for a loop body that proves its arena values stay inside the iteration. | `loop_arena_scope`'s qualification rule in `hir_analyses`. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The classifier picks stack, libc, calloc or huge for a `NewArray`; `ArenaBump` is listed but its trigger is not | A frame-confined `NewArray` whose shape no frame slot holds is stamped `ArenaBump` | missing | `crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/strategy.rs` (`decide_new_array`); `crates/0-base/axle_hir/src/expr/new_array.rs` (`lives_in_arena`) |
| `SharedAlloc` is described as a class-object variant | A `Shared<T[]>` holder routes its `NewArray` to the shared tier whatever its size | missing | `crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/strategy.rs` (`decide_new_array`, `ArrayHolder::Shared`); `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/intrinsics/shared_call.rs` (`share_array_allocation`) |
