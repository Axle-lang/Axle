# Dispatch — expr / stmt families + exhaustiveness

Expr and stmt dispatchers are codegen's lowering backbone. Each is **exhaustive** by construction.

## `stmt::dispatcher`

`hir_codegen/stmt/dispatcher.rs` — matches on `HirStmtKind`. Sibling
files in `stmt/`:

- `stmt/if_stmt.rs`
- `stmt/var_decl.rs`
- `stmt/return_stmt.rs`
- `stmt/break_continue.rs`
- `stmt/cleanup.rs` — the cleanup statement kinds (`StringFree`,
  `MutexDestroy`, `StackDtor`, …) sema's `drop_insertion` emits, kept out
  of the dispatcher so it stays a pure router
- `stmt/mod.rs` (re-exports)
- `stmt/tests.rs`

The public `lower_block` entry point lives in `stmt/dispatcher.rs`
(re-exported as `dispatch_stmt`). Loops and throw / try-catch lowering
live in dedicated top-level dirs (`loops/`, `exceptions/`) rather than
under `stmt/`.

## `expr::dispatcher`

`hir_codegen/expr/dispatcher.rs` — matches on `HirExprKind`. Sibling
files under `expr/`:

- `expr/leaves/` — `literals.rs` (bool / char / int / float / null
  routed through `lower_*`), `locals.rs`, `globals.rs`, `string_literal.rs`
- `expr/control.rs` — ternary, `if` as expression, `??` (null coalesce)
- `expr/diamond.rs` — reusable phi-merge helpers shared by `control.rs`
  and any other 2-way diamond site
- `expr/match_expr.rs` — match expressions
- `expr/calls.rs` — call lowering (free fn / method / builtin)
- `expr/casts.rs` — `as T`
- `expr/logic.rs` — short-circuit `&&` / `||`
- `expr/numeric.rs` — numeric coercion + promote-pair helpers
- `expr/range_value.rs` — `Range<T>` as a value
- `expr/rtti.rs` — `is` / `!is` type checks (downcasts are not lowered here; `CastKind::Downcast` is rejected as `Unsupported` in `expr/casts.rs`)
- `expr/strings.rs` — concat + interpolation lowering
- `expr/super_call.rs`
- `expr/args.rs` — argument lowering helpers (used by `calls.rs` /
  allocators)
- `expr/stubs.rs` — `internal_err` stubs for `AsyncBlock` / `Lambda`,
  which sema rejects (E0701 / E0700) before codegen; the stubs fire
  only on a bypassed check (direct-HIR fixture or sema regression)

Arithmetic / bitwise / comparison / unary ops live one level up under
`hir_codegen/ops/{arith, cmp, mod}.rs` because they're called from
multiple expr families.

## Exhaustiveness invariant

No wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR variant breaks compilation of **every** consumer until handled.

Variants reaching codegen without a lowering path are handled as data, never `_ => panic!()`. Two routes:

- Variants sema rejects upstream (`AsyncBlock` → E0701, `Lambda` → E0700) get an `internal_err` stub in `expr/stubs.rs` — unreachable in a sema-clean compile.
- Genuinely-unsupported shapes that slip through return `CodegenError::Unsupported { feature }` at their site (e.g. `CastKind::Downcast` without RTTI, `HirCallTarget::Import`, unsupported match patterns). The `check_unsupported_in_codegen.sh` watchdog caps these sites.

## Facts the lowerers read off the HIR (CONV-001)

The dispatchers and their lowerers never re-derive a fact from HIR shape;
sema stamps it and codegen reads the field:

- **Tail position** — `expr/calls.rs` reads the call node's
  `HirCallExpr.effect.tail_position` (stamped by `hir_analyses::call_effects`)
  and applies the LLVM `tail` qualifier; it does **not** consult the
  program-level `tail_call_sites` set per call.
- **Catch closure** — exception dispatch (`exceptions/`) reads
  `HirProgram::catch_closure(expected) -> Vec<TypeId>` (backed by sema's
  `subclass_closure` stamp) for the catch-arm id set, instead of holding a
  `catch_id_set` in codegen state or recomputing the `extends` closure.
- **Non-null loads** — `expr/leaves/locals.rs` reads
  `HirLocal::load_nonnull` (and field loads read `HirFieldExpr.load_attrs`)
  to attach `!nonnull` to the load, never testing the HIR type itself.
- **Unwind cleanups** — the four alloc dispatcher arms thread `expr.id`
  into `heap_alloc` / `stack_alloc` / `arena_alloc` / `shared_alloc`;
  `exceptions::emit_post_call_unwind_check` reads
  `HirProgram::call_site_unwind_cleanups` (stamped by sema's
  drop-insertion for throwing calls **and** ctor-invoking allocs) and
  re-lowers the stamped statements on the no-enclosing-try unwind edge.

See [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md).

## Add pattern

When adding a new `HirExprKind::Foo`:

1. The `match` in `expr/dispatcher.rs` breaks compilation.
2. Add an arm `HirExprKind::Foo(...) => emit_foo(cg, ...)`.
3. Create `emit_foo` in the right sibling module (`expr/<area>.rs`).
4. Tests: add fixture in `tests/samples/compile_pass/` or compile_fail.

## See also

- [`overview.md`](overview.md) — the 3 passes
- [`state-carriers.md`](state-carriers.md) — EmitState the dispatchers mutate
- [`../types/labels.md`](../types/labels.md) — LLVM labels used
