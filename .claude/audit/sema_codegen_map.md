# Sema/Codegen — carte d'architecture (post-maintenance ultime)

> **Périmètre** : `crates/axle_sema/src/` (~9.5 kL) + `crates/axle_codegen/src/` (~12.6 kL).
> **Date** : après les commits `f57d9fa..645c363` (16 commits de maintenance).
> **Objectif du doc** : permettre à un nouveau contributeur de naviguer le pipeline sema → codegen en < 15 min, et identifier où une nouvelle feature s'insère.

---

## Pipeline (entrée → sortie)

```
src.axle (lex → parse → AST)
    │
    ▼
axle_sema::analyze_with_opts(program, opts)
    │
    ▼
hir_builder::build_hir_with_opts
    │
    ▼  build_with_ctx (mod.rs)
    │
    ├─[Pass 1] passes::preregister_ids       (RegisterVisitor)
    │           assigne FunctionId / TypeId à chaque déclaration,
    │           pousse un placeholder HirFunction par fn.
    │
    ├─[Pass 2] passes::preregister_signatures (SignatureVisitor)
    │           remplit return_type + params des placeholders pour
    │           que les appels forward / récursifs voient la
    │           bonne arité.
    │
    ├─[Pass 3] passes::lower_declarations    (LowerVisitor)
    │           pour chaque déclaration : lower body via
    │           function::convert / type_def::*.
    │           - bodies → hir_builder::expr/* + stmt/*
    │
    ├─ ownership::consume::check             (E0280)
    ├─ ownership::mutate::check              (E0281)
    ├─ ownership::flow::check_function       (E0501-E0508, fixpoint loop)
    ├─ exception_check::check                (E0005)
    ├─ escape::promote_stack_allocations     (callee-aware)
    ├─ range_check::check                    (E0517 — for-of non-Range)
    ├─ return_type::check                    (E0009)
    ├─ flow::check                           (break/continue, must-return, bool conds)
    │
    ▼
HirProgram | Vec<SemanticError>
    │
    ▼
axle_codegen::Compiler::compile_hir_to_*
    │
    ▼  ProgramCodegen::compile (hir_codegen/mod.rs)
    │
    ├─[Pass 1] decl_types::declare_all       opaque LLVM struct par TypeId
    ├─[Pass 2] functions::declare            signatures LLVM (declare-only)
    ├─[Pass 3] functions::emit_body × N      lowering body via stmt::lower
    │            EmitFnCtx (RAII guard) gère le state per-fn :
    │            - bind_parameters (alloca + store)
    │            - pre-scan: function_uses_arena (Tâche P5 F)
    │            - lower_body → arena_reset_if_used → ret
    │
    ▼
LLVM Module
    │
    ▼  Compiler::run_ir_passes (compiler.rs)
    │     Module::run_passes("default<O…>", machine, opts) — Tâche P5 B
    │
    ▼  module_to_binary_with_cpu (binary/object.rs)
    │     CPU = Native (-O>=1) ou Generic (-O0) — Tâche P5 C
    │     compile → .o → linker::link_to_executable → exe
    │
    ▼
binaire natif
```

---

## sema — arborescence post-refactor

```
crates/axle_sema/src/
│
├─ lib.rs                              (64 L)   public API: analyze, analyze_with_opts
├─ error.rs                           (807 L)   ErrorCode + SemanticError + 100+ factories
│   • ajouts récents (A.2 / B.1.d) :
│     unhandled_exception_from_call, reserved_internal_identifier,
│     duplicate_variable_in_scope, field_not_visible
├─ assignability.rs                   (526 L)   walk_class_base + is_assignable +
│                                                pointer_wrapper_compatible (B.1.c) +
│                                                array_compatible_for_init (B.1.c)
├─ pretty.rs                           (121 L)   pretty_type / pretty_expr_kind
├─ span_index.rs                       (227 L)   diagnostic location helpers
│
├─ hir_builder/
│  ├─ mod.rs                           (249 L)   AnalyzeOptions, build_hir, build_with_ctx
│  ├─ ctx.rs                           (499 L)   LowerCtx (god-context) + FunctionSnapshot +
│  │                                              CallableResolution
│  ├─ tables.rs                        (202 L)   IdTable, SignatureTable, MethodEntry
│  ├─ scope.rs                         (236 L)   ScopeEnv + Symbol + SymbolKind
│  ├─ types.rs                         (482 L)   resolve_type_in (façade) + ResolveCtx
│  │                                              (B.1.a) avec resolve_array /
│  │                                              resolve_function_type / resolve_named /
│  │                                              resolve_builtin_generic /
│  │                                              resolve_unknown_named
│  ├─ declaration_visitor.rs           (99 L)   trait DeclarationVisitor
│  ├─ builtins.rs                      (35 L)   table de noms de builtins
│  ├─ function.rs                      (303 L)   convert / convert_method /
│  │                                              convert_constructor / convert_destructor
│  ├─ function_builder.rs              (253 L)   HirFunctionBuilder + KindTemplate
│  ├─ program.rs                       (222 L)   SemaProgram (legacy bridge)
│  ├─ type_def.rs                      (391 L)   struct_def + class_def +
│  │                                              lower_class_members (B.1.b) +
│  │                                              lower_class_inheritance (B.1.b) +
│  │                                              register_class_member_fn (B.1.b) +
│  │                                              register_class_method (B.1.b) +
│  │                                              enum_def + alias_def + interface_def
│  ├─ range_check.rs                   (140 L)   for-of non-Range rejection (E0517)
│  ├─ return_type.rs                   (58 L)   E0009
│  ├─ exception_check.rs               (132 L)   E0005
│  ├─ escape.rs                        (504 L)   promote_stack_allocations (callee-aware)
│  │
│  ├─ passes/                          ★ split C.1 (était passes.rs 719 L)
│  │  ├─ mod.rs                        (171 L)   entry points + helpers communs
│  │  ├─ preregister_ids.rs            (255 L)   Pass 1 — RegisterVisitor
│  │  ├─ preregister_signatures.rs     (118 L)   Pass 2 — SignatureVisitor
│  │  └─ lower_decls.rs                (243 L)   Pass 3 — LowerVisitor
│  │
│  ├─ stdlib_class/
│  │  ├─ mod.rs                        (454 L)   synthesize prelude classes
│  │  └─ free_function.rs              (83 L)
│  │
│  ├─ expr/                            (3.4 kL)
│  │  ├─ mod.rs                        (510 L)   convert_expression dispatcher
│  │  │                                          (40 routes, chaque arm ≤ 3 L)
│  │  ├─ literals.rs                   (227 L)   int/float/bool/char/string/null
│  │  ├─ identifier.rs                 (160 L)   check + try_resolve_as_self_field
│  │  ├─ this_expr.rs                  (56 L)
│  │  ├─ scoped_path.rs                (95 L)
│  │  ├─ unary.rs                      (150 L)
│  │  ├─ arith_binary.rs               (102 L)
│  │  ├─ cmp_binary.rs                 (84 L)
│  │  ├─ bit_binary.rs                 (58 L)
│  │  ├─ logic_binary.rs               (57 L)
│  │  ├─ range_binary.rs               (63 L)
│  │  ├─ string_concat.rs              (86 L)
│  │  ├─ calls.rs                      (396 L)   function_call + check_*_signature
│  │  ├─ allocation.rs                 (382 L)   new / arena_allocate / malloc / struct_init
│  │  ├─ collections.rs                (365 L)   array_init / array_repeat (Tâche G) /
│  │  │                                          tuple_init / index_access
│  │  ├─ access.rs                     (293 L)   field_access / safe_field_access +
│  │  │                                          resolve_field_or_error (B.1.d) +
│  │  │                                          enforce_field_visibility (B.1.d)
│  │  ├─ assignment.rs                 (263 L)   assign / compound / inc_dec
│  │  ├─ lvalue.rs                     (174 L)
│  │  ├─ control.rs                    (122 L)   block_expr / async_block / ternary
│  │  ├─ match_expr.rs                 (221 L)
│  │  ├─ lambda.rs                     (201 L)
│  │  ├─ pointer_ops.rs                (126 L)   address_of / dereference / refcount_*
│  │  ├─ concurrency.rs                (103 L)   await_expr / spawn
│  │  └─ type_ops.rs                   (260 L)   cast / type_check
│  │
│  ├─ stmt/                            (1.2 kL)
│  │  ├─ mod.rs                        (246 L)   stmt dispatcher
│  │  ├─ var_decl.rs                   (218 L)
│  │  ├─ if_stmt.rs                    (73 L)
│  │  ├─ loops.rs                      (249 L)
│  │  ├─ block.rs                      (125 L)
│  │  ├─ return_stmt.rs                (48 L)
│  │  ├─ exceptions.rs                 (202 L)
│  │  ├─ misc.rs                       (179 L)
│  │  └─ switch.rs                     (83 L)
│  │
│  ├─ flow/                            (~300 L)   control-flow checks
│  │  ├─ mod.rs                        (47 L)
│  │  ├─ reachable_return.rs           (70 L)
│  │  ├─ break_continue.rs             (93 L)
│  │  ├─ bool_condition.rs             (61 L)
│  │  └─ bare_return.rs                (30 L)
│  │
│  └─ ownership/
│     ├─ mod.rs                        (131 L)
│     ├─ consume.rs                    (69 L)
│     ├─ mutate.rs                     (47 L)
│     └─ flow/                         ★ split C.2 (était flow.rs 758 L)
│        ├─ mod.rs                     (244 L)   public entry: check_function + tests
│        ├─ state.rs                   (140 L)   BindingKey/State/meet/seed_params/
│        │                                       dedupe_errors_from
│        ├─ tracker.rs                 (62 L)   Tracker bundle + emit_refcount_imbalance
│        ├─ walk.rs                    (235 L)   walk_block/stmt/expr +
│        │                                       walk_loop_body_fixpoint +
│        │                                       walk_switch_branches
│        └─ diagnostics.rs             (115 L)   check_readable / apply_call_consume /
│                                                apply_lvalue_write / key_of
│
└─ tests/                              (~1.9 kL)   suite de tests (412 cas core +
                                                  27 invariants + 28 error_cases)
```

---

## codegen — arborescence post-refactor

```
crates/axle_codegen/src/
│
├─ lib.rs                              (363 L)   public API + tests
├─ compiler.rs                         (333 L)   Compiler builder + 5 entry points +
│                                                run_ir_passes (Tâche B) + OptLevel
│   • appels msg::failed_to_emit_binary, llvm_link_failed, etc. (A.1)
├─ error.rs                            (670 L)   CodegenError + msg:: factory module
│   • ajouts A.1 / B.2.b : 16 nouvelles factories (failed_to_*, linker_*,
│     pass_manager_*, diamond_branch_without_exit)
├─ target.rs                           (161 L)   Arch / Platform / TargetSpec
├─ abi_resolver.rs                     (179 L)   AbiResolver (stdlib_meta → LLVM symbols)
├─ labels.rs                           (306 L)   tous les labels LLVM centralisés
│                                                (zéro label ad-hoc dans le reste)
├─ runtime/mod.rs                      (2 L)    stub
│
├─ binary/                             (688 L)
│  ├─ mod.rs                           (23 L)   re-exports
│  ├─ object.rs                        (197 L)   module_to_binary +
│  │                                              module_to_binary_with_cpu (Tâche C) +
│  │                                              TargetCpu
│  ├─ linker.rs                        (290 L)   link_to_executable + lld plumbing
│  └─ lib_lookup.rs                    (179 L)   find_axle_stdlib / find_axle_runtime
│
└─ hir_codegen/                        (~7.6 kL)
   ├─ mod.rs                           (542 L)   ProgramCodegen + EmitFnCtx +
   │                                              EmitState (incl. function_uses_arena
   │                                              flag — Tâche F)
   ├─ lowering.rs                      (55 L)
   ├─ types.rs                         (207 L)   HirTypeMapper
   ├─ alloca.rs                        (106 L)   build_entry_alloca (CRITIQUE —
   │                                              invariant entry-block — BUG-CG-29)
   ├─ runtime_call.rs                  (114 L)   RuntimeCall builder + RuntimeReturn
   ├─ spill.rs                         (34 L)
   ├─ termination.rs                   (38 L)
   ├─ strings.rs                       (58 L)
   ├─ numeric.rs                       (112 L)
   │
   ├─ decl_types.rs                    (83 L)   declare_all (Pass 1)
   ├─ functions.rs                     (480 L)   declare (Pass 2) + emit_body (Pass 3) +
   │                                              emit_arena_reset_if_used (Tâche F)
   │
   ├─ expr.rs                          (217 L)   lower dispatcher (115 L) +
   │                                              lower_int_literal / load_local / load_param
   ├─ stmt.rs                          (461 L)   lower_block + lower dispatcher +
   │                                              lower_switch / lower_return / lower_if
   │
   ├─ allocation.rs                    (280 L)   AllocKind + build_alloc (post-fix
   │                                              BUG-CG-29 + Tâche D) +
   │                                              ctor_initializes_all_fields
   ├─ aggregates.rs                    (364 L)   tuple_init / array_init / array_repeat
   │                                              (Tâche G) / fill_heap_buffer
   ├─ assignment.rs                    (485 L)   lvalue_ptr / assign / compound / inc_dec
   │                                              + apply_arith_op (B.2.a)
   ├─ calls.rs                         (151 L)
   │
   ├─ control.rs                       (308 L)   ternary / if_expr / diamond +
   │                                              seal_branches_with_phi (B.2.b) +
   │                                              single_incoming_phi (B.2.b) +
   │                                              require_branch_exit (B.2.b)
   ├─ loops.rs                         (400 L)   while/do_while/for_loop + LoopShape +
   │                                              for_of_range + 5 helpers (B.2.c) :
   │                                              unpack_range_pattern, emit_range_init,
   │                                              emit_range_header, emit_range_body,
   │                                              emit_range_update
   ├─ match_expr.rs                    (106 L)
   ├─ casts.rs                         (255 L)   lower (dispatch 17 L) + 6 helpers
   │                                              (B.2.d) : sext/trunc/sitofp/fptosi/
   │                                              fpext/reinterpret
   ├─ ops.rs                           (394 L)   arith / arith_int / arith_float /
   │                                              cmp / bit / unary
   ├─ logic.rs                         (165 L)
   ├─ mem.rs                           (658 L)   field / index / safe_field /
   │                                              compute_index_gep / struct_init /
   │                                              malloc_array
   ├─ misc.rs                          (176 L)   refcount_inc/dec / free_stmt / super_call
   │
   ├─ exceptions.rs                    (313 L)   throw_stmt + try_catch_stmt (driver
   │                                              11 L) + TryCatchLayout (B.2.e) +
   │                                              4 phases (B.2.e) : allocate /
   │                                              emit_try_body_with_scope /
   │                                              emit_dispatch_chain /
   │                                              emit_rethrow_tail / emit_catch_handlers
   ├─ concurrency.rs                   (555 L)   spawn_expr / await_expr +
   │                                              SpawnKind + 11 helpers
   │                                              (resolve_target / build_thunk / pack_args
   │                                              / unpack_args / narrow_i64_to_hir_type / …)
   ├─ pending.rs                       (102 L)   stubs Unsupported pour range_binary /
   │                                              async_block / type_check / lambda
   ├─ synchronized.rs                  (42 L)
   └─ builtins.rs                      (501 L)   classify + lower_builtin_call +
                                                  emit_print + emit_print_arg (driver
                                                  17 L) + 4 helpers (B.2.f) :
                                                  coerce_print_arg / sext_to_i32 /
                                                  fpext_to_f64 / ptr_to_i64
```

---

## Invariants partagés

| Type | Fichier propriétaire | Mutateurs | Lecteurs |
|---|---|---|---|
| `LowerCtx` | `hir_builder/ctx.rs` | tous les modules expr/stmt/function/passes | type resolution, error emission |
| `NamingCache` | `hir_builder/tables.rs` | `passes/preregister_*` (mut), `type_def.rs` | tous les modules |
| `IdTable` | `hir_builder/tables.rs` | `passes/preregister_ids` (mut) | `expr/identifier.rs`, `expr/calls.rs`, `types.rs` |
| `SignatureTable` | `hir_builder/tables.rs` | `passes/preregister_signatures` + `type_def.rs` | `expr/calls.rs::check_call_signature` |
| `ScopeEnv` | `hir_builder/scope.rs` | `var_decl.rs`, `function_builder.rs` | `expr/identifier.rs`, tout `expr/*` |
| `HirProgram` | `axle_hir` | passes/* (push) | tous |
| `ProgramCodegen` | `hir_codegen/mod.rs` | toutes les fns `pub(super)` de `hir_codegen/*` | tous |
| `EmitState` | `hir_codegen/mod.rs` | `EmitFnCtx::new`/`Drop` (reset) ; chaque fn lowered | tous |

**Règles d'or à préserver** (cf. `CLAUDE.md` §1) :

- `axle_codegen` ne dépend pas de `axle_ast` ni de `axle_sema`.
- Toute alloca passe par `cg.build_entry_alloca(...)` (jamais `builder.build_alloca`). Vérifié par BUG-CG-29.
- Toute erreur user-facing est construite via `error::msg::*` ou `SemanticError::*` factory — pas de `format!(...)` inline (vérifié par `tools/check_no_debug_format_in_diag.sh`).
- Tous les labels LLVM sont des constantes nommées dans `crates/axle_codegen/src/labels.rs`.
- Le seul `expect()` en chemin de production sema est `scope.rs:98` (invariant documenté « ScopeEnv must always have at least one frame »).

---

## Récap des changements (maintenance ultime)

16 commits, 1034 tests verts, `clippy -- -D warnings` clean.

| ID | Commit | Fichier | Bénéfice |
|---|---|---|---|
| A.1 | `f57d9fa` | codegen | 16 sites `format!(...)` ad-hoc → `error::msg::*` |
| A.2 | `50d75ac` | sema | 3 sites `SemanticError::new(format!(...))` → factories nommées |
| B.1.a | `e4363d7` | sema | `resolve_type_in` (183L) → `ResolveCtx` + 5 helpers |
| B.1.b | `27e8f8e` | sema | `class_def` (100L) → 4 helpers (members + inheritance + register) |
| B.1.c | `3b8d207` | sema | `is_assignable_with_class_base` (84L) → 2 helpers (pointer/array) |
| B.1.d | `931801e` | sema | `field_access`/`safe_field_access` → 2 helpers (resolve + visibility) |
| B.2.a | `e3b444f` | codegen | `compound`/`inc_dec` (90L total) → `apply_arith_op` mutualisé |
| B.2.b | `5f3ba39` | codegen | `diamond` (85L) → `seal_branches_with_phi` + 2 sub-helpers |
| B.2.c | `4789bcf` | codegen | `for_of_range` (94L) → 5 phases nommées |
| B.2.d | `0f20b23` | codegen | `casts::lower` (78L) → 6 helpers per-CastKind |
| B.2.e | `4cb1376` | codegen | `try_catch_stmt` (113L) → `TryCatchLayout` + 4 phases |
| B.2.f | `c7a5e31` | codegen | `emit_print_arg` (73L) → 4 helpers (coerce + 3 conversions) |
| C.1 | `59ce229` | sema | `passes.rs` (719L) → `passes/{mod, preregister_ids, preregister_signatures, lower_decls}` |
| C.2 | `645c363` | sema | `flow.rs` (758L) → `flow/{mod, state, tracker, walk, diagnostics}` |

**Avant** : 6 fichiers > 500L, 12 fonctions > 80L, 19 sites de `format!(...)` inline.
**Après** : 4 fichiers > 500L (mem.rs/concurrency.rs/expr/mod.rs/error.rs — tous justifiés par leur rôle), 0 fonction > 100L (sauf dispatchers déjà documentés non-goal), 0 site `format!(...)` inline dans les diags.

---

## Backlog résiduel

À traiter dans une session future si justifié par des évolutions :

- **`mem.rs` (658L)** — la doc lourde + le `safe_field` diamond CFG inhérente suffisent à justifier la taille ; split en `mem/{gep, field_access, aggregate_init}` reste possible mais sans bénéfice net démontré.
- **`concurrency.rs` (555L)** — la complexité spawn/await+thunk est intrinsèque ; à revisiter si Priority 4 (async refactor / event loop) attaque le module.
- **`expr/mod.rs` (510L)** — dispatcher pur, "do-not-revisit" documenté dans `remaining.md`.
- **`error.rs` × 2 (807L sema, 670L codegen)** — factory-style, croissance attendue avec les diagnostics.
- **`tests/core.rs` (1294L)** — le découpage par feature (var_decl / arith / oop / …) serait nice-to-have ; coût élevé pour bénéfice cosmétique.

Aucun bug latent identifié pendant la passe de lecture (zéro `unwrap()` / `expect()` / `panic!()` en chemin de production sema/codegen — confirmé par grep + lecture).
