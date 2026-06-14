# Parameter ABI attributes — `ParamAbiAttrs`

LLVM-level parameter attributes (`nonnull`, `noundef`, `noalias`) that sema computes and codegen stamps on every function parameter. The rule is **"sema decides, codegen reads"** — codegen never re-derives attributes from `HirType`.

Source: `axle_hir::program::binding::{ParamAbiAttrs, HirParameter}` (`HirParameter.abi_attrs`).

## What gets stamped

```rust
pub struct ParamAbiAttrs {
    pub nonnull: bool,   // pointer is guaranteed non-null at every callsite
    pub noundef: bool,   // value is always fully initialised (no poison)
    pub noalias: bool,   // pointer doesn't alias any other parameter
}

pub struct HirParameter {
    // …
    pub abi_attrs: ParamAbiAttrs,
}
```

`noalias` is one of the three `ParamAbiAttrs` booleans — not a separate `HirParameter` field. `ParamAbiAttrs` is the single ABI-attribute surface a parameter carries.

## Derivation rules (sema)

The `hir_analyses::param_abi_attrs::run` pass walks every `HirFunction` and fills all three `abi_attrs` booleans. `nonnull` / `noundef` are derived per-parameter from the `HirType` (via `HirType::is_nonnull_pointer`); `noalias` is decided here too, OR-ing the source annotation with a structural rule that needs the whole function's parameter list.

| Attribute | True when |
|---|---|
| `nonnull` | `is_nonnull_pointer()` — the type is `HeapOwned`, `HeapShared`, `Borrow`, or `ArenaRef` (and not `Nullable<…>`), which Axle's type system rules out a null value for. |
| `noundef` | Always — Axle parameters are fully initialised at every call site, so `noundef` is safe across the board. |

`bool`, `i32`, etc. get `noundef` but not `nonnull` (not a pointer).

`noalias` is the **only** ABI attribute that is not purely per-type, and `param_abi_attrs::run` is the one place it is decided. It is the OR of two sound sources:

- **the source `@noalias` annotation** — carried into `abi_attrs.noalias` at parameter lowering (default `false`). The author takes responsibility.
- **the structural lone-pointer rule** — an `own<T>` (`OwnershipKind::Owned`) pointer parameter that is the **only** pointer parameter of its function. A lone pointer parameter has no sibling pointer to alias, so `noalias` is provably sound there. Stamping every `own<T>` pointer would be unsound: Axle does not reject mutable aliasing, so a caller can hand two `own` parameters the same buffer (`let b = a; f(a, b)`), and a false `noalias` lets LLVM miscompile. Two-or-more-pointer functions therefore get no structural `noalias`; a per-call-site aliasing analysis could recover it on the non-aliased majority — a noted optimisation, omitted for soundness.

The pointer-ness predicate that counts a function's pointer parameters mirrors codegen's `param_abi_type` lowering: pointer-like / `String` / `Array` / raw `Ptr` / function pointer / non-handle `User(class)` count as pointers; stdlib handle classes lower to `i64` and do not.

## Why it matters

Each attribute unlocks specific LLVM optimizations:

- **`nonnull`** → eliminates implicit null checks in `mem2reg`, enables aggressive load hoisting.
- **`noundef`** → lets LLVM's value-tracker prove branches one-sided; kills dead `if (param == undef)` checks.
- **`noalias`** → enables load/store reordering across two pointer parameters (TBAA-equivalent for owned references).

On the HTTP-handler microbench, stamping `noalias` on an `own req: Request` param shaved ~6% off `-O2` runtime by letting LLVM hoist a field-read out of the request-validation loop.

## Codegen consumption

`axle_codegen::hir_codegen::optimization::attrs::param_attrs::annotated` reads each `HirParameter.abi_attrs` and calls `Function::add_attribute(idx, …)` for each true field. The codegen file contains **no derivation logic** — it's a pure projection of sema's decision, including the structural `noalias`.

```rust
if is_ptr && param.abi_attrs.nonnull { fn_value.add_attribute(idx, nonnull_attr); }
if param.abi_attrs.noundef           { fn_value.add_attribute(idx, noundef_attr); }
if param.abi_attrs.noalias           { fn_value.add_attribute(idx, noalias_attr); }
```

## Invariant — single source of truth

If you find yourself writing `if param.ty.is_pointer() && …` inside codegen, **stop**. Move the rule to `axle_sema::hir_analyses::param_abi_attrs` and stamp the bool. Otherwise the rule lives in two places and they will drift.

This is the same pattern as `SlotClass` (see [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md)): sema annotates the HIR, codegen reads.

## See also

- [`allocator-routing.md`](allocator-routing.md) — sister pattern for storage class
- [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md) — the slot-class annotate pass
- `axle_hir::program::binding::{ParamAbiAttrs, HirParameter}` — the data
