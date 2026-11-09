# Parameter ABI attributes — `ParamAbiAttrs`

**What.** Every function parameter carries six LLVM-level flags:
`nonnull`, `noundef`, `noalias`, `readonly`, `writeonly` and `nocapture`. They
tell LLVM what it may assume about a pointer or a value at the call boundary.

**Why.** Each flag removes a class of assumption LLVM would otherwise have to
keep. Two rules follow from the design:

- **Sema decides, codegen reads.** Sema computes the flags and stores them on
  the HIR. Codegen only stamps them. It never re-derives one from `HirType`, so
  the rule lives in one place.
- **A flag is claimed only when it is sound.** Axle does not reject mutable
  aliasing, so a flag that assumes no aliasing must be granted with care.

**How.** Two sema passes fill the flags on each parameter. Codegen then applies
each true flag to the matching LLVM parameter slot.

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
    // ...
    pub abi_attrs: ParamAbiAttrs,
}
```

Source: `axle_hir::program::model::binding::{ParamAbiAttrs, HirParameter}`, the
field being `HirParameter.abi_attrs`.

## What gets stamped

| Pass | Flags it fills |
|---|---|
| `hir_analyses::abi::param_abi_attrs` | `nonnull`, `noundef`, `noalias` (per-type and structural) |
| `hir_analyses::abi::param_ref_attrs` | `readonly`, `writeonly`, `nocapture` (body walk) |

## Derivation rules (sema)

The `param_abi_attrs` pass walks every `HirFunction` and fills the first three
flags.

| Attribute | True when |
|---|---|
| `nonnull` | `PointerNullability::admits_nonnull_attr` holds. That is the case for a `HeapOwned`, `HeapWeak`, `Borrow` or `ArenaRef` type, which excludes `Nullable<...>`, because Axle's type system rules out null for them. It is also the case for a `HeapShared` parameter whose `nullability` is proven `NonNull`, since a zeroed `new Shared<T>[n]` slot can hand one out as null. |
| `noundef` | Always. Axle parameters are fully initialised at every call site. |

`bool`, `i32` and similar scalars get `noundef` but not `nonnull`, since they
are not pointers.

The `param_ref_attrs` pass is a read-only walk of each function body. It is not
derived from the ownership keyword: `OwnershipKind::Borrowed` is the default and
is not enforced read-only.

- `readonly`: no write lvalue roots at the parameter, and the parameter never
  escapes.
- `writeonly`: the mirror. It writes through the parameter, never reads its
  pointee, and never escapes. A dynamic `T[]` is excluded, because its bounds
  guard loads the length through the pointer.
- `nocapture`: the escapable-reference pointer never escapes the call.

See [`../../codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md).

### `noalias` is decided in one place

`noalias` is the only flag that is not purely per-type. `param_abi_attrs::run`
is the one place that decides it. The flag is the OR of two sound sources:

- **The source `@noalias` annotation.** It is carried into `abi_attrs.noalias`
  at parameter lowering, with default `false`. The author takes responsibility.
- **The structural lone-pointer rule.** An `own<T>` (`OwnershipKind::Owned`)
  pointer parameter that is the **only** pointer parameter of its function has
  no sibling pointer to alias, so `noalias` is sound there.

Stamping every `own<T>` pointer would be unsound. Axle does not reject mutable
aliasing, so a caller can pass the same buffer twice (`let b = a; f(a, b)`). A
false `noalias` would then let LLVM miscompile. A function with two or more
pointer parameters therefore gets no structural `noalias`.

**Which parameters count as pointers.** The predicate mirrors codegen's
`param_abi_type` lowering. A pointer-like type, `String`, an `Array`, a raw
`Ptr`, a function pointer or a non-handle `User(id)` counts. A `User(id)` is
decided by `HirTypeDef::param_abi_is_pointer`, so a class, an exception and a
trait all count. Stdlib handle classes lower to `i64` and do not. A parameter
stamped `ByAddress` (a `mut` struct) is a pointer whatever its type says, and
counts as a pointer sibling: it forfeits the structural `noalias` of an `own`
pointer beside it, and earns no `readonly` or `writeonly`.

## Why it matters

- `nonnull`: LLVM drops a null check on the parameter that it would otherwise
  keep.
- `noundef`: LLVM may treat the value as initialised, so a branch on an
  undefined value can be proven one-sided.
- `noalias`: LLVM may reorder loads and stores across two pointer parameters,
  since they cannot refer to the same memory.

## Codegen consumption

Three appliers under `axle_codegen::hir_codegen::optimization::attrs::param_attrs`
read each `HirParameter.abi_attrs`. Each applies its flags through
`axle_codegen_kernel::attributes::declare::apply_param_attr(types, function, AttrKind::*, index)`,
never through `Function::add_attribute` directly.

| Applier | Flags | Slot |
|---|---|---|
| `nullness` | `nonnull`, `noundef` | `nonnull` on pointer slots only; `noundef` on any slot |
| `annotated` | `noalias` | pointer slot only |
| `ref_attrs` | `readonly`, `writeonly`, `nocapture` | pointer slot only; `readonly` and `writeonly` are mutually exclusive |

Each applier holds no derivation logic. It is a projection of sema's decision:

```rust
// nullness.rs: reads the stamp, applies the LLVM enum attr by slot index.
if is_ptr && p.abi_attrs.nonnull { apply_param_attr(types, llvm_fn, AttrKind::Nonnull, i); }
if p.abi_attrs.noundef           { apply_param_attr(types, llvm_fn, AttrKind::Noundef, i); }
// annotated.rs: pointer slot only
if p.abi_attrs.noalias           { apply_param_attr(types, llvm_fn, AttrKind::Noalias, i); }
// ref_attrs.rs: pointer slot only
if p.abi_attrs.readonly          { apply_param_attr(types, llvm_fn, AttrKind::ReadonlyParam, i); }
if p.abi_attrs.writeonly         { apply_param_attr(types, llvm_fn, AttrKind::WriteonlyParam, i); }
if p.abi_attrs.nocapture         { apply_param_attr(types, llvm_fn, AttrKind::CapturesNone, i); }
// AttrKind::CapturesNone is LLVM 21's `captures(none)`, the retired standalone `nocapture`.
```

## Invariant — single source of truth

If you write `if param.ty.is_pointer() && ...` inside codegen, stop. Move the
rule to `axle_sema::hir_analyses::abi::param_abi_attrs` and stamp the boolean.
Otherwise the rule lives in two places and the two drift apart.

The same pattern governs `SlotClass`. See
[`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md):
sema annotates the HIR, codegen reads.

## See also

- [`allocator-routing.md`](allocator-routing.md): the sister pattern for storage class.
- [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md): the slot-class annotate pass.
- `axle_hir::program::model::binding::{ParamAbiAttrs, HirParameter}`: the data.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Structural `noalias` for functions with two or more pointer parameters | Not granted. A per-call-site aliasing analysis could recover it for the non-aliased majority. This is recorded as an optimisation that was left out for soundness. | An aliasing analysis in `hir_analyses::abi::param_abi_attrs`. |
