# Stack

**What.** The stack tier stores an object in an LLVM `alloca` in the function's
entry block. The slot is reclaimed when the frame pops.

**Why.** This is the cheapest tier: no allocator call, no free, no fragmentation
and no syscall. Escape analysis sends here every object that provably does not
outlive its frame.

**How to read it.** Sema rewrites `HeapAlloc` to `StackAlloc` when no escape position reaches it, and stamps a stack-or-heap decision on fixed-size arrays and frame-confined constant-count `new T[k]` buffers; codegen emits the `alloca`.

## In the code

| Step | File (under `crates/`) |
|---|---|
| Object promotion | `2-sema/axle_sema_passes/src/hir_passes/memory/escape/` (`promote_stack_allocations`) |
| Array tier | `2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/` |
| Emission | `3-codegen/axle_codegen_lowering/src/alloc/stack.rs`, `heap.rs` |

**Overview of the three routes.** Each route has its own decider and threshold;
the detail follows in the sections below.

| Route | Who decides | Threshold | Emitted as |
|---|---|---|---|
| Object `new T(...)` | sema `escape::promote_stack_allocations` (`HeapAlloc` → `StackAlloc`) | none: the absence of an escape position decides | entry-block `alloca`, zero-fill when the class requires it (`requires_zero_init`), constructor |
| `T[N](v)` literal | sema `alloc_routing` stamps `StackAlloca` | `STACK_ALLOC_BYTES_MAX` (32 KiB), byte-replicable fill | entry-block `alloca [N x T]` and one `memset` |
| `new T[k]`, constant `k` | `escape` stamps `Confined`; `alloc_routing::strategy::decide_new_array` → `StackAlloca` | header plus data within `STACK_ALLOC_BYTES_MAX`, plain scalars | one entry-block slot, header written at the allocation site |

```text
 HeapAlloc ── escape position reached? ── yes ──► stays heap
      │ no
      ▼
 StackPromoter ──► StackAlloc ──► alloc/heap.rs::allocate_storage(Stack)
                                    ├─ entry_slot(LL_STACK_ALLOC)  (alloca)
                                    ├─ llvm.lifetime.start right after the alloca (-O1 and above)
                                    ├─ llvm.lifetime.end at each clean exit
                                    └─ frame pop reclaims the slot
```

## When an object lands on the stack

Three paths:

### 1. Escape analysis (default path for `new T(...)`)

Sema produces `HirExprKind::HeapAlloc` by default. The [`escape::promote_stack_allocations`](../ownership/escape-analysis.md) pass rewrites it to `HirExprKind::StackAlloc` for any alloc that doesn't reach an **escape position**:

- Returned from the function (return / throw payload) or a block tail, unless the tail names a local from outside the block
- Passed to a callee that could retain it (`own` param, unknown target, or any argument of a machine callee) — a borrow / `mut` param of a known synchronous callee does not retain, unless that callee writes the value past the call
- Stored in a struct field, or moved into an enum payload (`EnumCtor`)
- Placed in a collection (`ArrayInit` / `TupleInit` / `ArrayRepeat`)
- Bound to a `try-resources`
- Materialised as a value-position arm of a conditional (`Ternary` / `If` / `Match` arm / `??`) whose own result escapes
- Passed to `spawn` (crosses the task boundary), or consumed by `share x`
- Built by a constructor that parks `self` (a field of an argument, a global, a collection, a callee that may keep it): the constructor's own verdict (`HirFunction::receiver_retention` is `Kept`), the one the raising-constructor release reads

A call that only lends `self` parks nothing: one of the constructor's own methods writing its fields, or a struct method called on one of its fields (`self.spot.root()`, handed `&self.spot`) whose result cannot carry an object address, such as a `string`, a number or a struct of those.

Borrowed (default) / `mut` parameters do **not** cause escape — a `new T(...)` flowing into a read-only borrow stays on the stack.

### 2. Byte-replicable threshold for `T[N]`

The stack-alloc byte threshold lives in `axle_common::limits::STACK_ALLOC_BYTES_MAX` (32 KiB). Fixed-size arrays below it, with a byte-replicable initialiser (zero, or a pattern that repeats cleanly across element bytes), get an entry-block `alloca` + a single `@llvm.memset` instead of a `malloc` round-trip.

Sema (`hir_analyses::memory::alloc_routing`) stamps the stack-vs-heap decision on the `ArrayRepeat`'s `HirAllocStrategy` and the concrete fill byte on its `fill_byte` field; codegen reads both from the `aggregates/array/` module and never re-derives byte-replicability. Codegen emits the slot sema named and does not weigh the size again.

- `i32[1024]` (4 KiB, byte-rep with `0`) → stack ✅
- `i32[10_000]` (40 KiB) → heap, over threshold
- `i32[100](42)` (400 B but `42` not byte-rep) → heap

Larger or non-byte-rep arrays stay on the heap.

### 3. Constant-count `new T[k]`

A `new T[k]` bound by a `let` to a local that the body never re-binds and only
indexes, measures or lends it to a call — not returned, stored, captured, spawned,
freed by hand or addressed — is reachable from its own frame alone. When `k` is a literal,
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

The slot is cleared by one `memset` before the header is laid, unless the site is written `new unzeroed T[n]` (`DataInit::Unzeroed`), which leaves the data uninitialised. Details and the cases that keep the heap: [the frame-resident buffer](dynamic-arrays.md#the-frame-resident-buffer).

### Two independent stack decisions (do not conflate the thresholds)

A `T[N]` literal passes through **two** separate stages, each with its own
threshold, and only the *tier* stage decides where the storage lives:

1. **Representation** — `hir_builder::expr::mem::array_repeat` picks the HIR
   *shape*: a small literal materialised element-by-element (`ArrayInit`,
   a value-typed `HirType::Array{elem,size}`) vs. a byte-replicable fill
   collapsed to a repeat (`ArrayRepeat`, a pointer-typed `HeapOwned<elem>`).
   Its gate is `STACK_ARRAY_BYTES_THRESHOLD` (512 B) / `STACK_ARRAY_MAX_COUNT`
   (64 elements), and the fill value must be side-effect free (`HirExpr::is_plain_literal`),
   because it is evaluated once per element. This is a *materialisation* choice, **not** a tier choice.
2. **Tier** — `hir_analyses::alloc_routing` stamps the allocator: an
   `ArrayRepeat`/buffer at or below `STACK_ALLOC_BYTES_MAX` (32 KiB) is
   promoted to a `StackAlloca`; above it stays heap (libc/huge). This is the
   decision that actually places the bytes on the stack.

Consequence: an `ArrayRepeat` buffer between 512 B and 32 KiB is emitted by stage 1 as a heap-typed `HeapOwned<T>` yet promoted onto the stack by stage 2 — it reaches the same `alloca` through a *second* mechanism.

The two stages cannot be merged trivially (their HIR *types* differ), so changing `STACK_ARRAY_BYTES_THRESHOLD` only moves the materialisation boundary, never the real stack/heap tier — that is `STACK_ALLOC_BYTES_MAX`'s job.

The ordering `STACK_ARRAY_BYTES_THRESHOLD ≤ STACK_ALLOC_BYTES_MAX` is locked by a const-assert in `axle_common::limits`, so a literal small enough to expand never routes *above* the stack tier.

## ABI / codegen

```text
HirExprKind::StackAlloc(...) → AllocKind::Stack → alloca in entry-block
                                                + emit_memset_zero (unless the class needs no zero-init)
                                                + construct_into (constructor call and RTTI tag)
```

All allocas live in the function's **entry block**, not in intermediate blocks, following the LLVM convention that lets `mem2reg` promote them to registers. `llvm.lifetime.start` is emitted in the entry block right after the alloca, and `llvm.lifetime.end` on each clean function exit (a return or a tail).

Both markers are emitted only when the IR pipeline runs (`-O1` and above); at `-O0` none is built. A throw and an `unreachable` path skip it: LLVM already treats both as an escape.

The lifetime markers span the whole function, not the lexical scope of the
binding. Stack coloring of disjoint bindings is not performed, because lexical
lifetime emission would need per-block rotation of the cache that the lifetime
path does not have.

## What does not stack-allocate

- Dynamic-size arrays (`new T[count]` with non-const `count`) don't stack-allocate. They are a separate node, `HirExprKind::NewArray`, and the stack pass rewrites only `HeapAlloc`. A `new T[k]` with a **constant** `k` reaches the stack by a third path: when its local is only indexed or measured and its elements are plain scalars, the frame holds it — path 3 above.
- A type cannot contain itself by value: the cycle is refused by the value-type walk (`value_type_is_inert`), not by a stack-tier check. A class reached through a pointer field is promotable.
- A stack object whose class has a destructor owes a `StackDtor` at scope exit; a container whose owned graph is promoted has that destructor elided.
- `StackPromoter` runs only on rewritable bodies: a native, machine, carried or unreached function keeps its heap allocations. It also skips the stdlib handle classes.

## See also

- [`overview.md`](overview.md) — the four tiers and the decision path
- [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md) — the deciding algorithm
- [`dynamic-arrays.md`](dynamic-arrays.md) — the frame-resident `new T[k]` buffer in full
- [`heap.md`](heap.md) — the fallback path
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Stack coloring of disjoint bindings | Not performed. Every lifetime marker spans the whole function. | Lexical `lifetime.start` / `end` placement in `alloc/stack.rs`, with a per-block cache rotation. |
| Byte-replicable fill above 32 KiB | Goes to the heap (`LibcZeroed` / `HugeZeroed` / `LibcUnzeroed`), not the stack. | `STACK_ALLOC_BYTES_MAX` in `axle_common::limits`, read by `alloc_routing`. |
