# 04 — Semantic analysis (`axle_sema`)

> **Scope** : AST → HIR construction, name resolution, type
> checking, ownership + exception diagnostics.
>
> **Prereq** : Parser (03) + AST (02) complete.
>
> **Status** : HIR-first pipeline. Everything below reflects
> the code as shipped.

---

## 1. Public surface

```rust
// axle_sema/src/lib.rs

pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

// The single entry point. Callers build an `AnalyzeOptions` via
// the constructors below and pass it through.
pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts: AnalyzeOptions<'_>,
) -> SemanticResult<axle_hir::HirProgram>;

// Options struct (lives in hir_builder, re-exported):
pub struct AnalyzeOptions<'a> {
    pub stdlib_meta: Option<&'a StdlibMetadata>,
    pub is_stdlib_module: bool,
    pub check_flow_ownership: bool,
    pub inline_trivial: bool,
    pub simd_capabilities: Option<SimdCapabilities>,
}

impl<'a> AnalyzeOptions<'a> {
    pub fn for_user() -> Self;                                // user crate
    pub fn for_stdlib() -> Self;                              // building stdlib
    pub fn with_stdlib(meta: &'a StdlibMetadata) -> Self;     // user + stdlib loaded
    pub fn with_flow_ownership(self, enabled: bool) -> Self;  // builder
    pub fn with_inline_trivial(self, enabled: bool) -> Self;  // builder (LSP off)
}
```

Three things to note:

- **`analyze_with_opts` returns `HirProgram` directly.** The old
  `TypedProgram { program, hir }` wrapper has been retired; every
  downstream consumer (CLI pipeline, stdlib build, codegen) takes
  `&HirProgram`. The CLI uses the `analyze_capturing` /
  `analyze_capturing_with_opts` wrappers from
  `axle_cli::pipeline` to keep diagnostics out of the typed
  return value.
- **No `Analyzer` struct, no `SymbolTable`, no `pass1_declare`
  sub-module.** `lib.rs` is a thin delegator that builds a
  `LowerCtx` from `AnalyzeOptions` and calls
  `hir_builder::build_hir_with_opts`.
- **Errors accumulate — they don't short-circuit.** Each pass
  pushes into `ctx.errors` and we continue walking (so the user
  sees multiple diagnostics per compile).

---

## 2. Pipeline overview

```
┌──────────────────────────────────────────────────┐
│ analyze_with_opts(ast, opts)                     │
│   → builds LowerCtx (with stdlib_meta if any)    │
│   → calls hir_builder::build_hir_with_opts       │
└──────────────┬───────────────────────────────────┘
               │
               ▼
┌──────────────────────────────────────────────────┐
│ build_with_ctx (hir_builder/mod.rs)              │
│                                                  │
│  0. synthesize_prelude / synthesize_imports      │
│     → register stdlib + `use` names first so     │
│       slots 0..N are reserved before user decls. │
│                                                  │
│  1. passes::preregister_ids   (RegisterVisitor)  │
│     → mints FunctionId + TypeId, populates       │
│       NamingCache.{types,functions,imports,      │
│       globals}_by_name. Detects E0003/E0004      │
│       duplicates on the way in.                  │
│                                                  │
│  2. passes::preregister_signatures               │
│                                  (SignatureVisitor)│
│     → resolves each function's return type,      │
│       stores NamingCache.fn_return_types.        │
│                                                  │
│  3. passes::lower_declarations                   │
│     → walks every decl, lowers body, pushes      │
│       HirFunction / HirTypeDef onto program.     │
│                                                  │
│  ── ctx.naming.ids.freeze() — no more name       │
│     registrations after this point. ──           │
│                                                  │
│  4. transforms::const_fold::fold_program         │
│     → literal arithmetic (`2 + 3` → `5`).        │
│                                                  │
│  5. transforms::escape::promote_stack_allocations│
│     → HirVisit + HirVisitMut: non-escaped        │
│       HeapAlloc → StackAlloc.                    │
│                                                  │
│  6. checks::ownership::check  (E0280 / E0281     │
│                                + E0501-E0508)    │
│  7. checks::exception_check::check       (E0005) │
│  8. checks::flow::check                          │
│       → E0008 / E0013 / E0001 / E0009 (missing). │
│  9. checks::return_type::check           (E0001) │
│ 10. checks::range_check::check           (E0517) │
│                                                  │
│ 11. transforms::inline_trivial::run              │
│     (opt-in; LSP keeps it off for hover queries) │
│ 12. transforms::slot_class::run                  │
│     → storage-class annotation (final HIR shape).│
│ 13. analysis::may_throw::compute                 │
│     → fixpoint over user fns; drives codegen's   │
│       polling-skip optimisation.                 │
│                                                  │
│ 14. bounds::infer + bounds::propagate            │
│     → array-index bounds inference.              │
│                                                  │
│  → return Ok(HirProgram) or Err(errors).         │
└──────────────────────────────────────────────────┘
```

All three declaration passes (1-3) share the same
`DeclarationVisitor` trait + `walk_declarations` helper (see §3).
The HIR-level checks (5-10) ride on `axle_hir::HirVisit` (see §5).
Adding a new `DeclarationKind` or `HirExprKind` variant is a
compile error in every pass until it's handled.

---

## 3. Declaration visitors (passes 1–3)

`hir_builder/declaration_visitor.rs` owns (visibility is
`pub(super)` — the trait is internal to `hir_builder`):

```rust
pub(super) trait DeclarationVisitor {
    fn on_function(&mut self, ctx: &mut SemaCtx, decl: &Declaration,
                   f: &FunctionDecl, span: Span) {}
    fn on_struct(&mut self, ctx: &mut SemaCtx, decl: &Declaration,
                 s: &StructDecl, span: Span) {}
    fn on_class(&mut self, ctx: &mut SemaCtx, decl: &Declaration,
                c: &ClassDecl, span: Span) {}
    fn on_interface(&mut self, ctx: &mut SemaCtx, decl, i, span) {}
    fn on_enum(&mut self, ctx, decl, e, span) {}
    fn on_type_alias(&mut self, ctx, decl, a, span) {}
    fn on_impl_block(&mut self, ctx, decl, b, span) {}
    fn on_import(&mut self, ctx, decl, i, span) {}
    fn on_variable(&mut self, ctx, decl, v, span) {}
}

pub(super) fn walk_declarations<V: DeclarationVisitor>(
    ctx: &mut LowerCtx,
    ast: &Program,
    visitor: &mut V,
);
```

Two concrete `DeclarationVisitor` implementors live under
`passes/`:

- **`passes::preregister_ids::RegisterVisitor`** — stateful
  counters `next_type` / `next_fn`, records each decl's id in the
  right `NamingCache` sub-table.
- **`passes::preregister_signatures::SignatureVisitor`** — reads
  `NamingCache.functions_by_name` to find the `FunctionId` already
  allocated, resolves the return type via the `types/` helpers,
  inserts into `NamingCache.fn_return_types`.

Pass 3 (`passes::lower_declarations`) is a free function — not a
`DeclarationVisitor` impl — that walks the AST, dispatches per
variant to `function::convert` / `type_def::struct_def` / etc.,
and pushes the lowered HIR nodes onto the program.

Synthetic decls (the legacy `synthesize_class_members` AST
re-injection) are filtered out in `walk_declarations` via
`decl.id.is_synthetic()`.

---

## 4. `LowerCtx` — threaded state

```rust
// crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs

pub struct LowerCtx {
    pub program: HirProgram,         // built incrementally
    pub errors: Vec<SemanticError>,
    pub scope: ScopeEnv,             // per-function, reset on begin_function
    pub current_locals: Vec<HirLocal>,
    pub is_stdlib_module: bool,
    pub naming: NamingCache,         // (see below)
    pub stdlib_meta: StdlibMetadata,
    pub current_class: Option<TypeId>,
    pub current_self_param: Option<ParamId>,
    pub check_flow_ownership: bool,  // wired from AnalyzeOptions
    pub inline_trivial: bool,
    pub simd_capabilities: Option<SimdCapabilities>,
    // private: next_hir_node_id, next_local_id, next_param_id
}

#[derive(Default)]
pub struct NamingCache {
    pub types_by_name: HashMap<String, TypeId>,
    pub functions_by_name: HashMap<String, FunctionId>,
    pub imports_by_name: HashMap<String, String>,
    pub globals_by_name: HashMap<String, HirType>,
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    pub method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>,
    pub class_type_ids: HashSet<TypeId>,
    pub fn_return_types: HashMap<FunctionId, HirType>,
}
```

`NamingCache` (defined in `hir_builder/tables.rs`) regroups the
name → id tables so `LowerCtx` surfaces only per-function state
(scope, locals, id counters). Callers refer to
`ctx.naming.types_by_name` etc.

### Context helpers

- `ctx.make_expr(span, ty, kind)` / `make_error(span, ty)` —
  allocates a fresh `HirNodeId` and wraps into `HirExpr`.
- `ctx.make_stmt(span, kind)` — same for statements.
- `ctx.lookup_type_or_err(name, span)` — returns `Option<TypeId>`,
  emits E0014 on miss.
- `ctx.lookup_type(name)` — non-erroring best-effort.
- `ctx.lookup_function_or_err(name, span)` — same pattern for E0002.
- `ctx.begin_function()` — resets scope, locals, per-function id
  counters. Called at the top of every function / method / ctor /
  dtor lowering.
- `ctx.take_current_locals()` — drains the buffer onto the
  resulting `HirFunction`.

---

## 5. HIR-level checks (passes 5–10)

All implement `axle_hir::HirVisit` and live under either
`hir_builder/transforms/` (rewrites) or `hir_builder/checks/`
(diagnostics):

### 5.1 `transforms/escape/` — allocation escape analysis

Two sub-passes per function body:

- `EscapeCollector` (read-only) — HashSet of `HirNodeId` for every
  `HeapAlloc` found in an escape position (return, throw, call
  arg, struct init field, collection element, spawn arg, resource
  init, If/Ternary branch).
- `StackPromoter` (`HirVisitMut`) — every `HeapAlloc` whose id is
  *not* in the escaped set is rewritten in place to `StackAlloc`.

### 5.2 `checks::ownership/` — E0280 / E0281 / E0501-E0508

`checks::ownership::check(program, errors, check_flow)` is the
single entry; it composes:

- `consume::check` — counts `HirExprKind::Param(id)` +
  `HirLValue::Param(id)` per `Owned` parameter. `count > 1` →
  E0280.
- `mutate::check` — records params that are the target of an
  `Assign` / `Compound` / `IncDec`. A `Mutable` param with no
  mutation → E0281.
- `flow::check_function` (gated on `check_flow`) — fixpoint
  dataflow over `BindingKey` states (max 8 iters) emitting
  E0501-E0508 for borrow / move / refcount violations.

### 5.3 `checks::exception_check` — E0005

`ExceptionVisitor` carries a `Vec<HashSet<String>>` catch-stack.
At `HirStmtKind::TryCatch`, push the set of caught exception
class names, walk the try / catches, pop. At `HirExprKind::Call`
with `HirCallTarget::Function(fid)`, read the callee's `throws`
list and diagnose anything that's neither in `catch_stack` nor in
the current function's own `throws`.

### 5.4 `checks::flow/` + `checks::return_type` + `checks::range_check` — control-flow

Independent `HirVisit` impls, each a focused diagnostic:

- `checks::return_type::check` — `return expr` whose type doesn't
  match the declared return type → E0001.
- `checks::flow::bare_return` — `Return(None)` in a non-Unit
  function → E0009.
- `checks::flow::break_continue` — carries `loop_depth`; `Break`
  / `Continue` at depth 0 → E0008 / E0013. Bumps depth inside
  `While` / `DoWhile` / `For*` / `Switch`.
- `checks::flow::bool_condition` — if / while / do-while / for
  condition not of type `Bool` → E0001.
- `checks::flow::reachable_return` — "missing return statement" diag.
- `checks::range_check::check` — for-of iterable not a Range → E0517.

---

## 6. Error codes (`error/code.rs`)

```rust
pub enum ErrorCode {
    E0001, // Type mismatch
    E0002, // Undefined variable
    E0003, // Duplicate declaration (functions, types, params, imports)
    E0004, // Cannot assign to immutable / access violation
    E0005, // Unhandled exception
    E0006, // Wrong number of arguments
    E0008, // Break outside loop
    E0009, // Return type mismatch
    E0013, // Continue outside loop
    E0014, // Undefined type
    E0015, // Method not found on type
    E0016, // Field not found on type
    E0017, // Undefined namespace
    E0018, // Callee expression is not callable
    E0280, // own<T> parameter used more than once
    E0281, // mut<T> parameter declared but never mutated
    E0282, // Refcount operation on non-refcounted type
    E0517, // For-of iterable not a Range
    E0501, // borrow / move / refcount flow violations …
    // …  E0501-E0508 ownership::flow dataflow diags
}
```

Helpers on `SemanticError`:
`type_mismatch` / `undefined_variable` / `duplicate_declaration` /
`wrong_argument_count` / `break_outside_loop` /
`continue_outside_loop` / `return_type_mismatch` /
`undefined_type` / `method_not_found` / `field_not_found` /
`undefined_namespace` / `callee_not_callable`.

Retired codes (E0007, E0010, E0011, E0012) were produced only by
unused helpers that carried `TODO(04-SEMA): Not yet integrated`
comments; they were purged in the cleanup pass. Codes remain
reserved in the numbering for reuse.

---

## 7. Module layout

```
crates/axle_sema/src/
├── lib.rs                    // analyze_with_opts + AnalyzeOptions re-export
├── assignability.rs          // type-compat helper used by sema + LSP
├── pretty.rs                 // HIR pretty-printer (`--emit=hir`)
├── span_index.rs             // LSP helper: byte offset → HirNodeId
├── error/                    // ErrorCode + SemanticError + msg/ catalogue
│   ├── code.rs               //   ErrorCode enum
│   ├── diag.rs               //   SemanticError + factories
│   ├── mod.rs
│   └── msg/                  //   one file per theme (arith / access /
│                             //   bounds / flow / internal / name /
│                             //   ownership / pattern / types)
├── tests/                    // integration tests (incl. invariants.rs)
└── hir_builder/
    ├── mod.rs                // build_hir_with_opts + AnalyzeOptions
    ├── ctx/                  // LowerCtx, helpers, name resolution
    ├── declaration_visitor.rs// DeclarationVisitor trait + walk_declarations
    ├── tables.rs             // NamingCache + IdTable (frozen post-lower)
    ├── scope.rs              // ScopeEnv (stack of frames)
    ├── int_eval.rs           // const-folding helper for sema
    ├── null_propagate.rs     // null-flow propagation
    ├── null_scope.rs         // null-scope tracking
    ├── type_def.rs           // struct / class / interface / enum / alias
    ├── stdlib_class/         // stdlib-metadata class synthesis
    ├── types/                // AxleType → HirType helpers
    ├── util/                 // misc helpers
    ├── function/             // convert / convert_method /
    │                         // convert_constructor / convert_destructor
    │                         // + HirFunctionBuilder
    ├── passes/               // pre-Phase 2 passes
    │   ├── preregister_ids.rs       // RegisterVisitor
    │   ├── preregister_signatures.rs// SignatureVisitor
    │   └── lower_decls.rs           // walks decls, calls function/type_def
    ├── transforms/           // HirVisitMut rewriters
    │   ├── const_fold.rs
    │   ├── escape/                  // promote_stack_allocations
    │   ├── inline_trivial.rs
    │   └── slot_class.rs
    ├── analysis/             // read-only HIR analyses
    │   └── may_throw.rs             // fixpoint over user fns
    ├── bounds/               // array-index bounds inference
    │   ├── infer.rs
    │   └── propagate.rs
    ├── checks/               // diagnostics-emitting walkers
    │   ├── exception_check.rs       // E0005
    │   ├── flow/                    // break_continue, bool_condition,
    │   │                            // bare_return, reachable_return
    │   ├── ownership/               // consume, mutate, flow/ dataflow
    │   ├── range_check.rs           // E0517
    │   └── return_type.rs           // E0001
    ├── expr/                 // one sub-tree per theme:
    │   ├── access_grp/              // member / index / scoped path
    │   ├── assignment.rs
    │   ├── binary/                  // arith / cmp / logic / bit / range
    │   ├── coerce/                  // implicit conversions
    │   ├── ctrl/                    // control-expression lowering
    │   ├── dispatch/                // call / method dispatch
    │   ├── leaves/                  // literals / identifier / this / lambda
    │   └── mem/                     // allocation / new / sizeof
    └── stmt/                 // block, var_decl, if_stmt, loops, switch,
                              // return_stmt, exceptions, misc
```

The `expr/` and `stmt/` sub-trees each hold one narrow
responsibility; the dispatcher in `expr/mod.rs` /
`stmt/mod.rs` is exhaustive over `ExpressionKind` /
`StatementKind`.

---

## 8. Invariants to preserve

1. **Every HIR walker rides `HirVisit`.** Adding a new
   `HirExprKind` / `HirStmtKind` variant must trigger compile
   errors in `walk_hir_*` + each consumer. No hand-rolled match
   cascades.
2. **`LowerCtx::NamingCache` is the single source of truth** for
   `types_by_name` / `functions_by_name` / `fn_return_types` /
   etc. Don't add parallel maps on `LowerCtx` directly.
3. **`ctx.make_expr` / `ctx.make_error`** are the only way to
   emit `HirExpr`. They allocate the `HirNodeId`; direct
   construction leaks ids.
4. **No `TypeId::new(0)` sentinels in production paths.** The
   grep invariant is that the only matches under
   `crates/axle_sema/src/hir_builder/` are inside `#[cfg(test)]`
   blocks.
5. **`naming.ids.freeze()` is irrevocable.** After
   `lower_declarations`, no pass may mint new function / type
   ids; `IdTable::assert_unfrozen` panics on attempts.
6. **Errors accumulate, they don't abort.** A diagnostic must be
   pushed via `ctx.err(…)` (or `ctx.err_at(span, |s| …)`); the
   lowerer still returns a best-effort HIR node so downstream
   checks can fire too.

---

## 9. How to add a new check

1. Create `hir_builder/my_check.rs` with a struct holding the
   state you need + a `&mut Vec<SemanticError>`:
   ```rust
   struct MyVisitor<'a> {
       errors: &'a mut Vec<SemanticError>,
       // …
   }
   ```
2. Implement `HirVisit`. Override only the arms that matter;
   delegate recursion to `walk_hir_expr` / `walk_hir_stmt` /
   `walk_hir_lvalue`.
3. Add a `pub fn check(program: &HirProgram, errors: &mut
   Vec<SemanticError>)` entry point that constructs your visitor
   and walks each function body.
4. Wire it into `build_with_ctx` after the existing checks, in
   the order that makes sense (diagnostics from earlier passes
   may make later checks spurious — abort if `errors` already
   non-empty if that's the case).
5. Add a regression test under `tests/error_cases.rs` (negative
   path) and `tests/core.rs` (positive path).

The `checks/ownership/consume.rs` + `checks/ownership/mutate.rs`
files (~110 L combined) are good minimal models for a new walker.
