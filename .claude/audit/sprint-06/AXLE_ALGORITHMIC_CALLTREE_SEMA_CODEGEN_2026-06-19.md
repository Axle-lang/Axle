# Plan algorithmique — arbre d'appel complet `sema` / `codegen`

> **Date** : 19 juin 2026
> **Nature** : livrable structurel. Arbre d'appel sémantique de bout en bout, du point d'entrée jusqu'à l'octet émis, avec **traitement exhaustif de chaque cas** au niveau des dispatchers (aucun `_` ⇒ aucune variante laissée à l'imprévu).
> **Source** : noms de fonctions réels lus dans le code au 19/06/2026. Les annotations `[Rxx]` renvoient aux rapports de correction.

---

## Légende

```
  fn_name(args)                 fonction appelée
    ├─▶ child(...)              appelle
    │     └─▶ grandchild(...)   appelle (imbriqué)
  «exhaustif»                   match sans bras `_` — chaque variante a un handler
  «read-only»                   ne mute pas le HirProgram
  ⟂                             transform mutant interleavé dans le bloc de checks
  ✓gate                         exécuté sous condition errors.is_empty()
```

---

## PARTIE A — SEMA : `&Program ──▶ HirProgram`

### A.0 — Point d'entrée

```
axle_sema::analyze_with_opts(program, opts)              [lib.rs]
  └─▶ hir_builder::build_hir_with_opts(program, opts)
        └─▶ LowerCtx::new(opts) ; SemaPipeline::new(ast, ctx, prof).run()

axle_sema::analyze_workspace(crates, opts)               (chemin multi-crate)
  └─▶ hir_builder::build_workspace_with_opts(...)
        └─▶ SemaPipeline::new_workspace(...).run()
```

### A.1 — `SemaPipeline::run()` — séquence maîtresse

```
run()                                                    [pipeline/orchestrate.rs]
 ├─▶ lower_all_crates()                                  PHASE 0+1
 │     ├─▶ synthesis::synthesize_prelude(ctx)            (base view)
 │     └─ pour chaque crate (dependency-first) :
 │          ├─▶ ctx.enter_crate(id, deps)
 │          ├─▶ synthesis::synthesize_imports(ctx, ast)
 │          ├─▶ synthesis::synthesize_user_class_bases(ctx, ast)
 │          ├─▶ register_names(ast)
 │          │     ├─▶ passes::preregister_ids(ctx, ast)          (réserve TypeId/FunctionId)
 │          │     ├─▶ passes::preregister_signatures(ctx, ast)   (signatures, pas de corps)
 │          │     └─▶ passes::preregister_field_layouts(ctx,ast) (layout base-first)
 │          ├─▶ record_exports(ast, id)   (multi-crate)
 │          └─▶ lower_bodies(ast) ─▶ passes::lower_declarations(ctx, ast)   (corps ──▶ HIR)
 │
 ├─▶ freeze()                                            PHASE 1-fin
 │     ├─▶ ctx.naming.ids.freeze()                       (tables nom→id gelées)
 │     └─▶ program.next_node_id = ctx.next_hir_node_id()
 │
 ├─▶ stamp_crate_symbols()   (multi-crate)               (link_name manglé deps)
 ├─  errors = ctx.take_errors()
 │
 └─ SI errors.is_empty() :                               ✓gate #1
      ├─▶ synthesize_destructors() ─▶ synth_dtor::run(program)   (dtors champ-freeing)
      │
      │   ◆ [R04] POINT D'INSERTION CIBLE : compute_shared_indices(program)
      │
      ├─▶ run_pre_check()                                PHASE 2
      │     └─▶ transforms::pipeline::run_pre_check(program, cfg, prof)
      │           └─▶ const_fold ▶ peephole ▶ abs_idiom ▶ array_idioms
      │               ▶ escape::promote_stack_allocations
      │                   └─▶ escape::promote_arena_allocations   (chaîné, OriginMap partagé)
      │
      ├─▶ returns_owned_string::compute(program)         PHASE 2.5  [R01: à documenter]
      ├─▶ transforms::materialize_temps::run(program)
      ├─  program.strict_error_model = …
      ├─▶ run_blocking_checks()                          PHASE 3  → voir A.2
      ├─▶ run_ffi_string_ownership()                     PHASE 3.5 [R01: avant async]
      │     └─▶ ffi_string_ownership::compute(program)
      │
      └─ SI errors.is_empty() :                          ✓gate #2
           ├─▶ lower_async()  ─▶ transforms::async_lowering::run(program)  (si !LSP)
           ├─▶ run_post_check()                          PHASE 4  → voir A.3
           ├─▶ run_analyses()                            PHASE 5  → voir A.4
           ├─▶ assert_invariants()                       PHASE 6
           │     ├─▶ program.assert_well_formed()        (#[cfg(debug)])
           │     ├─▶ program.assert_analyses_ran()
           │     └─▶ program.validate_references()
           └─ return Ok(program)
      sort_errors(&mut errors) ; return Err(errors)
```

### A.2 — `run_blocking_checks` — bloc de checks (exhaustif par construction)

```
run_blocking_checks(program, errors, flags, prof)        [pipeline/checks_run.rs]
  ├─ reg = registry()         ◆ [R02§1: cible = macro declare_checks!]
  ├─ assert_topological(reg)  (#[cfg(debug)] — valide l'ordre déclaré vs requires)
  └─ pour chaque adapter dans l'ordre déclaré, si should_run(flags) :
        adapter.run(program, errors)

  Séquence (15 adapters — CHAQUE cas du langage a un check dédié) :
   1  Ownership            ─▶ checks::ownership::check          E0281 / E0501-E0508
   2  RefcountBalance ⟂    ─▶ transforms::refcount_balance::run RefcountInc sur alias
   3  DropInsertion   ⟂    ─▶ transforms::drop_insertion::run   cleanups scope-exit  → A.2.1
   4  ExceptionCheck       ─▶ checks::exception_check::check     E0005
   5  Flow                 ─▶ checks::flow::check                E0001/E0008/E0009/E0013
   6  ReturnType           ─▶ checks::return_type::check         E0001
   7  ReturnWidening  ⟂    ─▶ transforms::return_widening::run   widen returns
   8  RangeCheck           ─▶ checks::range_check::check
   9  DoubleAwait          ─▶ checks::double_await::check        E0510
  10  AsyncCheck           ─▶ checks::async_check::check
  11  CloseableCheck       ─▶ checks::closeable_check::check     E0511
  12  AbstractMethods      ─▶ checks::abstract_methods::check
  13  InterfaceConformance ─▶ checks::interface_conformance::check
  14  UnsupportedFeatures  ─▶ checks::unsupported_features::check E0700/E0701/E0703/E0705
  15  MainPresent          ─▶ checks::main_present::check        (si require_main && !stdlib)
```

#### A.2.1 — `drop_insertion::run` — émission de cleanup mémoire (cœur sûreté)

```
drop_insertion::run(program, errors)                     [drop_insertion/mod.rs]
  ├─ destructors = TypeIndices::compute(program).destructors  ◆ [R02§6: HashSet ; R04: SharedIndices]
  ├─ (callee_ownership, method_fids) = build_lookup_tables(program)  [R02§3: partager]
  ├─ returns_owned_fresh = returns_fresh::compute(program)
  ├─ owning_enums = collect_owning_enums(program)
  └─ pour chaque fonction non-Destructor :
        rewrite_function(f, ids, errors, tables, unwind_stamps)
          ├─▶ OriginMap::build(&f.body, AllFour)   «exhaustif sur kinds d'alloc» [R05§3]
          ├─ collectors : collect_locals · collect_transition_consumed
          │              · collect_moved_out · collect_explicit_freed
          │              · collect_exit_escaping_locals
          └─▶ handle_stmt::* (dispatcher per-HirStmtKind)
                └─ à chaque exit-edge (fall-through / Return / Throw) :
                     emit_dec::pick(binding) «exhaustif sur forme du backing» :
                       HeapShared ─▶ RefcountDec        HeapWeak ─▶ WeakDec
                       T[] dyn    ─▶ FreeArray(+elem)   buffer   ─▶ DropArray
                       HeapOwned  ─▶ DropOwnedObject    stack+dtor ─▶ StackDtor
                       enum owning─▶ DropEnumPayload
                  [R05§3: assert debug « un seul free par origin »]
```

### A.3 — `run_post_check` — transforms post-checks

```
run_post_check() ─▶ transforms::pipeline::run_post_check(program, cfg, prof)
  └─ inline_trivial ▶ self_tail_call ▶ strength_reduce ▶ licm ▶ cse
     ▶ dce ▶ uninit_alloc ▶ monotonic_break ▶ auto_vectorize ▶ slot_class
        (toutes [HirVisitMut] ou rewriters délégant à walk_hir_* ✓ check CI)
```

### A.4 — `run_all` — analyses read-only (exhaustif, flip de bit)

```
run_all(program, prof)                                   [hir_analyses/mod.rs]
  ◆ [R02§2: macro analysis!(bit, label, run) → flip intégré]
  Pour CHAQUE analyse : timed(...) ; program.analyses_run.<bit> = true

   may_throw::compute        tail_call::compute     call_effects::run
   purity::run               termination::compute   cold_fn::run        [R01: doc manque]
   arena_usage::compute      ctor_init::run         zero_init::run      [R01: doc manque]
   loop_shape::run           alloc_routing::run     loop_arena_scope::compute
   loop_unroll::run          index_signedness::run  main_signature::run
   tail_expr::run            [R01: doc manque]      param_abi_attrs::run
   load_abi_attrs::run       inline_decision::run   subclass_closure::run
   interface_vtables::run    [R01: doc manque]
```

---

## PARTIE B — CODEGEN : `&HirProgram ──▶ exécutable`

### B.0 — Point d'entrée

```
Compiler::compile_hir_to_binary(hir, out)                [compiler/]
  └─▶ Compiler::compile_module(hir)                       [compiler/pipeline.rs]
        ├─▶ ProgramCodegen::compile(hir)                  → 3 passes  (B.1–B.3)
        ├─▶ prepare_user_module(...)  (triple, datalayout, bitcode, globaldce)
        └─▶ binary::module_to_binary(...)  ─▶ write_to_file + lld
  (variantes : compile_hir_to_ir_str / _to_bitcode — mêmes passes, sortie finale différente)
```

### B.1 — Pass 0 : déclarer les types

```
decl_types::declare_all(mcg, hir)
  ├─ graphe struct ──▶ struct  ;  ordre topologique via DFS
  └─ pour chaque type en ordre topo : register dans le contexte LLVM
     («exhaustif» sur HirTypeDef : Class/Struct/Interface/Enum/Alias)
```

### B.2 — Pass 1 : déclarer les fonctions

```
functions::declare_all(mcg, hir)
  └─ pour chaque HirFunction :
       ├─ signature (params+return)  ·  linkage (internal / external export)
       ├─ attrs dérivés des FACTS sema (purity→memory(), may_throw→nounwind,
       │   termination→willreturn/mustprogress, cold, inline_hint)   «read facts, ne recalcule pas» ✓
       └─ peuple constructors / class_bases / class_by_name
  └─ mcg.freeze()                       ✓ functions gelé : pass 3 ne peut plus déclarer
```

### B.3 — Pass 2 : émettre les corps

```
functions::emit_body(cg, f)                              [functions/]
  ├─ state = EmitState::default()  (reset par fonction)
  ├─ crée entry block ; bind params (alloca + store)
  ├─ push 1 defer-frame
  ├─▶ stmt::dispatcher::lower_block(cg, &f.body)          → B.3.1
  ├─ flush defers (LIFO)
  ├─ emit axle_arena_reset() si la fn touche un ArenaAlloc (fact arena_usage)
  └─ terminateur par défaut (ret void / ret value / unreachable)
```

#### B.3.1 — `stmt::dispatcher::lower` — EXHAUSTIF sur `HirStmtKind`

> Chaque variante de statement a **un** handler. Aucun `_`. Une nouvelle variante casse la compilation.

```
match &stmt.kind :
  Return(opt)        ─▶ return_stmt::lower_return
  Expression(e)      ─▶ expr::lower
  VariableDecl(v)    ─▶ var_decl::lower_variable_decl
  If(i)              ─▶ if_stmt::lower_if(cond, then, else_block, else_if)  [R03§1: → else_branch]
  While(w)           ─▶ loops::lower_while
  DoWhile(dw)        ─▶ loops::lower_do_while
  Break / Continue   ─▶ break_continue::lower_break / lower_continue
  Block(b)           ─▶ lower_block (récursif)
  ForLoop(fl)        ─▶ loops::lower_for_loop
  ForOf(fo)          ─▶ si iterable.ty == Range ─▶ loops::for_of_range
                        sinon ─▶ unsupported(UNSUPPORTED_FOR_OVER_NON_RANGE)
  Throw(t)           ─▶ exceptions::lower_throw
  Free(e)            ─▶ free_stmt::lower_free
  FreeArray{…}       ─▶ array_free::lower_free_array
  StringFree(e)      ─▶ cleanup::lower_string_free
  MutexDestroy(e)    ─▶ cleanup::lower_mutex_destroy
  StackDtor{…}       ─▶ cleanup::lower_stack_dtor
  DropOwnedObject{…} ─▶ free_stmt::lower_drop_owned_object
  DropArray{…}       ─▶ free_stmt::lower_drop_array
  DropEnumPayload{…} ─▶ drop_enum::lower_drop_enum_payload
  TryCatch{…}        ─▶ exceptions::lower_try_catch          [R01§2.4: commentaire à corriger]
  TryResources(_)    ─▶ internal_err(TRY_RESOURCES_LEAKED…)  (gaté sema E0703)
  Synchronized{…}    ─▶ synchronized::lower_synchronized
  Defer(inner)       ─▶ push defer_stack (garde-fou DEFER_WITHOUT_FRAME ✓) [R05§4: modèle à imiter]
  SuperCall(sc)      ─▶ super_call::lower_super_call
  ArrayFill(af)      ─▶ loops::lower_array_fill
  ArrayCopy(ac)      ─▶ loops::lower_array_copy
  NestedItem(Function) ─▶ Ok(())  (corps émis par le walk top-level)
  NestedItem(Type)     ─▶ internal_err(NESTED_TYPE_LEAKED…)  (gaté sema E0705)
  Error              ─▶ internal_err(HIR_STMT_ERROR_REACHED_CODEGEN)
```

#### B.3.2 — `expr::dispatcher::lower` — EXHAUSTIF sur `HirExprKind`

> Tout `HirExpr` produit une valeur LLVM **ou** une `CodegenError` explicite. Aucun `_`.

```
match &expr.kind :
  IntLiteral/FloatLiteral/BoolLiteral/CharLiteral/StringLiteral/NullLiteral
                     ─▶ leaves::literals::* / leaves::string_literal::lower
  Local(id)/Param(id)─▶ leaves::locals::load_local / load_param
  Global(id)         ─▶ leaves::globals::load_global   (constante inline)
  ArithBinary/CmpBinary/BitBinary/Unary ─▶ ops::{arith,cmp,bit,unary}
  LogicBinary        ─▶ logic::logic
  Call(c)            ─▶ calls::lower_call(target, args, effect)   → B.3.3
  Assign/Compound/IncDec/AddrOf/Deref   ─▶ assignment::{assign,compound,inc_dec,addr_of,deref}
  Ternary(c) / If(c) ─▶ control::lower_diamond   ◆ [R03§2: fusionner en Conditional → 1 bras]
  Block(b)           ─▶ control::block_expr
  Cast(c)            ─▶ casts::lower
  TupleInit/TupleAccess/ArrayInit/ArrayRepeat ─▶ aggregates::*
  This/ScopedPath/EnumCtor                    ─▶ aggregates::*
  Field(f)/SafeField(f) ─▶ mem::field / mem::safe_field   (?. = diamant null-guard)
  Index(i)           ─▶ mem::index
  StructInit(s)      ─▶ mem::struct_init
  HeapAlloc/StackAlloc/ArenaAlloc/SharedAlloc ─▶ allocation::*_alloc
  MallocArray(m)     ─▶ mem::malloc_array
  RefcountInc/RefcountDec ─▶ refcount::refcount_{inc,dec}
  ShareOwned/TryUnwrapShared/Downgrade/UpgradeWeak/WeakDec ─▶ transitions::emit_*
  RangeBinary(r)     ─▶ range_value::range_binary (élem via expr.ty.range_elem())
  StringConcat{…}    ─▶ strings::string_concat
  Spawn/Await/TaskIsAlive/FutureIsDone/AwaitTimeout/CoroCreate ─▶ concurrency::*
  AsyncBlock(b)      ─▶ stubs::async_block  (internal_err — gaté sema E0701)
  Lambda(_)          ─▶ stubs::lambda      (internal_err — gaté sema E0700)
  TypeCheck(t)       ─▶ rtti::type_check
  Match(m)           ─▶ match_expr::match_expr   → B.3.4
  NullCoalesce(nc)   ─▶ control::null_coalesce
  Error              ─▶ internal_err(HIR_ERROR_REACHED_CODEGEN)
```

#### B.3.3 — `calls::lower_call` — EXHAUSTIF sur `HirCallTarget`

```
match target :
  Function(fid)      ─▶ build_call direct (lookup mcg.functions[fid])
  Method{class,m}    ─▶ résolution statique via class tables
  Static{…}          ─▶ dispatch static fn (chemin documenté, pas de dummy self ✓)
  Constructor{…}     ─▶ new + __ctor
  Builtin(b)         ─▶ builtins::* (abs, min/max, …)
  Vector(v)          ─▶ vector_builtins::*
  Interface{iface,m} ─▶ interface_dispatch (lit interface_vtables, fact sema ✓)
  Import(...)        ─▶ FFI resolver (abi_resolver)
  (chaque cible a un handler — aucun `_`)
```

#### B.3.4 — `match_expr` & cleanup dispatch (exhaustifs)

```
match_expr::match_expr(scrutinee, arms, ty)
  └─ pour chaque arm : HirPattern «exhaustif»
        Literal/Range/EnumVariant/Binding/Wildcard ─▶ handler dédié
        Unsupported(what) ─▶ unsupported(...)   (jamais silencieux)

ctx/cleanup/dispatch.rs  (émission des cleanups avant terminateur)
  └─ Cleanup «exhaustif» : MutexUnlock(ptr) ─▶ emit unlock
     (owned_ffi_strings gérés séparément sur ScopeStacks)
```

---

## PARTIE C — Garantie « aucun imprévu »

La propriété « chaque cas peut être traité » est **structurelle**, pas déclarative :

| Surface | Mécanisme d'exhaustivité | Effet d'une variante manquante |
|---------|--------------------------|-------------------------------|
| `expr::dispatcher` | `match HirExprKind` sans `_` | **ne compile pas** |
| `stmt::dispatcher` | `match HirStmtKind` sans `_` | **ne compile pas** |
| `calls::lower_call` | `match HirCallTarget` sans `_` | **ne compile pas** |
| `decl_types` | `match HirTypeDef` | **ne compile pas** |
| pattern match codegen | `HirPattern` + `Unsupported(what)` | erreur explicite, jamais silence |
| analyses | `assert_analyses_ran` (debug) | panic de dev localisé |
| checks order | `assert_topological` (debug) | panic de dev localisé |
| facts sema lus par codegen | `assert_well_formed` + watchdog walker | invariant gardé |

**Cibles de durcissement de cette garantie** (rapport 05) :
- `int_eval::signed_range_of` → rendre `match` exhaustif (une primitive entière nouvelle force une décision).
- `OriginMap::build` → `match` exhaustif sur kinds d'alloc (un nouvel `*Alloc` casse la compilation).
- piles LIFO d'`EmitState` → garde-fou « pop sur vide ⇒ internal_err » uniforme (modèle : `DEFER_WITHOUT_FRAME`).

Avec ces trois ajouts, **toutes** les surfaces où une évolution future du HIR pourrait introduire un cas non traité deviennent des erreurs de compilation ou des panics de dev localisés — jamais un comportement silencieux à l'exécution. C'est la définition opérationnelle de « ne jamais donner place à l'imprévu ».

---

## Annexe — points d'insertion recommandés pour une future optimisation HIR

```
Veux optimiser AVANT checks (ne crée pas d'arête d'ownership) ?
  ▶ insérer dans transforms::pipeline::run_pre_check   (phase 2)

Veux optimiser APRÈS checks (peut surfacer consume/borrow) ?
  ▶ insérer dans transforms::pipeline::run_post_check  (phase 4)

Besoin d'un fact read-only consommé par codegen ?
  ▶ ajouter une analyse dans run_all (phase 5) + 1 bit AnalysesRun
     (avec la macro analysis! du R02§2, c'est UNE ligne + 1 champ)

Besoin d'un index type↔ctor↔method partagé ?
  ▶ lire SharedIndices (R04) — déjà calculé, ne pas reconstruire
```

Chaque point d'insertion est **nommé** et **unique** : il n'y a jamais d'ambiguïté sur « où » brancher une nouvelle passe, ce qui élimine la classe de bug « passe insérée à la mauvaise phase ».
