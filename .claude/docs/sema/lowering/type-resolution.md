# Type resolution

How `AxleType` (AST) becomes `HirType`. Lookup table + scope env + caching.

## `IdTable`

`hir_builder/tables.rs` — maps `name → TypeId` (and `name → FunctionId`). Populated during `preregister_ids`, **frozen** after `lower_declarations`.

Every typed setter asserts `assert_unfrozen` to prevent transforms from minting ids unknown to codegen.

## `ScopeEnv`

`hir_builder/scope.rs` — stack of scope frames. Each entry maps
`name → Symbol`, where `Symbol.kind` is a `SymbolKind` of `Local(LocalId)`
or `Param(ParamId)` (the symbol also carries its `HirType` and
`Mutability`). Functions and types are not held in the scope env — they
resolve through the `IdTable` / naming cache. Push on block entry, pop on
exit.

## `Named { "X" }` resolution path

1. Check local scope env (locals, params)
2. Else, check `IdTable` (top-level types / fns)
3. Else, check builtin classes via [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md)
4. Else, emit `E0014` — except in stdlib context, where an unresolved `Named { "X" }` is tolerated and lowered to `Unit` so stdlib template bitcode still emits. Once user-defined generics monomorphise per call site, this fallback collapses into a hard `E0014` and the proper `HirType::TypeParam` carries the binding.

## Memoization

`hir_builder/types/` is a stateless resolver — `resolve(ctx, ty)` walks
each `AxleType` to its `HirType` with no per-type cache. The one
memoization is `LowerCtx::generic_instances`, a
`HashMap<(template_id, mono_dims), TypeId>` that collapses repeated
generic instantiations (`ArrayList<i32>` referenced twice resolves to a
single instantiated `TypeId`) — see
[`stdlib-class-synthesis.md`](stdlib-class-synthesis.md). It survives the
whole sema run; it is not scope-scoped.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — builtin class resolution
- [`../typing/assignability.md`](../typing/assignability.md) — promotion / coercion
- [`lower-ctx.md`](lower-ctx.md) — LowerCtx hosts IdTable + ScopeEnv
