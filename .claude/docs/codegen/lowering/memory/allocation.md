# Allocation dispatch — strategy table and construct-in-place

**What.** How each `HirAllocStrategy` becomes an allocation call or an inline sequence, and how a constructor runs on the result.

**Why.** The tier (stack, heap, huge, arena, shared) decides lifetime and cost. Codegen must emit exactly the sequence that tier names, or the teardown would free memory the wrong way.

**How.** Sema writes the strategy. `alloc/heap.rs` resolves the constructor and calls it on the new object.

## Allocation routing table

Codegen reads the sema-stamped `HirAllocStrategy` variant and emits the
matching IR sequence — no size/threshold inspection at lowering time:

```
HirExprKind::*Alloc ──► HirAllocStrategy ──┬─ StackAlloca ──────► alloca (entry block)
                                           ├─ LibcMalloc ───────► malloc
                                           ├─ LibcCalloc ───────► calloc
                                           ├─ HugeAlloc/HugeCalloc ─► __axle_runtime_huge_*
                                           ├─ ArenaBump ────────► inline bump, axle_arena_alloc_slow
                                           ├─ SharedAlloc ──────► axle_shared_alloc
                                           └─ StdlibFfiHandle ──► the class's native constructor
                                                      │
                                                      ▼
                       zero-init (requires_zero_init) ─► construct_into ─► call_ctor
```

| Strategy | Codegen emission | Header | Cleanup |
|---|---|---|---|
| `StackAlloca` | `alloca [N x T]` (+ optional memset) | none | frame reclaim |
| `LibcCalloc` | `calloc(count, sizeof T)` | none | `libc::free` |
| `HugeCalloc` | `__axle_runtime_huge_calloc(count, sizeof T)` | none | `__axle_runtime_huge_free` |
| `LibcMalloc` | `malloc(count * sizeof T)` (+ optional fill) | none | `libc::free` |
| `HugeAlloc` | `__axle_runtime_huge_alloc(size)` | none | `__axle_runtime_huge_free` |
| `ArenaBump` | inline bump → `axle_arena_alloc_slow` on chunk-exhaustion | none | frame reclaim |
| `SharedAlloc` | `axle_shared_alloc` (16-byte refcount header) | yes | `axle_shared_free` |
| `StdlibFfiHandle` | `__axle_stdlib_<Class>_new(args)` | depends on class | depends on class |

`hir_analyses::alloc_routing` is the sole writer.

## Common tail: zero-init + `invoke_ctor`

The constructor call in this section's name is emitted by `call_ctor` in `alloc/heap.rs`.

All allocation paths converge on:
1. Zero-init decision (read off `HirProgram::requires_zero_init`)
2. Invoke the constructor (if any), through `call_ctor` in `alloc/heap.rs`

The class-alloc zero-init decision is made by `hir_analyses::zero_init` and
read off `HirProgram::requires_zero_init` keyed by the allocated `TypeId` (the
map folds in the `HirFunction::ctor_inits_all` proof that the ctor writes every
field); codegen reads the map rather than re-combining its `constructors` index
with `ctor_inits_all` (CONV-001).

The array-repeat path skips zero-init when sema stamped `uninit_ok`. When the
ctor may throw, `call_ctor` runs `exceptions::emit_polled_unwind_check` with
the allocation expression's own unwind edge, so the owned locals live at
`new C(…)` are released when the ctor throws. A constructor cannot carry the
failure in its return, so the runtime-slot probe is the question (see
[`../exceptions.md`](../exceptions.md), section "Unwind-edge cleanups").

## Construct-in-place (stack-promoted objects)

Some classes are stack-promoted and never heap-allocated:
- stdlib collections (`HashMap`, `HashSet`, `ArrayList`, `StringBuilder`)
- user-defined classes with stack-compatible destructors

> **Unverified:** the list above names the classes sema promotes to the stack. The
> promotion itself is `hir_passes::memory::escape::promote_stack_allocations`; the
> per-class outcome for each named collection was not traced here.

The allocation strategy for such a class is `StackAlloca`, and the constructor
is still invoked: the stack path runs the same `construct_into` as the heap
path (zero-init when `requires_zero_init` says so, the RTTI tag, then the
constructor call). The destructor is not run by the allocation site. Sema
schedules a `HirStmtKind::StackDtor` at the frame's exit, which
`stmt/cleanup.rs::lower_stack_dtor` lowers to a direct `__dtor` call with no
`free`, since the alloca is reclaimed by the frame.

## See also

- [`../memory.md`](../memory.md) — memory lowering overview
- [`addressing.md`](addressing.md) — GEP emission
- [`lifecycle.md`](lifecycle.md) — free and transition paths
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md) — runtime dispatcher
- [`../../../memory/tiers/heap.md`](../../../memory/tiers/heap.md) — tier semantics
- [`../../../sema/analyses/lowering-stamps/allocation.md`](../../../sema/analyses/lowering-stamps/allocation.md) — the stamp that decides `HirAllocStrategy` and the tier, which this page's dispatch table transcribes

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The per-class stack promotion of the stdlib collections named in the construct-in-place section | stated, not traced to the escape pass's per-class outcome | `hir_passes::memory::escape::promote_stack_allocations` and the class list it reads from `stdlib_handle_classes` |
