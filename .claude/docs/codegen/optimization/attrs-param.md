# Parameter attributes — `noalias` / `nonnull` / `nocapture` / `dereferenceable`

`hir_codegen/optimization/attrs/param_attrs/` — attaches LLVM attributes to pointer parameters. Split into sub-modules by concern: `nullness.rs::apply` (lowers the sema-stamped `abi_attrs.nonnull` / `abi_attrs.noundef`), `annotated.rs::apply` (lowers the sema-stamped `abi_attrs.noalias`), and `mod.rs` (the param-attr application entry point). Both `apply` functions read `HirParameter.abi_attrs` and never inspect `HirType` — the classification is decided in sema.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `noalias` | `@noalias`-annotated params, and the lone `own<T>` pointer param of a function | sema `param_abi_attrs` (via `ParamAbiAttrs.noalias`) |
| `nonnull` | params whose non-`Nullable` type is pointer-like | sema `param_abi_attrs` (via `ParamAbiAttrs.nonnull`) |
| `noundef` | params sema proves are always initialised | sema `param_abi_attrs` (via `ParamAbiAttrs.noundef`) |
| `nocapture` | params escape analysis proves don't escape past call | escape analysis (future) |
| `dereferenceable(N)` | pointer params with known layout | type size lookup |
| `dereferenceable_or_null(N)` | nullable pointer params with known layout | type size + nullable check |
| `readonly` | borrowed params (read-only) | ownership keyword |
| `writeonly` | output params (out-param) | (future, gated on param_mutation analysis) |
| `align N` | pointer params with known alignment | datalayout lookup |

## The `nonnull` classification (sema-owned)

The non-null predicate is `HirType::is_nonnull_pointer()` in
`axle_hir` — the single source of truth that sema's
`hir_analyses::param_abi_attrs` reads to stamp `abi_attrs.nonnull`. It
returns `true` for the five owning / borrowing pointer wrappers:

- `HeapOwned<T>` (always non-null)
- `HeapShared<T>` (always non-null)
- `HeapWeak<T>` (always non-null — the weak handle itself, not its
  upgrade result)
- `Borrow<T>` (always non-null — an empty borrow is a typing error)
- `ArenaRef<T>` (always non-null)
- **Not** `Nullable<T>` (can be null), and not a non-pointer primitive

Codegen never calls this predicate: `nullness.rs::apply` reads the
already-stamped `HirParameter.abi_attrs` (`ParamAbiAttrs`, populated by
`axle_sema::hir_analyses::param_abi_attrs::run`) and lowers each boolean
— `nonnull`, `noundef` — to the matching LLVM attribute on every
pointer-shaped slot. `annotated.rs::apply` does the same for `noalias`,
which `param_abi_attrs::run` decides as the OR of the source `@noalias`
annotation and the structural lone-`own<T>`-pointer rule (a function
with one pointer parameter has nothing for it to alias; two-or-more-
pointer functions get no structural `noalias`, since Axle does not
reject mutable aliasing). `ParamAbiAttrs` is the single ABI-attribute
surface a parameter carries — "sema decides, codegen transcribes". See
[`../../memory/runtime/abi-attributes.md`](../../memory/runtime/abi-attributes.md).

## Return-position attributes (`nonnull` / `noundef` / `noalias`)

`hir_codegen/optimization/attrs/return_attrs.rs::apply` stamps the result
slot, the mirror of the parameter attributes above. It reads two sema
facts and never inspects HIR shape:

| Attribute | When | Source |
|---|---|---|
| `nonnull` | `is_nonnull_pointer(effective_return_type)` — the return is one of the five non-null pointer wrappers | `HirType::is_nonnull_pointer` (same SSOT as the param `nonnull`) |
| `noundef` | same predicate — Axle returns no `undef` / `poison` value | as above |
| `noalias` | `HirFunction.returns_fresh_alloc` — every return path (and the body tail) provably yields a freshly-minted `new T()` owned object | sema `hir_passes::drop_insertion` (from the `returns_fresh` proof) |

`noalias` on the return is the malloc-style contract: the returned
pointer is based on no pre-existing pointer and is not otherwise reachable
to the caller. It is stamped **only** on a proven-fresh allocation. A
move-through return (`return p;`), an interior projection
(`return self.f;`), or any non-allocating path classifies
`returns_fresh_alloc = false`, so a pointer that may alias the caller's
own storage never earns `noalias` — a wrong stamp there would let LLVM
assume no aliasing and reorder illegally (a miscompile). The stamp rides
the same freshness proof `drop_insertion` uses to decide `Call`-init
ownership teardown: one proof, two readers.

Native (`@link_name`) declarations are excluded by the call site
(`functions/declare.rs`, gated `!is_native`): a foreign body's
return-nullness / freshness is the FFI author's contract, and `returns_fresh`
leaves a bodyless native decl `false` regardless.

## Why attach

`noalias` + `nonnull` + `dereferenceable` let LLVM hoist loads from these params out of loops, CSE between loads/stores, and vectorise copies through the param.

Without these attributes, LLVM assumes the worst (possible alias, null pointer, unknown dereferenceable size) and emits much more defensive code.

## See also

- [`overview.md`](overview.md) — full catalog
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — own/shared/mut/borrow
- [`metadata.md`](metadata.md) — `!nonnull` MD on loads (complement to `nonnull` attrs on params)
