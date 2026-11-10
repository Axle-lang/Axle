# Stack

**What.** The stack tier stores an object in an LLVM `alloca` in the function's
entry block. The slot is reclaimed when the frame pops.

**Why.** This is the cheapest tier: no allocator call, no free, no fragmentation
and no syscall. Escape analysis sends here every object that provably does not
outlive its frame.

**How.** Sema rewrites a `HeapAlloc` to `StackAlloc` when no escape position
reaches it. Sema also stamps a stack-or-heap decision on fixed-size arrays and on
frame-confined constant-count `new T[k]` buffers. Codegen emits the `alloca`.

**Overview of the three routes.** Each route has its own decider and threshold;
the detail follows in the sections below.

| Route | Who decides | Threshold | Emitted as |
|---|---|---|---|
| Object `new T(...)` | sema `escape::promote_stack_allocations` (`HeapAlloc` → `StackAlloc`) | none: the absence of an escape position decides | entry-block `alloca`, zero-fill unless `ctor_inits_all`, constructor |
| `T[N](v)` literal | sema `alloc_routing` stamps `StackAlloca` | `STACK_ALLOC_BYTES_MAX` (32 KiB), byte-replicable fill | entry-block `alloca [N x T]` and one `memset` |
| `new T[k]`, constant `k` | `escape` stamps `Confined`; `alloc_routing::strategy::decide_new_array` → `StackAlloca` | header plus data within `STACK_ALLOC_BYTES_MAX`, plain scalars | one entry-block slot, header written at the allocation site |

```
 HeapAlloc ── escape position reached? ── yes ──► stays heap
      │ no
      ▼
 StackPromoter ──► StackAlloc ──► alloc/heap.rs::allocate_storage(Stack)
                                    ├─ entry_slot(LL_STACK_ALLOC)  (alloca)
                                    ├─ llvm.lifetime.start right after the alloca
                                    ├─ llvm.lifetime.end at each clean exit
                                    └─ frame pop reclaims the slot
```

## When an object lands on the stack

Three paths:

### 1. Escape analysis (default path for `new T(...)`)

Sema produces `HirExprKind::HeapAlloc` by default. The [`escape::promote_stack_allocations`](../ownership/escape-analysis.md) pass rewrites it to `HirExprKind::StackAlloc` for any alloc that doesn't reach an **escape position**:

- Returned from the function (return / throw payload) or a block tail
- Passed to a callee that could retain it (`own` param, unknown target, or any argument of an `async` callee) — a borrow / `mut` param of a known synchronous callee does not retain
- Stored in a struct field, or moved into an enum payload (`EnumCtor`)
- Placed in a collection (`ArrayInit` / `TupleInit` / `ArrayRepeat`)
- Bound to a `try-resources`
- Materialised as a value-position branch of a conditional (`Ternary` / `If` / `Match` arm / `??`)
- Passed to `spawn` (crosses the task boundary), or consumed by `share x`

Borrowed (default) / `mut` parameters do **not** cause escape — a `new T(...)` flowing into a read-only borrow stays on the stack.

### 2. Byte-replicable threshold for `T[N]`

The stack-alloc byte threshold lives in `axle_common::limits::STACK_ALLOC_BYTES_MAX` (32 KiB). Fixed-size arrays below it, with a byte-replicable initialiser (zero, or a pattern that repeats cleanly across element bytes), get an entry-block `alloca` + a single `@llvm.memset` instead of a `malloc` round-trip. Sema (`hir_analyses::alloc_routing`) stamps the stack-vs-heap decision on the `ArrayRepeat`'s `HirAllocStrategy` and the concrete fill byte on its `fill_byte` field; codegen reads both from the `aggregates/array/` module and never re-derives byte-replicability. It does repeat the size test before emitting the `alloca` (see the Limits table).

- `i32[1024]` (4 KiB, byte-rep with `0`) → stack ✅
- `i32[10_000]` (40 KiB) → heap, over threshold
- `i32[100](42)` (400 B but `42` not byte-rep) → heap

Larger or non-byte-rep arrays stay on the heap.

### 3. Constant-count `new T[k]`

A `new T[k]` bound by a `let` to a local that the body never re-binds and only
indexes or measures — not passed, returned, stored, captured, spawned, freed by
hand or addressed — is reachable from its own frame alone. When `k` is a literal,
the elements are plain scalars and the region (`ARRAY_HEADER_SIZE` plus the data)
is within `STACK_ALLOC_BYTES_MAX`, it is placed in the frame:

- `hir_passes::escape` stamps `HirNewArray::confinement = Confined`;
- `alloc_routing`'s `decide_new_array` turns that into
  `HirAllocStrategy::StackAlloca`, and `drop_insertion` asks the same classifier
  and files no release;
- codegen reserves one entry-block `alloca` for the whole region, writes the
  `[capacity | length]` header at the allocation site — a declaration in a loop
  re-initialises it each iteration over the one slot — and returns the pointer
  past the header.

The contents are uninitialised unless the site is a `new T[k]`, whose slot is cleared by one `memset` before the header is laid (there is no other spelling of a buffer). Details, and the cases
that keep the heap, are in [`dynamic-arrays.md`](dynamic-arrays.md) §"The
frame-resident buffer".

### Two independent stack decisions (do not conflate the thresholds)

A `T[N]` literal passes through **two** separate stages, each with its own
threshold, and only the *tier* stage decides where the storage lives:

1. **Representation** — `hir_builder::expr::mem::array_repeat` picks the HIR
   *shape*: a small literal materialised element-by-element (`ArrayInit`,
   a value-typed `HirType::Array{elem,size}`) vs. a byte-replicable fill
   collapsed to a repeat (`ArrayRepeat`, a pointer-typed `HeapOwned<elem>`).
   Its gate is `STACK_ARRAY_BYTES_THRESHOLD` (512 B) / `STACK_ARRAY_MAX_COUNT`
   (64 elements). This is a *materialisation* choice, **not** a tier choice.
2. **Tier** — `hir_analyses::alloc_routing` stamps the allocator: an
   `ArrayRepeat`/buffer at or below `STACK_ALLOC_BYTES_MAX` (32 KiB) is
   promoted to a `StackAlloca`; above it stays heap (libc/huge). This is the
   decision that actually places the bytes on the stack.

Consequence: an `ArrayRepeat` buffer between 512 B and 32 KiB is emitted by
stage 1 as a heap-typed `HeapOwned<T>` yet promoted onto the stack by stage 2
— it reaches the same `alloca` through a *second* mechanism. The two stages
cannot be merged trivially (their HIR *types* differ), so changing
`STACK_ARRAY_BYTES_THRESHOLD` only moves the materialisation boundary, never
the real stack/heap tier — that is `STACK_ALLOC_BYTES_MAX`'s job. The
ordering `STACK_ARRAY_BYTES_THRESHOLD ≤ STACK_ALLOC_BYTES_MAX` is locked by a
const-assert in `axle_common::limits`, so a literal small enough to expand
never routes *above* the stack tier.

## ABI / codegen

```
HirExprKind::StackAlloc(...) → AllocKind::Stack → alloca in entry-block
                                                + emit_memset_zero (unless ctor_inits_all)
                                                + construct_into (constructor call and RTTI tag)
```

All allocas live in the function's **entry block**, not in intermediate blocks,
following the LLVM convention that lets `mem2reg` promote them to registers.
`llvm.lifetime.start` is emitted in the entry block right after the alloca, and
`llvm.lifetime.end` on each clean function exit (a return or a tail). A throw
and an `unreachable` path skip it: LLVM already treats both as an escape.

The lifetime markers span the whole function, not the lexical scope of the
binding. Stack coloring of disjoint bindings is not performed, because lexical
lifetime emission would need per-block rotation of the cache that the lifetime
path does not have.

## Limits

- Dynamic-size arrays (`new T[count]` with non-const `count`) don't stack-allocate. They are a separate node, `HirExprKind::NewArray`, and the stack pass rewrites only `HeapAlloc`. A `new T[k]` with a **constant** `k` reaches the stack by a third path: when its local is only indexed or measured and its elements are plain scalars, the frame holds it — path 3 above.
- Recursive types (struct that indirectly contains itself) can't stack-allocate. **Unverified:** the refusal was not traced to a sema check.
- Classes with non-trivial destructors are less natural for the stack, but can stack-allocate if escape analysis validates.

## See also

- [`overview.md`](overview.md) — the four tiers and the decision path
- [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md) — the deciding algorithm
- [`dynamic-arrays.md`](dynamic-arrays.md) — the frame-resident `new T[k]` buffer in full
- [`heap.md`](heap.md) — the fallback path
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Size bound checked in codegen as well as sema | `try_stack_alloc_buffer` (`aggregates/array/alloc.rs`) compares the total with `STACK_ALLOC_BYTES_MAX` before emitting the `alloca`, so the threshold is applied twice. The stamped `StackAlloca` should decide alone. | Sema's `alloc_routing` stamp; codegen then trusts the strategy and drops its own comparison. |
| Stack coloring of disjoint bindings | Not performed. Every lifetime marker spans the whole function. | Lexical `lifetime.start` / `end` placement in `alloc/stack.rs`, with a per-block cache rotation. |
| Recursive types on the stack | Refused for the reason the page does not trace (**unverified**). | The refusal site, once it is traced. |
| Byte-replicable fill above 32 KiB | Goes to the heap (`LibcCalloc` / `HugeCalloc` / `LibcMalloc`), not the stack. | `STACK_ALLOC_BYTES_MAX` in `axle_common::limits`, read by `alloc_routing`. |
