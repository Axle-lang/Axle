# Parameter ABI attributes — `ParamAbiAttrs`

LLVM-level parameter attributes (`nonnull`, `noundef`, `noalias`, `readonly`, `writeonly`, `nocapture`) that sema computes and codegen stamps on every function parameter. The rule is **"sema decides, codegen reads"** — codegen never re-derives attributes from `HirType`.

Source: `axle_hir::program::model::binding::{ParamAbiAttrs, HirParameter}` (`HirParameter.abi_attrs`).

## What gets stamped

```rust
pub struct ParamAbiAttrs {
    pub nonnull: bool,    // pointer is guaranteed non-null at every callsite
    pub noundef: bool,    // value is always fully initialised (no poison)
    pub noalias: bool,    // pointer doesn't alias any other parameter
    pub readonly: bool,   // never written through this pointer, never escapes
    pub nocapture: bool,  // no copy of the pointer outlives the call
    pub writeonly: bool,  // written through but never read; never escapes
}

pub struct HirParameter {
    // …
    pub abi_attrs: ParamAbiAttrs,
}
```

`ParamAbiAttrs` is the single ABI-attribute surface a parameter carries. Its six booleans are filled by **two** sema passes: `param_abi_attrs` stamps the per-type / structural three (`nonnull`, `noundef`, `noalias`); `param_ref_attrs` stamps the body-walk three (`readonly`, `writeonly`, `nocapture`).

## Derivation rules (sema)

The `hir_analyses::param_abi_attrs::run` pass walks every `HirFunction` and fills the first three `abi_attrs` booleans. `nonnull` / `noundef` are derived per-parameter from the `HirType` (via `PointerNullability::admits_nonnull_attr`, which reads the parameter's `nullability` for a `Shared<T>`); `noalias` is decided here too, OR-ing the source annotation with a structural rule that needs the whole function's parameter list.

| Attribute | True when |
|---|---|
| `nonnull` | `PointerNullability::admits_nonnull_attr` — the type is `HeapOwned`, `HeapWeak`, `Borrow`, or `ArenaRef` (and not `Nullable<…>`), which Axle's type system rules out a null value for; or `HeapShared` with the parameter's `nullability` proven `NonNull`, since a zeroed `malloc<Shared<T>>(n)` slot hands one out as null. |
| `noundef` | Always — Axle parameters are fully initialised at every call site, so `noundef` is safe across the board. |

The remaining three — `readonly`, `writeonly`, `nocapture` — are stamped by the separate `hir_analyses::param_ref_attrs::run` pass, a single read-only walk of each function body (**not** derived from an ownership keyword: `OwnershipKind::Borrowed` is the default and is not enforced read-only). `readonly` when no write lvalue roots at the parameter and it never escapes; `writeonly` the mirror (writes through it, never reads its pointee, never escapes — dynamic `T[]` excluded, its bounds guard loads the length through the pointer); `nocapture` when the escapable-ref pointer never escapes the call. See [`../../codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md).

`bool`, `i32`, etc. get `noundef` but not `nonnull` (not a pointer).

`noalias` is the **only** ABI attribute that is not purely per-type, and `param_abi_attrs::run` is the one place it is decided. It is the OR of two sound sources:

- **the source `@noalias` annotation** — carried into `abi_attrs.noalias` at parameter lowering (default `false`). The author takes responsibility.
- **the structural lone-pointer rule** — an `own<T>` (`OwnershipKind::Owned`) pointer parameter that is the **only** pointer parameter of its function. A lone pointer parameter has no sibling pointer to alias, so `noalias` is provably sound there. Stamping every `own<T>` pointer would be unsound: Axle does not reject mutable aliasing, so a caller can hand two `own` parameters the same buffer (`let b = a; f(a, b)`), and a false `noalias` lets LLVM miscompile. Two-or-more-pointer functions therefore get no structural `noalias`; a per-call-site aliasing analysis could recover it on the non-aliased majority — a noted optimisation, omitted for soundness.

The pointer-ness predicate that counts a function's pointer parameters mirrors codegen's `param_abi_type` lowering: pointer-like / `String` / `Array` / raw `Ptr` / function pointer / non-handle `User(id)` count as pointers. Which `User(id)` is a pointer comes from the one door `HirTypeDef::param_abi_is_pointer` — a class, an exception and a trait all count, since a trait is a reference type too — while stdlib handle classes lower to `i64` and do not.

## Why it matters

Each attribute unlocks specific LLVM optimizations:

- **`nonnull`** → eliminates implicit null checks in `mem2reg`, enables aggressive load hoisting.
- **`noundef`** → lets LLVM's value-tracker prove branches one-sided; kills dead `if (param == undef)` checks.
- **`noalias`** → enables load/store reordering across two pointer parameters (TBAA-equivalent for owned references).

On the HTTP-handler microbench, stamping `noalias` on an `own req: Request` param shaved ~6% off `-O2` runtime by letting LLVM hoist a field-read out of the request-validation loop.

## Codegen consumption

Three codegen appliers under `axle_codegen::hir_codegen::optimization::attrs::param_attrs` read each `HirParameter.abi_attrs` and stamp each true field through the shared `axle_codegen_kernel::attributes::declare::apply_param_attr(context, llvm_fn, AttrKind::*, i)` helper (never `Function::add_attribute` directly): `nullness` (`nonnull` / `noundef`), `annotated` (`noalias`), and `ref_attrs` (`readonly` / `writeonly` / `nocapture`, on pointer slots only, `readonly`/`writeonly` mutually exclusive). Each contains **no derivation logic** — a pure projection of sema's decision.

```rust
// nullness.rs — reads the stamp, applies the LLVM enum attr by slot index.
// `nonnull` lands on a pointer slot only; `noundef` applies to any slot.
if is_ptr && p.abi_attrs.nonnull { apply_param_attr(context, llvm_fn, AttrKind::Nonnull, i); }
if p.abi_attrs.noundef           { apply_param_attr(context, llvm_fn, AttrKind::Noundef, i); }
// annotated.rs — pointer slot only:
if p.abi_attrs.noalias           { apply_param_attr(context, llvm_fn, AttrKind::Noalias, i); }
// ref_attrs.rs — pointer slot only:
if p.abi_attrs.readonly          { apply_param_attr(context, llvm_fn, AttrKind::ReadonlyParam, i); }
if p.abi_attrs.writeonly         { apply_param_attr(context, llvm_fn, AttrKind::WriteonlyParam, i); }
if p.abi_attrs.nocapture         { apply_param_attr(context, llvm_fn, AttrKind::CapturesNone, i); }
// AttrKind::CapturesNone is LLVM 21's `captures(none)` — the retired standalone `nocapture`.
```

## Invariant — single source of truth

If you find yourself writing `if param.ty.is_pointer() && …` inside codegen, **stop**. Move the rule to `axle_sema::hir_analyses::param_abi_attrs` and stamp the bool. Otherwise the rule lives in two places and they will drift.

This is the same pattern as `SlotClass` (see [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md)): sema annotates the HIR, codegen reads.

## See also

- [`allocator-routing.md`](allocator-routing.md) — sister pattern for storage class
- [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md) — the slot-class annotate pass
- `axle_hir::program::model::binding::{ParamAbiAttrs, HirParameter}` — the data
