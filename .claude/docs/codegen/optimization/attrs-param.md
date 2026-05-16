# Parameter attributes — `noalias` / `nonnull` / `nocapture` / `dereferenceable`

`hir_codegen/optimization/param_attrs/` — attaches LLVM attributes to pointer parameters.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `noalias` | `own<T>` params (sole caller) | ownership keyword |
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

This "from-the-type" computation is a **slight leak** of responsibility — sema should stamp the `nonnull: bool` bit on the HIR, and codegen would just read it. Tracking: `HirAccess.metadata.nonnull` future field, see [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §6.2.

## Why attach

`noalias` + `nonnull` + `dereferenceable` let LLVM hoist loads from these params out of loops, CSE between loads/stores, and vectorise copies through the param.

Without these attributes, LLVM assumes the worst (possible alias, null pointer, unknown dereferenceable size) and emits much more defensive code.

## See also

- [`overview.md`](overview.md) — full catalog
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — own/shared/mut/borrow
- [`metadata.md`](metadata.md) — `!nonnull` MD on loads (complement to `nonnull` attrs on params)
