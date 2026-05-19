# Type resolution

How `AxleType` (AST) becomes `HirType`. Lookup table + scope env + caching.

## `IdTable`

`hir_builder/tables.rs` — maps `name → TypeId` (and `name → FunctionId`). Populated during `preregister_ids`, **frozen** after `lower_declarations`.

Every typed setter asserts `assert_unfrozen` to prevent transforms from minting ids unknown to codegen.

## `ScopeEnv`

`hir_builder/scope.rs` — stack of scopes. Each entry maps `local_name → SymbolKind` (Local / Param / Function / Type). Push on block entry, pop on exit.

## `Named { "X" }` resolution path

1. Check local scope env (locals, params, imported fns)
2. Else, check `IdTable` (top-level types / fns)
3. Else, check builtin classes via [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md)
4. Else, emit `E0014` — except in stdlib context, where an unresolved `Named { "X" }` is tolerated and lowered to `Unit` so stdlib template bitcode still emits. Once user-defined generics monomorphise per call site, this fallback collapses into a hard `E0014` and the proper `HirType::TypeParam` carries the binding.

## Caching

`hir_builder/types/` carries a resolved cache to avoid re-walking complex types (e.g. `ArrayList<HashMap<string, MyClass>>`). Invalidated on each scope pop.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — builtin class resolution
- [`../typing/assignability.md`](../typing/assignability.md) — promotion / coercion
- [`lower-ctx.md`](lower-ctx.md) — LowerCtx hosts IdTable + ScopeEnv
