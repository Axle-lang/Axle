# 04 — Semantic analysis (`axle_sema`)

> **Scope** : AST → HIR construction, name resolution, type
> checking, ownership + exception diagnostics.
>
> **Prereq** : Parser (03) + AST (02) complete.
>
> **Status** : HIR-first pipeline; the original 6-pass AST
> analyser retired in audit v4 / v5. Everything below reflects
> the code as shipped.

---

## 1. Public surface

```rust
// axle_sema/src/lib.rs

pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

// Unified entry — every other analyze* variant is a thin wrapper.
pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts: AnalyzeOptions<'_>,
) -> SemanticResult<axle_hir::HirProgram>;

// Shortcuts:
pub fn analyze(program: &Program)
    -> SemanticResult<HirProgram>;
pub fn analyze_with_stdlib(program: &Program, meta: StdlibMetadata)
    -> SemanticResult<HirProgram>;
pub fn analyze_stdlib_module(program: &Program)
    -> SemanticResult<HirProgram>;

// Options struct (lives in hir_builder, re-exported):
pub struct AnalyzeOptions<'a> {
    pub stdlib_meta: Option<&'a StdlibMetadata>,
    pub is_stdlib_module: bool,
}
```

Three things to note:

- **`analyze*` returns `HirProgram` directly.** The old
  `TypedProgram { program, hir }` wrapper was retired in v5
  Phase M; every downstream consumer (CLI pipeline, stdlib build,
  codegen) takes `&HirProgram`.
- **No `Analyzer` struct, no `SymbolTable`, no `pass1_declare`
  sub-module.** They were deleted in v5 Phase L. `lib.rs` is now
  a thin delegator.
- **Errors accumulate — they don't short-circuit.** Each pass
  pushes into `ctx.errors` and we continue walking (so the user
  sees multiple diagnostics per compile).

---

## 2. Pipeline overview

```
┌──────────────────────────────────────────────────┐
│ analyze_with_opts(ast, opts)                     │
│   → builds SemaCtx (with stdlib_meta if any)     │
│   → calls hir_builder::build_with_ctx            │
└──────────────┬───────────────────────────────────┘
               │
               ▼
┌──────────────────────────────────────────────────┐
│ build_with_ctx                                   │
│                                                  │
│  1. preregister_ids           (RegisterVisitor)  │
│     → mints FunctionId + TypeId, populates       │
│       NamingCache.{types,functions,imports,      │
│       globals}_by_name. Detects E0003/E0004      │
│       duplicates on the way in.                  │
│                                                  │
│  2. preregister_signatures    (SignatureVisitor) │
│     → resolves each function's return type,      │
│       stores NamingCache.fn_return_types.        │
│       Needed for forward-ref: `let x : i32 =     │
│       helper()` when helper is declared later.   │
│                                                  │
│  3. lower_declarations        (LowerVisitor)     │
│     → walks every decl, lowers body, pushes      │
│       HirFunction / HirTypeDef onto program.     │
│                                                  │
│  ── If ctx.errors non-empty at this point: ──    │
│     return Err(errors).                          │
│                                                  │
│  4. escape::promote_stack_allocations            │
│     → HirVisit + HirVisitMut: non-escaped        │
│       HeapAlloc → StackAlloc.                    │
│                                                  │
│  5. ownership::{consume,mutate,flow}::check      │
│     → E0280/E0281 + E0501-E0508 dataflow.        │
│                                                  │
│  6. exception_check::check                (E0005)│
│     → ExceptionVisitor HirVisit with catch-stack.│
│                                                  │
│  7. range_check + return_type + flow checks      │
│     → E0001/E0008/E0009/E0013/E0517.             │
│                                                  │
│  8. (debug) assert_well_formed + validate_refs.  │
│                                                  │
│  → return Ok(HirProgram) or Err(errors).         │
└──────────────────────────────────────────────────┘
```

All three declaration passes (1-3) share the same
`DeclarationVisitor` trait + `walk_declarations` helper (see §3).
All four HIR-level checks (4-7) ride on `axle_hir::HirVisit` (see
§5). Adding a new `DeclarationKind` or `HirExprKind` variant is a
compile error in every pass until it's handled.

---

## 3. Declaration visitors (passes 1–3)

`hir_builder/declaration_visitor.rs` owns:

```rust
pub trait DeclarationVisitor {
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

pub fn walk_declarations<V: DeclarationVisitor>(
    ctx: &mut SemaCtx,
    ast: &Program,
    visitor: &mut V,
);
```

Three concrete visitors:

- **`RegisterVisitor`** (preregister_ids) — stateful counters
  `next_type` / `next_fn`, records each decl's id in the right
  `NamingCache` sub-table.
- **`SignatureVisitor`** (preregister_signatures) — reads
  `NamingCache.functions_by_name` to find the `FunctionId` already
  allocated, resolves the return type via `types::resolve_type`,
  inserts into `NamingCache.fn_return_types`.
- **`LowerVisitor`** (lower_declarations) — calls
  `function::convert` / `type_def::struct_def` / … for each
  variant. Delegates method lowering to
  `function_builder::HirFunctionBuilder`.

Synthetic decls (the legacy `synthesize_class_members` AST
re-injection) are filtered out in `walk_declarations` via
`decl.id.is_synthetic()`.

---

## 4. `SemaCtx` — threaded state

```rust
// crates/axle_sema/src/hir_builder/ctx.rs

pub struct SemaCtx {
    pub program: HirProgram,         // built incrementally
    pub errors: Vec<SemanticError>,
    pub scope: ScopeEnv,             // per-function, reset on begin_function
    pub current_locals: Vec<HirLocal>,
    pub is_stdlib_module: bool,
    pub naming: NamingCache,         // (see below)
    pub stdlib_meta: StdlibMetadata,
    pub current_class: Option<TypeId>,
    pub current_self_param: Option<ParamId>,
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

`NamingCache` (v5 Phase K) regroups the name → id tables so
`SemaCtx` surfaces only per-function state (scope, locals, id
counters). Callers refer to `ctx.naming.types_by_name` etc.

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

## 5. HIR-level checks (passes 4–7)

All four files under `hir_builder/` implement `axle_hir::HirVisit`:

### 5.1 `escape.rs` — allocation escape analysis

Two sub-passes per function body:

- `EscapeCollector` (read-only) — HashSet of `HirNodeId` for every
  `HeapAlloc` found in an escape position (return, throw, call
  arg, struct init field, collection element, spawn arg, resource
  init, If/Ternary branch).
- `StackPromoter` (`HirVisitMut`) — every `HeapAlloc` whose id is
  *not* in the escaped set is rewritten in place to `StackAlloc`.

### 5.2 `ownership/` — E0280 / E0281 / E0501-E0508

- `ownership::consume::check` — counts `HirExprKind::Param(id)` +
  `HirLValue::Param(id)` per `Owned` parameter. `count > 1` →
  E0280.
- `ownership::mutate::check` — records params that are the target
  of an `Assign` / `Compound` / `IncDec`. A `Mutable` param with
  no mutation → E0281.
- `ownership::flow::check_function` — fixpoint dataflow over
  `BindingKey` states (max 8 iters) emitting E0501-E0508 for
  borrow / move / refcount violations.

### 5.3 `exception_check.rs` — E0005

`ExceptionVisitor` carries a `Vec<HashSet<String>>` catch-stack.
At `HirStmtKind::TryCatch`, push the set of caught exception
class names, walk the try / catches, pop. At `HirExprKind::Call`
with `HirCallTarget::Function(fid)`, read the callee's `throws`
list and diagnose anything that's neither in `catch_stack` nor in
the current function's own `throws`.

### 5.4 `flow/` + `return_type.rs` + `range_check.rs` — control-flow

Independent `HirVisit` impls, each a focused diagnostic:

- `return_type::check` — `return expr` whose type doesn't match
  the declared return type → E0001/E0009.
- `flow/bare_return.rs` — `Return(None)` in a non-Unit function
  → E0009.
- `flow/break_continue.rs` — carries `loop_depth`; `Break` /
  `Continue` at depth 0 → E0008 / E0013. Bumps depth inside
  `While` / `DoWhile` / `For*` / `Switch`.
- `flow/bool_condition.rs` — if / while / do-while / for
  condition not of type `Bool` → E0001.
- `flow/reachable_return.rs` — "missing return statement" diag.
- `range_check::check` — for-of iterable not a Range → E0517.

---

## 6. Error codes (`error.rs`)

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
├── lib.rs                    // 3 free fns: analyze*, + AnalyzeOptions re-export
├── error.rs                  // ErrorCode + SemanticError constructors
├── span_index.rs             // LSP helper: byte offset → HirNodeId
├── types.rs                  // AST type checker helper (small)
├── tests/
│   ├── core.rs               // happy / error path samples
│   ├── error_cases.rs        // intentional-failure programs
│   └── invariants.rs         // structural post-conditions
└── hir_builder/
    ├── mod.rs                // build_hir + AnalyzeOptions + SignatureVisitor
    ├── ctx.rs                // SemaCtx + NamingCache
    ├── scope.rs              // ScopeEnv (stack of frames)
    ├── types.rs              // AxleType → HirType
    ├── type_def.rs           // struct / class / interface / enum / alias lowering
    ├── function.rs           // convert / convert_method / convert_constructor / convert_destructor
    ├── function_builder.rs   // HirFunctionBuilder (shared body-lowering pipeline)
    ├── declaration_visitor.rs// DeclarationVisitor trait + walk_declarations
    ├── escape.rs             // EscapeCollector + StackPromoter
    ├── ownership/            // consume + mutate + flow/ (dataflow)
    ├── exception_check.rs    // ExceptionVisitor (E0005)
    ├── return_type.rs        // E0009
    ├── range_check.rs        // E0517 (for-of non-Range)
    ├── flow/                 // break_continue, bool_condition,
    │                         // bare_return, reachable_return
    ├── expr/                 // one file per theme: arith/cmp/logic/bit/range,
    │                         // allocation, calls, access, identifier, lvalue,
    │                         // scoped_path, type_ops, match_expr, lambda,
    │                         // pointer_ops, string_concat, literals, this_expr, …
    └── stmt/                 // block, var_decl, if_stmt, loops, switch,
                              // return_stmt, exceptions, misc
```

The `expr/` and `stmt/` sub-modules each hold one narrow
responsibility; the dispatcher in `expr/mod.rs` /
`stmt/mod.rs` is exhaustive over `ExpressionKind` /
`StatementKind`.

---

## 8. Invariants to preserve

1. **Every HIR walker rides `HirVisit`.** Adding a new
   `HirExprKind` / `HirStmtKind` variant must trigger compile
   errors in `walk_hir_*` + each consumer. No hand-rolled match
   cascades.
2. **`SemaCtx::NamingCache` is the single source of truth** for
   `types_by_name` / `functions_by_name` / `fn_return_types` /
   etc. Don't add parallel maps on `SemaCtx` directly.
3. **`ctx.make_expr` / `ctx.make_error`** are the only way to
   emit `HirExpr`. They allocate the `HirNodeId`; direct
   construction leaks ids.
4. **No `TypeId::new(0)` sentinels in production paths.** v5
   Phase P purged them; the grep invariant is that the only
   matches under `crates/axle_sema/src/hir_builder/` are inside
   `#[cfg(test)]` blocks.
5. **Errors accumulate, they don't abort.** A diagnostic must be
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

The `ownership/consume.rs` + `ownership/mutate.rs` files (~110 L
combined) are good minimal models for a new walker.
