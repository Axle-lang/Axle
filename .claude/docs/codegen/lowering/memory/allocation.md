# Allocation dispatch — strategy table and construct-in-place

`hir_codegen/alloc/` — how allocation strategy determines IR emission.

## Allocation routing table

Codegen reads the sema-stamped `HirAllocStrategy` variant and emits the
matching IR sequence — no size/threshold inspection at lowering time:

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

All allocation paths converge on:
1. Zero-init decision (read off `HirProgram::requires_zero_init`)
2. Invoke the constructor (if any)

The class-alloc zero-init decision is made by `hir_analyses::zero_init` and
read off `HirProgram::requires_zero_init` keyed by the allocated `TypeId` (the
map folds in the `HirFunction::ctor_inits_all` proof that the ctor writes every
field); codegen reads the map rather than re-combining its `constructors` index
with `ctor_inits_all` (CONV-001).

The array-repeat path skips zero-init when sema stamped `uninit_ok`. When the
ctor may throw, `invoke_ctor` threads the **alloc expression's node id** into
`exceptions::emit_post_call_unwind_check`, so the owned locals live at `new C(…)`
are released on the post-ctor unwind edge (see [`../exceptions.md`](../exceptions.md)
§"Unwind-edge cleanups").

## Construct-in-place (stack-promoted objects)

Some classes are stack-promoted and never heap-allocated:
- stdlib collections (`HashMap`, `HashSet`, `ArrayList`, `StringBuilder`)
- user-defined classes with stack-compatible destructors

The allocation strategy for such a class is `StackAlloca` but the constructor
is still invoked (write-all-fields semantics). The `invoke_ctor` machinery
ensures the frame-exit destructor runs before the alloca is reclaimed.

## See also

- [`../memory.md`](../memory.md) — memory lowering overview
- [`addressing.md`](addressing.md) — GEP emission
- [`lifecycle.md`](lifecycle.md) — free and transition paths
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md) — runtime dispatcher
- [`../../../memory/tiers/heap.md`](../../../memory/tiers/heap.md) — tier semantics
- [`../../../sema/analyses/lowering-stamps/allocation.md`](../../../sema/analyses/lowering-stamps/allocation.md) — the stamp that decides `HirAllocStrategy` and the tier, which this page's dispatch table transcribes
