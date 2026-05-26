# AST → HIR contract

What sema guarantees when it hands a `HirProgram` to codegen.

## Guarantees

1. **Every `HirNodeId` has a valid source span.** No `Span::dummy()` in production.
2. **All id references are resolved.** Every `TypeId` or `FunctionId` in the HIR points to a populated slot. `assert_well_formed` validates in debug.
3. **`IdTable` is frozen.** No mutation possible after pre-passes.
4. **All types are resolved.** No ambiguous `HirType` (`AxleType::Named { "T" }` that resolves to nothing becomes `HirType::Error`, never silently `Unit` — except in specific stdlib context for non-instantiated generics).
5. **"Stub" codegen variants are marked.** `HirExprKind::Lambda`, `AsyncBlock`, standalone `RangeBinary`, etc., are emitted as-is but codegen will raise `Unsupported` rather than crash silently.
6. **Ownership is annotated.** Every parameter carries its `OwnershipKind`. Every `HirLocal` carries its `SlotClass` (stack/arena/shared/heap) after the `slot_class` pass.
7. **Allocation tier is decided.** Every `new T(...)` is `HirExprKind::{Stack|Arena|Heap|Shared}Alloc`, not an ambiguous placeholder.
8. **Call targets are typed.** `HirCallTarget::{Function|Method|Builtin|Constructor|VectorBuiltin|Lambda|Import}` exhaustively covers call sites (`VectorBuiltin` carries the `{ shape, op }` payload sema's `vector_builtins` dispatch builds — see [`../../simd/builtins.md`](../../simd/builtins.md)).
9. **`may_throw` is precomputed.** After `hir_analyses::may_throw`, every `HirFunction.may_throw` is settled.
10. **Errors sorted deterministically.** When `analyze_with_opts` returns `Err(vec)`, the vec is sorted by `(span.start, code)`.

## What codegen can take for granted

- No need to re-typecheck. All types are correct.
- No need to re-resolve ids. All `TypeId`/`FunctionId` are valid.
- Expr/stmt dispatchers have **no** wildcard — adding a HIR variant breaks compilation until handled.
- Variants codegen can't yet lower emit `CodegenError::Unsupported { feature }` (explicit loud-fail, never silent).

## What can still reach codegen malformed

- Bugs in a new sema pass. That's why `assert_well_formed` exists: in debug, panic if an id reference is broken. In release, sema ships a typed error and codegen raises `Internal`.

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — pass ordering
- [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md) — exhaustiveness invariant codegen side
- [`../../hir/`](../../hir/) — HIR variants (step 2, HIR README in `crates/axle_hir/README.md`)
