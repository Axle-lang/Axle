# Codegen pipeline — 3 passes

`ProgramCodegen::compile(hir)` runs three passes on the immutable HIR.

It is driven from `Compiler::compile_module` (`compiler/pipeline.rs`).
After lowering, `prepare_user_module` pins the target triple + data
layout, links in the extra bitcode blobs (`with_extra_bitcode` — the
CLI passes stdlib + runtime), prunes dead externals, and — when stdlib
bitcode was merged at `-O0` — runs a standalone `globaldce` so dead
stdlib bodies aren't codegen'd per compile (at `-O ≥ 1` the default
pass pipeline's own globaldce covers it). See
[`../optimization/overview.md`](../optimization/overview.md) for the
per-level pass pipeline.

The bitcode-producing path (`compile_hir_to_bitcode`, used by the stdlib
build) runs `module.verify()` on each module before publishing its blob,
so a malformed function — a return type disagreeing with its `ret`
operand, say — fails at its source module instead of as a downstream
`merge_bitcodes` `Invalid record`.

## Pass 0 — declare types

`decl_types::declare_all` registers every user struct/class in the LLVM context in **topological order**, so field references resolve when bodies emit.

```
struct A { b: B }    // A depends on B
struct B { x: i32 }  // B must be declared before A
```

Topo order is computed via DFS on the struct → struct dependency graph.

## Pass 1 — declare functions

Each `HirFunction` becomes an LLVM `FunctionValue` with:
- The right signature (params + return)
- The right linkage (`internal` for user fns, `external` for exports)
- LLVM attributes derived from sema analyses (purity, may_throw, termination → `memory()`, `nounwind`, `willreturn`, …)

Class tables (`constructors`, `class_bases`, `class_by_name`) are populated here for `new`, `super(...)`, and `this` lowering.

After this pass, `mcg.functions` is **frozen**: no new fn can be declared. `assert!(!self.frozen)` guards every subsequent `declare_function` call.

## Pass 2 — emit bodies

`functions::emit_body` for each fn:
1. Allocates a fresh `EmitState`
2. Creates the entry block
3. Binds parameters via `alloca` + `store`
4. Dispatches the body through the exhaustive `stmt::dispatcher` / `expr::dispatcher`
5. Flushes pending `defer`s (LIFO)
6. Emits `axle_arena_reset()` if the fn touches an ArenaAlloc
7. Emits the default terminator (`ret void` / `ret value` / `unreachable`)

## Exhaustiveness — invariant

Expr/stmt dispatchers have **no** wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR variant breaks codegen compilation until handled.

Variants that parse + sema-check but lack lowering (e.g. `range_binary`, `async_block`, `lambda`, plus a few stmts like `TryResources` / `Unset` / `NestedItem`) return `CodegenError::Unsupported { feature }` from `expr/stubs.rs` — explicit, never silent.

## See also

- [`state-carriers.md`](state-carriers.md) — `ProgramCodegen` / `ModuleCg` / `EmitState`
- [`dispatch.md`](dispatch.md) — how dispatchers are organised
- [`../types/type-mapping.md`](../types/type-mapping.md) — Pass 0 detail
