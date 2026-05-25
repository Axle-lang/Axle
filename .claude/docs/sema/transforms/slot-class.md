# `slot_class` — binding storage-class annotation

`hir_builder/transforms/slot_class/` — annotates each `HirParameter`
and each `HirLocal` with its final [`SlotClass`]. Runs **last** in the
post-check pipeline so the analysis sees the post-inline shape.

## What `SlotClass` actually encodes

`SlotClass` describes **how a binding lives at the LLVM level** — SSA
register vs. entry-block alloca. It does **not** pick the allocator
tier (stack / arena / shared / heap); the tier is encoded in the
`HirExprKind::{StackAlloc, ArenaAlloc, SharedAlloc, HeapAlloc}` variant
of the binding's initializer.

```rust
// crates/axle_hir/src/program/binding.rs
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SlotClass {
    /// Read-only, non-address-taken — keep on the LLVM SSA register.
    Direct,
    /// Mutated or `&`-taken — needs a real entry-block alloca.
    #[default]
    Alloca,
}
```

Two orthogonal axes:

| Axis | Where it's encoded | Decides |
|---|---|---|
| Storage class | `HirParameter.slot_class` / `HirLocal.slot_class` | SSA value vs. entry-block alloca |
| Allocator tier | `HirExprKind::*Alloc` variant of the initializer | stack / arena / shared / heap |

`SlotClass` lives on the **binding**; the allocator tier lives on the
**expression** that produces the binding's initial value.

## Why last

If `slot_class` ran before `inline_trivial`, a parameter / local that
appeared to be mutated through a call could become a read-only SSA
register after the call body is inlined. Running last sees the final
shape so as many bindings as possible downgrade to `Direct`.

## How the analysis decides

`MutationVisitor` walks the function body once, collecting
`ParamId.0` / `LocalId.0` of every binding that is

- the target of an `Assign` / `Compound` / `IncDec`, **or**
- the root of an `AddrOf` chain (including `&p[i]`, `&p.field` — the
  root binding inherits "address-taken").

Then for each binding:

```text
slot_class = if mutated_or_addr_taken { Alloca }
             else if !ty.fits_in_ssa_value() { Alloca }   // locals only
             else                            { Direct }
```

Aggregates (`Array<T, N>`, structs, embedded classes) always stay
`Alloca` because field / index access lowers through GEP, which needs
a base pointer.

Default is `Alloca` (conservative) so ad-hoc HIR fixtures that bypass
this pass still produce correct (if unoptimized) LLVM. The pass only
downgrades — it never upgrades a `Direct` back to `Alloca`.

## Codegen consumption

- `functions/bind_params.rs` reads `HirParameter.slot_class` and
  emits either `ParamSlot::Direct(incoming)` or
  `ParamSlot::Alloca(entry_alloca + store)`.
- `stmt/var_decl.rs` reads `HirLocal.slot_class` directly through
  `cg.current_local(id)` (no `EmitState` mirror — the historical
  `local_slot_classes` HashMap was dropped) and skips the
  alloca/store/load chain for `Direct` locals — the init's SSA value
  flows straight into `BindingState.locals`.

## See also

- [`escape-promote.md`](escape-promote.md) — picks the allocator tier
  (heap → stack / arena), an orthogonal axis
- [`overview.md`](overview.md) — full transforms pipeline
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — codegen-side tier dispatch
