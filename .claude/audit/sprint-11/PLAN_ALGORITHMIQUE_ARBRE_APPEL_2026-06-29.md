# Plan algorithmique — Arbre d'appel sema & codegen

**Date:** 2026-06-29

> Livrable de consolidation. Aucune feature de langage nouvelle, aucun fichier
> Rust édité. Ce document fixe l'arbre d'appel **total** et **corrigé** de
> `axle_sema` (AST→HIR + analyses + checks + transforms) et `axle_codegen`
> (HIR→LLVM), de sorte qu'à chaque nœud de dispatch chaque cas soit nommé et
> traité — « aucune place laissée à l'imprévu ». Chaque correction citée renvoie
> au rapport d'audit sprint-11 qui l'a établie.

---

## Principe

Quatre règles gouvernent **tout** l'arbre d'appel ci-dessous. Elles sont la
forme opérationnelle du contrat fondateur « sema decides, codegen transcribes ».

1. **Tout dispatcher est total.** Un `match &expr.kind` / `&stmt.kind` /
   `HirCallTarget` énumère **chaque** variant, sans `_ =>`. Un variant ajouté au
   HIR casse la compilation de tout consommateur jusqu'à ce qu'il soit traité
   (CONV-003/028). Le dispatcher **route** ; il n'émet ni IR ni décision de forme
   (CONV-002). La seule logique tolérée dans un arm est l'extraction d'adressage
   dans la whitelist CONV-002.

2. **Un variant impossible renvoie un `internal_err` typé, jamais `_ =>` ni
   `panic!`.** Un cas que sema rejette en amont (E07xx) ou qu'une autre passe a
   éliminé est nommé explicitement et renvoie `internal_err(msg::…)` /
   `Unsupported { feature }` — bruyant et localisé, jamais silencieux
   (CONV-020/023). C'est la différence entre « inatteignable en compile propre »
   (→ `internal_err`) et « feature non livrée » (→ `Unsupported`, plafonné par
   `check_unsupported_in_codegen.sh`).

3. **Tout walker chevauche un visiteur exhaustif.** Un walk HIR passe par
   `HirVisit` / `HirVisitMut` / `walk_hir_stmt*` (exhaustifs sans wildcard), ou
   bien énumère **tous** les variants à la main avec un bras groupé *nommé* pour
   le straight-line. Un `_ =>` dans un `impl HirVisit` qui délègue une **décision
   sémantique** (join vs union de flux) — et non une simple descente — annule la
   garantie d'exhaustivité (cf. SEMA_FLOW_DEFINITE_ASSIGN F5). Le modèle est
   `axle_hir::control_flow` (énumère sans `_`).

4. **Un fait stampé se lit, ne se re-dérive jamais.** Une décision de forme
   (signedness d'index, tier mémoire, may_throw, ownership FFI, layout enum…)
   est calculée **une fois** par une passe `hir_analyses::*` qui stampe un champ
   HIR ; codegen lit le champ via `cg.current_local(id).xxx`. Le même fait
   produit deux fois (write-side ≠ read-side) est un canal de drift = miscompile
   silencieux (CONV-001/004). La règle s'étend aux **prédicats** : un layout/seuil
   partagé entre deux chemins vit dans **un seul helper** (CONV-005/007).

**Couverture du présent plan :** 2 dispatchers AST→HIR (expr / stmt côté sema),
2 dispatchers HIR→LLVM (expr / stmt côté codegen), 1 dispatcher d'appel
(`HirCallTarget`) répété des deux côtés, ~22 analyses stampantes, 5 walkers de
check de sûreté (ownership, definite-assignment, exception, async, double-await,
closeable), 3 walkers d'évasion (stack / arena / loop-arena), le sous-arbre
allocation/free (4 tiers × 3 variants de teardown), et le moteur de boucle/range.

---

## 1. Pipeline sema (ordre des passes)

`analyze_with_opts(&Program, AnalyzeOptions) -> Result<HirProgram, Vec<SemanticError>>`
délègue à `SemaPipeline::new(ast, ctx, profiler).run()`. `run()` pilote une
méthode par phase derrière **deux** gates `errors.is_empty()` : aucune phase ne
tourne sur un HIR qu'un check a déjà rejeté. L'ordre est non-négociable ; chaque
position est justifiée par un `requires(...)` qu'une étape ultérieure exige.

```
analyze_with_opts(ast, opts)
└─ SemaPipeline::new(ast, ctx, profiler).run()
   │
   ├─ STAGE 0 — Stdlib synthesis ............ lower_all_crates
   │   ├─ synthesize_prelude            (→ shared `base` view)
   │   ├─ synthesize_imports            (per crate, `use` graph)
   │   └─ synthesize_user_class_bases
   │
   ├─ STAGE 1 — Pre-passes (passes/, per crate)
   │   ├─ preregister_ids               reserve TypeId / FunctionId (write-once)
   │   │     └─ on_variable → eval_global_const   [↪ extraire en global_const.rs, SEMA_HIR_BUILDER_PIPELINE S4]
   │   ├─ preregister_signatures        fn signatures, no bodies
   │   ├─ preregister_field_layouts     base-first flattened field layout
   │   ├─ check_inheritance             E0001 (extends Exception) / E0032 (cycle)
   │   ├─ (record_exports)              workspace only
   │   ├─ lower_declarations            bodies → HIR  ◀── arbre §2
   │   ├─ freeze()                      ids.freeze(); publish next_node_id  ═╗ FREEZE
   │   ├─ synth_dtor::run               field-freeing dtors (fresh ids,     ║ write-once
   │   │                                post-freeze, before any check)      ║ barrier
   │   └─ (stamp_crate_symbols)         workspace only: link_name mangling  ═╝
   │
   ├─ [GATE 1: errors.is_empty()] ──────────────── sinon → return Err(take_errors)
   │
   ├─ STAGE 2 — Pre-check transforms (hir_passes::pipeline::run_pre_check)
   │   ├─ const_fold
   │   ├─ peephole + abs_idiom + array_idioms
   │   ├─ escape::promote_stack_allocations
   │   │     └─ chains escape::promote_arena_allocations  (OriginMap partagé)
   │   ├─ returns_owned_string::compute   ◀ run by orchestrate, hors run_all
   │   │     └─ DOIT poser son propre bit analyses_run  [SEMA_HIR_BUILDER_PIPELINE S3]
   │   └─ materialize_temps::run          hoist owned-str temps
   │
   ├─ STAGE 3 — Blocking checks + transforms entrelacés (CheckRegistry, ordre déclaré)
   │   │  requires() + assert_topological (debug) vérifie la linéarisation
   │   │
   │   ├─ ownership::check ............ E0281/E0501/E0504/E0505/E0506/E0508/E0513   ◀ arbre §4.2
   │   ├─ ⟂ refcount_balance::run ..... requires(Ownership)   RefcountInc sur alias
   │   ├─ ⟂ drop_insertion::run ....... requires(RefcountBalance)  cleanup par scope ◀ arbre §4 + §5
   │   ├─ exception_check::check ...... E0005/E0014
   │   │     └─ requires(DropInsertion)   ◀── ARÊTE À AJOUTER [SEMA_HIR_BUILDER_PIPELINE S2]
   │   │         (aujourd'hui requires()==&[] : un reorder passe l'assert et
   │   │          miscompile — un dtor synthétisé peut throw, ses cleanups
   │   │          doivent être vus par exception_check)
   │   ├─ flow::check ................. E0001/E0008/E0009/E0010/E0013              ◀ arbre §4.1
   │   ├─ return_type::check .......... E0001
   │   ├─ ⟂ return_widening::run ...... requires(ReturnType)  widen return exprs
   │   ├─ range_check::check .......... E0517/E0518
   │   ├─ double_await::check ......... E0510                                       ◀ arbre §4.3
   │   ├─ async_check::check .......... requires(DoubleAwait)  E0721-E0726/E0729
   │   ├─ closeable_check::check ...... E0511/E0014
   │   ├─ trait_conformance::check .... E0026/E0029/E0030
   │   │     └─ signature_matches DOIT comparer `throws`  [SEMA_EXCEPTION_ASYNC F-02]
   │   ├─ unsupported_features::check . E0700/E0701/E0703/E0705/E0710-E0713
   │   └─ main_present::check ......... E0001  (should_run: require_main && !stdlib)
   │
   ├─ STAGE 3.5 — ffi_string_ownership::compute   stampe HirLocal::owns_ffi_string
   │       (avant async lowering, qui cacherait `let x = <native call>`)
   │       └─ DOIT poser son bit analyses_run + ordre gardé vs returns_owned_string
   │          [SEMA_ANALYSES_STAMPED_FACTS S2-002]
   │
   ├─ [GATE 2: errors.is_empty()] ──────────────── sinon → return Err(take_errors)
   │
   ├─ STAGE 4a — Async lowering (lower_async, gated sur AnalysisMode::Codegen)
   │       └─ async_lowering::run   async fn → coroutine state machine; calls → CoroCreate
   │          [proxy `inline_trivial` → remplacer par AnalysisMode{Codegen,Editor}, S2]
   │
   ├─ STAGE 4b — Post-check transforms (run_post_check)
   │   inline_trivial → self_tail_call → strength_reduce → licm → cse → dce
   │   → uninit_alloc → monotonic_break → auto_vectorize → slot_class
   │       (ordre implicite par les `if t.x{}` ; candidat à un requires()+assert
   │        topologique comme STAGE 3 — durcissement, SEMA_HIR_BUILDER_PIPELINE note)
   │
   ├─ STAGE 5 — Analyses read-only (hir_analyses::run_all, dans cet ordre)   ◀ arbre §3
   │   may_throw · tail_call · call_effects · purity · termination · cold_fn
   │   · arena_usage · ctor_init · zero_init · loop_shape · alloc_routing
   │   · loop_arena_scope · loop_unroll · index_signedness · main_signature
   │   · tail_expr · param_abi_attrs · load_abi_attrs · inline_decision
   │   · subclass_closure · trait_vtables · template_body
   │
   └─ STAGE 6 — Debug invariants (debug builds only)
       program.assert_well_formed / assert_analyses_ran / validate_references
```

**Invariants d'ordre load-bearing (à protéger mécaniquement) :**

| Arête `requires` | Pourquoi | Statut |
|---|---|---|
| `RefcountBalance ⟶ Ownership` | le walker observe la forme utilisateur avant les `RefcountInc` | ✅ encodé |
| `DropInsertion ⟶ RefcountBalance` | drop_insertion voit les paires inc/dec équilibrées | ✅ encodé |
| `ExceptionCheck ⟶ DropInsertion` | un dtor synthétisé peut throw → ses cleanups doivent être comptés | ❌ **manquant — à ajouter** [SEMA_HIR_BUILDER_PIPELINE S2] |
| `ReturnWidening ⟶ ReturnType` | widen seulement après validation du type de retour | ✅ encodé |
| `AsyncCheck ⟶ DoubleAwait` | groupe les diagnostics de concurrence | ✅ encodé |
| `ffi_string_ownership ⟶ returns_owned_string` + ownership params | lit `f.returns_owned_string` + `p.ownership` | ⚠️ **ordre non gardé** [SEMA_ANALYSES_STAMPED_FACTS S2-002] |

---

## 2. Lowering AST→HIR (arbre de dispatch)

Point d'entrée : `lower_declarations` → `convert_expression(ctx, &Expr)` et le
lowering des statements. `convert_expression` route chaque forme d'AST vers un
lowerer focalisé qui produit un `HirExpr { kind, ty, … }`. Les familles
`HirExprKind` (14 sous-enums) sont stampées ici.

```
convert_expression(ctx, expr)              [LowerCtx = contexte porté]
│
├─ Littéraux ........... Int/Float/Bool/Char/Null/String → leaves::* (make_expr)
├─ Local / Param ...... resolve via scope → HirExprKind::Local(LocalId)/Param
├─ Identifiant .......... ident_target → {Local, Param, Global, Function, Import}
├─ Binaire ............. arith / bit / cmp / logic / null-coalesce → ops familles
├─ Unaire .............. neg / not / addr-of(&) / deref(*)  (E0707 hors unsafe)
├─ Ternaire / If-expr .. ctrl::diamond  (LUB des branches)
├─ Block-expr .......... convert_block → tail = result
├─ Cast ............... casts (stampe CastKind)
├─ Index .............. mem::index  (bounds → E0293/E0294, stampe idx pré-shape)
├─ Field / SafeField .. access_grp  (stampe field index)
├─ ArrayInit/Repeat .... aggregates  (N == elements.len())
├─ StructInit ......... aggregates  (champs base-first)
├─ TupleInit/Access .... aggregates
├─ Match-expr .......... ctrl::match_expr   ◀── arbre §2-bis (pattern lowering)
├─ Match-type ......... ctrl::match_type   (résolu compile-time, jamais codegen)
├─ New / Allocation .... mem::allocation  (AllocShape → Heap/Stack/Arena/Shared)
├─ Lambda ............. expr::lambda  (capture; rejeté codegen E0700 si résiduel)
├─ Spawn / Await ....... dispatch::concurrency
└─ Call ............... ╴╴╴╴╴╴╴╴ dispatch::calls ╴╴╴╴╴╴╴╴►  ARBRE D'APPEL ci-dessous
```

### Arbre d'appel sema — `dispatch::calls`

```
convert_call(ctx, callee_expr, args, span)
│
├─ free_function::function_call         callee = identifiant nu
│   ├─ ident_target → IdentTarget::{ Function(fid) | Builtin | Import }
│   ├─ build_function_call → check_call_signature → HirCallExpr{ target: Function }
│   └─ resolve_return_type   ⚠ 6 bras sur 8 inatteignables [SEMA_EXPR_CALL_DISPATCH S4]
│
├─ free_function::scoped_path_call      callee = `Type::name(...)`  (forme ::)
│   └─ static_identifier_call / static_method_call
│
├─ method::method_call                  callee = `recv.name(...)`
│   ├─ receiver = convert_expression(object)         (effets de bord !)
│   ├─ user_hir_args = args.map(convert_expression)  ◀ converti UNE fois
│   ├─ resolution = resolve_overload(...).or_else(resolve_method)
│   │   ├─ None  ⟶ err(method_not_found)
│   │   │          ❌ NE PAS re-walker args  [SEMA_EXPR_CALL_DISPATCH S2:185]
│   │   │             (double diagnostic + inflation NodeId — bug actuel)
│   │   └─ Some(class, method_id, fn_id)
│   ├─ is_static = fn.kind.is_static_method()
│   │   ├─ static  ⟶ prelim_args = user_hir_args      (PAS de This synthétique, CONV-012)
│   │   │            ⚠ effet de bord du `receiver` perdu pour value.staticMethod()
│   │   │              [SEMA_EXPR_CALL_DISPATCH S2:43] → rejeter ou séquencer
│   │   └─ instance ⟶ prelim_args = [receiver] ++ user_hir_args
│   ├─ subst = method_substitution(receiver_class_id)
│   │            ⚠ composer le long de base_chain pour méthode héritée [S2:197]
│   ├─ check_call_signature_subst(fn_id, prelim_args, subst)
│   │            ⚠ doit intégrer l'élargissement numérique (i32→i64) [S2:108]
│   │              sinon mauvaise surcharge / mauvais diagnostic
│   └─ HirCallExpr{ target: Method }
│
├─ method::static_method_call           `Type::method(...)` → desugar new+method
│   └─ (même queue que method_call ; subst ABSENTE → unifier) [S3:394]
│
├─ trait_dispatch::trait_method_call    receiver typé trait
│   └─ check_contract_args   ⚠ span d'arité = site d'appel, pas contract.span [S3:139]
│
├─ primitives / safe_method / shared_call / weak_call / task_methods (intrinsèques)
│
└─ vector_builtins → HirCallTarget::VectorBuiltin   (hors scope)

▶ CORRECTION STRUCTURANTE [SEMA_EXPR_CALL_DISPATCH S3] : extraire
  finish_method_call(ctx, defining_class, method_id, fn_id, receiver_class_id,
                     receiver: ReceiverSource, user_args, span, method_span)
  avec  enum ReceiverSource { Value(HirExpr), SynthAlloc(TypeId) }.
  method_call et static_method_call ne gardent que la résolution amont + le choix
  de ReceiverSource ; la subst, le bras None (sans re-walk), et la construction
  HirCallExpr deviennent uniques → ferme S2:185, S2:384, S3:394 d'un coup.
```

### §2-bis — Lowering des patterns (`ctrl::match_expr` → `pattern_lower`)

```
match_expr::convert(ctx, scrutinee, arms)
├─ scrutinee_ty = convert_expression(scrutinee).ty
├─ pour chaque arm : pattern_lower::convert_pattern(ctx, pat, scrutinee_ty, span)
│   ├─ Binding(name) ─ const_value_ref? → IntRange/const-eq sinon HirPattern::Binding
│   │     ⚠ variant nu `Red` tombe ici en catch-all [SEMA_MATCH_PATTERN F2]
│   │       → si peel_user_id(scrutinee_ty) est enum & name∈variants
│   │         router vers convert_variant_pattern
│   ├─ Variant(Enum::V(x)) → convert_variant_pattern → bind_payload_locals
│   │     └─ field_ty = field_tys.get(i)  (zip, pas index brut) [F8]
│   ├─ Struct{f:p} → convert_struct_pattern
│   ├─ Or(a|b) → convert_or_pattern
│   │     ❌ garde anti-binding superficielle [SEMA_MATCH_PATTERN F1, S2→S1]
│   │       → pattern_binds(&HirPattern) RÉCURSIF (EnumVariant.bindings, Struct, Or)
│   │         avant bind_payload_locals (sinon HirLocal poussé sur chemin Unsupported)
│   ├─ IntRange(lo..hi) → convert_range_pattern
│   └─ Float/String literal → HirPattern::Unsupported (codegen ne matche pas)
├─ exhaustivité : verdict typé { Exhaustive | MissingEnum(Vec) | Unknown }
│     (unifier pattern_is_irrefutable / collect_covered_variants /
│      collect_bool_literals via fold_or) [F9]
└─ type du match = premier arm NON-Error (pas arms[0]) → LUB à terme [F3]
```

---

## 3. Producteurs de faits stampés

Chaque analyse a une **entrée**, un **champ stampé** (la seule écriture), et un
**consommateur** unique-ou-multiple côté codegen. Toutes posent leur bit
`analyses_run` **dans** `compute()/run()` (le couplage travail↔attestation est la
SSOT — cf. les deux qui ne le font pas, SEMA_HIR_BUILDER_PIPELINE S3).

| Analyse | Entrée(s) | Champ stampé | Consommateur codegen |
|---|---|---|---|
| `index_signedness` | écritures/AddrOf sur locals (HirVisitMut) | `HirIndexExpr.idx_signedness`, `HirRangeBinary.signedness` | `mem::index::gep` (zext vs sext) ; `loops::range` (ULT/SLT **et** nuw) |
| `may_throw` | graphe d'appel inverse (worklist O(N+E)) | `HirProgram.may_throw` + miroir `HirFunction.may_throw` | poll post-call `exceptions::emit_post_call_unwind_check` |
| `ffi_string_ownership` | `let s=native()` + escape value-flow | `HirLocal.owns_ffi_string` | `functions::emit_body` (axle_string_free au scope-exit) |
| `returns_owned_string` | tail/return d'un owned str | `HirFunction.returns_owned_string` | consommé par ffi_string_ownership (chaînage) |
| `alloc_routing` | taille const + tier (escape) | `HirAllocStrategy` sur MallocArray/ArrayRepeat/HeapAlloc | `mem::malloc_array::emit_buffer_alloc`, `aggregates::array::alloc` |
| `escape::promote_stack` | EscapeCollector (positions d'évasion) | `HeapAlloc → StackAlloc` | `alloc::stack` |
| `escape::promote_arena` | FrameWalker + fixpoint (OriginMap) | `HeapAlloc → ArenaAlloc` (garde `.ty=HeapOwned`) | `alloc::arena_inline` |
| `loop_arena_scope` | qualif boucle + détection évasion | `arena_per_iteration` | `loops::HirLoopBuilder` (mark/reset_to_mark) |
| `loop_unroll` | trip-count, scatter strié, accès random | `unroll_directive` | métadonnée LLVM `loops::metadata` |
| `call_effects` | position tail | `HirCallExpr.effect` | `calls::lower_call` (qualifier `tail`) |
| `subclass_closure` | graphe `extends` | `HirProgram.subclass_closure` | `exceptions/dispatch` (catch_closure) |
| `trait_vtables` | conformance closure | `HirProgram.trait_vtables[(trait,class)]` | `trait_dispatch::lower` (switch par tag) |
| `param_abi_attrs` / `load_abi_attrs` | nullabilité, readonly | attrs ABI sur params / `HirFieldExpr.load_attrs`, `HirLocal.load_nonnull` | `functions::declare`, `leaves/locals` (!nonnull) |
| `purity`/`termination`/`cold_fn` | corps fn | flags fn | `functions::declare` (`memory()`,`willreturn`,`cold`) |
| `ctor_init`/`zero_init` | écriture exhaustive des champs | `requires_zero_init`, `ctor_inits_all` | `alloc::heap` (needs_zero_init) |

**Le helper canonique unique d'alias/escape-peeling.** Aujourd'hui dispersé en
≥4 pèleurs divergents (`peel_to_local` Local/Cast ; `resolve_pure_shared_source`
Local/Cast/Field/SafeField/Index/Deref ; `OriginMap::resolve` ; `alias_source_local`).
La divergence **est** la racine de SEMA_DROP_INSERTION_REFCOUNT F1 (double-free
potentiel : `let b = obj.buf` non reconnu comme alias single-owner) et de
SEMA_ESCAPE_ARENA F1 (UAF : qualif par `kind` ArenaAlloc mais évasion par `type`
ArenaRef). **Cible :** un classifieur d'origine partagé que toutes les passes
appellent, décidant l'arène par **origine** (`OriginMap`/kind) et non par type, et
énumérant les positions d'évasion via le **même** `for_each_branch` (collector et
arena/escape le partagent déjà ; loop_arena_scope ne l'utilise pas → S2-01).

```
                  ┌─────────────────────────────────────────┐
escape (stack) ───┤                                         │
escape (arena) ───┤  EscapePositions (énumération unique)   ├── for_each_branch
loop_arena_scope ─┤  + AliasOrigin (peeling unique)         │   (branches cond.)
drop_insertion ───┤  + is_strong_refcounted() (prédicat)    │
refcount_balance ─┤                                         │   ◀── helper canonique
ffi_string_own. ──┤  + MethodResolution (class,m)→FunctionId│       (architecture
may_throw ────────┘                                         │        synthesis)
                  └─────────────────────────────────────────┘
```

**`HirType::is_strong_refcounted()`** (prédicat unique HeapShared | Nullable<HeapShared>)
ferme le canal de drift inc/dec triplé entre `refcount_balance`, `handle_stmt`,
`emit_dec` [SEMA_DROP_INSERTION_REFCOUNT F2/D1] — sinon un nouveau wrapper
shared-like d'un seul côté = double-free ou fuite, sans watchdog.

---

## 4. Checks de sûreté — visiteurs totaux

Chaque check est un visiteur **sans wildcard décisionnel** : tout nœud de flot de
contrôle (If/Match/Ternary/TryCatch/ShortCircuit/Loops, incl. for-init/update) a
un bras de visite/join dédié. Le modèle d'exhaustivité est
`axle_hir::control_flow::stmt_terminates` (énumère tous les variants).

### 4.1 Definite-assignment (`flow::definite_assignment`)

Dataflow forward ; `join` = **intersection** des survivants. Le contrat : ne
fire (E0010) que sur une lecture non-initialisée sur **tout** chemin. La direction
dangereuse est le **faux négatif** (lecture uninit ratée → ICE codegen sur un
`Direct`, ou lecture d'alloca uninit).

```
DefiniteAssignment::visit_stmt(stmt)        ◀── ÉNUMÉRER, supprimer les 2 `_ =>`
│                                               [SEMA_FLOW_DEFINITE_ASSIGN F5]
├─ VariableDecl(v) ......... init ? mark_assigned(local)
├─ If(i) .................. run_branch(then) ; run_branch(else) ; join
│     └─ arm_leaves_join(b) = block_terminates(b) || break/continue terminal  [F3]
│        (sinon E0010 faux positif sur `if{x=1}else{continue}; return x`)
├─ While/DoWhile/ForLoop/ForOf  body en run_branch (corps conditionnel)
│     └─ ForLoop : visiter init (1×) + replay update avec le corps
├─ Match(m) ............... run_branch par arm ; join          ◀ DÉJÀ correct
├─ TryCatch(tc) ........... ◀── BRAS DÉDIÉ À AJOUTER  [F1, S1]
│     ├─ try-state (si !block_terminates)
│     ├─ chaque catch joué depuis l'état PRÉ-try (throw peut précéder l'assign)
│     ├─ finally filé tout droit (tous chemins)
│     └─ conservatif sûr : ne pas faire survivre les affectations du try au join
├─ Defer(d) ............... ◀── visiter le corps en LECTURE seule sur copie jetée [F4]
│     (Defer(_)=>{} rate une lecture uninit uniquement-dans-defer)
└─ <straight-line nommés> . VariableDecl-less stmts → walk_hir_stmt(self, stmt)
      (Free, drops, Block, Synchronized, TryResources, SuperCall, ArrayFill/Copy…)

DefiniteAssignment::visit_expr(expr)        ◀── ÉNUMÉRER, supprimer le `_ =>`
├─ Ternary ................ run_branch(then/else) ; join     ◀ DÉJÀ correct
├─ Match/MatchType ........ run_branch par arm ; join        ◀ DÉJÀ correct
├─ Assign(lv,rhs) ......... visit rhs ; define_or_descend(lv)
├─ LogicBinary(&&,||) ..... ◀── BRAS DÉDIÉ  [F2, S1]
│     LHS tout droit ; RHS en run_branch ; join({pré-RHS, post-RHS})
├─ NullCoalesce(??) ....... ◀── BRAS DÉDIÉ  [F2, S1]
│     LHS tout droit ; RHS en run_branch (évalué seulement si LHS null) ; join
└─ <straight-line> ........ walk_hir_expr(self, expr)

Pré-passes : UninitDeclScan (bare decls), AddrTakenScan (AddrOf(Local) → untrack)
  ⚠ étendre AddrTakenScan à la prise d'adresse implicite mut/borrowed, ou
    s'appuyer sur l'escape analysis  [F6, à confirmer surface langage]
```

### 4.2 Ownership / borrow (`ownership::check` + `ownership::flow` lattice)

```
ownership::check → ownership::flow (vraie lattice meet, flow-lattice.md)
├─ suit les MOVES (consume / transfer), pas les scalaires uninit (§4.1)
├─ chaque sortie de scope : E0501/E0504/E0505/E0506/E0508/E0513
└─ feed refcount_balance + drop_insertion (qui voient la forme user)
```

### 4.3 Exception / async / double-await / closeable

```
exception_check::check(fn)                  coverage id-based (TypeId), pas name-based
│                                            [doc F-04 à corriger : "name-based" périmé]
├─ check_callee_throws : pour chaque thrown, thrown_chains → (ids, names) UN passage
│     [F-05/D-01 : fusionner thrown_id_chain + thrown_name_chain]
├─ HirCallTarget::TraitMethod => ◀ AUJOURD'HUI None → throws du contrat jamais vérifiés
│     [F-03, S2] → callee_throws lit trait.method.throws (pas de vtable, sur la déf)
├─ check_throw : type_is_throwable (renommer should_check_throwability) [F-09]
└─ is_checked (name-based) ne gate QUE le chemin stdlib lenient

async_check::check(fn)                       walk_hir_stmt (couvre les 4 sous-nœuds for)
├─ E0721 await-in-loop, E0726 async-sans-await
│     └─ fusionner block_has_suspension dans AsyncRules (1 passe, pas 2) [F-06]
└─ handle_type_is_portable ⟷ codegen widen/narrow (lien mécanique manquant) [F-08]

double_await::check(fn)                      replay 2-passes du corps de boucle
├─ ForLoop(fl) => ◀ visite condition + body MAIS rate init & update  [F-01, S2]
│     → visiter fl.init (1×) + replay (body + fl.update) ×2
└─ dedup (TaskKey, span) : invariant du replay [F-07]

closeable_check::check                       scan structurel (E0511/E0014)
└─ HashMap<LocalId,_> (newtype, pas u32 brut) [F-08 CONV-016]
```

---

## 5. Codegen HIR→LLVM (arbre de dispatch)

`ProgramCodegen::compile(hir)` : Pass 1 declare_types (topo) → Pass 2
declare_functions (+ freeze `mcg.functions`) → Pass 3 emit_body. Pass 3 dispatche
le corps via les deux dispatchers exhaustifs.

### 5.1 `stmt::dispatcher::lower` — routeur pur (zéro IR, zéro logique)

```
lower_block(cg, block)                       walks block.stmts, stop si terminé
└─ lower(cg, stmt)  match &stmt.kind {
   ├─ Return(o) .............. return_stmt::lower_return
   ├─ Expression(e) ......... expr::lower  (valeur jetée — corriger commentaire [DISPATCH S4])
   ├─ VariableDecl(v) ....... var_decl::lower_variable_decl
   ├─ If(i) ................. if_stmt::lower_if           (branch_if_live garde le BB)
   ├─ While/DoWhile ......... loops::lower_while / lower_do_while
   ├─ Break/Continue ........ break_continue::*           (cleanup depth snapshot)
   ├─ Block(b) .............. lower_block (recurse)
   ├─ ForLoop(fl) ........... loops::lower_for_loop       ─┐ HirLoopBuilder
   ├─ ForOf(range) .......... loops::for_of_range         ─┘ (2 moteurs — converger §5.4)
   ├─ Throw(t) .............. exceptions::lower_throw
   ├─ Free / FreeArray ...... alloc::free / array_free    ─┐
   ├─ DropOwnedObject ....... free_stmt::lower_drop_owned ─┤ teardown §5.3
   ├─ DropArray ............. free_stmt::lower_drop_array ─┤
   ├─ DropEnumPayload ....... drop_enum::*                ─┤
   ├─ StringFree/MutexDestroy/StackDtor  cleanup::*       ─┘
   ├─ TryCatch .............. exceptions::lower_try_catch
   ├─ Synchronized .......... synchronized::lower
   ├─ Defer(inner) .......... push defer_stack            (émet 0 IR)
   ├─ SuperCall ............. super_call::lower
   ├─ ArrayFill/ArrayCopy ... loops::lower_array_fill/copy
   ├─ NestedItem(Function) .. no-op (corps remonté)
   ├─ TryResources(_) ....... internal_err  (sema E0703)        ◀ impossible→typé
   ├─ NestedItem(Type) ...... internal_err  (sema E0705)        ◀ impossible→typé
   └─ Error ................. internal_err                       ◀ impossible→typé
   }
```

### 5.2 `expr::dispatcher::lower` — routeur pur

```
lower(cg, expr)  match &expr.kind {
   ├─ Littéraux/String/Local/Param/Global ... leaves::*
   ├─ ArithBinary/BitBinary/Unary ........... ops::arith/bit/unary
   │     └─ BitOp::Shr→ashr, Ushr→lshr (champ stampé, jamais re-dérivé)
   ├─ CmpBinary ............................. ops::cmp (lit unified_ty)
   ├─ LogicBinary ........................... logic::logic (court-circuit)
   ├─ Call(c) ............................... calls::lower_call (lit c.effect)  ▼ §5.2-bis
   ├─ Assign/Compound/IncDec/AddrOf/Deref ... assignment::*  (whitelist match lvalue)
   ├─ Ternary/If ............................ control::lower_diamond
   ├─ Block(b) .............................. control::block_expr
   ├─ NullCoalesce .......................... control::null_coalesce (coerce rhs→result_ty)
   ├─ Cast(c) ............................... casts::lower (lit c.kind ; Downcast→Unsupported)
   ├─ TupleInit/TupleAccess ................. aggregates::tuple_*
   ├─ ArrayInit/ArrayRepeat ................. aggregates::array_* (lit strategy)
   ├─ This .................................. aggregates::this_expr
   ├─ ScopedPath/EnumCtor ................... aggregates::scoped_path/enum_ctor
   │     └─ variant_payload_struct() PARTAGÉ avec match_enum  ◀ [AGGREGATES S2-001]
   │        (sinon offset GEP payload peut driver write≠read → corruption enum)
   ├─ Field/SafeField ...................... mem::field/safe_field (lit load_attrs)
   ├─ Index(i) ............................. mem::index (lit idx_signedness, check)
   │     └─ Checked perdu pour Param const-count [MEM_INDEX S2-002] → static_buf_count sur HirParameter
   ├─ StructInit(s) ........................ mem::struct_init
   ├─ HeapAlloc/StackAlloc/ArenaAlloc/SharedAlloc  allocation::*
   ├─ MallocArray(m) ....................... mem::malloc_array (lit strategy, runtime_check)  ▼ §5.3
   ├─ RefcountInc/RefcountDec .............. refcount::*
   ├─ ShareOwned/TryUnwrapShared/Downgrade/UpgradeWeak/WeakDec  transitions::emit_*
   ├─ RangeBinary(r) ....................... range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, &expr.ty)
   │     ◀── DÉPLACER range_elem().ok_or_else dans le lowerer  [DISPATCH S3]
   │         (le dispatcher doit rester routeur pur — arm de 9 lignes anormal)
   ├─ StringConcat ......................... strings::string_concat
   ├─ Spawn/Await/AwaitTimeout/CoroCreate/TaskIsAlive/FutureIsDone  concurrency::*
   ├─ AsyncBlock ........................... stubs::async_block  internal_err (E0701)   ◀ impossible
   ├─ TypeCheck(t) ......................... rtti::type_check  (!is = LogicalNot)
   ├─ Match(m) ............................. match_expr::match_expr
   │     └─ corps de bras : coerce_numeric vers result_ty ?  [LOOPS_MATCH S2-001 à trancher]
   ├─ MatchType(_) ......................... internal_err  (résolu par sema)            ◀ impossible
   ├─ Lambda(_) ............................ stubs::lambda  internal_err (E0700)        ◀ impossible
   └─ Error ................................ internal_err                                ◀ impossible
   }
```

### §5.2-bis — Arbre d'appel codegen — `calls::lower_call` (`HirCallTarget`, total)

```
lower_call(cg, call)  match call.target {
├─ Function(fid)
│   ├─ callee.intrinsic == Some(kind) ⟶ ops::float_intrinsic (@llvm.<op>.f64)   [lit champ]
│   └─ sinon ⟶ call direct + tail si call.effect (lit champ, jamais re-dérivé)
├─ Builtin(id) ⟶ builtins::lower_builtin_call  (match Builtin exhaustif, name_for)
│     └─ bits: cttz/ctlz/popcnt/bswap/rotl/rotr → intrinsèque LLVM unique
├─ VectorBuiltin ⟶ simd::lower
├─ Method ⟶ appel concret (récepteur en tête)
├─ TraitMethod{trait,method_index} ⟶ trait_dispatch::lower
│     ├─ load rtti_tag (i32 @offset 0) → switch par TypeId.0 trié
│     ├─ case → FunctionId de trait_vtables[(trait,class)][method_index]
│     ├─ default ⟶ emit_panic_msg(TRAIT_DISPATCH_NO_MATCH) + unreachable  (jamais bare)
│     ├─ table vide ⟶ internal_err(NO_IMPLEMENTORS)                        ◀ impossible
│     └─ receiver non-ptr ⟶ internal_err(RECEIVER_NOT_PTR)                 ◀ impossible
└─ Import ⟶ Unsupported { feature }  (sema devrait résoudre au merge)
}
```

### 5.3 Sous-arbre mémoire — alloc / free (tier → (allocator, deallocator))

Le défaut central (CODEGEN_ALLOC_TIERS) : **trois** variants de teardown aux
capacités disjointes, aucun ne fait *à la fois* free tier-correct **et** cleanup
par élément. Et `emit_buffer_alloc` **collapse** 6 tiers non-huge vers libc malloc.

```
                         RÉSOLVEUR DE TIER UNIQUE (à introduire)
       ┌──────────────────────────────────────────────────────────────┐
       │ resolve_tier(strategy: HirAllocStrategy)                       │
       │   -> Result<(Allocator, Deallocator), CodegenError>            │
       │   LibcMalloc   → (malloc,       libc_free)                      │
       │   LibcCalloc   → (calloc,       libc_free)                      │
       │   HugeAlloc    → (huge_alloc,   huge_free(base, size))          │
       │   HugeCalloc   → (huge_calloc,  huge_free)                      │
       │   SharedAlloc  → (shared_alloc, shared_free/refcount)           │
       │   ArenaBump    → (arena_bump,   <none: arena reset>)            │
       │   StackAlloca  → (entry_alloca, <none>)                         │
       │   StdlibFfiHandle → (ffi_new,   ffi_close)                      │
       │   <tier impossible au site dynamique> → internal_err(unexpected_tier)│
       └──────────────────────────────────────────────────────────────┘
                 ▲                                   ▲
   ALLOCATION    │                                   │   TEARDOWN
   ┌─────────────┴───────────┐         ┌─────────────┴──────────────────────┐
   mem::malloc_array          │         emit_buffer_free(cg, base, free_size) │ ◀ helper unique
   ::emit_buffer_alloc        │         (tier-correct, lit free_size stampé)  │
   ◀ rejeter tiers impossibles│         ┌──────────────────────────────────┐ │
     par internal_err, ne PAS │         │ Free          : buffer + 0 élément │ │
     collapse  [MEM_INDEX     │         │ FreeArray     : élément-walk + ◀── │ │ free_size
       S2-001]                │         │                 buffer (tier!)     │ │ discriminator
   aggregates::array::alloc   │         │ DropArray     : buffer tier-correct│ │ À AJOUTER
   ::malloc_array_buffer      │         │                 + 0 élément        │ │ sur FreeArray
   ◀ fallback dyn lit `tier`, │         └──────────────────────────────────┘ │ [ALLOC S2-001]
     internal_err si Huge     │         emit_element_walk :                    │
     [AGGREGATES S2-003]      │           i_slot = build_ENTRY_alloca  ◀──     │ [ALLOC S1-002]
                              │           (jamais build_alloca dans une boucle │
                              │            → stack overflow)                    │
                              │         emit_refcount_dec_with_drop(cg,ptr,cls) │ ◀ helper unique
                              │           dec → icmp eq %rc,1 → dtor+free / end │ [ALLOC S2-002]
                              │           (sentinelle 1 = REFCOUNT_LAST_DROP)   │ 3 copies → 1
                              └────────────────────────────────────────────────┘

   Huge munmap : free_size DOIT inclure ARRAY_HEADER_SIZE quand has_header
                 (base = ptr-16 ; size payload-only → unmap court d'1 page) [ALLOC S1-003]
```

### 5.4 Boucle / range — induction signedness-correcte

```
loops::HirLoopBuilder::build  (while/do-while/for classique)
├─ push_loop_context(continue_bb, break_bb, arena_mark)   ◀ helper unique (4 depths) [LOOPS S3-001]
├─ arena_per_iteration ? emit_arena_mark … emit_arena_reset_to_mark
└─ latch + attach_loop_metadata

loops::for_of_range  (for x of lo..hi)
├─ induction en phi SSA (pas d'alloca — sema marque Const)
├─ build_induction_inc :
│     add nsw  (toujours valide sous hi<TYPE_MAX)
│     add nuw  ◀── SEULEMENT si both_bounds_nonneg  [LOOPS_MATCH S1-001]
│       (sinon `for i of -1..2` : add nuw (-1),1 = poison → branch sur poison = UB)
├─ emit_range_compare : (inclusive, both_bounds_nonneg) → ULE/SLE/ULT/SLT
│     ◀ la comparaison honore déjà le signe ; l'incrément DOIT l'honorer aussi
└─ arena_per_iteration : aujourd'hui forcé None ; si sema le stampe true sur ForOf
      ⟶ internal_err (échec bruyant > fuite silencieuse) [LOOPS_MATCH S2-002]
      cible long terme : converger for_of_range vers HirLoopBuilder

loops::dispatch for-of non-range : énumère TOUS les HirType (pas de `_`) → nouveau
      type itérable casse la compilation  ✅ déjà conforme
```

---

## 6. Tableau de couverture des cas

| Dispatcher / Walker | Variants / cas | Fonction de traitement (bien nommée) | Impossible → internal_err ? | Réf. gap |
|---|---|---|---|---|
| `convert_call` (sema) | free / scoped / method / static / trait / intrinsics | `function_call`/`static_method_call`/`finish_method_call` | err typée (method_not_found) | EXPR_CALL S2/S3 |
| `convert_pattern` (sema) | Binding/Variant/Struct/Or/IntRange/literal | `convert_*_pattern` + `pattern_binds` | `Unsupported(msg)` | MATCH F1/F2 |
| `flow::definite_assignment::visit_stmt` | VarDecl/If/loops/Match/**TryCatch**/**Defer**/straight | bras dédié + `arm_leaves_join` | walk_hir_stmt nommé | FLOW F1/F3/F4/F5 |
| `flow::definite_assignment::visit_expr` | Ternary/Match/Assign/**Logic**/**NullCoalesce** | bras dédié + `run_branch`/`join` | walk_hir_expr nommé | FLOW F2/F5 |
| `exception_check` callee | Function/Method/**TraitMethod**/unresolvable | `check_callee_throws` + `thrown_chains` | `TraitMethod`→throws du contrat | EXC F-03/F-05 |
| `may_throw` call target | Function/Method/Ctor/**Import**/**Lambda**/Trait | `record_*_edge` ; Import/Lambda → taint conservateur | unresolvable=taint | ANALYSES S2-003/4 |
| `double_await::visit_stmt` | If/While/**ForLoop(init+update)**/Match | replay 2-passes + dedup | — | EXC F-01 |
| `escape` positions | Return/Throw/Call/agg/Spawn/branches | `EscapePositions` + `for_each_branch` partagé | — | ESCAPE S2-01/02 |
| `loop_arena_scope` qualif | ArenaAlloc par **origine** (pas type) | `AliasOrigin`/`OriginMap` + for_each_branch | — (UAF si type-based) | ESCAPE S1-01 |
| `stmt::dispatcher::lower` (codegen) | 26 HirStmtKind | lowerers focalisés | TryResources/NestedType/Error→internal_err | DISPATCH ✅ |
| `expr::dispatcher::lower` (codegen) | ~40 HirExprKind | lowerers focalisés | AsyncBlock/MatchType/Lambda/Error→internal_err | DISPATCH ✅ ; RangeBinary S3 |
| `calls::lower_call` (codegen) | Function/Builtin/Vector/Method/Trait/**Import** | `lower_*` ; trait switch | NO_IMPLEMENTORS/RECEIVER→internal_err ; Import→Unsupported | DISPATCH ✅ |
| `emit_buffer_alloc` tiers | 8 HirAllocStrategy | `resolve_tier` | tiers impossibles → **internal_err** (pas collapse) | MEM_INDEX S2-001 |
| `malloc_array_buffer` fallback dyn | tier lu | lire `tier`, garde | Huge en fallback → **internal_err** | AGGREGATES S2-003 |
| teardown buffer | Free/FreeArray/DropArray | `emit_buffer_free` tier-correct | — | ALLOC S2-001 |
| `build_induction_inc` | both_bounds_nonneg ? | nuw gated, nsw inconditionnel | — | LOOPS_MATCH S1-001 |
| `variant_payload_struct` | layout enum (write+read) | helper unique | — | AGGREGATES S2-001 |

---

## 7. Fonctions à (re)nommer / introduire

| Nom proposé | Rôle / contrat (une ligne) |
|---|---|
| `finish_method_call(ctx, defining_class, method_id, fn_id, recv_class, ReceiverSource, args, span, m_span)` | queue unique de dispatch méthode ; ferme le double-walk + subst absente (EXPR_CALL S3) |
| `enum ReceiverSource { Value(HirExpr), SynthAlloc(TypeId) }` | source du récepteur paramétrant `finish_method_call` (CONV-015) |
| `pattern_binds(&HirPattern) -> bool` | prédicat récursif « ce pattern lie un nom » (EnumVariant/Struct/Or) ; garde or-pattern (MATCH F1) |
| `enum_def(ctx, ty) -> Option<&[HirEnumVariant]>` | résolution enum unique + accès indexé ; dédup mod.rs/pattern_lower (MATCH F6/F7) |
| `declare_local(ctx, name, ty, mutability, span) -> LocalId` | alloue id + déclare scope + push HirLocal ; dédup binding/payload (MATCH D2) |
| `arm_leaves_join(block) -> bool` | `block_terminates || break/continue terminal` ; place près de `stmt_can_break` (FLOW F3) |
| `AliasOrigin` / classifieur d'origine unique | pèle Local/Cast/Field/…/Deref vers l'alloc d'origine ; décide arène par origine (DROP F1, ESCAPE S1-01) |
| `EscapePositions` (trait/itérateur) | énumère les positions d'évasion une fois ; chaque passe fournit son `mark` (ESCAPE S2-02) |
| `HirType::is_strong_refcounted() -> bool` | prédicat inc/dec unique (HeapShared\|Nullable<HeapShared>) ; ferme drift double-free (DROP F2) |
| `HirType::is_static_array() -> bool` | jumeau de `is_dynamic_array` ; ferme prédicat array tripliqué (MEM_INDEX S3-001) |
| `HirType::demands_value() -> bool` | `!Unit && !Error (+ fits_in_ssa)` ; SSOT de is_non_unit/is_trackable (FLOW C1) |
| `is_static_array_by_pointer(ty) -> bool` | SSOT ABI array→ptr partagé param_abi_type + lower_arg (DISPATCH S2-01) |
| `MethodResolution { method_fids, ctor_by_type }` | table (class,method)→FunctionId construite une fois ; dédup triplé (ANALYSES S3-001) |
| `thrown_chains(program, thrown) -> (Vec<TypeId>, Vec<String>)` | une passe au lieu de deux walks base-chain (EXC F-05/D-01) |
| `resolve_tier(strategy) -> Result<(Allocator, Deallocator)>` | résolveur tier→(alloc,dealloc) unique ; internal_err sur tier impossible (MEM_INDEX/ALLOC S2) |
| `emit_buffer_free(cg, base, free_size: Option<u64>)` | free tier-correct unique consommé par Free/FreeArray/DropArray (ALLOC S2-001) |
| `emit_refcount_dec_with_drop(cg, ptr, class_id)` + `emit_dec_is_last(cg, ptr)` | diamant dec-then-drop unique ; 3 copies → 1 (ALLOC S2-002) |
| `build_entry_alloca(...)` (usage à corriger dans emit_element_walk) | tout alloca dans le bloc d'entrée ; ferme le stack-overflow de boucle (ALLOC S1-002) |
| `variant_payload_struct(cg, enum_ty, variant_index) -> (StructType, Vec<BasicTypeEnum>)` | layout enum unique write+read ; ferme drift offset GEP (AGGREGATES S2-001) |
| `push_loop_context(cg, continue_bb, break_bb, arena_mark)` | snapshot des 4 profondeurs en un point ; dédup 2 moteurs (LOOPS S3-001) |
| `range_struct_ty(cg, elem_ll) -> StructType` | layout `{T,T,i1}` du Range unique (LOOPS S3-002) |
| `should_check_throwability(ty)` (renomme `type_is_throwable`) | sens corrigé : « ce type-classe doit être vérifié » (EXC F-09) |
| `mk_refcount_dec_stmt` (renomme `refcount_balance::mk_dec_stmt`) | désambiguïse l'homonyme avec emit_dec::mk_dec_stmt (DROP F9) |
| `enum AnalysisMode { Codegen, Editor }` (sur LowerCtx/AnalyzeOptions) | remplace le proxy `inline_trivial` à 3 sites (HIR_BUILDER_PIPELINE S2) |
| `effective_ctor: Option<FunctionId>` (stampé sur la type-def) | ctor hérité résolu par sema ; codegen lit au lieu de walker la base-chain (ALLOC S3-002) |
| `static_buf_count` sur `HirParameter` (miroir de HirLocal) | propage le count const à travers l'ABI ; restaure Checked sur Param (MEM_INDEX S2-002) |

---

*Fin du plan. Les corrections S1/S2 citées (FLOW F1/F2, MATCH F1, ESCAPE S1-01,
DROP F1, ALLOC S1-001/002/003, LOOPS_MATCH S1-001, MEM_INDEX S2-001) doivent
chacune être accompagnées d'un sample `compile_pass`/`compile_fail` ou d'un test
d'intégration avant landing — le corpus est le contrat exécutable (CONV-034).*
