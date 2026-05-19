# Allocator routing — `HirAllocBuilder`

Every allocation, regardless of tier, goes through `alloc/HirAllocBuilder` on the codegen side. Single funnel for the 4 HIR variants.

## Dispatch

```rust
match alloc_kind {
    AllocKind::Heap   => HeapAllocBuilder.emit(),    // malloc / huge_alloc
    AllocKind::Stack  => StackAllocBuilder.emit(),   // alloca in entry-block
    AllocKind::Arena  => ArenaAllocBuilder.emit(),   // axle_arena_allocate
    AllocKind::Shared => SharedAllocBuilder.emit(),  // axle_shared_alloc
}
```

All 4 builders share a common tail:
1. Allocate storage
2. `emit_memset_zero` (unless `uninit_ok` flipped by `transforms::uninit_alloc`)
3. `invoke_ctor` (user-defined constructor or default)

## Per-variant detail

### Heap
```
build_malloc(sizeof T)
  → if static_size ≥ 2 MiB : __axle_runtime_huge_alloc
  → else                   : malloc
```

### Stack
```
alloca [T x 1] in entry-block
  → emit_lifetime_start at declaration site
  → emit_lifetime_end at scope exit
```

Allocas always live in the entry block (not intermediate blocks) so `mem2reg` can promote them to registers.

### Arena
```
axle_arena_allocate(sizeof T)
  → implicit reset at the enclosing function's return
```

See [`../tiers/arena.md`](../tiers/arena.md) for reset detail.

### Shared
```
axle_shared_alloc(sizeof T)
  → 16 B header (strong=1, size=sizeof T) written by the runtime
  → returned ptr points at the payload, not the header
  → matching free is axle_shared_free(ptr); the size is recovered
    from the header so the call site doesn't have to remember it
```

See [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

## Slot classification

Sema annotates each local with its final storage class via the [`transforms::slot_class`](../../sema/transforms/slot-class.md) pass, which runs **last** in the post-check pipeline to see the post-inline shape. Result stored on `HirLocal.slot_class : SlotClass`.

Codegen reads the `slot_class` to decide the matching `alloca`/`malloc` site.

## Centralisation

- All runtime calls go through `runtime/call_builder.rs::RuntimeCall` (idempotent declaration via `HirCodegen::declare_runtime_fn`).
- ABI names come from `axle_common::abi::symbol::*` — never hand-typed string literals on the codegen side.

## See also

- [`../tiers/overview.md`](../tiers/overview.md) — the 4 tiers
- [`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md) — codegen detail
- [`destructors.md`](destructors.md) — defer / drop elaboration at cleanup
- [`abi-attributes.md`](abi-attributes.md) — sister pattern: sema decides `nonnull` / `noundef` / `noalias`, codegen stamps
