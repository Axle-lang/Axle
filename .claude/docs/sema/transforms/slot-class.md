# `slot_class` — final storage-class annotation

`transforms/slot_class.rs` — annotates each `HirLocal` with its final `SlotClass` (stack / arena / shared / heap). Runs **last** in the post-check pipeline to see the post-inline shape.

## Why last

If `slot_class` ran before `inline_trivial`, a local that seemed to escape before inlining might appear clean after. We'd miss the stack-promote opportunity.

## `SlotClass` enum

```rust
pub enum SlotClass {
    Stack,    // alloca in entry-block
    Arena,    // axle_arena_allocate
    Shared,   // axle_shared_alloc (refcount)
    Heap,     // malloc / huge_alloc
}
```

Stored on `HirLocal.slot_class`. Codegen reads it to decide placement.

## How slot_class decides

1. If the local is bound to `HirExprKind::StackAlloc(...)` → `Stack`.
2. If in an `arena { ... }` block → `Arena`.
3. If `shared<T>` or flowing into long-lived collection → `Shared`.
4. Otherwise → `Heap`.

Consistent with the `HirExprKind::*Alloc` variant produced — slot_class confirms and propagates.

## See also

- [`escape-promote.md`](escape-promote.md) — Heap → Stack rewrite
- [`overview.md`](overview.md)
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md)
