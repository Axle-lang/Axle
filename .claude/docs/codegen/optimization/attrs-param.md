# Parameter attributes — `noalias` / `nonnull` / `nocapture` / `dereferenceable`

`hir_codegen/optimization/attrs/param_attrs/` — attaches LLVM attributes to pointer parameters. Split into sub-modules by concern: `nullness.rs` (the `pointer_is_nonnull(ty)` predicate), `annotated.rs` (reads the sema-stamped `ParamAbiAttrs` and lowers them to LLVM `nonnull` / `noundef` / `noalias`), and `mod.rs` (the param-attr application entry point, which also stamps `nocapture` on non-escaping pointer params).

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `noalias` | `@noalias`-annotated params, and the lone `own<T>` pointer param of a function | sema `param_abi_attrs` (via `ParamAbiAttrs.noalias`) |
| `nonnull` | params whose non-`Nullable` type is pointer-like | type inference |
| `nocapture` | params escape analysis proves don't escape past call | escape analysis (future) |
| `dereferenceable(N)` | pointer params with known layout | type size lookup |
| `dereferenceable_or_null(N)` | nullable pointer params with known layout | type size + nullable check |
| `readonly` | borrowed params (read-only) | ownership keyword |
| `writeonly` | output params (out-param) | (future, gated on param_mutation analysis) |
| `align N` | pointer params with known alignment | datalayout lookup |

## `nullness.rs` module

Computes `nonnull` from the type. `pointer_is_nonnull(ty)` returns `true` for:
- `HeapOwned<T>` (always non-null)
- `HeapShared<T>` (always non-null)
- `Borrow<T>` (always non-null — an empty borrow is a typing error)
- `ArenaRef<T>` (always non-null)
- **Not** `Nullable<T>` (can be null)

The sema-stamped path is `annotated.rs`: it reads
`HirParameter.abi_attrs: ParamAbiAttrs` (populated by
`axle_sema::hir_analyses::param_abi_attrs::run`) and lowers each
boolean — `nonnull`, `noundef`, `noalias` — to the matching LLVM
attribute. `ParamAbiAttrs` is the single ABI-attribute surface a
parameter carries: `nonnull` / `noundef` are type-derived, and
`noalias` is fully decided in `param_abi_attrs::run` — the OR of the
source `@noalias` annotation and the structural lone-`own<T>`-pointer
rule (a function with one pointer parameter has nothing for it to alias;
two-or-more-pointer functions get no structural `noalias`, since Axle
does not reject mutable aliasing). Codegen does not re-derive the rule
from `HirType` — "sema decides, codegen transcribes". See
[`../../memory/runtime/abi-attributes.md`](../../memory/runtime/abi-attributes.md).

## Why attach

`noalias` + `nonnull` + `dereferenceable` let LLVM hoist loads from these params out of loops, CSE between loads/stores, and vectorise copies through the param.

Without these attributes, LLVM assumes the worst (possible alias, null pointer, unknown dereferenceable size) and emits much more defensive code.

## See also

- [`overview.md`](overview.md) — full catalog
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — own/shared/mut/borrow
- [`metadata.md`](metadata.md) — `!nonnull` MD on loads (complement to `nonnull` attrs on params)
