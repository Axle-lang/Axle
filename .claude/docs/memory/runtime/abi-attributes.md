# Parameter ABI attributes — `ParamAbiAttrs`

LLVM-level parameter attributes (`nonnull`, `noundef`, `noalias`) that sema computes and codegen stamps on every function parameter. The rule is **"sema decides, codegen reads"** — codegen never re-derives attributes from `HirType`.

Source: `axle_hir::program::binding::{ParamAbiAttrs, HirParameter}` (`HirParameter.abi_attrs` + `HirParameter.noalias`).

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

The `hir_analyses::param_abi_attrs::run` pass walks every `HirFunction` and fills the two `abi_attrs` booleans from the parameter's `HirType` (via `HirType::is_nonnull_pointer`):

| Attribute | True when |
|---|---|
| `nonnull` | `is_nonnull_pointer()` — the type is `HeapOwned`, `HeapShared`, `Borrow`, or `ArenaRef` (and not `Nullable<…>`), which Axle's type system rules out a null value for. |
| `noundef` | Always — Axle parameters are fully initialised at every call site, so `noundef` is safe across the board. |

`bool`, `i32`, etc. get `noundef` but not `nonnull` (not a pointer).

`noalias` is **not** computed by this pass. It reaches LLVM by two codegen paths in `optimization::attrs::param_attrs`:

- **`annotated`** — the explicit user `@noalias` annotation, carried on `HirParameter.noalias` (default `false`). The author takes responsibility.
- **`aliasing`** — a *structural* stamp for `own<T>` pointers, but **only when the function has at most one pointer parameter**. A lone pointer parameter has no sibling pointer to alias, so `noalias` is provably sound there. Stamping every `own<T>` pointer would be unsound: Axle does not reject mutable aliasing, so a caller can hand two `own` parameters the same buffer (`let b = a; f(a, b)`), and a false `noalias` lets LLVM miscompile (audit T-2 / soundness-002). Two-or-more-pointer functions therefore get no structural `noalias`; a per-call-site aliasing analysis could recover it on the non-aliased majority — a noted optimisation, omitted for soundness.

## Why it matters

Each attribute unlocks specific LLVM optimizations:

- **`nonnull`** → eliminates implicit null checks in `mem2reg`, enables aggressive load hoisting.
- **`noundef`** → lets LLVM's value-tracker prove branches one-sided; kills dead `if (param == undef)` checks.
- **`noalias`** → enables load/store reordering across two pointer parameters (TBAA-equivalent for owned references).

On the HTTP-handler microbench, stamping `noalias` on an `own req: Request` param shaved ~6% off `-O2` runtime by letting LLVM hoist a field-read out of the request-validation loop.

## Codegen consumption

`axle_codegen::hir_codegen::optimization::attrs::param_attrs::nullness::apply` reads each `HirParameter.abi_attrs` (and `HirParameter.noalias`) and calls `Function::add_attribute(idx, …)` for each true field. The codegen file contains **no derivation logic** — it's a pure projection of sema's decision.

```rust
if is_ptr && param.abi_attrs.nonnull { fn_value.add_attribute(idx, nonnull_attr); }
if param.abi_attrs.noundef           { fn_value.add_attribute(idx, noundef_attr); }
if param.noalias                     { fn_value.add_attribute(idx, noalias_attr); }
```

## Invariant — single source of truth

If you find yourself writing `if param.ty.is_pointer() && …` inside codegen, **stop**. Move the rule to `axle_sema::hir_analyses::param_abi_attrs` and stamp the boolean. Otherwise the rule lives in two places and they will drift.

This is the same pattern as `SlotClass` (see [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md)): sema annotates the HIR, codegen reads.

## See also

- [`allocator-routing.md`](allocator-routing.md) — sister pattern for storage class
- [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md) — the slot-class annotate pass
- `axle_hir::program::binding::{ParamAbiAttrs, HirParameter}` — the data
