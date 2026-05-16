# Dispatch — expr / stmt families + exhaustiveness

Expr and stmt dispatchers are codegen's lowering backbone. Each is **exhaustive** by construction.

## `stmt::dispatcher`

`hir_codegen/stmt/dispatcher.rs` — matches on `HirStmtKind`. Sub-modules:
- `stmt/if_stmt.rs`
- `stmt/loops.rs`
- `stmt/block.rs`
- `stmt/var_decl.rs`
- `stmt/return_stmt.rs`
- `stmt/exceptions.rs` (throw, try-catch)
- `stmt/switch.rs`
- `stmt/misc.rs` (break, continue, etc.)

## `expr::dispatcher`

`hir_codegen/expr/dispatcher.rs` — matches on `HirExprKind`. Sub-modules organised by "family":
- `expr/leaves/` — literals, idents
- `expr/binary/` — arithmetic, comparison, logical
- `expr/access_grp/` — `.field`, `[]`, `?.`
- `expr/coerce/` — implicit + explicit conversions
- `expr/ctrl/` — ternary, `??`, match-as-expr
- `expr/mem/` — `new`, `malloc`, `free`
- `expr/dispatch/` — call resolution + method dispatch
- `expr/assignment.rs` — `=` / `+=` / …
- `expr/calls.rs` — call lowering
- `expr/casts.rs` — `as T`

## Exhaustiveness invariant

No wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR variant breaks compilation of **every** consumer until handled.

Variants that parse + sema-check but aren't lowered yet (e.g. `range_binary`, `async_block`, `lambda`, `try_resources`) return `CodegenError::Unsupported { feature }` from `expr/stubs.rs` — not `_ => panic!()`.

## Add pattern

When adding a new `HirExprKind::Foo`:

1. The `match` in `expr/dispatcher.rs` breaks compilation.
2. Add an arm `HirExprKind::Foo(...) => emit_foo(cg, ...)`.
3. Create `emit_foo` in the right sub-module (`expr/<family>/foo.rs`).
4. Tests: add fixture in `tests/samples/compile_pass/` or compile_fail.

## See also

- [`overview.md`](overview.md) — the 3 passes
- [`state-carriers.md`](state-carriers.md) — EmitState the dispatchers mutate
- [`../types/labels.md`](../types/labels.md) — LLVM labels used
