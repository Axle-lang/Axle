# Remaining Work

What's left across the whole rearchitecture effort.

**Snapshot**: commit `838a437`. 58 test suites green.
`axle_codegen` is now HIR-only (C.HIR.13b + D-04 done).
The codegen bascule is **closed** — see [`codegen-bascule.md`](codegen-bascule.md).

## Audit V4 progress

| Phase | Items | Status |
|-------|-------|--------|
| **A** Chirurgical | A.1–A.9 | **DONE** — 9 commits |
| **B** TypeId(0) sentinels | 4 sites | **DONE** — already migrated in earlier commits; Phase B added two compile_fail samples for regression coverage (`field_not_found.axle`, `undefined_namespace.axle`) |
| **C** SemaCtx helpers | C.1–C.4 | **DONE** — `lookup_type_or_err` returns `Option<TypeId>`, `walk_args_for_errors`, `lookup_function_or_err` + applied to 5 call sites |
| **D.1** Payload structs | all multi-field variants | **DONE** — 5 commits (alloc / binary / access+control / call+assign / misc); 25+ variants now use dedicated payload structs (HirAllocation, HirArithBinary, HirConditional, HirCallExpr, HirUnaryExpr, HirCastExpr, …) |
| **F** HIR error propagation | F.1 | **BLOCKED** on Phase G — propagating `build_hir` errors surfaces 7 real HIR builder gaps (globals, imports, nested fns). `var_decl` auto-routing landed as prep. |
| **H.2** Stmt no-ops | 6 stmts → Unsupported | **DONE** — TryCatch/Synchronized/Defer/SuperCall/Unset/NestedItem now fail loudly |
| **H.3** range_binary | InternalRole lowering | **DEFERRED** — needs stdlib `Range<T>` struct; current placeholder preserved so `range.axle` keeps compiling |
| **I** Dynamisation finale | I.1–I.3 | **DONE** — `exception_class_name` module, audit of `format!("{}::{}")` / `format!("{}.{}")` clean |
| **D.3** `lower_expr` as method | HirCodegen::lower_expr | **DONE** — `cg.lower_expr(e)` method wraps `expr::lower`; ~40 call sites migrated |
| **D.4** HirStmtKind payloads | VariableDecl, If, While, ForLoop, ForOf, ForIn, Switch, TryCatch, TryResources, Synchronized, SuperCall | **DONE** — all 12 struct-style HirStmtKind variants regrouped (2 commits) |
| **E (prep)** Helpers | `ctx.begin_function()` | **DONE** — 4 convert_* sites use shared prelude |
| **E.1** HirFunctionBuilder | full builder | **TODO** (low ROI vs current direct functions after begin_function) |
| **E.2-E.4** Builders | Call / Alloc / Loop builders | **TODO** |
| **G.1** storage_strategy | delete dead pass | **DONE** — -589 lines, hir_builder::escape already replaced it |
| **G.2** ownership_map | drop dead mirror | **DONE** — Analyzer.ownership_map retired; axle_hir::OwnershipMap kept |
| **G.3** pass5_ownership retirement | move_analysis + borrow_check → HIR | **DONE** — `hir_builder::ownership_check` emits E0280/E0281/E0282; legacy `pass5_ownership/` directory removed (~460 lines) |
| **G.4** pass4_exceptions retirement | E0005 → HIR | **DONE** — `hir_builder::exception_check` emits E0005; legacy `pass4_exceptions.rs` removed (~354 lines) |
| **G.5 (partial)** pass3_typewalk | resolved_type walker | **DONE** — 611 lines removed; pass2 writers now dump into a field nobody reads |
| **G.5 iter_element decoupling** | simple_type_of helper | **DONE** — no longer calls pass3_typeinfer's infer_expr_type; unblocks the rest of pass3 retirement |
| **G.6+** remaining legacy | pass2_typecheck + pass2_resolution (~2450 lines, 30 files) + pass3_typeinfer (the helper kept for pass2) + synthesize_class_members | **TODO** — must retire as a unit: pass2_resolution reads synthetic decls, pass2_typecheck calls infer_expr_type, pass3_typeinfer is the shared helper. Full HIR port would need ~2500 lines of HIR walker work. Dedicated session. |
| **F.1 (partial)** error propagation | E0005/E0280/E0281/E0282 | **DONE** — those 4 codes from hir_builder now surface through `analyze()`'s Err channel. E0002/E0014 remain dropped until remaining legacy passes retire. |
| **H.1** Defer | LIFO defer_stack | **DONE** — real per-function defer_stack, LIFO flush at return + fallback |
| **H.4** Synchronized | mutex_lock/unlock | **DONE** — `axle_runtime::mutex` (advisory counter MVP) + codegen `synchronized_stmt` emits paired `axle_mutex_lock` / `axle_mutex_unlock` |
| **H.5** SuperCall | base ctor lookup | **DONE** — `class_bases` + `current_class` + `class_by_name` caches on HirCodegen; `misc::super_call` emits `Base::__ctor(self, args…)` |
| **H.6** TryCatch | LLVM landing pads | **TODO** (biggest single feature — 1-2 weeks) |
| **R-08** method_tables dup | drop HirCodegen copy | **DONE** — `'hir` lifetime added; method resolution reads `cg.hir.types[class].methods` directly |

Session wrap: 21 commits between `3ee6352` and `2798627`. All green
throughout. See `.claude/plans/groovy-growing-axolotl.md` for the
master plan.

---

## Priority 1 — HIR builder error propagation (blocking everything else)

**File**: `crates/axle_sema/src/analyzer.rs` ~330

```rust
// TODAY — HIR errors silently dropped:
let hir = crate::hir_builder::build_hir_with_stdlib(&program, m).ok();
```

If the HIR builder returns `Err(vec![...])`, those errors are dropped.
`TypedProgram.hir` becomes `None`. Codegen then fails with an opaque
`"TypedProgram without hir"` — the user sees an internal codegen error
instead of the real semantic error (e.g. "undefined variable", "type not
found").

**This is the most urgent fix**: the pipeline is only as reliable as its
weakest link. Until this is fixed, any HIR builder regression is invisible.

**Fix**: propagate builder errors into `analyze()`'s `Err` channel:
```rust
// After all legacy passes succeed:
let hir = match metadata {
    Some(m) => crate::hir_builder::build_hir_with_stdlib(&program, m),
    None    => crate::hir_builder::build_hir(&program),
};
match hir {
    Ok(h)   => Ok(TypedProgram::new(program).with_hir(h)),
    Err(es) => Err(es.into_iter().map(Into::into).collect()),
}
```
Requires mapping `hir_builder::BuildError` → `SemanticError` (or a unified
error enum). One commit.

---

## SUIT audit open red flags

Source of truth: `.claude/audit/AXLE_SUIT_AUDIT_REPORT.md`.

### R-01 — Sentinel fallbacks without diagnostics (D-02) 🔴

`grep 'unwrap_or(TypeId::new(0))'` in `hir_builder/expr/` hits:
`access.rs:70`, `lvalue.rs:55`, `scoped_path.rs:33/39`,
`function.rs:189`, `types.rs:105`, `type_ops.rs:59`.
None emit a `SemanticError`. Failed resolution silently produces
`TypeId(0)`, which codegen may treat as the first declared class.

**Fix (D-02)**: add error codes E0015–E0018 to `axle_sema/src/error.rs`,
then at each site: `ctx.err(SemanticError::field_not_found(...))` +
early `return HirExpr::error(...)`.

### R-03 — `program.clone()` in `analyzer.rs` 🔴

`let mut program = program.clone();` at analyzer.rs ~312.
Clones the entire AST on every `analyze` call. No longer blocked on
C.HIR.13b (done). Now blocked on: `analyze` must stop mutating the AST
(passes 1-6 mutate it for `resolved_type` annotations). Once `analyze`
produces only HIR and drops all AST-mutating passes, the clone disappears.

### R-06 — Dead HIR variants (`ArenaAllocate`, `RefcountInc/Dec`) 🟠

Declared in `axle_hir/src/expr.rs`, never emitted by the builder.
Mislead downstream match exhaustiveness.

**Fix**: remove or document with `// TODO(arena-phase):`.

### R-07 — `axle_stdlib/build.rs` parses `.axle` via regex 🟠

`collect_axle_native_names` uses string matching, not `axle_parser`.
Fragile and breaks SSOT.

**Fix**: add `axle_parser` as a build-dep, parse each `.axle` properly.

### R-08 — `method_tables` duplicated (sema + codegen) 🟠

`SemaCtx.method_tables` and `HirCodegen.method_tables` track the same
concept independently. `HirProgram.types` already has `Class { methods }`.

**Fix**: codegen reads `hir.types` directly; drop `HirCodegen.method_tables`.

### R-09 — 72 `TODO/FIXME/MVP` comments 🟡

15 active `MVP` comments mark known incorrect behaviour
(`storage_strategy` always Heap, `throw_ctx_stack` stub, etc.).

### R-10 — No uniqueness check in `preregister_ids` 🟡

`HashMap::insert` without checking for duplicates. Two functions with
the same name silently overwrite each other.

**Fix**: `if ctx.functions_by_name.insert(name, id).is_some() { ctx.err(...) }`.

---

## HIR-construction deferrals

1. **Forward-reference return types** — `calls::resolve_return_type`
   reads only already-lowered functions. A function defined below its
   call site gets `Unit` as return type. Fix: third pre-pass collecting
   `FunctionId → (param_tys, return_ty)` before body lowering.

2. **Nested declarations** — `fn f() { fn g() {} }` / class-in-fn.
   Low priority (rare pattern). Needs a `NestedItemRef` lowerer in the
   stmt dispatcher.

---

## Memory pass migration 🟠

`axle_memory::SafetyAnalyzer` still calls `typed.program.declarations`
(walks the AST). It should consume `HirProgram` instead.

**Status**: out of scope until HIR builder error propagation lands.
`axle_memory` is structurally independent — its migration is a single
self-contained PR once the HIR is reliable.

---

## Async refactor

**Audit**: `AXLE_ASYNC_AUDIT.md`.

HIR variants `Spawn`/`Await`/`AsyncBlock` lower to null/zero placeholders.
Full support needs:

1. Coroutine representation in HIR (`HirType::Future` partially there).
2. Runtime scheduler in `axle_runtime`.
3. Futures monomorphisation pass.

**Blocked on**: HIR builder error propagation + memory pass migration.

---

## Stdlib refactor — ✅ DONE

S.1–S.14 + S.RE.1–11. See [`stdlib-refonte.md`](stdlib-refonte.md).

---

## Architecture hierarchy — leftover lint

- **A.5** — `wildcard_enum_match_arm = deny`. 107 sites. One afternoon.

---

## LSP prerequisites (in dependency order)

See [`lsp-roadmap.md`](lsp-roadmap.md) for full detail.

1. **L.PRE.1 = Priority 1 above** — HIR error propagation in `analyzer.rs`.
   Blocking: without this, LSP shows `"TypedProgram without hir"` for any
   source with a semantic error.

2. **L.PRE.2** — `SourceMap::span_to_lsp_range` in `axle_common/src/source.rs`.
   Tiny: wraps existing `locate()` to 0-based LSP `Position`. One commit,
   no tests affected.

3. **L.PRE.3** — `SpanIndex` in `axle_sema/src/span_index.rs`.
   `BTreeMap<(SourceId, u32), HirNodeRef>` built after analysis; enables
   hover + go-to-definition. One commit.

4. **L.0** — `axle_lsp` crate scaffold (`tower-lsp`, `tokio`, `ropey`, `dashmap`).
   Depends on L.PRE.1–3. Delivers: `initialize` responds, empty diagnostics pushed.

Stdlib resolution in the LSP **must** use `axle_stdlib::STDLIB_METADATA` +
`bincode::deserialize` + `axle_sema::analyze_with_stdlib`. Never a hardcoded
`Vec<axle_ast::Declaration>`.

---

## Resumption checklist

- [ ] `git log --oneline -5` — last commit is `dcab07e` or later.
- [ ] `cargo test --workspace` → 57 suites green.
- [ ] Next: **HIR builder error propagation** (Priority 1 above, also L.PRE.1).
      Then **D-02** (sentinel diagnostics).
      Then **L.PRE.2 + L.PRE.3** (LSP foundations, each one commit).
      Then **memory pass migration**.
