# Parameter ABI attributes — `ParamAbiAttrs`

LLVM-level parameter attributes (`nonnull`, `noundef`, `noalias`) that sema computes and codegen stamps on every function parameter. The rule is **"sema decides, codegen reads"** — codegen never re-derives attributes from `HirType`.

Source: `axle_hir::program::ParamAbiAttrs` + `HirParameter.noalias`.

## What gets stamped

```rust
pub struct ParamAbiAttrs {
    pub nonnull: bool,   // pointer is guaranteed non-null at every callsite
    pub noundef: bool,   // value is always fully initialised (no poison)
}

pub struct HirParameter {
    // …
    pub noalias: bool,   // pointer doesn't alias any other parameter
    pub abi_attrs: ParamAbiAttrs,
}
```

## Derivation rules (sema)

The `hir_analyses::param_abi_attrs::run` pass walks every `HirFunction` and fills the booleans from the parameter's `HirType` + `OwnershipKind`:

| Attribute | True when |
|---|---|
| `nonnull` | Type is `HeapOwned`, `HeapShared`, `Borrow`, or `ArenaRef` — Axle's type system rules out a null value for these. |
| `noundef` | Always — `let x : T = …` requires an initialiser, so every parameter is fully defined. |
| `noalias` | Parameter ownership is `own` (unique) **and** no other parameter is a borrow of the same backing type. |

`bool`, `i32`, etc. get `noundef` but neither `nonnull` (not a pointer) nor `noalias` (not a reference).

## Why it matters

Each attribute unlocks specific LLVM optimizations:

- **`nonnull`** → eliminates implicit null checks in `mem2reg`, enables aggressive load hoisting.
- **`noundef`** → lets LLVM's value-tracker prove branches one-sided; kills dead `if (param == undef)` checks.
- **`noalias`** → enables load/store reordering across two pointer parameters (TBAA-equivalent for owned references).

On the HTTP-handler microbench, stamping `noalias` on an `own req: Request` param shaved ~6% off `-O2` runtime by letting LLVM hoist a field-read out of the request-validation loop.

## Codegen consumption

`axle_codegen::hir_codegen::functions::declare::stamp_param_attrs` reads each `HirParameter.abi_attrs` and calls `Function::add_attribute(idx, …)` for each true field. The codegen file contains **no derivation logic** — it's a pure projection of sema's decision.

```rust
if param.abi_attrs.nonnull { fn_value.add_attribute(idx, nonnull_attr); }
if param.abi_attrs.noundef { fn_value.add_attribute(idx, noundef_attr); }
if param.noalias           { fn_value.add_attribute(idx, noalias_attr); }
```

## Invariant — single source of truth

If you find yourself writing `if param.ty.is_pointer() && …` inside codegen, **stop**. Move the rule to `axle_sema::hir_analyses::param_abi_attrs` and stamp the boolean. Otherwise the rule lives in two places and they will drift.

This is the same pattern as `SlotClass` (see [`allocator-routing.md`](allocator-routing.md#slot-classification)): sema annotates the HIR, codegen reads.

## See also

- [`allocator-routing.md`](allocator-routing.md) — sister pattern for storage class
- [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md) — the slot-class annotate pass
- `axle_hir::program::{ParamAbiAttrs, HirParameter}` — the data
