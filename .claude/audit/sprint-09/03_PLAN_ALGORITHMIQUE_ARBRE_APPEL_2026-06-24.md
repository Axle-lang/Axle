# Plan algorithmique — arbre d'appel cible `sema` / `codegen`

> **Date** : 24 juin 2026
> **Rapport** : 03 / 06 — arbre d'appel **cible**, une fonction nommée par responsabilité, **chaque cas traité**. Les analyses flow-sensitives passent par `axle_sema_dataflow::solve` ; la plomberie par `axle_codegen_llvm::FnBuilder` ; l'ordonnancement par `axle_sema_pass::Schedule`.
> **Contrainte** : iso-sémantique. L'ordre des phases et la sémantique d'émission sont ceux de l'arbre actuel (`orchestrate.rs`, `expr/dispatcher.rs`).

---

## Légende

```
  fn nom_de_fonction      fonction (verbe-premier)
    ├─ …                  appelle              ⟂  transform mutant interleavé
    ◆                     autorité unique      ✓ exhaustif  match qui casse la compilation si une variante manque
    [L0]…[L3]             couche propriétaire  « gate »  exécution conditionnelle
```

Nommage : *décider* (sema) → `compute_/check_/stamp_/resolve_/promote_/synthesize_` ;
*transcrire* (codegen) → `lower_/emit_/build_/seal_/declare_`.

---

## 1. Racine et aiguillage

```
fn build_one(source, opts)                                          [L4]
  ├─ tokens = tokenize(source)            [L2]  ✓
  ├─ ast    = parse(tokens)               [L2]  → Result<Program, Vec<ParseError>>
  ├─ hir    = analyze_with_opts(&ast, …)  [L2]  → Result<HirProgram, Vec<SemanticError>>   §2
  └─ binary = compile_hir_to_binary(&hir) [L3]  → Result<(), Vec<CodegenError>>            §3

  Aiguillage : une erreur à un étage ⇒ stop, étage suivant non atteint. Jamais de fallback silencieux.
```

---

## 2. Arbre sema — `analyze_with_opts`

### 2.1 L'orchestrateur (◆ unique autorité de l'ordre)

```
fn SemaPipeline::run(self)                                          [L2]   ◆
  ├─ Phase 0   fn lower_all_crates()           AST ──▶ HIR                        §2.2
  ├─ Phase 1   fn freeze()                     gèle IdTable ✓   « gate: errors.is_empty() »
  ├─ Phase 1b  fn synthesize_destructors() ; fn stamp_crate_symbols()  (mangling)  rapport 05
  ├─ Phase 2   fn run_pre_check()              Schedule transforms [axle_sema_pass]   §2.3
  ├─ Phase 2.5 fn run_owned_string_prep()      returns_owned_string ▶ materialize_temps (NOMMÉE)
  ├─ Phase 3   fn run_blocking_checks()        Schedule checks (15) [axle_sema_pass]   §2.4
  ├─ Phase 3.5 fn run_ffi_string_ownership()   stamp owns_ffi_string (NOMMÉE, on_ran ✓)
  ├─ Phase 4a  fn lower_async()                « gate: inline_trivial »
  ├─ Phase 4b  fn run_post_check()             Schedule transforms (suite)
  ├─ Phase 5   fn run_analyses()               Schedule analyses (23) [axle_sema_pass]  §2.5
  └─ Phase 6   fn assert_invariants()          « gate: debug_assertions »
```

### 2.2 Phase 0 — lowering AST → HIR

```
fn lower_all_crates()
  └─ pour chaque CrateFront : register_names(ast) ; lower_bodies(ast) ; record_exports(ast, id)
       fn lower_declaration(decl)   ✓ exhaustif : Function/Class/Interface/Enum/Struct/Alias/Global
  fn lower_expr(ctx, e) -> HirExpr  ✓ exhaustif sur ast::ExprKind   (nœud non supporté → Error + diag)
  fn lower_stmt(ctx, s) -> HirStmt  ✓ exhaustif sur ast::StmtKind
```

### 2.3 Phases 2 / 4b — Schedule transforms (gate = toggle)

```
fn run_pre_check()  ─▶ Schedule<HirProgram, (), TransformsToggle>::run(…)   [L2→L0 axle_sema_pass]
  const_fold ; peephole (abs_idiom, array_idioms) ; escape_promote
fn run_post_check() ─▶ inline_trivial · self_tail_call · strength_reduce · licm · cse · dce
                       · uninit_alloc · monotonic_break · auto_vectorize · slot_class
  Invariant : pré-check AVANT les checks, post-check APRÈS.  ✓
  Ajouter une optim HIR = 1 ligne de table, position vérifiée par validate_order.
```

### 2.4 Phase 3 — Schedule checks (sink = erreurs, gate = flags)

```
fn run_blocking_checks() ─▶ Schedule<HirProgram, Vec<SemanticError>, CheckFlags>   [axle_sema_pass]
  check_ownership* · run_refcount_balance⟂[ownership] · run_drop_insertion⟂[refcount]
  · check_exceptions · check_flow · check_return_type · run_return_widening⟂[return_type]
  · check_range · check_double_await* · check_async[double_await] · check_closeable*
  · check_abstract_methods · check_interface_conformance[abstract] · check_unsupported
  · check_main_present « gate: require_main && !is_stdlib »

  * = flow-sensitif : sa décision passe par axle_sema_dataflow::solve (rapport 06).
```

Chaque check répond *accepte* ou *rejette E0xxx*. Un `compile_fail` atteint exactement son
rejeteur — exhaustivité de décision.

### 2.5 Phase 5 — Schedule analyses (sink = (), on_ran = flip) ; dataflow ici

```
fn run_analyses() ─▶ Schedule<HirProgram, (), ()>::run(…)   [axle_sema_pass]
  Chaque passe : on_ran = |p| p.analyses_run.X = true   ✓ (plus de flip manuel)

  ANALYSES FLOW-SENSITIVES (via axle_sema_dataflow::solve)  [L2→L0]
    may_throw         ─▶ solve(call_graph, MayThrowTransfer)     (union)
    returns_owned_string ─▶ solve(call_graph, …)                (union)
    subclass_closure  ─▶ solve(call_graph, …)                   (clôture)
    (ownership / definite_assignment / double_await : côté checks, §2.4, mais MÊME moteur)

  ANALYSES SIMPLE-WALK (restent des walks — PAS de sur-abstraction)
    termination · purity · cold_fn · arena_usage · ctor_init · zero_init · loop_shape
    · alloc_routing · loop_arena_scope · loop_unroll · index_signedness · main_signature
    · tail_expr · param_abi_attrs · load_abi_attrs · inline_decision · interface_vtables
    · template_body · intrinsic_lowering · call_effects · tail_call
```

> Le moteur ne sert qu'aux analyses réellement flow-sensitives / transitives. Forcer une simple
> walk dans le moteur reproduirait le défaut qu'on corrige.

### 2.6 Phase 6 — invariants debug

```
fn assert_invariants() « gate: debug_assertions »   assert_well_formed · assert_analyses_ran · validate_references
```

---

## 3. Arbre codegen — `compile_hir_to_binary`

### 3.1 Trois passes (freeze entre 2 et 3)

```
fn compile_module(context, hir)                                    [L3]   ◆
  ├─ Pass 1  declare_types(cg)       HIR types ──▶ LLVM   ✓
  ├─ Pass 2  declare_functions(cg) ; ModuleCg::freeze()   ◆ FunctionId stable ✓
  ├─ Pass 3  emit_all_bodies(cg)     pour chaque fn : emit_body   §3.2
  └─ emit_binary(module, out)        verify ─▶ object ─▶ link
```

### 3.2 `emit_body` (ouvre un `FnBuilder`)

```
fn emit_body(cg, fn_id)
  ├─ EmitFnCtx::new(cg, fn_id)   reset ; assert_clean (anti-leak)
  ├─ let fb = cg.ir()            ◆ FnBuilder [L0 axle_codegen_llvm]
  ├─ emit_prologue · lower_block(cg, &fn.body)   §3.3
  ├─ emit_epilogue_cleanups(cg)  cleanup model   rapport 05
  └─ EmitFnCtx::drop             reset (unwind-safe)
```

### 3.3 Dispatcher statements (✓ exhaustif — 29 variantes)

```
fn lower_stmt(cg, stmt)   match &stmt.kind { … }   ◆ ✓ aucun `_`
  ├─ DÉCLARATION   VariableDecl ─▶ lower_var_decl
  ├─ CONTRÔLE      Expression/Return/If/While/DoWhile/ForLoop/ForOf/Break/Continue/Block
  │                ─▶ lower_expr_stmt/return/if(diamond)/while/do_while/for/for_of/break/continue/nested_block
  ├─ EXCEPTIONS    Throw/TryCatch/TryResources/Synchronized/Defer ─▶ lower_throw/try_catch/try_resources/synchronized ; register_defer
  ├─ CLEANUP/DROPS Free/FreeArray/StringFree/MutexDestroy/StackDtor/DropOwnedObject/DropEnumPayload/DropArray/SuperCall
  │                ─▶ emit_free/free_array/string_free/mutex_destroy/stack_dtor/drop_owned_object(chaînage, rapport 05)/drop_enum_payload/drop_array/super_call
  ├─ IDIOMES       ArrayFill ─▶ emit_array_fill (memset)   ArrayCopy ─▶ emit_array_copy (memcpy)
  └─ TERMINAUX     NestedItem / Error ─▶ Err(internal_err(msg::…))   ✓ jamais en IR
```

### 3.4 Dispatcher expressions (✓ exhaustif — 60 variantes)

```
fn lower_expr(cg, expr)   match &expr.kind { … }   ◆ ✓ aucun `_`
  ├─ LITTÉRAUX     IntLiteral/FloatLiteral/BoolLiteral/CharLiteral/StringLiteral/NullLiteral ─▶ leaves::*
  ├─ ADRESSAGE     Local/Param/Global/Field/SafeField/Index/ScopedPath/EnumCtor/This ─▶ leaves / mem::*
  ├─ OPÉRATEURS    ArithBinary/CmpBinary/LogicBinary/BitBinary/RangeBinary/StringConcat/Unary ─▶ ops::* / builtins::strings
  ├─ ALLOCATION    StackAlloc/ArenaAlloc/HeapAlloc/SharedAlloc/MallocArray/StructInit/ArrayInit/ArrayRepeat/TupleInit/TupleAccess ─▶ alloc::* / aggregates::*
  ├─ CONTRÔLE-VAL  Block/Conditional(*)/Match/NullCoalesce ─▶ expr::control (diamond via fb)
  ├─ AFFECTATION   Assign/Compound/IncDec ─▶ assignment::*
  ├─ POINTEURS     Deref/AddrOf ─▶ mem::*
  ├─ COMPTAGE-RÉF  RefcountInc/RefcountDec/ShareOwned/TryUnwrapShared/Downgrade/UpgradeWeak/WeakDec ─▶ alloc::transitions (cleanup, rapport 05)
  ├─ CONVERSION    Cast/TypeCheck ─▶ ops::cast / expr::rtti
  ├─ CONCURRENCE   Spawn/AsyncBlock/Await/TaskIsAlive/FutureIsDone/AwaitTimeout/CoroCreate ─▶ concurrency::* (await: stamp call_id, rapport 05)
  ├─ FERMETURE     Lambda ─▶ concurrency::thunk
  └─ TERMINAL      Error ─▶ Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))   ✓ jamais en IR
  (*) Conditional : après fusion If/Ternary (rapport 02 §6.2), une seule variante.
```

**Garantie « jamais d'imprévu »** : dispatchers sans `_` (CONV-003 + watchdog). Ajouter une
variante HIR casse la compilation jusqu'à traitement.

### 3.5 Émission binaire

```
fn emit_binary(module, out)   verify_module ─▶ compile_module_to_object ─▶ link_object (lld)
```

---

## 4. Le plancher L0 — `FnBuilder` (axle_codegen_llvm)

```
fn <n'importe quel lower_*>(cg, …)
  └─ let fb = cg.ir()                                              [L0 axle_codegen_llvm]
       ├─ fb.append / position / is_terminated / branch_if_live
       ├─ fb.cond_br / br / unreachable
       ├─ fb.alloca / load / store / struct_gep / phi
       ├─ Diamond::seal(fb, …)   CallSite::new(fb, …)   Guard::emit(fb, …)
  Aucune ne lit le HIR.   ◆ frontière « sema décide / codegen transcrit ».
```

---

## 5. Matrice « aucun imprévu »

```
┌──────────────────────┬───────────────────────────────┬───────────────────────────────┐
│ Catégorie            │ Foyer                         │ Exhaustivité                  │
├──────────────────────┼───────────────────────────────┼───────────────────────────────┤
│ ast::ExprKind/StmtKind│ lower_expr / lower_stmt       │ match exhaustif → Error+diag  │
│ HirExprKind (60)     │ expr::dispatcher              │ ✓ aucun `_` (CONV-003)        │
│ HirStmtKind (29)     │ stmt::dispatcher              │ ✓ aucun `_`                   │
│ Analyse flow-sensitive│ axle_sema_dataflow::solve    │ moteur unique, treillis testé │
│ Faute (ownership/…)  │ check_* (via solve si flow)   │ E0xxx rejette                │
│ Libération mémoire   │ cleanup model (rapport 05)    │ 1 stamp sema + 1 émission cg │
│ IR malformée         │ verify_module                 │ rejette avant binaire        │
│ Variante imprévue    │ bras Error des dispatchers    │ internal_err, jamais en IR   │
└──────────────────────┴───────────────────────────────┴───────────────────────────────┘
```

Deux verrous : **exhaustivité statique** (dispatchers sans `_`) et **terminaux typés**
(`Error`/`NestedItem` → `internal_err`).

---

## 6. Schéma de synthèse

```
build_one [L4]
  ├─ tokenize ─▶ parse ─▶ analyze_with_opts [L2]
  │     │ SemaPipeline::run ◆ ordre des phases
  │     ├─ lower_all_crates · freeze · synthesize_destructors
  │     ├─ Schedule pre_check  [axle_sema_pass]
  │     ├─ Schedule blocking_checks (15)  ─── check_ownership* ─▶ solve [axle_sema_dataflow]
  │     ├─ Schedule analyses (23, on_ran) ─── may_throw ─▶ solve [axle_sema_dataflow]
  │     └─ Schedule post_check · assert_invariants
  └─ compile_hir_to_binary [L3]
        ├─ declare_types · declare_functions · freeze
        ├─ emit_body ─▶ cg.ir() ─▶ lower_stmt / lower_expr (✓) ─▶ FnBuilder · Diamond [axle_codegen_llvm]
        └─ emit_binary ─▶ verify ─▶ object ─▶ link

  Kernel L0 : axle_sema_pass · axle_sema_dataflow · axle_codegen_llvm   ◆ mécanique, ∅ HIR, ∅ Axle.
```

---

## 7. Conclusion

L'arbre cible réorganise l'existant pour que (1) l'ordonnancement descende dans
`axle_sema_pass`, (2) le point fixe dans `axle_sema_dataflow`, (3) la construction d'IR dans
`axle_codegen_llvm`, et que chaque cas atteigne **un** foyer nommé. Les analyses simple-walk
restent des walks (pas de sur-abstraction). Exhaustivité statique + terminaux typés garantissent
qu'aucune omission ne devient un miscompile silencieux.
