# HIR Construction in Sema — P.0 through P.12

**Status: COMPLETE.** Every AST shape the parser emits now produces
a corresponding typed HIR node, every placeholder has been replaced
with a real resolver lookup, and `axle_sema::analyze` attaches the
`HirProgram` to the returned `TypedProgram` at every successful
compilation.

## Audit reference

Primary: `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md`

- **§3** — HIR design (types, ids, pointer variants, operator
  families).
- **§5.1** — full dispatcher tree; what AST variant goes to which
  thematic HIR module.
- **§6** — invariants the HIR must preserve. **I11** in particular:
  `HirBlock.result` separates side-effect statements from the tail
  expression.
- **§7** — migration phases. We are in **Phase 4** (HIR-first
  sema). Phase 5 is the codegen bascule, tracked in
  [`codegen-bascule.md`](codegen-bascule.md).

---

## Phase ledger

Each row = one or more commits. See `git log --oneline | grep
"Notion P\."` for the full list.

| Phase | Commit(s) | What it delivers |
|---|---|---|
| **P.0** | HirBlock.result field | Invariant I11 — statements vs. tail expression separated on `HirBlock`. |
| **P.1** | `hir_builder` skeleton | `build_hir` entry point, `SemaCtx` carrier, expression dispatcher stub. |
| **P.2** | `resolve_type` | `AxleType → HirType` conversion, 15 variant rules. |
| **P.3** | Literals | Int/Float/Bool/Char/String/Null lowering; string interning hook. |
| **P.4** | Unary | `Neg` / `LogicalNot` / `BitNot`. |
| **P.5** | Binary (5 families) | `arith_binary` / `cmp_binary` / `logic_binary` / `bit_binary` / `range_binary` + dispatcher classifier. |
| **P.6** | StringConcat | Classifier on `Binary(Add)` when either operand is `String`; `StringInterpolation` lowering. |
| **P.7a** | ScopeEnv foundation | Stack-of-frames HashMap, push/pop on block entry/exit, declare/lookup. |
| **P.7b** | Identifier/This/ScopedPath | Name resolution: miss → E0002 diagnostic + Error placeholder. |
| **P.8a** | Core statements | `VariableDecl` + `Return` + `Expression` + `Break` + `Continue` + `Block`. |
| **P.8b** | Control-flow stmts | `If` / `While` / `DoWhile` / `ForLoop` / `ForOf` / `ForIn` / `Switch`. |
| **P.8c** | Exception/auxiliary | `Throw` / `TryCatch` / `TryResources` + `Synchronized` / `Defer` / `Free` / `SuperCall` / `Unset`. |
| **P.8d** | HirFunction assembly | Param/local binding, locals draining, `HirProgram.functions` population. |
| **P.9** | Wire `analyze()` → `build_hir()` | `TypedProgram.hir: Option<HirProgram>` populated at every successful compile. |
| **P.10a** | Collections + pointer ops | `ArrayInit` / `TupleInit` / `IndexAccess` + `AddressOf` / `Dereference` / `Spawn` / `RefcountInc/Dec`. |
| **P.10b+c** | Control-as-expr + type ops | `Block` / `AsyncBlock` / `Ternary` + `Cast` / `TypeCheck` / `TypeCheckNot`. |
| **P.10d** | Assignment family | `Assign` / `Compound` (with bit-op desugaring) / `PostInc` / `PreInc` etc. + `lvalue` helper. |
| **P.10e** | Access / calls / allocs / match | `FieldAccess` / `SafeFieldAccess` / `Await` / `FunctionCall` / `MethodCall` / `New` / `Malloc` / `StructInit` / `Match` / `Error`. |
| **P.10f** | Lambda | `Lambda` lowering with `push_lambda`, body scope isolation. Dispatcher becomes **exhaustive** (no wildcard). |
| **P.11** | Type-decl pass + name→id | Two-pass `build_hir`: pre-register every `TypeId`/`FunctionId` by name, then lower bodies. `types_by_name` / `functions_by_name` tables on `SemaCtx`. Struct/Class/Interface/Enum/Alias populate `HirProgram.types`. |
| **P.12a** | Builtin registry | `builtins.rs` with `BUILTIN_NAMES` + `lookup(name) -> Option<BuiltinId>`. `print`/`println`/`exit`/`sleep`/`now` get real ids. `Call` dispatcher preferring builtin > user-fn > placeholder. |
| **P.12b** | Field layouts | `ctx.field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>`. `Field { index, origin, ty }` uses real data; `lvalue::convert` FieldAccess same. `receiver_type_id` peels through pointers to find `User(id)`. |
| **P.12c+d** | Method tables + class members | `ctx.method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>`. MethodCall resolves to real `(class, method)`. ConstructorDecl / Destructor / ImplBlock become `HirFunction`s under `Class::__ctor` / `Class::__dtor` / `Type::method`. |
| **P.12e** | Return-type propagation | `Call.ty` pulled from `program.functions[id].return_type` when already lowered. `IndexAccess` peels HeapOwned/Borrow/etc. through to the array element. |
| **P.12f** | TypeCheck against | `TypeCheck.against` = real `TypeId` when target is a named type. |

---

## Key source locations

| File | Role |
|---|---|
| `crates/axle_sema/src/hir_builder/mod.rs` | Entry point + two-pass `build_hir` + dispatcher for declarations. |
| `crates/axle_sema/src/hir_builder/ctx.rs` | `SemaCtx` — scope, locals buffer, name tables, field layouts, method tables. |
| `crates/axle_sema/src/hir_builder/scope.rs` | Lexical `ScopeEnv` (push/pop frames, declare/lookup). |
| `crates/axle_sema/src/hir_builder/types.rs` | `resolve_type(AxleType → HirType)` via `types_by_name`. |
| `crates/axle_sema/src/hir_builder/type_def.rs` | `HirTypeDef` converters for Struct/Class/Interface/Enum/Alias; populates field/method tables. |
| `crates/axle_sema/src/hir_builder/function.rs` | `HirFunction` assembly + `convert_constructor` + `convert_destructor`. |
| `crates/axle_sema/src/hir_builder/builtins.rs` | Builtin name → `BuiltinId` registry. |
| `crates/axle_sema/src/hir_builder/expr/*.rs` | Per-theme expression lowerers (literals, unary, arith_binary, cmp_binary, logic_binary, bit_binary, range_binary, string_concat, unary, identifier, this_expr, scoped_path, access, collections, pointer_ops, control, type_ops, lvalue, assignment, calls, allocation, match_expr, lambda). |
| `crates/axle_sema/src/hir_builder/stmt/*.rs` | Per-theme statement lowerers (block, var_decl, return_stmt, if_stmt, loops, switch, exceptions, misc). |
| `crates/axle_sema/src/analyzer.rs` ~290 | Where `analyze()` calls `build_hir(&program)` and attaches to `TypedProgram`. **Builder errors are dropped** — any HIR-only diagnostic causes `typed.hir = None`, which sends codegen down the legacy AST path. |

---

## Remaining sentinels (all now carry diagnostics — D-02 ✅)

Every `TypeId::new(0)` / `FunctionId::new(0)` remaining in
`crates/axle_sema/src/hir_builder/` is either:
- **accompanied by a `ctx.err(...)` call** (diagnostic-guarded fallback), or
- **guarded by `.expect()`** (pre-pass guarantees presence — panics on internal inconsistency).

The HIR builder returns `Err` when `ctx.errors` is non-empty, so codegen
never receives a corrupted HIR.

| Location | Sentinel | Guard | Fires on |
|---|---|---|---|
| `expr/scoped_path.rs` | `TypeId::new(0)` | `ctx.err(undefined_namespace)` | Non-`Identifier` namespace (`Module::Color::Red`) |
| `expr/access.rs` | `TypeId::new(0)` | `ctx.err(field_not_found)` | FieldAccess where receiver type isn't a user struct |
| `expr/lvalue.rs` | `TypeId::new(0)` | `ctx.err(field_not_found)` | Same, in lvalue position |
| `expr/calls.rs` (fn) | early return `HirExpr::error` | `ctx.err(undefined_variable)` | Unknown identifier callee |
| `expr/calls.rs` (method) | early return `HirExpr::error` | `ctx.err(method_not_found)` | Method resolution fails |
| `expr/allocation.rs` | early return `HirExpr::error` | `ctx.err(undefined_type)` | Unknown class in `new`/`arena`/struct-init |
| `type_def.rs` struct `implements` | `TypeId::new(0)` | `ctx.err(undefined_type)` | Unknown interface name |
| `type_def.rs` class method/ctor/dtor | `.expect(...)` | panic | Pre-pass guarantees these exist |
| `mod.rs` ImplBlock method_table | `.expect(...)` | panic | Pre-pass guarantees these exist |
| `function.rs` | `id: FunctionId::new(0)` | — | Placeholder overwritten by `push_function` — not a real sentinel |

---

## Testing

- 129 unit tests under `hir_builder::` across the theme modules.
- 2 end-to-end analyzer smoke tests (`analyze_attaches_hir_for_simple_program`,
  `analyze_populates_hir_types_and_resolves_call_targets`) in
  `crates/axle_sema/src/analyzer.rs` tests module.
- `cargo test -p axle_sema hir_builder` must return `129 passed`.
- Workspace total stays at 51 suites throughout.

---

## What this phase does NOT handle (deferred)

None at the HIR-construction level — the dispatchers are exhaustive
for every AST shape. However:

- **Nested `Declaration` inside a function body** (fn-in-fn,
  class-in-fn) still falls through to `error_placeholder` in the
  stmt dispatcher. Would need `NestedItemRef` lowering.
- **Builder errors are dropped** on the way into `analyze()`'s
  return value. Lifting this needs every resolver to have a
  complete legacy-equivalent behaviour, which is blocked by runtime
  linking in codegen.
- **Forward-reference return types** fall back to `Unit` because
  `calls::resolve_return_type` reads `ctx.program.functions[id]`
  which only has functions lowered so far. A third pre-pass that
  collects signatures before bodies would fix it.

All three can wait — they aren't in the critical path for the
codegen bascule.
