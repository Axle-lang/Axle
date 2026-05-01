# Sema/Codegen — carte d'architecture

> **Périmètre** : `crates/axle_sema/src/` (~9.5 kL) + `crates/axle_codegen/src/` (~12.6 kL).
> **Objectif** : naviguer le pipeline sema → codegen en < 15 min, et savoir où une nouvelle feature s'insère.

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
    │           — bodies → hir_builder::expr/* + stmt/*
    │
    ├─ ownership::consume::check             (E0280)
    ├─ ownership::mutate::check              (E0281)
    ├─ ownership::flow::check_function       (E0501-E0508, fixpoint loop)
    ├─ exception_check::check                (E0005)
    ├─ escape::promote_stack_allocations     (callee-aware)
    ├─ range_check::check                    (E0517 — for-of non-Range)
    ├─ return_type::check                    (E0009)
    └─ flow::check                           (break/continue, must-return, bool conds)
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
    └─[Pass 3] functions::emit_body × N      lowering body via stmt::lower
                 EmitFnCtx (RAII guard) gère le state per-fn :
                 — bind_parameters (alloca + store)
                 — pre-scan: function_uses_arena
                 — lower_body → arena_reset_if_used → ret
    │
    ▼
LLVM Module
    │
    ▼  Compiler::run_ir_passes (compiler.rs)
    │     Module::run_passes("default<O…>", machine, opts)
    │
    ▼  module_to_binary_with_cpu (binary/object.rs)
    │     CPU = Native (-O≥1) ou Generic (-O0)
    │     compile → .o → linker::link_to_executable → exe
    │
    ▼
binaire natif
```

---

## sema — arborescence

```
crates/axle_sema/src/
│
├── lib.rs                              public API: analyze, analyze_with_opts
├── error.rs                            ErrorCode + SemanticError + factories nommées
├── assignability.rs                    walk_class_base + is_assignable
├── pretty.rs                           pretty_type / pretty_expr_kind
├── span_index.rs                       diagnostic location helpers
│
├── hir_builder/
│   ├── mod.rs                          AnalyzeOptions, build_hir, build_with_ctx
│   ├── ctx.rs                          LowerCtx + FunctionSnapshot + CallableResolution
│   ├── tables.rs                       IdTable, SignatureTable, MethodEntry
│   ├── scope.rs                        ScopeEnv + Symbol + SymbolKind
│   ├── types.rs                        resolve_type_in (façade) + ResolveCtx
│   ├── declaration_visitor.rs          trait DeclarationVisitor
│   ├── builtins.rs                     table de noms de builtins
│   ├── function.rs                     convert / convert_method /
│   │                                   convert_constructor / convert_destructor
│   ├── function_builder.rs             HirFunctionBuilder + KindTemplate
│   ├── program.rs                      SemaProgram (legacy bridge)
│   ├── type_def.rs                     struct/class/enum/alias/interface_def
│   ├── range_check.rs                  for-of non-Range rejection (E0517)
│   ├── return_type.rs                  E0009
│   ├── exception_check.rs              E0005
│   ├── escape.rs                       promote_stack_allocations (callee-aware)
│   │
│   ├── passes/                         entry points + lowering passes
│   │   ├── mod.rs                      helpers communs
│   │   ├── preregister_ids.rs          Pass 1 — RegisterVisitor
│   │   ├── preregister_signatures.rs   Pass 2 — SignatureVisitor
│   │   └── lower_decls.rs              Pass 3 — LowerVisitor
│   │
│   ├── stdlib_class/
│   │   ├── mod.rs                      synthesize prelude classes
│   │   └── free_function.rs
│   │
│   ├── expr/                           convert_expression dispatcher (40 routes)
│   │                                   + literals / identifier / this / scoped_path
│   │                                   + unary / arith_binary / cmp_binary / bit_binary
│   │                                   + logic_binary / range_binary / string_concat
│   │                                   + calls / allocation / collections / access
│   │                                   + assignment / lvalue / control / match_expr
│   │                                   + lambda / pointer_ops / concurrency / type_ops
│   │
│   ├── stmt/                           stmt dispatcher
│   │                                   + var_decl / if_stmt / loops / block / return_stmt
│   │                                   + exceptions / misc / switch
│   │
│   ├── flow/                           control-flow checks
│   │   ├── mod.rs
│   │   ├── reachable_return.rs
│   │   ├── break_continue.rs
│   │   ├── bool_condition.rs
│   │   └── bare_return.rs
│   │
│   └── ownership/
│       ├── mod.rs
│       ├── consume.rs
│       ├── mutate.rs
│       └── flow/                       dataflow E0501-E0508
│           ├── mod.rs                  check_function + tests
│           ├── state.rs                BindingKey / State / meet / seed_params
│           ├── tracker.rs              Tracker bundle + emit_refcount_imbalance
│           ├── walk.rs                 walk_block / stmt / expr + fixpoint
│           └── diagnostics.rs          check_readable / apply_call_consume / …
│
└── tests/                              suite (412 cas core + 27 invariants + 28 error_cases)
```

---

## codegen — arborescence

```
crates/axle_codegen/src/
│
├── lib.rs                              public API + tests
├── compiler.rs                         Compiler builder + 5 entry points +
│                                       run_ir_passes + OptLevel
├── error.rs                            CodegenError + msg:: factory module
├── target.rs                           Arch / Platform / TargetSpec
├── abi_resolver.rs                     AbiResolver (stdlib_meta → LLVM symbols)
├── labels.rs                           tous les labels LLVM centralisés
├── runtime/mod.rs                      stub
│
├── binary/
│   ├── mod.rs                          re-exports
│   ├── object.rs                       module_to_binary + module_to_binary_with_cpu
│   ├── linker.rs                       link_to_executable + lld plumbing
│   └── lib_lookup.rs                   find_axle_stdlib / find_axle_runtime
│
└── hir_codegen/
    ├── mod.rs                          ProgramCodegen + EmitFnCtx + EmitState
    ├── lowering.rs
    ├── types.rs                        HirTypeMapper
    ├── alloca.rs                       build_entry_alloca (CRITIQUE — invariant
    │                                   entry-block, BUG-CG-29)
    ├── runtime_call.rs                 RuntimeCall builder + RuntimeReturn
    ├── spill.rs
    ├── termination.rs
    ├── strings.rs
    ├── numeric.rs
    │
    ├── decl_types.rs                   declare_all (Pass 1)
    ├── functions.rs                    declare (Pass 2) + emit_body (Pass 3) +
    │                                   emit_arena_reset_if_used
    │
    ├── expr.rs                         lower dispatcher + literals + load_local/param
    ├── stmt.rs                         lower_block + lower dispatcher +
    │                                   lower_switch / lower_return / lower_if
    │
    ├── allocation.rs                   AllocKind + build_alloc + ctor_initializes_all_fields
    ├── aggregates.rs                   tuple_init / array_init / array_repeat /
    │                                   fill_heap_buffer
    ├── assignment.rs                   lvalue_ptr / assign / compound / inc_dec
    ├── calls.rs
    │
    ├── control.rs                      ternary / if_expr / diamond +
    │                                   seal_branches_with_phi
    ├── loops.rs                        while / do_while / for_loop + LoopShape +
    │                                   for_of_range
    ├── match_expr.rs
    ├── casts.rs                        lower (dispatch) + 6 helpers per-CastKind
    ├── ops.rs                          arith / arith_int / arith_float / cmp / bit / unary
    ├── logic.rs
    ├── mem.rs                          field / index / safe_field /
    │                                   compute_index_gep / struct_init / malloc_array
    ├── misc.rs                         refcount_inc/dec / free_stmt / super_call
    │
    ├── exceptions.rs                   throw_stmt + try_catch_stmt (driver) +
    │                                   TryCatchLayout + 4 phases
    ├── concurrency.rs                  spawn_expr / await_expr + SpawnKind + helpers
    ├── pending.rs                      stubs Unsupported pour range_binary /
    │                                   async_block / type_check / lambda
    ├── synchronized.rs
    └── builtins.rs                     classify + lower_builtin_call +
                                        emit_print + emit_print_arg + helpers
```

---

## Invariants partages

| Type | Fichier proprietaire | Mutateurs | Lecteurs |
|---|---|---|---|
| `LowerCtx` | `hir_builder/ctx.rs` | tous les modules expr/stmt/function/passes | type resolution, error emission |
| `NamingCache` | `hir_builder/tables.rs` | `passes/preregister_*` (mut), `type_def.rs` | tous les modules |
| `IdTable` | `hir_builder/tables.rs` | `passes/preregister_ids` (mut) | `expr/identifier.rs`, `expr/calls.rs`, `types.rs` |
| `SignatureTable` | `hir_builder/tables.rs` | `passes/preregister_signatures` + `type_def.rs` | `expr/calls.rs::check_call_signature` |
| `ScopeEnv` | `hir_builder/scope.rs` | `var_decl.rs`, `function_builder.rs` | `expr/identifier.rs`, tout `expr/*` |
| `HirProgram` | `axle_hir` | passes/* (push) | tous |
| `ProgramCodegen` | `hir_codegen/mod.rs` | toutes les fns `pub(super)` de `hir_codegen/*` | tous |
| `EmitState` | `hir_codegen/mod.rs` | `EmitFnCtx::new`/`Drop` (reset) ; chaque fn lowered | tous |

**Regles d'or** (cf. `CLAUDE.md` §1) :

- `axle_codegen` ne depend pas de `axle_ast` ni de `axle_sema`.
- Toute alloca passe par `cg.build_entry_alloca(...)` (jamais `builder.build_alloca`). Verifie par BUG-CG-29.
- Toute erreur user-facing est construite via `error::msg::*` ou `SemanticError::*` factory - pas de `format!(...)` inline.
- Tous les labels LLVM sont des constantes nommees dans `crates/axle_codegen/src/labels.rs`.
- Le seul `expect()` en chemin de production sema est `scope.rs` (invariant documente "ScopeEnv must always have at least one frame").
