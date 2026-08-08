# Sema — passes d'analyse et de transformation HIR : duplication, ordonnancement, faits perdus

> Ledger de reprise. Branche `enrichssment`. Tranche exclusive :
> `crates/2-sema/axle_sema/src/{hir_analyses,hir_passes,hir_shared}/**`,
> plus la couverture de test (`src/tests/**`, `tests/invariants.rs`).
> Audit **lecture seule** — aucun fichier de `crates/` n'a été modifié.

---

## Périmètre & méthode

**Ce qui est couvert.** 232 fichiers `.rs` :

| Sous-arbre | Fichiers | Lignes totales |
|---|---:|---:|
| `hir_analyses/**` | 122 | ~33 400 |
| `hir_passes/**` | 104 | ~31 700 |
| `hir_shared/**` | 6 | ~1 240 |

**Ce qui est délibérément hors tranche** (couvert par les audits frères du
même chantier) : `hir_builder/**` (lowering AST→HIR), `hir_checks/**` (les 18
checks bloquants), `axle_codegen/**`, `axle_runtime/**`, `axle_hir/**` (sauf
pour nommer les champs à créer), et le kernel `axle_sema_kernel` lui-même
(je le lis comme fournisseur d'API, je n'audite pas son implémentation).

**La question posée.** Trois axes, dans l'ordre de gravité :

1. **L'ordre** — qu'est-ce qui garantit qu'une passe voit ce que la
   précédente a stampé ? Il y a **quatre** mécanismes différents dans le
   même pipeline, dont un seul est vérifié.
2. **La duplication** — deux passes qui calculent le même fait avec deux
   arithmétiques différentes. Le danger n'est pas le coût CPU, c'est qu'une
   seule des deux soit corrigée.
3. **Les faits perdus** — ce qu'une passe *prouve* puis jette, forçant un
   consommateur en aval (codegen, ou une autre passe sema) à le redériver,
   ou pire, à s'en passer.

**Méthode.** Lecture de la totalité des tables d'ordonnancement
(`hir_analyses/schedule.rs`, `hir_passes/transforms_schedule.rs`,
`hir_builder/pipeline/{orchestrate,checks_schedule}.rs`), puis balayage
fichier par fichier pour : point fixe fait main, cap numérique, construction
de CFG, table keyée par `HirNodeId`, `_ =>` avalant une variante, fait
calculé non stampé. Recoupement systématique avec l'API réellement offerte
par `axle_sema_kernel` (`pass`, `dataflow`, `graph`, `interval`,
`relational`, `bounds`, `scope`).

**Ce que cet audit ne reprend PAS.** Le §P4 de
`.claude/roadmap/responsibility-audit.md` a déjà nommé cinq symptômes (trois
prouveurs de non-négativité, trois constructeurs de CFG, trois points fixes
faits main, l'invariance de boucle en double, `bounds::Stores::intervals`
vide). Ce document ne les recopie pas : il donne pour chacun **l'arithmétique
exacte de chaque copie**, **laquelle est correcte**, **la signature de la
formulation unique**, **le site d'écriture**, **la liste des lecteurs**, et
**le test qui échoue sans le fix**. Il ajoute par ailleurs 14 constats que le
§P4 ne couvre pas.

---

## Cartographie exhaustive (lit / écrit)

> Convention de lecture des tables : `LIT` = ce que la passe consomme sur le
> HIR (champ de nœud, table `HirProgram`, résultat d'une passe amont).
> `ÉCRIT` = ce qu'elle stampe. `—` = elle ne stampe rien (fait jeté, ou passe
> purement structurelle).

### `hir_analyses/` — le socle (hors familles numérique et relationnelle)

| Fichier | L. | Rôle | LIT | ÉCRIT |
|---|---:|---|---|---|
| `address_taken.rs` | 337 | union des 3 arêtes de référence indirecte (slot vtable / cible spawn / resume async / FnValue) | `trait_vtables`, `f.{is_async,async_frame,body}`, `resolve_call_fid`, `resolve_ctor_fid` | `program.address_taken` |
| `alloc_routing/mod.rs` | 221 | stampe `HirAllocStrategy` sur chaque site d'allocation | `f.kind` (Destructor→has_dtor), corps, `ArrayElementCleanup::classify` | `HirAllocation.strategy`, `MallocArray.{strategy,runtime_check,zero_data}`, `ArrayRepeat.{strategy,fill_byte}`, `HeapArrayInit.strategy`, `ArrayConcat.strategy` |
| `alloc_routing/strategy.rs` | 498 | classifieur pur : seuils octets → tier + plan de free | `ty.storage_size_bytes()`, `limits::{STACK_ALLOC_BYTES_MAX,HUGE_PAGE_MIN_BYTES,ARRAY_HEADER_SIZE}` | — (rend, ne stampe pas) |
| `arena_usage.rs` | 103 | un bit : le corps contient-il un `ArenaAlloc` | `f.{is_native,body}` | `HirFunction.uses_arena` |
| `call_effects.rs` | 251 | projette `tail_call_sites` + alias-freedom locale sur chaque `Call` | `tail_call_sites`, `may_throw`, `args[].ty.is_by_value_scalar()` | `HirCallExpr.effect.{tail_position,preserves_caller_locals}` |
| `call_graph.rs` | 209 | graphe d'appels + nœuds sur cycle (garde `alwaysinline`) | corps, `types`, `resolve_call_fid` | — (rend à `inline_decision`) |
| `cold_fn.rs` | 532 | fn « throw sur tout chemin » + bras `if` froid | corps, `relational::leading_fault_guard` | `program.cold_functions`, `program.cold_if_arms` |
| `ctor_init.rs` | 977 | par ctor : tous les champs écrits → skip du memset pré-ctor | `program.types` (`fields.len()`, `base`), `f.{kind,may_throw,body}` | `HirFunction.ctor_inits_all` |
| `ffi_string_ownership/mod.rs` | 1294 | locals `string` possédant un buffer FFI malloc-backé | `f.{is_native,body,locals}`, `OwnedStringFacts` | `HirLocal.owns_ffi_string`, `analyses_run.ffi_string_ownership` |
| `ffi_string_ownership/facts.rs` | 241 | snapshot côté callee (native / owned-returning / non-retaining par param) | `f.*`, `OwnershipFacts`, `captured_params_with` | — |
| `ffi_string_ownership/array_elems/mod.rs` | 248 | upgrade du cleanup d'un `string[]` prouvé propriétaire | `DropArray`/`FreeArray`, `VariableDecl.init` | `FreeArray.element_cleanup = FreeString` |
| `…/array_elems/disqualify.rs` | 264 | deny-by-default : quelles arrays perdent la marche par slot | corps (Index/Assign/ArrayLen/Call), `facts.arg_is_moved` | — |
| `hash_key_usage.rs` | 170 | preuve whole-program qu'un `hash_key` survit | corps, `HirCallTarget::Builtin` | `program.uses_hash_key` |
| `inline_decision.rs` | 426 | `InlineHint::{Always,Hint,None}` par fonction | `call_graph::recursive_functions`, `limits::INLINE_*_STMT_THRESHOLD` | `HirFunction.inline_hint` |
| `intrinsic_lowering.rs` | 106 | stampe `@llvm.<op>.f64` sur les bindings libm fidèles | `f.{is_native,link_name}` | `HirFunction.intrinsic` |
| `load_abi_attrs.rs` | 279 | `!nonnull` / `!dereferenceable` par accès champ | `expr.ty` sur Field/SafeField, `ty.is_nonnull_pointer()` | `HirFieldExpr.load_attrs.*`, `HirLocal.load_nonnull` |
| `main_signature.rs` | 65 | promotion `void main` → `i32 main` | `f` | `HirFunction.effective_return_type` |
| `may_throw.rs` | 584 | point fixe call-graph des fn pouvant propager une exception | `f.{throws,body}`, `program.types`, `stdlib_handle_classes` | `program.may_throw`, `HirFunction.may_throw` |
| `nofree.rs` | 519 | point fixe call-graph `nofree` | `purity[f].no_free`, `f.uses_arena`, corps | `program.purity[f].no_free` (raise only) |
| `param_abi_attrs.rs` | 391 | `nonnull`/`noundef`/`noalias` par paramètre | `stdlib_handle_classes`, `types`, `params[].{ty,ownership}` | `HirParameter.abi_attrs` (**reconstruit entièrement**) |
| `param_ref_attrs.rs` | 979 | `readonly`/`writeonly`/`nocapture` par paramètre | `captured_params` (partagé), corps | `HirParameter.abi_attrs.{readonly,writeonly,nocapture}` |
| `purity.rs` | 474 | classification body-locale `memory(...)` + whitelist native libm | `f.{is_native,link_name,body}` | `program.purity[f]` |
| `returns_owned_string.rs` | 298 | point fixe : fn `String` dont tout retour possède | `string_facts::native_string_fns`, `OwnershipFacts` | `HirFunction.returns_owned_string`, `analyses_run.*` |
| `rtti_layout.rs` | 270 | ensemble **négatif** : classes pouvant perdre `__type_id` | `types`, `trait_vtables`, `trait_impl_closure`, corps (`TypeCheck`) | `program.tagless_classes` |
| `shared_weak_usage.rs` | 200 | preuve whole-program « aucun `Weak<T>` » | `types` (champs), `f.*`, `HirExprKind::Downgrade` | `program.program_weak_free` |
| `subclass_closure.rs` | 112 | fermeture transitive des sous-classes d'exception | `types` (`Exception.base`) | `program.subclass_closure` |
| `tail_call.rs` | 214 | sites `return f(args)` à args scalaires | corps, `args[].ty.is_by_value_scalar()` | `program.tail_call_sites` |
| `tail_expr.rs` | 78 | le corps finit-il par une expression-queue | `f.{body.result,return_type,effective_return_type}` | `HirFunction.tail_expr_returns` |
| `template_body.rs` | 163 | corps de templates génériques non instanciés | `types` (`type_params`/`type_args`), `f.*` | `HirFunction.is_template_body` |
| `thread_locality/mod.rs` | 739 | classes `Shared<T>` ne traversant jamais un `spawn` | `OwnershipFacts` | `program.thread_local_shared_classes` |
| `thread_locality/stamp.rs` | 664 | univers des classes vues à un site refcount + stamp | corps, `call_site_unwind_cleanups`, `types` | `RefcountInc/Dec.atomicity`, `ArrayConcat.atomicity`, `ArrayElementCleanup::RefcountDec.atomicity` |
| `thread_locality/seed.rs` | 371 | seeds `escaping` (spawn + native) + fermeture sur le graphe de champs | `f.*`, `trait_vtables`, `base_chain`, `resolve_ctor_fid` | — (mute les sets) |
| `trait_box_synth.rs` | 61 | injecte une ligne de dispatch par boîte de coercion | `program.trait_box_rows` | `program.trait_vtables` (insert) |
| `trait_impl_closure.rs` | 96 | par trait, l'ensemble des implémenteurs concrets | `trait_vtables.keys()` | `program.trait_impl_closure` |
| `trait_vtables.rs` | 217 | table `(trait, classe) → [FunctionId]` | `types`, `implemented_trait_closure` | `program.trait_vtables` (clear + rebuild) |
| `zero_init.rs` | 113 | par type : faut-il un `memset(self,0)` pré-ctor | `TypeIndices`, `f[ctor].ctor_inits_all` | `program.requires_zero_init` |

### `hir_analyses/` — la famille numérique (bornes, signes, boucles)

| Fichier | L. | Rôle | LIT | ÉCRIT |
|---|---:|---|---|---|
| `index_signedness/mod.rs` | 62 | orchestre collecte nonneg + stamp | corps | `HirFunction::nonneg_locals` |
| `index_signedness/nonneg.rs` | 407 | graine `let x = <lit≥0>` / `for x of <lit≥0>..`, démoli par toute écriture | `VariableDecl`, `ForOf`, `collect_binding_writes` | — |
| `index_signedness/stamp.rs` | 169 | `IndexSignedness` sur Index/LValue::Index, `RangeSignedness` sur RangeBinary | set nonneg, `HirRangeBinary.{lo,hi}` | `idx_signedness`, `HirRangeBinary::signedness` |
| `bounds_dom.rs` | 876 | élision par dominance textuelle (`ScopeStack`, pas de CFG) | `HirLocal::static_buf_count`, kinds Index/Assign/If/Block | `BoundsCheckPolicy::Elided` |
| `bounds_dom/sig.rs` | 388 | algèbre de signature `(base, index)` + invalidation du Domset | kinds Local/Param/Self/Field, `HirCastExpr::signedness` | `BoundsCheckPolicy::Elided` (`:91`) |
| `bounds_redundancy/mod.rs` | 304 | élision `arr[i+kA]` couverte par `arr[i+kD]` dominant | `f.nonneg_locals` (`:86`), `collect_binding_writes` | `Elided` via `Scan` |
| `bounds_redundancy/scan.rs` | 515 | **construit un CFG** (`CfgGraph`) + enregistre/estampille en 2 passes | 9 `HirStmtKind`, ~12 `HirExprKind` | `Elided` (`:344`) |
| `div_guard.rs` | 385 | Div/Mod dont le diviseur est un **littéral ≥1** | `ArithBinary{op,rhs}`, `ty.is_integer()` | `program.div_guard_safe` (**écrase**) |
| `positive_range.rs` | 211 | étend `div_guard_safe` via l'intervalle prouvé `>= 1` | `program.nonneg_values` | `program.div_guard_safe` (extend) |
| `nonneg_params.rs` | 419 | seed interproc des params entiers + ré-interprétation `range` | `nonneg_values`, `address_taken`, `f.*` | `program.nonneg_values` (extend), `Elided` indirect |
| `assume_utility.rs` | 443 | filtre d'utilité des `llvm.assume` (point fixe fait main) | `functions`, `nonneg_values` | `program.assume_suppressed` |
| `scalar_signedness.rs` | 131 | `signedness` sur ArithBinary / CmpBinary / Cast | `unified_ty`, `expr.ty` | `HirArithBinary/HirCmpBinary/HirCastExpr::signedness` |
| `trip_count.rs` | 272 | trip-count par boucle (additif + délégation multiplicative) | `ForOf.iterable`, `While.{condition,body}` | `HirLoopMeta::trip_count` |
| `mul_induction.rs` | 484 | borne de trip pour `while (cap<need) cap = cap*2` | `While`, `If`, `ArithBinary(Mul)`/`BitBinary(Shl)` | — (rend à `trip_count`) |
| `loop_shape.rs` | 206 | le corps atteint-il un `continue` visant CETTE boucle | `HirStmtKind::*` (**exhaustif**) | `HirForOfStmt::has_outer_continue` |
| `loop_unroll/mod.rs` | 278 | hint source `@vectorize` + heuristiques → `LoopUnrollDirective` | `HirLoopMeta::vectorize_hint`, corps | `HirLoopMeta::unroll_directive` |
| `loop_unroll/random_access.rs` | 576 | lecture indexée `arr[v]` avec `v ≠ induction` | `Index.idx`, `LValue::Index` | — |
| `loop_unroll/strided.rs` | 230 | `arr[i] = const; i = i + s` à stride non constant | `Assign`, `LValue::Index`, `ArithBinary(Add)` | — |
| `loop_unroll/nested.rs` | 156 | boucle imbriquée dans le corps (**exhaustif**) | `HirStmtKind::*` | — |
| `loop_unroll/small_unroll.rs` | 85 | itérable `0..K`, `K ≤ SMALL_TRIP_MAX` | `HirRangeBinary` | — |
| `loop_unroll/vector_main.rs` | 98 | reconnaît la boucle principale d'`auto_vectorize` | `HirCallTarget::VectorBuiltin` | — |
| `loop_bounds_hoist/mod.rs` | 113 | hisse la garde par itération en un précheck de préheader | `f.{is_async,is_template_body}` | `bounds_prechecks` (via forof/whileloop) |
| `loop_bounds_hoist/scan.rs` | 535 | walkers partagés : faits du corps, invariance de borne, flip des gardes | `HirIndexExpr.*`, `Call/Spawn/Await/CoroCreate/AwaitTimeout` | `Elided` (`:341,356`) + `HirBoundsPrecheck` |
| `loop_bounds_hoist/whileloop.rs` | 341 | `i = L; while (i<n) { …; i = i+c }` | séquence de statements | `HirWhileStmt::bounds_prechecks` |
| `loop_bounds_hoist/forof.rs` | 154 | `for (i of L..n)`, `L` littéral ≥0, exclusif | `ForOf`, `RangeBinary` | `HirForOfStmt::bounds_prechecks` |
| `loop_bounds_hoist/keys.rs` | 175 | identité de place (`ArrayKey`) + invalidation | kinds Local/Param/Field/Self/Cast | — |
| `loop_invariant_divisor.rs` | 235 | Div/Mod i64 à diviseur loop-invariant (magic multiply) | `AddrOf`, `ArithBinary`, statements de boucle | `program.loop_invariant_divisors` |
| `loop_arena_scope/mod.rs` | 996 | corps de boucle dont les allocs arena ne survivent pas | `HirStmtKind::*` (**exhaustif**), `ArenaAlloc`, `ArenaRef` | `HirLoopMeta::arena_per_iteration` |
| `loop_arena_scope/checker.rs` | 248 | checker d'échappement (**60+ variantes énumérées**) | `HirExprKind::*` | — (un booléen remonte) |
| `len_source.rs` | 165 | `Const(n)` si le local n'est jamais re-lié, `Header` sinon | `static_buf_count`, `written_locals` | `HirIndexExpr::len_source` |
| `buf_count.rs` | 60 | supprime `static_buf_count` sur tout local re-lié | `static_buf_count`, `written_locals` | `HirLocal::static_buf_count = None` |
| `termination/mod.rs` | 430 | terminaison / progrès via point fixe (kernel `grow_fixpoint`) | `functions`, `types`, `HirCallTarget::*` | `program.termination` |
| `termination/counted_for.rs` | 244 | preuve du `for` compté borné | `ForLoop.*`, `CmpBinary` | — |
| `termination/loop_class.rs` | 80 | classe un `HirStmtKind` (**exhaustif = tripwire**) | `HirStmtKind::*` | — |
| `termination/call_edges.rs` | 62 | arêtes d'appel implicites (ctor/dtor) → `FunctionId` | `functions`, `types` | — |

### `hir_analyses/relational/**` — le domaine de zones (34 fichiers, ~5 900 l.)

| Fichier | L. | Rôle | ÉCRIT |
|---|---:|---|---|
| `mod.rs` | 535 | orchestrateur 5 phases (invariants → units → fixpoint global → solve → stamp) | `discharged_faults` (`:172`), `call_interface_facts` (`:176`), `Elided` (`:208`) |
| `cfg.rs` + `cfg/{expr,stmt,shape}.rs` | 449+167+162+99 | constructeur CFG-contraintes sur `CfgGraph` kernel + assume-nodes polarisés | `Elided` (`cfg/expr.rs:100`) |
| `cfg_types.rs` | 106 | modèle de données du nœud CFG (`Payload`, `CallSiteRec`) | — |
| `flow.rs` | 398 | dataflow forward *must* : kills, meet+pinning, widening retardé | — |
| `decompose.rs` | 482 | condition HIR → contraintes de différence | — |
| `extract.rs` | 560 | extraction de formes (index affine, cible de store, alias de `self`) | — |
| `terms.rs` / `interface.rs` / `seed.rs` / `record.rs` / `place_inv.rs` / `units.rs` | 242/188/97/80/28/201 | vocabulaire, espace de clés canonique, seeds, unité d'analyse | — |
| `consume.rs` / `grow.rs` / `grow_precondition.rs` | 124/346/369 | seeds d'entrée, transfer de croissance, décharge de précondition | — |
| `invariant.rs` / `invariant_solve.rs` / `positivity.rs` / `class_invariant.rs` | 392/133/411/74 | invariants de classe : inférence, solve, tier `cap≥1`, publication | `class_invariants` (`class_invariant.rs:33`) |
| `whole_program.rs` + `{keys,propose,sites}.rs` | 420+113+259+115 | le plus grand point fixe global, budget, filtre de coût | — |
| `size_effect/{mod,derive}.rs` / `size_ctx.rs` | 334+350/326 | résumés d'effet de taille + pont HIR ↔ `ContainerSize` | — |
| `interproc_fault/{mod,call_site}.rs` | 321+171 | faits d'entrée interprocéduraux | — |
| `fault_lower/{mod,guard,kill,recognise,splice,write}.rs` | 412+174+123+372+78+301 | **réécriture** : retarge les appels dont la faute est déchargée | réécrit les corps ; **vide `discharged_faults`** ; `Elided` (`write.rs:295`) |
| `accessor_stamp.rs` | 86 | reconnaît la forme accesseur et la stampe | `f.accessor` (`:42`), `analyses_run.accessor_shape` (`:45`) |
| `fault_summary.rs` / `external_write.rs` / `field_mutation.rs` / `trace.rs` / `nonneg.rs` | 105/89/126/142/334 | garde de faute, stores hors classe, rebinds de champ, tracing, point fixe nonneg | — |

### `hir_analyses/range/**`

| Fichier | L. | Rôle | ÉCRIT |
|---|---:|---|---|
| `mod.rs` | 642 | entrée : `RangeCtx` par fonction, lance l'interp, agrège les nonneg | `program.nonneg_values` (`:182`) |
| `interp.rs` | 492 | interpréteur structuré, join des `if`, fixpoint de boucle avec widening | — |
| `eval.rs` | 572 | évaluateur d'expression, élide le check d'index, marque les nonneg | `BoundsCheckPolicy::Elided` (`:444`), `RangeCtx::nonneg` |
| `eval_pure.rs` / `env.rs` / `tyrange.rs` | 350/541/211 | évaluateur read-only, environnement `MapLattice`, algèbre de type | — |

### `hir_passes/` — la famille mémoire / ownership

| Fichier | L. | Rôle | ÉCRIT |
|---|---:|---|---|
| `escape/mod.rs` | 149 | orchestre stack→owned_stack→arena + `peel_escape_receiver` | — |
| `escape/collector/mod.rs` | 249 | état + règles du walk d'échappement pile ; **le point fixe `seal`** | — |
| `escape/collector/walk.rs` | 335 | descente **exhaustive** : où un `HeapAlloc`/`Closure` échappe | — |
| `escape/arena/mod.rs` | 683 (code 96) | promeut en `ArenaAlloc` ce qui n'échappe pas la frame | — |
| `escape/arena/escape.rs` | 600 (**0 test**) | `FrameWalker` : échappement frame + graphe conteneur→enfant + `propagate` | — |
| `escape/arena/promote.rs` | 72 | réécrit `HeapAlloc`→`ArenaAlloc` hors des 3 garde-fous | `kind = ArenaAlloc{arena: ArenaId(0)}` |
| `escape/owned_stack.rs` | 451 | descend sur la pile les enfants owned d'un conteneur inliné | `HeapAlloc`→`StackAlloc` ; `program.dtor_elided_containers` |
| `escape/origin.rs` | 179 | `OriginMap` : `LocalId` → nœud d'alloc d'origine | — |
| `escape/positions.rs` | 209 | classifieur **déclaré** des positions d'échappement (1 seul consommateur) | — |
| `escape/promoter.rs` | 86 | `StackPromoter` + tier d'environnement des closures | `StackAlloc`, `HirClosure.env_tier`, `Capture.refcount_on_capture` |
| `escape/{owned_util,arena/frame_util}.rs` | 46/25 | classifieurs partagés du graphe owned | — |
| `drop_insertion/mod.rs` | 1683 (code 722) | pilote : tables programme, état `Walker` (~35 champs), walk scope-managé | `f.returns_fresh_alloc`, `program.call_site_unwind_cleanups`, `f.locals`, statements de cleanup |
| `drop_insertion/walker_ops.rs` | 687 | émission LIFO des decs, hoist du résultat, snapshots unwind | statements `mk_dec_stmt`, `__retN`, `unwind_stamps` |
| `drop_insertion/collectors.rs` | 576 | 6 pré-walks read-only + peelers de places | — |
| `drop_insertion/emit_dec.rs` | 459 | choisit la forme de teardown d'une liaison | `DropEnumPayload`/`DropClosureEnv`/`CloseStdlibHandle`/`FreeArray`/`DropArray`/`StackDtor`/`DropOwnedObject`/`WeakDec`/`RefcountDec` |
| `drop_insertion/handle_stmt.rs` | 455 | dispatcher par `HirStmtKind` (**exhaustif via `other @ (…)`**) | `Return`/`Throw` réécrits, decs préfixés |
| `drop_insertion/handle_decl.rs` | 380 | raisonnement d'ownership par `let` + tous les skips anti-double-free | registres du Walker |
| `drop_insertion/local_reclaim.rs` | 420 | éligibilité du reclaim d'un local owned réassigné | — |
| `drop_insertion/local_cfg.rs` | 370 (**0 test**) | **CFG structuré fait main** (HIR → `CfgGraph<NodeEffect>`) | — |
| `drop_insertion/local_flow.rs` | 264 | treillis `Bottom/Unique/Aliased` via `forward_dataflow` kernel | — |
| `drop_insertion/returns_fresh.rs` | 279 | chaque chemin de retour rend-il une alloc **fraîche** | — (stampé par `mod.rs`) |
| `drop_insertion/terminates.rs` | 80 | porte de divergence par bloc | — |
| `refcount_balance.rs` | 900 | `RefcountInc` à chaque site d'alias `Shared`/`Nullable<Shared>` | statements `RefcountInc`/`RefcountDec` |
| `param_rc_convention.rs` | 464 | descend un param `Shared<T>` de `Consumes` à `Borrows` | `HirParameter.rc_convention` |
| `field_reclaim/{mod,eligibility,emit}.rs` | 47/617/189 | reclaim de l'ancienne valeur d'un champ owned mono-propriétaire | statement de cleanup inséré avant le store |
| `uninit_alloc/{mod,detect,local_uses}.rs` | 658/197/198 | supprime le zero-fill d'un `T[N]` écrasé intégralement | `ArrayRepeat.uninit_ok = true` |
| `slot_class/{mod,mutation_visitor}.rs` | 325/87 | `Direct` si ni muté ni address-taken (+ `fits_in_ssa_value`) | `HirParameter.slot_class`, `HirLocal.slot_class` |
| `addr_taken.rs` | 125 | ensemble des liaisons dont l'adresse est prise | — |
| `alias/mod.rs` | 132 | peleur d'alias « canonique » — **entièrement `#[allow(dead_code)]`, 0 consommateur** | — |
| `materialize_temps.rs` | 311 | hoiste les producteurs de `string` owned imbriqués | `VariableDecl __strtmpN` inséré |

### `hir_passes/` — la famille boucles / scalaire / idiomes

| Fichier | L. (code) | Rôle | ÉCRIT |
|---|---:|---|---|
| `licm/mod.rs` | 1220 (359) | sort les `let` invariants / appels purs vers un pré-header | statements déplacés, `_licm` locals — **aucun fait stampé** |
| `licm/invariance.rs` | 708 (447) | `LoopDeps` + prédicats hoistables + extraction | mutation in-place ; `LoopDeps` **jeté** |
| `licm/load_hoist.rs` | 48 | trap-safety d'un load spéculé | — |
| `cse/{mod,key,writes}.rs` | 939(383)/258/164 | CSE intra-bloc, empreinte structurelle (**mémo par adresse**), fenêtre d'écritures | `_cse` temporaires — aucun stamp |
| `auto_vectorize/mod.rs` | 413 (346) | classification des boucles vectorisables → `VectorPlan` | `Block{ForLoop vector; ForOf tail}` ; **`meta: Default::default()`** |
| `auto_vectorize/legality.rs` | 510 (175) | légalité + profitabilité + choix des lanes | — (**verdicts entièrement jetés**) |
| `auto_vectorize/emit.rs` | 950 (382) | construction main+tail, `build_vec`, `try_build_fma` | `VectorBuiltin` ; `bounds_prechecks: Vec::new()` ; `len_source: Unknown` |
| `auto_vectorize/reduce.rs` | 727 (397) | réduction accumulateur → `vacc` + `.sum()` | idem |
| `auto_vectorize/node.rs` | 102 | constructeurs de nœuds vectoriels | — |
| `array_idioms/mod.rs` | 726 (257) | `for-of` → `ArrayFill`/`ArrayCopy`/`ArrayMove` | statements bulk ; `meta: Default::default()` |
| `array_idioms/for_loop.rs` | 492 (163) | normalise un `for` C-style compté | idem |
| `array_idioms/fission.rs` | 478 (168) | fission d'un corps multi-statements | idem |
| `array_idioms/recognise.rs` | 371 | matcher de forme + `ArrayBulkMode` | `ArrayBulkMode::{Inline{bytes},RuntimeIntrinsic}` |
| `array_idioms/array_move.rs` | 426 (159) | shift affine intra-tableau → `ArrayMove` | `HirStmtKind::ArrayMove` |
| `array_idioms/alias.rs` | 294 (147) | carte de provenance (`Fresh`/`AliasOf`/`Unknown`) | — (**carte jetée**) |
| `array_idioms/calloc_elision.rs` | 194 | réconcilie `ArrayFill` avec le `calloc` précédent | `*uninit_ok = true` |
| `monotonic_break/{mod,pattern,rewrite}.rs` | 716(196)/235/64 | `if(!flag){…}` → `if(flag) break;` | `body.stmts` réécrit ; `meta: Default::default()` |
| `self_tail_call/{mod,rewrite}.rs` | 737(342)/304 | TRE : récursion terminale → `while(true)` + `continue` | shadow locals, `While` ; `meta: Default::default()` |
| `strength_reduce.rs` | 772 (371) | `Mul/Div/Mod` par 2^n → `Shl/UShr/And` | `ArithBinary` → `BitBinary` |
| `realloc_idiom/{mod,recognise,places}.rs` | 252/225/237 | replie alloc+copie+free en un `realloc` stampé | **`alloc.supersedes`** (`mod.rs:228`), `analyses_run.realloc_idiom` |
| `peephole.rs` + `{narrow,vector,three_way,bool_literal}.rs` | 1042(390)/656/175/123/88 | catalogue de réécritures locales | réécriture in place ; **`nc.branchless = true`** (`:128`) |
| `const_fold.rs` | 560 (196) | fold des arbres littéraux | `kind = IntLiteral(v)` |
| `dce.rs` | 223 (136) | supprime `let` inutilisé + stmt-expression pure | `block.stmts.retain(…)` |
| `inline_trivial/{mod,substitute}.rs` | 577(229)/135 | inline des fn `return <leaf>` | `expr.kind` remplacé ; ids frais |
| `ctor_inline/{mod,substitute}.rs` | 638(389)/88 | inline du ctor au site `new C(...)` | splice des stores ; **`program.inlined_ctor_sites`** |
| `abs_idiom.rs` | 308 | `v = e%c; if v<0 { v = -v }` → `Call(Builtin(abs))` | statement unique |
| `safe_field_narrow.rs` | 198 (83) | `obj?.field` → `obj.field` sur receveur non-null | `HirExprKind::Field` |
| `return_widening.rs` | 197 (82) | `Cast` de widening implicite sur les `return` | `HirExprKind::Cast` |
| `prim_bound_dispatch.rs` | 168 (76) | `TraitMethod` sur primitif → appel statique | `call.target = Function(fid)` |

### `hir_shared/` — le socle partagé

| Fichier | L. | Rôle | Consommateurs réels |
|---|---:|---|---|
| `ownership_facts.rs` | 197 | source unique « comment le callee traite son argument » (5 prédicats) | `escape/mod.rs:100`, `drop_insertion/mod.rs:297`, `field_reclaim/mod.rs:41` — **construit 3×**, **0 test** |
| `param_capture.rs` | 378 | le seul walk « quels params cette fn laisse échapper » (**exhaustif**) | `param_rc_convention:78`, `param_ref_attrs:98,656`, `ffi_string_ownership/facts:234` — **le modèle à imiter** |
| `local_writes.rs` | 234 | le seul scan « quels locaux ce corps écrit » | `const_fold`, `len_source`, `buf_count`, `licm/invariance:61` |
| `reclaim_facts.rs` | 338 | prédicats mono-owner partagés (tier huge, alloc fraîche, arg déplacé) | `local_reclaim`, `field_reclaim/eligibility` |
| `string_facts.rs` | 49 | « cet appel rend-il un buffer `String` owned frais ? » | `ffi_string_ownership`, `returns_owned_string` — **0 test** |
| `schedule_report.rs` | 40 | `OrderError` du kernel → diagnostic sema interne | les 4 `Schedule` |

---

## Le graphe de passes actuel vs cible

### L'état actuel

Quatre mécanismes d'ordonnancement coexistent. Un seul est vérifié par le
kernel.

```
LÉGENDE
  ══▶   arête d'ordre VÉRIFIÉE par axle_sema_kernel::pass::Schedule::try_new
        (colonne `requires`, rejetée dans tous les profils de build)
  ──▶   arête d'ordre tenue par la POSITION D'APPEL dans une fonction Rust
        (`orchestrate::run_on_clean_program`) — rien ne la vérifie
  ┄┄▶   arête d'ordre documentée en PROSE dans un commentaire, inexprimable
        aujourd'hui (elle traverse une frontière de phase)
  ⟦…⟧   Schedule kernel (nb de lignes)
  ⟨…⟩   passe hors de tout Schedule
  ✱     passe MUTANTE assise dans la table « analyses read-only »


                       AST (par crate, dépendances d'abord)
                                    │
                          ⟨lower_all_crates⟩          front/
                                    │──▶
                             ⟨freeze⟩  (ids.freeze + next_node_id)
                                    │──▶
                    ┌───────────────┴───────────────┐
                    │  gate: ctx.take_errors().is_empty()
                    └───────────────┬───────────────┘
                                    │──▶
                        ⟨synth_dtor::run⟩            orchestrate.rs:249
                                    │──▶ (doc: dtors AVANT le mangling)
                   ⟨prim_bound_dispatch::run⟩        orchestrate.rs:179
                                    │──▶
                  ⟨stamp_crate_symbols⟩ [si multi]   orchestrate.rs:183
                                    │──▶
   ┌────────────────────────────────┴───────────────────────────────┐
   │ ⟦PRE-CHECK⟧ transforms_schedule::pre_check_schedule (6 lignes) │
   │                                                                │
   │  const_fold ══▶ peephole ══▶ abs_idiom ══▶ array_idioms        │
   │                                    ══▶ ctor_inline             │
   │                                        ══▶ escape_promote      │
   └────────────────────────────────┬───────────────────────────────┘
                                    │──▶
             ⟨returns_owned_string::compute⟩         orchestrate.rs:192
                                    │──▶ (doc: AVANT materialize-temps
                                    │        ET AVANT ffi_string_ownership)
               ⟨materialize_temps::run⟩              orchestrate.rs:200
                                    │──▶
   ┌────────────────────────────────┴───────────────────────────────┐
   │ ⟦CHECKS⟧ checks_schedule::blocking_checks (18 lignes)          │
   │                                                                │
   │  ownership ══▶ param_rc_convention ══▶ refcount_balance        │
   │            ══▶ field_reclaim ══▶ drop_insertion                │
   │                              ══▶ exception_check               │
   │  flow · ctor_field_init · return_type ══▶ return_widening      │
   │  range_check · double_await ══▶ async_check                    │
   │  closeable_check · closure_capture · trait_conformance         │
   │  unsupported_features · main_present[gate]                     │
   └────────────────────────────────┬───────────────────────────────┘
                                    │──▶
        ⟨ffi_string_ownership::compute⟩             orchestrate.rs:307
                                    │──▶ (doc: OBLIGATOIREMENT avant
                                    │        async_lowering — précondition
                                    │        NÉGATIVE, inexprimable)
                    ┌───────────────┴───────────────┐
                    │  gate: self.errors.is_empty() │
                    └───────────────┬───────────────┘
                                    │──▶
   ⟨ffi_string_ownership::compute_array_elems⟩      orchestrate.rs:323
                                    │──▶
       ⟨async_lowering::run⟩ [gate ctx.inline_trivial] orchestrate.rs:294
                                    │──▶
   ┌────────────────────────────────┴───────────────────────────────┐
   │ ⟦POST-CHECK⟧ transforms_schedule::post_check_schedule (13)     │
   │                                                                │
   │  inline_trivial ══▶ self_tail_call                             │
   │                 ══▶ const_fold_cleanup ══▶ peephole_cleanup    │
   │                 ══▶ safe_field_narrow                          │
   │                                       ══▶ licm ══▶ cse         │
   │                                                    ══▶ dce     │
   │                        dce ══▶ uninit_alloc                    │
   │                            ══▶ monotonic_break                 │
   │                                ══▶ auto_vectorize              │
   │                                    ══▶ strength_reduce         │
   │  {self_tail_call, auto_vectorize} ══▶ slot_class               │
   └────────────────────────────────┬───────────────────────────────┘
                                    │──▶
   ┌────────────────────────────────┴───────────────────────────────┐
   │ ⟦ANALYSES⟧ hir_analyses::schedule (49 lignes)                  │
   │                                                                │
   │  may_throw ══▶ ctor_init ══▶ zero_init                         │
   │  tail_call ══╗                                                 │
   │  may_throw ══╬═▶ call_effects                                  │
   │  purity ══╗                                                    │
   │  arena_usage ══╬═▶ nofree                                      │
   │  len_source ══▶ buf_count                                      │
   │  div_guard · range ══▶ positive_range                          │
   │  range ══▶ relational ══▶ accessor_shape✱ ══▶ fault_lower✱     │
   │  alloc_routing · template_body ══▶ realloc_idiom✱              │
   │  main_signature ══▶ tail_expr                                  │
   │  param_abi_attrs ══▶ param_ref_attrs                           │
   │  trait_vtables ══▶ {thread_locality, trait_box_synth✱,         │
   │                     address_taken}                             │
   │  trait_box_synth ══▶ trait_impl_closure ══▶ rtti_layout        │
   │  {range, address_taken} ══▶ nonneg_params ══▶ assume_utility   │
   └────────────────────────────────┬───────────────────────────────┘
                                    │──▶
        ⟨assert_invariants⟩ [#[cfg(debug_assertions)] SEULEMENT]
                                    │──▶
        ⟨value_trait_use + trait_field_gate⟩ [gate require_main]
                                    │
                                    ▼
                                  HIR → codegen


ARÊTES ┄┄▶ QUE PERSONNE NE VÉRIFIE (traversent une frontière de phase) :

  uninit_alloc (POST-CHECK) ┄┄▶ alloc_routing        (ANALYSES)
      schedule.rs:110-113 « Runs after the `uninit_alloc` transform
      (phase-ordered in `orchestrate`), so no intra-phase `requires`. »
  auto_vectorize (POST-CHECK) ┄┄▶ trip_count         (ANALYSES)
      schedule.rs:122-131
  drop_insertion (CHECKS) ┄┄▶ realloc_idiom          (ANALYSES)
      schedule.rs:202-206 « the free it subsumes is inserted by
      `drop_insertion` (already run, in the checks half) »
  returns_owned_string ┄┄▶ materialize_temps         (orchestrate)
  returns_owned_string ┄┄▶ ffi_string_ownership      (orchestrate)
  drop_insertion (CHECKS) ┄┄▶ compute_array_elems    (orchestrate:314-321)
  ffi_string_ownership ┄┄▶ ¬async_lowering  ⚠ PRÉCONDITION NÉGATIVE
      orchestrate.rs:211-216 : la passe doit tourner AVANT que
      async_lowering ait réécrit `let x = <native call>` en store de champ
      de frame. Aucun formalisme actuel ne peut exprimer « X doit tourner
      avant Y » quand X et Y sont dans deux phases différentes.
  synth_dtor ┄┄▶ stamp_crate_symbols ┄┄▶ pre_check   (orchestrate:243-248)
  escape_promote (PRE-CHECK) ┄┄▶ slot_class (POST-CHECK)
      testé par tests/invariants.rs::escape_runs_before_slot_class —
      le SEUL de ces couples qui ait un garde exécutable.
```

**Le chiffre qui résume.** 86 arêtes d'ordre sont vérifiées par le kernel
(réparties sur 4 `Schedule`), **9 arêtes inter-phases ne le sont pas**, et
**8 passes** (`synth_dtor`, `prim_bound_dispatch`, `stamp_crate_symbols`,
`returns_owned_string`, `materialize_temps`, `ffi_string_ownership::compute`,
`compute_array_elems`, `async_lowering::run`) n'apparaissent dans aucune
table : leur ordre est la ligne à laquelle `run_on_clean_program` les appelle.

### La cible

Une **seule** `Schedule` de niveau programme, dont les lignes sont les phases
et les passes hors-phase, avec les arêtes inter-phases enfin exprimables.

```
   ┌──────────────────────────────────────────────────────────────────┐
   │ ⟦SEMA⟧ une seule Schedule<HirProgram, SemaSink, SemaFlags>       │
   │                                                                  │
   │  lower ══▶ freeze ══▶ synth_dtor ══▶ prim_bound_dispatch         │
   │        ══▶ crate_symbols[gate multi]                             │
   │        ══▶ PHASE(pre_check)        ← sous-schedule inchangé      │
   │        ══▶ returns_owned_string                                  │
   │        ══▶ materialize_temps                                     │
   │        ══▶ PHASE(checks)           ← sous-schedule inchangé      │
   │        ══▶ ffi_string_ownership                                  │
   │        ══▶ owned_string_elems                                    │
   │        ══▶ async_lowering[gate !lsp]                             │
   │        ══▶ PHASE(post_check)       ← sous-schedule inchangé      │
   │        ══▶ PHASE(analyses)         ← sous-schedule inchangé      │
   │        ══▶ value_trait_check[gate require_main]                  │
   └──────────────────────────────────────────────────────────────────┘
```

Deux extensions du kernel rendent la cible exprimable — les deux sont des
ajouts purs, sans casser l'API existante (détail en §C1) :

1. **`requires` transitif à travers un sous-schedule.** Une entrée
   `PassEntry` gagne `provides: &'static [&'static str]`. Une ligne
   `PHASE(post_check)` déclare `provides = &["uninit_alloc",
   "auto_vectorize", "dce", …]` — les labels de son sous-schedule — et
   `PHASE(analyses)` peut alors écrire `requires = &["uninit_alloc"]`.
   `Schedule::try_new` accumule `provides ∪ {label}` au lieu de `{label}`.
2. **`forbids: &'static [&'static str]`** — la précondition NÉGATIVE
   (`ffi_string_ownership` doit précéder `async_lowering`). `try_new`
   rejette une table où un `forbids` nomme un label déjà vu.


---

## Constats

### C1 — `P0` — Neuf arêtes d'ordre inter-phases sont tenues par la position d'un appel Rust

**Symptôme.** `hir_analyses/schedule.rs` documente lui-même la limite :

> « Dependencies on passes outside this phase (e.g. `alloc_routing` reading
> the transform `uninit_alloc`'s result) are honoured by phase ordering in
> `orchestrate`, not expressible here. »
> — `hir_analyses/schedule.rs:11-14`

Le kernel vérifie 86 arêtes intra-phase. Les 9 arêtes qui traversent une
frontière de phase ne sont vérifiées par rien : déplacer un appel de trois
lignes dans `run_on_clean_program` compile, passe `cargo test`, et change
silencieusement ce que voit une analyse.

**Preuve.**

| Arête inter-phases | Producteur | Consommateur | Ce qui la tient |
|---|---|---|---|
| `uninit_alloc` → `alloc_routing` | `hir_passes/uninit_alloc/mod.rs` (POST-CHECK) | `hir_analyses/alloc_routing/mod.rs` (ANALYSES) | commentaire `schedule.rs:110-113` |
| `auto_vectorize` → `trip_count` | POST-CHECK | ANALYSES | commentaire `schedule.rs:122-131` |
| `drop_insertion` → `realloc_idiom` | CHECKS | ANALYSES | commentaire `schedule.rs:202-206` |
| `drop_insertion` → `compute_array_elems` | CHECKS | `orchestrate.rs:323` | commentaire `orchestrate.rs:314-321` |
| `returns_owned_string` → `materialize_temps` | `orchestrate.rs:192` | `orchestrate.rs:200` | position d'appel |
| `returns_owned_string` → `ffi_string_ownership` | `orchestrate.rs:192` | `orchestrate.rs:307` | commentaire `orchestrate.rs:189-193` |
| `synth_dtor` → `stamp_crate_symbols` | `orchestrate.rs:250` | `orchestrate.rs:183` | commentaire `orchestrate.rs:167-171` |
| `escape_promote` → `slot_class` | PRE-CHECK | POST-CHECK | **testé** (`tests/invariants.rs`) |
| `ffi_string_ownership` **avant** `async_lowering` | `orchestrate.rs:307` | `orchestrate.rs:294` | commentaire `orchestrate.rs:211-216` |

La dernière est la plus dangereuse : c'est une précondition **négative**
(« X doit avoir tourné avant que Y n'existe »), donc même une colonne
`requires` classique ne l'exprimerait pas. Le commentaire dit le prix exact :
« else every owned string in an `async fn` leaks ».

**Risque.** Trois classes distinctes, par ordre de gravité :

- **Fuite mémoire silencieuse** — `ffi_string_ownership` déplacée après
  `async_lowering` : le matcher cherche `let x : String = <native call>`,
  ne trouve plus que des stores de champ de frame, ne stampe rien, et
  chaque `String` possédée d'une `async fn` fuit. Aucun test, aucun
  diagnostic, aucun watchdog.
- **Miscompile** — `realloc_idiom` déplacée avant `drop_insertion` : le
  `free` qu'elle subsume n'existe pas encore, elle stampe `supersedes` sur
  une allocation dont le free sera ensuite inséré → double-free.
- **Pessimisation muette** — `trip_count` avant `auto_vectorize` : le poids
  `!prof` de la back-edge décrit la boucle pré-réécriture, que ni la boucle
  vectorisée ni son résidu ne sont.

**Correction.** Deux ajouts au kernel, puis une table unique.

*Étape 1 — le kernel apprend `provides` et `forbids`* dans
`crates/2-sema/axle_sema_kernel/src/pass.rs` :

```rust
pub struct PassEntry<U, S, C> {
    pub label: &'static str,
    pub requires: &'static [&'static str],
    /// Labels que cette entrée *rend disponibles* en plus de son propre
    /// `label`. Une ligne qui encapsule un sous-schedule déclare ici les
    /// labels de ce sous-schedule, pour qu'une ligne ultérieure puisse
    /// écrire `requires` dessus.
    pub provides: &'static [&'static str],
    /// Labels qui ne doivent PAS avoir tourné avant cette entrée — la
    /// précondition négative (`ffi_string_ownership` avant
    /// `async_lowering`). `try_new` rejette la table si l'un d'eux est
    /// déjà dans `seen`.
    pub forbids: &'static [&'static str],
    pub gate: fn(&C) -> bool,
    pub run: fn(&mut U, &mut S),
    pub on_ran: fn(&mut U),
}

pub enum OrderError {
    MissingRequire { pass: &'static str, missing: &'static str },
    DuplicateLabel { label: &'static str },
    /// `pass` déclare `forbids = [ran]`, mais `ran` a déjà tourné.
    ForbiddenPredecessor { pass: &'static str, ran: &'static str },
}
```

`try_new` change de trois lignes : `seen.extend(e.provides)` après
l'insertion du label, et une boucle `for &f in e.forbids { if
seen.contains(f) { return Err(ForbiddenPredecessor { … }) } }` **avant**
l'insertion.

*Étape 2 — une `Schedule` de niveau programme* dans un nouveau
`hir_builder/pipeline/sema_schedule.rs`, dont chaque ligne est soit une
passe hors-phase, soit un `PHASE(x)` encapsulant le sous-schedule existant.
`run_on_clean_program` se réduit à `sema_schedule().run(&mut self.ctx.program,
&mut sink, &flags, prof)`.

*Étape 3 — les 9 arêtes deviennent des données* :

```rust
phase("post_check", PROVIDES_POST_CHECK, |t| true, run_post_check),
// …
phase("analyses", PROVIDES_ANALYSES, always, run_analyses),
//   ↑ requires = &["uninit_alloc", "auto_vectorize", "drop_insertion"]
step_forbids("ffi_string_ownership", &["returns_owned_string"],
             /* forbids */ &["async_lowering"], run_ffi_string_ownership),
```

**Garde.** Trois tests, chacun rouge sans le fix :

- `test_sema_schedule_rejects_ffi_string_after_async_lowering` — construit
  la table avec les deux lignes inversées, assert
  `Err(ForbiddenPredecessor { pass: "ffi_string_ownership", ran:
  "async_lowering" })`. Rouge aujourd'hui : la table n'existe pas.
- `test_sema_schedule_rejects_analyses_before_post_check` — inverse
  `PHASE(analyses)` et `PHASE(post_check)`, assert `MissingRequire { pass:
  "analyses", missing: "uninit_alloc" }`. Prouve que `provides` traverse
  bien la frontière de sous-schedule.
- `test_owned_string_in_async_fn_is_freed` — sample end-to-end sous
  `tests/samples/compile_pass/`, une `async fn` qui construit une `String`
  possédée dans une boucle et l'attend N fois ; le **code de sortie** du
  binaire vérifie la RSS. Le garde exécutable de l'arête négative, celui
  qui manque aujourd'hui.

---

### C2 — `P1` — Quatre passes MUTANTES vivent dans la table « analyses read-only »

**Symptôme.** `hir_analyses/mod.rs:1-2` déclare :

> « Read-only analyses — passes that produce a derived set (`may_throw`
> predicate) **without mutating the `HirProgram`**. »

C'est faux pour quatre lignes de la table.

**Preuve.**

| Ligne du schedule | Fichier | Ce qu'elle mute réellement |
|---|---|---|
| `realloc_idiom` (`schedule.rs:215-220`) | `hir_passes/realloc_idiom/mod.rs` | replie une allocation + copie + `free` en un `realloc` stampé, **supprime des statements**. C'est un `hir_passes::` importé depuis `hir_analyses::schedule`. |
| `accessor_shape` (`schedule.rs:241-245`) | `hir_analyses/relational/accessor_stamp.rs` | stampe `HirFunction::accessor` avec des **clones de sous-arbres de corps** — le commentaire l'admet : « a pass rewriting a body between the two would leave it describing a body that no longer exists » |
| `fault_lower` (`schedule.rs:246-250`) | `hir_analyses/relational/fault_lower/**` (7 fichiers, 1149 l.) | **retarge un appel** `recv.f(i) ?? d` vers le chemin non-vérifié, « dropping the nullable box + the call ». Réécriture pure. |
| `trait_box_synth` (`schedule.rs:339-343`) | `hir_analyses/trait_box_synth.rs` | **synthétise** des classes de boxing et étend `trait_vtables` |

**Risque.** Deux effets composés :

1. Le contrat de phase de `hir_analyses/mod.rs:4-22` (« Every analysis here
   runs **after** the structural rewrite phase … Adding a new transform that
   inserts statements: land it in `super::transforms`, not here. ») a déjà
   été violé quatre fois. La prochaine passe ajoutée lira ce contrat, verra
   les quatre précédents, et la règle sera morte.
2. `accessor_shape` est le cas dangereux concret : son stamp tient des
   **clones** de sous-arbres. `AnalysesRun::accessor_shape` documente que le
   stamp périme (`analyses_run.rs:41-44`), mais rien n'invalide le bit.
   Une passe insérée entre `accessor_shape` et `fault_lower` — n'importe
   quelle ligne du tableau — laisse `fault_lower` raisonner sur un corps
   disparu, et elle **retarge un appel** sur cette base.

**Correction.** Pas de déplacement mécanique — chacune est là pour une
raison d'ordre réelle. Ce qu'il faut, c'est **le dire dans le type** :

```rust
// axle_sema_kernel/src/pass.rs
/// Ce qu'une entrée fait à l'unité. Le scheduler ne s'en sert pas pour
/// ordonner : il le sert au lecteur et aux gardes, pour qu'une table
/// nommée « analyses » ne puisse pas contenir une réécriture par accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassEffect {
    /// Ne touche pas l'unité. Rejouable, ordre libre vis-à-vis des autres
    /// `Reads`.
    Reads,
    /// N'écrit que des champs de décision (stamps) sur des nœuds
    /// existants ; ne crée, ne supprime, ne déplace aucun nœud.
    Stamps,
    /// Réécrit la structure : crée / supprime / déplace des nœuds.
    /// Invalide tout stamp tenant un clone de sous-arbre.
    Rewrites,
}
```

et `PassEntry { effect: PassEffect, … }`. Puis un test de table :

```rust
#[test]
fn test_analyses_schedule_rewrites_are_declared_not_hidden() {
    let rewriters: Vec<&str> = analyses_schedule()
        .expect("…").entries()
        .filter(|e| e.effect == PassEffect::Rewrites)
        .map(|e| e.label).collect();
    assert_eq!(rewriters,
        vec!["realloc_idiom", "accessor_shape", "fault_lower", "trait_box_synth"],
        "une réécriture ajoutée à la table `analyses` doit être déclarée ici");
}
```

et le garde qui compte vraiment, pour `accessor_shape` :

```rust
// axle_hir : invalider le bit quand quiconque réécrit
impl HirProgram {
    /// Toute passe `Rewrites` appelle ceci ; les stamps qui tiennent des
    /// clones de sous-arbres redeviennent inexploitables.
    pub fn invalidate_subtree_clone_stamps(&mut self) {
        self.analyses_run.accessor_shape = false;
    }
}
```

`fault_lower` commence par `debug_assert!(p.analyses_run.accessor_shape,
"fault_lower reads accessor shapes that hold body-subtree clones")` — non,
mieux : il **retourne sans rien faire** si le bit est tombé, et un test
`test_fault_lower_skips_when_accessor_stamp_is_stale` insère une réécriture
factice entre les deux et vérifie qu'aucun appel n'est retargé.

**Garde.** Le test de table ci-dessus + le test de péremption + la mise à
jour de `hir_analyses/mod.rs:1-22` (CONV-035 : le doc de zone ment
aujourd'hui).

---

### C3 — `P1` — Six caps numériques hors `axle_common::limits`, dont trois changent le résultat quand ils sont atteints

**Symptôme.** CONV-007 exige qu'un seuil partagé vive dans
`axle_common::limits`. La famille `relational` respecte scrupuleusement la
règle (`REL_MAX_KEYS`, `REL_MAX_HOPS`, `REL_MAX_SOLVE_ROUNDS`,
`REL_MAX_WP_CANDIDATES`, `REL_MAX_INTERPROC_ROUNDS`, `REL_WIDEN_DELAY_BASE`,
`REL_PRODUCT_CEILING_HOPS` — 7 constantes). Le reste de la tranche a six
copies locales, et le vrai problème n'est pas leur emplacement : c'est que
**trois d'entre elles tronquent un point fixe sans que personne ne le
sache**.

**Preuve.**

| Constante | Site | Valeur | Ce qui arrive au cap | Sens |
|---|---|---:|---|---|
| `MAX_FIXEDPOINT_ITERATIONS` | `hir_passes/dce.rs:35` | 3 | la boucle sort, du code mort survit | ✅ conservateur (on garde trop) |
| `MAX_ITERATIONS` | `hir_passes/inline_trivial/mod.rs:88` | 3 | l'inlining s'arrête, des appels triviaux survivent | ✅ conservateur |
| `WIDEN_ROUND_LIMIT` | `hir_analyses/range/interp.rs:35` | 32 | `Fixpoint { converged: false }` → `interp.rs:228` remplace l'état par `Env::new()` (⊤) | ✅ conservateur — **vérifié** |
| `MAX_CAST_DEPTH` | `hir_analyses/inline_decision.rs:156` | 8 | la chaîne de casts n'est plus suivie | ✅ conservateur (pas d'inline) |
| `TERMS_PER_PARAM` | `hir_analyses/relational/interface.rs:28` | 3 | des termes de résumé sont abandonnés | ✅ conservateur (moins de preuve) |
| `HEAP_N` / `STACK_N` | `hir_passes/uninit_alloc/mod.rs:147,617` | 20 000 / 1 000 | seuils de fixture de test noyés dans le code de prod | — |
| `CONTAINER_SITE` | `hir_passes/escape/owned_stack.rs:239` | 10 | — | — |

`dce.rs:24-25` et `inline_trivial/mod.rs:82-87` expliquent tous deux pourquoi
3 suffit. Ils ont raison, et ils sont deux copies du même raisonnement, à
deux endroits, sans lien. Une seule `axle_common::limits::HIR_REWRITE_FIXPOINT_ROUNDS`
avec **une** justification.

**Ce qui est déjà correct, et qu'il faut préserver.** Les deux caps qui
alimentent un moteur du kernel testent bien leur convergence avant de croire
le résultat — c'est exactement la discipline demandée :

```rust
// hir_analyses/range/interp.rs:220-228
let fx = iterate_to_fixpoint(head, WIDEN_ROUND_LIMIT, |head| { … });
let mut stamp_head = if fx.converged { fx.state } else { Env::new() };
//                                                      ^^^^^^^^^^^ ⊤ :
// aucun intervalle, donc aucune élision.

// hir_analyses/relational/flow.rs:320
fp.converged.then_some(fp.state)   // → None → mod.rs:229-233 : zéro élision,
                                   //   zéro discharge, zéro fait d'interface
```

Un intervalle issu d'une itération tronquée n'est **pas** une
sur-approximation valide ; élider un bounds-check dessus est un débordement
mémoire, pas une pessimisation. Les deux sites font le bon geste. Le problème
est qu'**aucun test ne l'exige** : supprimez le `if fx.converged` et toute la
suite reste verte.

Le troisième cap non conservateur par nature, `REL_MAX_WP_CANDIDATES = 96`
(`relational/whole_program.rs:378-381`), a un comportement « falaise » :
dépassement ⟹ `return nothing()` — **tous** les candidats sont jetés, y
compris ceux qui auraient été prouvés. C'est sûr (on garde toutes les
gardes) mais c'est un précipice de performance invisible : un programme qui
franchit 96 candidats perd d'un coup toute élision relationnelle, sans
diagnostic ni trace en release.

**Correction.**

1. Les six constantes locales migrent vers `axle_common::limits`, chacune
   avec sa **direction de conservativité écrite dans le doc-comment** — pas
   seulement sa valeur, à l'image de ce que la famille `REL_*` fait déjà :

```rust
/// Nombre de tours d'un point fixe de réécriture HIR (DCE, inlining
/// trivial). Atteindre le cap laisse du travail non fait : du code mort
/// survit, un appel trivial n'est pas substitué. **La troncature est
/// conservatrice** — elle ne peut que coûter une optimisation, jamais
/// produire un programme faux.
pub const HIR_REWRITE_FIXPOINT_ROUNDS: u32 = 3;

/// Tours de widening de l'analyse d'intervalles (`hir_analyses::range`).
/// **L'état rendu n'est une sur-approximation valide QUE si
/// `Fixpoint::converged`** — tout lecteur qui élide une garde doit tester
/// `converged` et retomber sur ⊤ sinon (`range/interp.rs:228`).
pub const RANGE_WIDEN_ROUNDS: u32 = 32;
```

2. `REL_MAX_WP_CANDIDATES` gagne un compteur de dépassement dans le
   `Profiler` (`--verbose`), pour que la falaise soit observable.

**Garde.** Deux tests, chacun rouge sans le fix, et un watchdog :

- `test_range_does_not_elide_when_widening_did_not_converge` — un corps dont
  le treillis d'intervalles ne converge pas en 32 tours ; assert que
  **toutes** les `BoundsCheckPolicy` restent `Checked`. **Rouge si on
  supprime le `if fx.converged` de `interp.rs:228`** — c'est le point : le
  garde n'existe pas aujourd'hui.
- `test_relational_does_not_elide_when_flow_did_not_converge` — le jumeau
  sur `flow.rs:320`.
- `check_no_inline_threshold.sh` étendu au motif
  `const [A-Z_]*(ITERATIONS|ROUND_LIMIT|_CAP|_MAX)\s*:\s*(u8|u32|u64|usize|i64)`
  sous `crates/2-sema/axle_sema/src/hir_{analyses,passes}/`, avec sa fixture
  rejetée **et** sa fixture acceptée, câblées dans `test_watchdogs.sh`.

---

### C4 — `P1` — Dix tables `HirProgram` keyées par `HirNodeId`, dont quatre décident de la correction

**Symptôme.** L'audit racine en nommait neuf et trois critiques. Le compte
exact sur `enrichssment` est **dix**, et la liste critique en compte
**quatre** — `nonneg_values` manquait.

**Preuve** (`crates/0-base/axle_hir/src/program/mod.rs`) :

| Champ | Ligne | Écrit par (tranche sema) | Correction en dépend ? |
|---|---:|---|---|
| `div_guard_safe: HashSet<HirNodeId>` | 230 | `hir_analyses/div_guard.rs`, étendu par `positive_range.rs` | **OUI** — une entrée orpheline laisse la garde ; une entrée qui *alias* un autre nœud élide une garde de division par zéro |
| `discharged_faults: HashSet<HirNodeId>` | 314 | `hir_analyses/relational/fault_lower/**` | **OUI** — retarge un appel vers son chemin non-vérifié |
| `call_site_unwind_cleanups: HashMap<HirNodeId, Vec<HirStmt>>` | 381 | `hir_passes/drop_insertion/**` | **OUI** — fuite sur chemin de throw |
| `nonneg_values: HashMap<HirNodeId, Interval>` | 260 | `hir_analyses/range`, étendu par `nonneg_params.rs` | **OUI** — lu par `positive_range` pour élider la garde `INT_MIN / -1` |
| `assume_suppressed: HashSet<HirNodeId>` | 292 | `hir_analyses/assume_utility.rs` | non (ensemble négatif) |
| `loop_invariant_divisors: HashSet<HirNodeId>` | 241 | `hir_analyses/loop_invariant_divisor.rs` | non (profitabilité) |
| `tail_call_sites: HashSet<HirNodeId>` | 213 | `hir_analyses/tail_call.rs` | non |
| `inlined_ctor_sites: HashSet<HirNodeId>` | 218 | `hir_passes/ctor_inline/mod.rs` | non |
| `cold_if_arms: HashMap<HirNodeId, ColdArm>` | 182 | `hir_analyses/cold_fn.rs` | non |
| `call_interface_facts: HashMap<HirNodeId, Dbc>` | 344 | `hir_analyses/relational/interface.rs` | non |

**Risque, précisément.** `HirNodeId(0)` est un id **réel et mintable**, pas
une sentinelle (mémoire `hir_node_id_zero_not_sentinel` : une CSE
miscompilée en sprint-11 est venue exactement de là). Deux passes de la
tranche **renumérotent** :

- `hir_passes/inline_trivial/mod.rs:80` prend l'allocateur d'ids
  (`take_node_id_allocator`) et substitue des sous-arbres clonés → les
  nœuds substitués reçoivent des ids **frais** ; l'entrée que `div_guard`
  avait posée sur le nœud original devient orpheline.
- `hir_passes/ctor_inline/substitute.rs` idem au site `new C(…)`.

Or l'ordre est : CHECKS (`drop_insertion` écrit `call_site_unwind_cleanups`)
→ POST-CHECK (`inline_trivial` renumérote) → ANALYSES. Donc
`call_site_unwind_cleanups` est **écrit avant** le renumérotage et lu par
codegen après. C'est la table la plus exposée des dix.

**Correction.** Le précédent à imiter est déjà dans l'arbre : `idx_signedness`,
`len_source`, `atomicity` sont des **champs de nœud**, exactement pour cette
raison. Migration par ordre de risque :

```rust
// 1. call_site_unwind_cleanups → champ sur le nœud d'appel
pub struct HirCall {
    // …
    /// Les cleanups à émettre sur l'arête d'unwind de CET appel.
    /// Champ de nœud et non table : le nœud voyage avec ses cleanups à
    /// travers l'inlining, qui renumérote les ids.
    pub unwind_cleanups: Vec<HirStmt>,
}

// 2. div_guard_safe + nonneg_values → champs sur HirArithBinary
pub struct HirArithBinary {
    // …
    /// Ce que sema a prouvé du diviseur, et POURQUOI.
    pub div_guard: Stamped<DivGuard>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DivGuard {
    /// Rien n'est prouvé : codegen émet les deux gardes
    /// (division par zéro, `INT_MIN / -1`).
    Checked,
    /// Le diviseur est un littéral non nul et ≠ -1.
    LiteralSafe,
    /// `range` a prouvé l'intervalle du diviseur ⊆ [1, +∞).
    ProvenPositive,
    /// L'opération n'est pas une division signée (pas de garde à poser).
    NotApplicable,
}

// 3. discharged_faults → champ sur le nœud de garde
pub struct HirFaultGuard {   // ou le porteur réel du `?? d`
    pub discharge: Stamped<FaultDischarge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaultDischarge {
    /// La faute peut survenir : garder la boîte nullable + l'appel.
    Live,
    /// La preuve relationnelle a déchargé la faute : retarger vers le
    /// chemin heureux non-vérifié de l'accesseur.
    Discharged { accessor: FunctionId },
    /// La forme du guard n'a pas été reconnue.
    Unrecognised,
}
```

Chaque nouveau champ naît en `Stamped<T>` (`axle_hir/src/stamp.rs`, déjà
livré, aucun champ ne le porte encore) : `{ value, by: PassId, why: Reason }`.
`positive_range` *raffine* `div_guard` de `Checked` vers `ProvenPositive` via
`Stamped::refine()`, qui déplace la raison avec la valeur — on peut alors
répondre « pourquoi cette garde a-t-elle disparu ? » depuis le HIR seul.

**Garde.** Un test par migration, chacun rouge sans le fix :

- `test_inline_trivial_preserves_unwind_cleanups_across_renumbering` —
  fonction `f` avec un appel throwing portant des cleanups, appelée depuis
  un corps que `inline_trivial` substitue ; assert que le nœud d'appel final
  porte encore ses cleanups. Aujourd'hui rouge par construction (la table est
  keyée par l'ancien id).
- `test_div_guard_survives_ctor_inline` — même forme sur `div_guard_safe`.
- `test_stamped_div_guard_records_the_pass_that_proved_it` — assert
  `by == PassId::PositiveRange` sur un diviseur prouvé, `PassId::DivGuard`
  sur un littéral.

---

### C5 — `P1` — 84 fichiers de la tranche n'ont aucun test

**Symptôme.** Sur 232 fichiers, **84 ne contiennent aucun `#[test]`** et
n'ont ni fichier `tests.rs` frère ni couverture nommée dans `src/tests/**`.
La concentration n'est pas uniforme : elle est maximale exactement là où la
correction se décide.

**Preuve** (`grep -rL '#\[test\]'` sur les trois sous-arbres) :

| Zone | Fichiers sans test | Dont |
|---|---:|---|
| `hir_analyses/relational/**` | 34 / 34 | **la totalité** — `flow.rs`, `mod.rs`, `whole_program*.rs`, `fault_lower/**` (7), `cfg*.rs` (5), `grow.rs`, `positivity.rs`, `terms.rs`… |
| `hir_passes/escape/**` | 9 / 13 | `collector/mod.rs` (le point fixe), `collector/walk.rs`, `arena/escape.rs`, `arena/promote.rs`, `origin.rs`, `promoter.rs` |
| `hir_analyses/termination/**` | 4 / 5 | tout sauf `tests.rs` |
| `hir_passes/realloc_idiom/**` | 3 / 4 | tout sauf `tests.rs` |
| `hir_passes/drop_insertion/**` | 2 / 11 | `handle_decl.rs`, **`local_cfg.rs`** (le constructeur de CFG) |
| `hir_shared/**` | 3 / 6 | **`ownership_facts.rs`**, `string_facts.rs`, `mod.rs` |
| divers | 29 | `abs_idiom.rs`, `array_idioms/recognise.rs`, `buf_count.rs`, `len_source.rs`, `loop_invariant_divisor.rs`, `alloc_routing/mod.rs`, `uninit_alloc/{detect,local_uses}.rs`, … |

Le sous-arbre `relational/**` (34 fichiers, ~5 900 lignes) n'a **aucun test
unitaire**. Il est couvert *indirectement* par cinq fichiers d'intégration
(`src/tests/relational_{invariant,write_shape,whole_program,interproc,
consume,class_invariant_stamp}.rs`, 33 tests au total) qui compilent des
sources Axle et vérifient le résultat de bout en bout. C'est la bonne forme
de test — mais 33 tests end-to-end pour 5 900 lignes de domaine abstrait ne
peuvent pas distinguer « le zone-domain est correct » de « le zone-domain ne
prouve jamais rien », et **la seconde passe tous les tests**.

**Risque.** Trois trous nommés :

1. **`hir_shared/ownership_facts.rs` (197 l., zéro test).** Le doc de
   `hir_shared/mod.rs:8-11` le désigne comme le fait le plus dangereux du
   module : « most dangerously "does this callee retain / consume its
   argument" ». C'est la SSOT de la rétention d'argument, lue par
   `refcount_balance`, `drop_insertion` et le check `ownership`. Une
   régression ici est un double-free ou une fuite, et rien ne la voit.
2. **`hir_passes/escape/collector/mod.rs` (249 l., zéro test).** Le point
   fixe d'escape. Une entrée manquante = une allocation promue sur la pile
   alors qu'elle survit à la frame → use-after-free. `escape/tests.rs`
   (1 174 lignes) existe et teste `escape/` — mais pas le `seal` du
   collecteur.
3. **`hir_passes/drop_insertion/local_cfg.rs` (370 l., zéro test).** L'un
   des trois constructeurs de CFG (cf. C7). Il est le seul dont le
   commentaire demande explicitement de « garder en phase » avec les deux
   autres, et le seul des trois sans test.

**Correction.** Pas « ajouter des tests » — ajouter **les tests qui échouent
sans le fix**, en respectant la leçon du dépôt : un test qui construit le HIR
à la main ne prouve que l'accord du code avec votre modèle de sema
(précédent `ctor_init`, `CLAUDE.md`). Chaque test unitaire proposé ci-dessous
est donc **apparié** à un sample front-end.

| Test | Fichier | Ce qu'il verrouille | Pourquoi il est rouge sans le fix |
|---|---|---|---|
| `test_ownership_facts_reports_retains_for_a_native_shim_spelled_as_method` | `hir_shared/ownership_facts.rs` | le landmine `arg_is_moved` de `CLAUDE.md` : dériver du *fait* (le callee a-t-il un corps ?) et non de l'*orthographe* (`HirCallTarget::Method`) | supprimez l'arme native et le test rend `false` → fuite |
| `test_ownership_facts_conservative_default_names_its_failure` | idem | `None => true` : contre quoi il protège | change de valeur si quelqu'un inverse le défaut |
| `test_escape_collector_seal_reaches_a_two_hop_transitive_escape` | `escape/collector/mod.rs` | le point fixe atteint bien la clôture transitive (`a → b → escape`) | tronquez le point fixe à un tour et il passe au vert seulement pour un saut |
| `test_escape_collector_seal_is_order_independent` | idem | le résultat ne dépend pas de l'ordre d'itération de la `HashSet` | rouge si le point fixe est en fait un seul tour |
| `test_local_cfg_back_edge_makes_the_loop_body_a_predecessor_of_the_header` | `drop_insertion/local_cfg.rs` | l'arête arrière existe (sinon un slot réassigné dans la boucle est vu `Unique`) | rouge si l'arête arrière manque → double-free |
| `test_local_cfg_break_targets_the_loop_exit_join` | idem | `break` / `continue` sont bien câblés | le `StructuredCfg` kernel les gère ; le CFG maison, à vérifier |
| `test_relational_zone_proves_a_staircase_merge_bound` | `src/tests/relational_*.rs` | que le domaine prouve **quelque chose** (garde anti-« ne prouve jamais rien ») | rouge si `bounds::Stores::intervals` reste vide (cf. C8) |

Et le garde structurel, à ajouter à `tools/watchdogs/` :

```sh
# check_sema_pass_has_a_guard.sh
# Tout fichier de crates/2-sema/axle_sema/src/hir_{analyses,passes}/ qui
# stampe un champ de décision (grep '\.\(policy\|guard\|strategy\|
# signedness\|atomicity\|cleanup\)\s*=') doit être nommé par au moins un
# test — inline, dans un tests.rs frère, ou dans src/tests/.
```
avec sa fixture rejetée (un fichier qui stampe sans test) et sa fixture
acceptée, câblées dans `test_watchdogs.sh`. **Un gate jamais vu échouer n'est
pas un gate.**

---

### C6 — `P2` — Une entrée d'allowlist de watchdog pointe un fichier qui n'existe plus

**Symptôme.** `tools/watchdogs/check_file_lengths.sh` exempte
`crates/2-sema/axle_sema/src/hir_passes/escape/collector.rs`. Ce chemin
n'existe pas : le fichier a été éclaté en `escape/collector/mod.rs` (249 l.)
et `escape/collector/walk.rs` (335 l.), tous deux **sous** le cap.

**Preuve.** `check_file_lengths.sh:46`, et l'inventaire :
`find hir_passes/escape -name '*.rs'` ne rend aucun `collector.rs`.

**Risque.** Faible en soi (l'entrée est inerte), mais c'est le motif que
`CLAUDE.md` nomme : *« A justification that names a mechanism dies with it. »*
Une allowlist qui accumule des chemins morts finit par exempter, un jour, un
fichier que quelqu'un recrée à ce nom sans savoir qu'il est exempté.

**État réel du cap.** Cinq fichiers de la tranche dépassent 450 lignes de
production, **tous les cinq déjà sur l'allowlist avec une justification** :

| Fichier | Prod / total | Justification à l'allowlist |
|---|---:|---|
| `hir_passes/drop_insertion/mod.rs` | 722 / 1683 | contrat de module + conteneur d'état `Walker` |
| `hir_passes/escape/arena/escape.rs` | 600 / 600 | énumération plate exhaustive de `HirExprKind` |
| `hir_passes/drop_insertion/collectors.rs` | 521 / 576 | cinq `HirVisit` exhaustifs |
| `hir_analyses/param_ref_attrs.rs` | 519 / 979 | énumération plate `HirExprKind` |
| `hir_passes/async_lowering/segments.rs` | 452 / 745 | segmenteur de machine à états |

CONV-017 est donc **satisfait**. Les gros fichiers restants
(`ffi_string_ownership/mod.rs` 1 294, `licm/mod.rs` 1 220,
`async_lowering/mod.rs` 1 076, `peephole.rs` 1 042, `loop_arena_scope/mod.rs`
996, `ctor_init.rs` 977) passent parce que leur moitié basse est un
`#[cfg(test)] mod tests`. C'est légitime au sens du watchdog ; c'est aussi
la contrepartie exacte de C5 — les fichiers bien testés sont énormes, les
fichiers non testés sont courts.

**Correction.** Retirer la ligne 46 de `check_file_lengths.sh` et vérifier
que le gate reste vert. Puis, tant qu'on y est : ajouter au harnais une
assertion que **chaque chemin de l'allowlist existe** —

```sh
# dans test_watchdogs.sh
for p in "${ORGANIC_ALLOWLIST[@]}"; do
  [ -f "$ROOT/${p%%#*}" ] || fail "allowlist entry points at a missing file: $p"
done
```

**Garde.** La boucle ci-dessus est elle-même le garde ; sa fixture rejetée
est une allowlist contenant un chemin bidon.

---

### C7 — `P0` — Deux passes affirment le contraire l'une de l'autre sur l'unicité de `HirNodeId`

**Symptôme.** Quatre tables de `HirProgram` qui décident d'une élision de
garde sont keyées par `HirNodeId` et reposent explicitement sur l'unicité
**globale au programme**. Une cinquième passe a construit son propre système
de numérotation séquentielle **parce qu'elle ne croit pas à cette unicité**.
Les deux affirmations sont dans l'arbre, à 400 lignes l'une de l'autre.

**Preuve — mot pour mot.**

```
hir_analyses/range/mod.rs:169-171
  « Node-ids are program-globally unique, so a flat union (later insert
    wins, but no id repeats across functions) is correct. »
  → et sur cette base : program.nonneg_values (mod.rs:182)

hir_analyses/nonneg_params.rs:81-83
  même affirmation, même base
  → program.nonneg_values (extend, nonneg_params.rs:90)

hir_analyses/bounds_redundancy/scan.rs:18-20
  « the sequence number is a stable identity with no reliance on
    `HirNodeId` (which is not unique). »
  → et sur cette base : un compteur séquentiel maison
```

Ce que la mémoire du dépôt en dit (`hir_node_id_zero_not_sentinel`) : `id 0`
est mintable et porté par tous les nœuds synthétisés ; keyer une mémo par
`HirNodeId` a **déjà** causé un miscompile de CSE en sprint-11.

**Risque.** Si `bounds_redundancy` a raison, alors `nonneg_values`,
`div_guard_safe` et `assume_suppressed` peuvent voir une entrée d'une
fonction A répondre pour un nœud de la fonction B. Conséquences dans l'ordre
de gravité :

- `div_guard_safe` : la garde `INT_MIN / -1` est élidée sur une division qui
  n'a jamais été prouvée → **UB**, comportement dépendant du CPU.
- `nonneg_values` → `positive_range` → même chemin.
- `assume_suppressed` : un `llvm.assume` supprimé à tort → pessimisation.

Si `range` a raison, alors `bounds_redundancy` porte un mécanisme de
numérotation entier (`scan.rs`, 515 lignes) pour rien.

**Correction — trancher, dans le type, une bonne fois.**

L'invariant n'est pas documentable, il est **vérifiable**. Trois étapes :

*Étape 1 — l'affirmation devient une assertion exécutable*, dans
`axle_hir::program::invariants` :

```rust
impl HirProgram {
    /// Tout `HirNodeId` porté par un nœud d'expression ou de statement
    /// est unique dans le programme entier. Les tables `HashMap<HirNodeId,
    /// _>` de ce module (`nonneg_values`, `div_guard_safe`,
    /// `assume_suppressed`, `discharged_faults`, `call_interface_facts`,
    /// `cold_if_arms`, `tail_call_sites`, `inlined_ctor_sites`,
    /// `loop_invariant_divisors`, `call_site_unwind_cleanups`) en
    /// dépendent : une collision fait répondre l'entrée d'une fonction
    /// pour le nœud d'une autre, et une garde de division ou de bornes
    /// tombe sans preuve.
    pub fn assert_node_ids_unique(&self) { … }
}
```

appelée depuis `assert_invariants` (`orchestrate.rs:368-375`) — mais aussi
**en test d'intégration en profil release**, parce qu'un invariant de
correction gardé uniquement par `debug_assertions` ne garde rien de ce qui
est livré.

*Étape 2 — si l'assertion tombe*, alors `bounds_redundancy` a raison et les
quatre tables doivent devenir des champs de nœud (cf. C4). C'est le même
travail, déclenché par la même preuve.

*Étape 3 — si l'assertion tient*, alors `bounds_redundancy/scan.rs` supprime
son compteur séquentiel et lit `HirNodeId`, et le commentaire `scan.rs:18-20`
disparaît.

**Garde.**

- `test_hir_node_ids_are_unique_across_the_whole_program` — sur les ~40
  samples de `tests/samples/compile_pass/`, analyser puis
  `assert_node_ids_unique()`. Rouge dès qu'une passe minte un doublon.
- `test_inline_trivial_does_not_reuse_a_node_id` — le cas précis :
  `inline_trivial` prend l'allocateur (`mod.rs:80`), substitue, le rend ;
  vérifier qu'aucun id substitué ne collisionne avec un id préexistant.
- `test_ctor_inline_does_not_reuse_a_node_id` — le jumeau.

---

### C8 — `P0` — Trois `_ =>` vont dans la mauvaise direction de conservativité

**Symptôme.** Le dépôt applique par endroits une discipline exemplaire :
`loop_arena_scope/checker.rs:178-244` énumère **60+ variantes de
`HirExprKind`** avec la justification écrite (« Enumerated (not `_`) so a
NEW `HirExprKind` … breaks this match »). Trois sites font l'inverse, et
leur défaut ouvre un trou de sûreté, pas une pessimisation.

**Preuve, par ordre de gravité.**

**(a) `hir_analyses/loop_bounds_hoist/scan.rs:228` — `_ => {}` dans
`BodyScan::visit_expr`.**
La passe hisse une garde par itération (`arr[i]` vérifié à chaque tour) en
**un** précheck de préheader `n <= arr.length`. Cette réécriture n'est sûre
que si rien dans le corps ne peut **réallouer** le tableau. Les gardes
explicites sont listées `scan.rs:215-221` : `Call`, `Spawn`, `Await`,
`CoroCreate`, `AwaitTimeout`. Tout le reste tombe dans le wildcard.
Ajoutez demain une variante `HirExprKind` capable de réallouer (une nouvelle
forme d'appel, un builtin de conteneur, une opération de concurrence) et :
`has_call` reste `false` → la garde est hissée → l'accès sort des bornes
**sans trap**. Le sibling `scan.rs:315` (`_ => false` dans
`reads_untracked_memory`) a exactement la même forme.

**(b) `hir_analyses/loop_arena_scope/mod.rs:247` — `_ => false` dans
`expr_is_arena`.**
Une variante qui propagerait une valeur arena ne serait pas reconnue → la
boucle serait classée `arena_per_iteration` → reset de l'arène à chaque
itération → **use-after-free** sur la valeur propagée. Et c'est le **même
module** dont le fichier frère `checker.rs` énumère 60+ variantes pour
exactement cette raison. L'incohérence est interne à un dossier de deux
fichiers.

**(c) `hir_analyses/assume_utility.rs:153` — `_ => {}` dans
`DirectWalker::visit_expr`.**
La passe décide quel `llvm.assume` **retenir**. Sa doc (`assume_utility.rs:
36-45`) affirme que la conservativité doit aller « vers l'émission » (dans le
doute, on émet l'assume). Le wildcard va dans l'autre sens : une nouvelle
forme de garde consommant un fait de borne ne serait pas vue → le paramètre
serait classé inerte → **l'assume serait supprimé**. Ici la conséquence est
une pessimisation, pas un miscompile — mais c'est un défaut qui contredit sa
propre documentation, ce qui est exactement le motif « une garde verte parce
qu'aveugle ».

**(d) Bonus, auto-déclaré : `hir_analyses/termination/mod.rs:304-312`.**
`record_stmt_call_edges` **n'est pas exhaustif par construction**, et le
commentaire l'admet : un nouveau `HirStmtKind` émettant un
`<class>::__dtor` échapperait au gate, laissant un destructeur infini
conserver le `willreturn` de son appelant. `willreturn` est un attribut LLVM
sur lequel le middle-end supprime des boucles — un `willreturn` faux est un
miscompile.

**Risque.** Les quatre sont des bombes à retardement de la même famille : ils
ne cassent rien aujourd'hui, ils cassent **au prochain variant HIR ajouté**,
sans diagnostic. C'est précisément ce que CONV-003 / CONV-028 existent pour
empêcher — mais les watchdogs
(`check_no_hir_stmt_walk_wildcard.sh`, `check_no_manual_full_hir_walk.sh`)
ne visent que les walks de **statements** dans sema, pas les walks
d'**expressions**.

**Correction.**

1. Les trois sites (a)(b)(c) deviennent des matchs exhaustifs sur
   `HirExprKind`, sur le modèle littéral de `loop_arena_scope/checker.rs:
   178-244` — même forme, même commentaire justificatif, une ligne par
   variante avec son verdict.
2. `termination/mod.rs` : `record_stmt_call_edges` devient exhaustif, et le
   commentaire d'aveu (`mod.rs:304-312`) est remplacé par l'énumération.
3. Un nouveau watchdog, jumeau expression du gate statement existant :

```sh
# tools/watchdogs/check_no_hir_expr_walk_wildcard.sh
# Un `match &<expr>.kind` sur HirExprKind, écrit à la main hors d'un
# `impl HirVisit*`, ne porte pas de bras `_`. Motivation : le wildcard
# transforme l'ajout d'un variant en trou de sûreté silencieux, alors
# que l'exhaustivité en fait une erreur de compilation.
# (jumeau de check_no_hir_stmt_walk_wildcard.sh)
```
avec sa fixture rejetée (un walk avec `_ => {}`) **et** sa fixture acceptée
(le même walk énuméré), câblées dans `test_watchdogs.sh`.

**Garde.** Le watchdog est le garde structurel. Les gardes exécutables :

- `test_loop_bounds_hoist_refuses_when_body_reaches_an_unlisted_expr_kind` —
  construit un corps contenant une variante non listée qui peut réallouer,
  assert qu'aucun `bounds_prechecks` n'est posé. Rouge aujourd'hui.
- `test_loop_arena_scope_refuses_when_an_unlisted_expr_propagates_arena` —
  même forme, assert `arena_per_iteration == false`.
- `test_termination_denies_willreturn_when_a_dtor_edge_is_unmodelled` —
  un statement portant un dtor via une variante non modélisée ; assert que
  `willreturn` **n'est pas** stampé.

---

### C9 — `P1` — Trois prouveurs de non-négativité, trois arithmétiques, une seule stampée

> Le §P4 de l'audit racine nomme ce symptôme. Voici les trois arithmétiques
> exactes, le verdict, et la formulation unique.

**Symptôme.** Trois passes prouvent « cette valeur est ≥ 0 », avec trois
domaines différents, aucune ne lisant les deux autres.

**Preuve — les trois arithmétiques, terme à terme.**

| | (a) `index_signedness/nonneg.rs` | (b) `relational/nonneg.rs` | (c) `range/eval.rs` |
|---|---|---|---|
| Domaine | ensemble de `LocalId` | ensemble de `LocalId` | `Interval` par nœud |
| Graines | `let x = <lit ≥0>` (`:40-46`), `for x of <lit ≥0>..hi` (`:47-55`) | toutes définitions d'un local sous hypothèse d'induction (`:52-66`) | littéraux + type + seeds interproc |
| `lit ≥ 0` | oui, **littéral brut seulement** (`0 + 1` refusé, test `:227-238`) | oui (`:145`) | oui |
| `arr.length` | — | **`true` inconditionnel** (`:147`) | via `static_buf_count` |
| `a + b` | — | **seulement** le pas d'auto-induction `slf + c`, `c` littéral ≥0 (`:169-171`) | `fit_or_top`, ⊤ si débordement de type (`eval.rs:74`) |
| `a - b` | — | **`false`** (`:172`) | `fit_or_top` |
| `a * b` | — | **`false`** (`:172`) | `fit_or_top` |
| `a / b` | — | les **deux** opérandes ≥0 (`:155-157`) | `nonneg_div_bound` : `[0, hi]` ssi les deux ≥0 (`tyrange.rs:33-45`) |
| `a % b` | — | les deux ≥0 (`:155-157`) | `rem_by`, suit le signe du dividende (`eval.rs:82`) |
| `a & m` | — | **l'un OU l'autre** ≥0 (`:175-177`) | `and_mask` seulement si masque littéral ≥0 (`eval.rs:101-105`) |
| `a << k` | — | — | `fit_or_top`, `k ∈ 0..127` (`eval.rs:108-111`) |
| `\|`, `^`, `>>`, `>>>` | — | `false` (`:178`) | ⊤ (`eval.rs:114`) |
| Cast | — | `false` (`:178`) | widening = identité, truncation = `fit_or_top`, **autre = ⊤** (`eval.rs:144`) |
| Paramètre | jamais prouvé (test `:123-130`) | `false` | seed interproc (`nonneg_params`) |
| Démolition | **toute** écriture du local, même `i = 5` (`:20,25` + test `:245-252`) | définitions scannées une à une ; `let` sans init, `-=`, `--`, `&x` excluent (`:84-124`) | empoisonnement des locaux adresse-prise (`range/mod.rs:246-252`) |
| **Stampé ?** | **OUI** — `HirFunction::nonneg_locals` (`mod.rs:51`) | **NON** | **partiel** — 2 positions seulement |

**Le détail qui décide.** (c) `range` ne stampe **que deux positions** :
les opérandes d'un `Div`/`Mod` dont les deux côtés sont `is_nonneg()`
(`eval.rs:63-70`) et les arguments d'appel entiers (`eval.rs:272-274`).
L'intervalle d'un local en **tout autre point du programme** est calculé, puis
détruit à la sortie de `interpret_function` (`range/mod.rs:239-240`). C'est le
fait le plus riche des trois, et c'est celui qu'on jette le plus.

**Qui lit qui.**

```
index_signedness ──stampe──▶ f.nonneg_locals
                                 │
        ┌────────────────────────┼────────────────────────┐
        ▼                        ▼                        ▼
  relational/units.rs:67   bounds_redundancy      strength_reduce.rs:85,90
  (lit le champ, puis           /mod.rs:86        ⚠ RECALCULE compute_nonneg_locals
   UNION avec (b) l.68)         (lit le champ)      au lieu de lire le champ

relational/nonneg.rs (b) ──▶ jeté, RECALCULÉ 3 fois :
     fault_lower/mod.rs:127 · relational/mod.rs:509 · relational/units.rs:68

range (c) ──▶ program.nonneg_values (2 positions) ──▶ positive_range.rs:57,78
                                                 ──▶ assume_utility.rs:227
                                                 ──▶ nonneg_params.rs:212

⚠ range NE LIT NI (a) NI (b). (a) et (b) NE LISENT PAS range.
```

**Verdict.** (b) `relational/nonneg.rs` est la plus fine sur les locaux
inductifs (elle prouve `i` d'une boucle d'accumulation que (a) démolit dès la
première écriture). (c) `range` est la plus fine dans l'absolu (elle porte
des bornes hautes, pas juste un signe). (a) est la plus pauvre — et c'est la
seule stampée.

**Correction.** Une seule formulation, sur le nœud, portant l'intervalle
complet et sa provenance :

```rust
// axle_hir/src/expr/payloads.rs — sur HirLocal ET sur HirExpr
/// Ce que sema a prouvé de la plage de valeurs de ce local / de cette
/// expression, et par quelle preuve.
pub value_range: Stamped<ValueRange>,

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueRange {
    /// Rien n'est prouvé : la plage est celle du type.
    Unproven,
    /// Un intervalle prouvé. `lo >= 0` implique la non-négativité ; le
    /// `hi` fini est ce que `index_signedness` et `relational/nonneg`
    /// ne peuvent pas porter.
    Proven { lo: i128, hi: i128 },
    /// Prouvé non-négatif sans borne haute (`arr.length`, un `&` de
    /// masque positif, un paramètre seedé).
    NonNegUnbounded,
}
```

et la `Reason` de `Stamped` porte **laquelle** des trois preuves a répondu :

```rust
pub enum Reason {
    // …
    /// Graine littérale, jamais réécrite (index_signedness).
    LiteralSeedNeverRebound,
    /// Point fixe inductif sur les définitions (relational/nonneg).
    InductiveDefinitions,
    /// Interprétation abstraite convergée (range).
    IntervalFixpoint,
    /// Joint des intervalles d'argument aux sites d'appel (nonneg_params).
    CallSiteJoin,
}
```

**Le plan de convergence, en trois temps** (chacun vert avant le suivant) :

1. **`range` stampe partout.** Aujourd'hui il stampe 2 positions ; il en
   connaît N. Ajouter `HirLocal::value_range` écrit à la sortie de
   `interpret_function`, quand `fx.converged`. Coût : un champ, zéro
   nouvelle analyse. Gain immédiat : `strength_reduce`, `bounds_redundancy`,
   `loop_invariant_divisor` lisent un fait plus fort que celui qu'ils lisent
   ou recalculent.
2. **`relational/nonneg.rs` disparaît** au profit d'une lecture de
   `HirLocal::value_range` (`lo >= 0`), avec ses 3 sites de recalcul. Son
   arithmétique inductive (`slf + c`) est **conservée** en la portant dans
   les transferts de `range` — c'est le seul endroit où (b) bat (c), et
   c'est un ajout de règle, pas une passe.
3. **`index_signedness/nonneg.rs` disparaît** ; `stamp.rs` lit
   `value_range.lo >= 0`. `f.nonneg_locals` reste comme **projection** de
   `value_range` (comme `enum_payload_owns_resource` est la projection de
   `enum_payload_drop`), pour que les deux ne puissent plus diverger.

**Garde.** Un test par étape, chacun rouge sans le fix :

- `test_range_stamps_a_value_range_on_every_converged_local` — une fonction
  à 3 locaux bornés ; assert 3 `Proven`.
- `test_value_range_proves_an_accumulator_index_signedness_demolishes` —
  `let i = 0; while (…) { i = i + 1; a[i]; }` : (a) démolit `i` dès `i = i+1`,
  (b)/(c) le prouvent. Assert `idx_signedness == KnownNonNeg`. **Rouge
  aujourd'hui**, et c'est la démonstration que la convergence gagne quelque
  chose de mesurable, pas seulement du code en moins.
- `test_strength_reduce_reads_the_stamp_instead_of_recomputing` — grep-test
  ou assert que `compute_nonneg_locals` n'a plus qu'un appelant.
- `test_stamped_value_range_names_which_proof_answered` — assert
  `by`/`why` sur les trois formes.

---

### C10 — `P1` — Cinq collecteurs d'« adresse prise » indépendants

**Symptôme.** « Ce local a-t-il eu son adresse prise ? » est la précondition
de toute preuve de flot local (si `&x` s'échappe, aucune analyse locale sur
`x` n'est valide). Cinq passes se posent la question et cinq passes y
répondent chacune de son côté.

**Preuve.**

| Site | Forme | Portée |
|---|---|---|
| `hir_analyses/range/mod.rs:246-252` | `RangeCtx::poisoned` | fonction |
| `hir_analyses/loop_invariant_divisor.rs:38-42,61-76` | `AddrCollector` → `addr_locals` / `addr_params` | fonction **entière**, y compris hors boucle |
| `hir_analyses/termination/counted_for.rs:191-197` | `collect_addr_taken` | corps de boucle |
| `hir_analyses/loop_bounds_hoist/scan.rs:223-227` | dans `BodyScan::visit_expr` | corps de boucle |
| `axle_hir::collect_binding_writes` (canonique) | `record_binding_write` traite `AddrOf` comme une écriture | consommé par `index_signedness/nonneg.rs:20`, `buf_count.rs`, `len_source.rs`, `licm/invariance.rs:61` |

Le cinquième est **le bon** : `axle_hir::record_binding_write` est l'helper
canonique, exhaustif sur `HirLValue`, partagé. Les quatre autres le
réimplémentent avec quatre portées différentes.

**Risque.** Divergence silencieuse. `loop_invariant_divisor` est
sur-strict (un `&d` **après** la boucle disqualifie le diviseur) — bénin, la
passe est une heuristique de coût. Mais `range/mod.rs:246-252` empoisonne des
locaux pour **décider une élision de bornes** : si sa notion d'adresse-prise
diverge de celle de `collect_binding_writes`, un local muté par pointeur peut
garder un intervalle prouvé. Personne ne comparerait jamais les deux.

**Correction.** Un seul fait, stampé, sur `HirLocal` :

```rust
// axle_hir/src/program/function.rs, sur HirLocal
/// Comment l'adresse de ce local circule. Toute analyse de flot local sur
/// ce local n'est valide que pour `AddressFlow::Contained`.
pub address_flow: Stamped<AddressFlow>,

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressFlow {
    /// Aucun `&local` n'existe dans le corps. Toute preuve locale tient.
    Contained,
    /// `&local` est passé à un callee prouvé non-capturant et
    /// non-écrivant (`readonly` + `nocapture`) : la valeur ne peut pas
    /// changer par ce chemin.
    BorrowedReadOnly,
    /// `&local` atteint une position qui peut écrire à travers.
    /// Aucune preuve de valeur locale ne tient.
    EscapesWritable,
}
```

écrit par une passe unique `address_flow` (dérivée de
`hir_passes/addr_taken.rs`, qui existe déjà, 125 lignes), placée **avant**
`range` dans la table des analyses (`requires = &["param_ref_attrs"]` pour
la distinction `BorrowedReadOnly`). Les cinq sites lisent le champ.

Le gain n'est pas seulement l'unification : `BorrowedReadOnly` est un fait
**nouveau** qu'aucun des cinq ne calcule aujourd'hui, et qui débloque les
preuves d'intervalle sur un local passé en `&` à un accesseur pur.

**Garde.**

- `test_address_flow_contained_when_no_addr_of_exists` / `_escapes_writable_
  when_passed_to_a_mutating_callee` / `_borrowed_readonly_when_callee_is_
  readonly_nocapture` — la matrice à trois cellules (CONV-015 : toute
  énumération se teste sur toutes ses cellules).
- `test_range_does_not_prove_an_interval_for_an_escaping_writable_local` —
  le garde de correction : `let i = 0; mutate(&i); a[i];` doit garder sa
  garde de bornes. Rouge si un seul des cinq collecteurs diverge.

---

### C11 — `P2` — Deux arithmétiques d'invariance de boucle, et l'une n'utilise pas l'helper canonique

> Le §P4 de l'audit racine nomme le couple. Voici lequel est correct et
> pourquoi le second reste néanmoins légitime.

**Symptôme.** `hir_passes/licm/invariance.rs` et
`hir_analyses/loop_invariant_divisor.rs` répondent tous deux à « cette
expression est-elle invariante dans cette boucle ? », avec deux collecteurs
d'écritures distincts.

**Preuve.**

| Axe | `loop_invariant_divisor.rs` | `licm/invariance.rs` |
|---|---|---|
| Formes acceptées | `Local` / `Param` **nus** ; `_ => false` (`:232`) — pas même un littéral | arbre arithmétique arbitraire, feuille par feuille (`:264-290`) |
| Collecteur d'écritures | `AssignCollector` maison (`:106-128`) | **`axle_hir::record_binding_write`** (`:61-65`) — l'helper canonique |
| Adresse prise | fonction entière (`:38-42`) — sur-strict | ce que voit `record_binding_write` |
| Portée d'un `VariableDecl` | **tout** `let` dans le corps compte comme écriture (`:120-127`) | `body_decls`, même effet |
| Gardes supplémentaires | aucune | pureté (`:314-326`), non-trappant (`:132-152`), non-écriture-mémoire (`:193-200`) |
| Conséquence d'une erreur | **perf seulement** — `axle_sdiv_magic` est pur, LLVM hisse lui-même, résultat bit-identique (doc `:6-23`) | **correction** — LICM déplace physiquement le calcul |

**Verdict.** `licm/invariance.rs` est la version correcte et la plus forte.
`loop_invariant_divisor.rs` est **volontairement** plus pauvre, et c'est
défendable : son domaine est une heuristique de coût. Ce n'est donc pas une
duplication à fusionner de force — c'est une duplication à **rendre
dérivée** : le prouveur pauvre doit être une *projection* du riche, pas une
seconde implémentation.

**Correction.**

1. `loop_invariant_divisor.rs` supprime `AssignCollector` (`:102-128`) et
   appelle `licm::invariance::LoopDeps::collect`. Zéro changement de
   comportement attendu sur les formes qu'il accepte (`Local`/`Param` nus) ;
   il gagne la couverture exacte de `record_binding_write` sur les écritures
   nichées dans un lvalue index — que son collecteur maison peut rater.
2. `LoopDeps` remonte de `hir_passes/licm/` vers `hir_shared/loop_deps.rs`,
   à côté de `local_writes.rs` — c'est exactement la même famille de fait
   partagé (« qu'est-ce que ce corps écrit »), et `hir_shared/mod.rs:22-25`
   décrit déjà `local_writes` dans ces termes.

**Garde.**

- `test_loop_invariant_divisor_sees_a_write_nested_in_an_index_lvalue` —
  `while (…) { a[d] = 1; x / d; }` où `d` est écrit via `a[d] = …` — non,
  précisément : un corps où le diviseur est écrit **à travers** une forme
  d'lvalue que `AssignCollector` ne modélise pas. Assert que le diviseur
  n'est **pas** stampé invariant. Rouge aujourd'hui si le collecteur maison
  la rate.
- `test_loop_deps_is_the_only_write_collector_for_loops` — le grep-test qui
  empêche une troisième implémentation d'apparaître.

---

### C12 — `P1` — Des analyses entières s'effondrent en un booléen

**Symptôme.** Plusieurs passes calculent une structure riche, qui répondrait
à « pourquoi cette stratégie a-t-elle été choisie ? », et n'en écrivent
qu'un bit. Le HIR ne peut alors plus expliquer ses propres décisions — ce qui
est exactement l'objectif du chantier (« le HIR doit être riche »).

**Preuve, les cas les plus coûteux.**

| Fait riche | Calculé en | Ce qui survit |
|---|---|---|
| `Checker { has_arena_alloc, escapes }` — **248 lignes**, match exhaustif sur 60+ variantes | `loop_arena_scope/checker.rs` | **un `bool`** `arena_per_iteration` (`mod.rs:194`) |
| `LocalTermination { has_loop, has_unproven_loop, call_in_loop, has_opaque_call, callees }` | `termination/mod.rs:142-155` | **2 `bool`** (`:167-173`), et les entrées égales au défaut sont **filtrées** (`:132`) — on ne distingue plus « analysé et négatif » de « jamais analysé » |
| `steps` exact de l'induction multiplicative + facteur + valeur d'entrée + plafond de type | `mul_induction.rs:238-251` | `AtMost(NonZeroU32)` (`:92`) |
| `BodyFacts { indexed, mutated, declared_in_body, has_call }` | `loop_bounds_hoist/scan.rs:106-118` | les `bounds_prechecks` + les flips `Elided` |
| `tested_params: HashMap<FunctionId, HashSet<u32>>` (point fixe interprocédural complet) | `assume_utility.rs:70-96` | `assume_suppressed: HashSet<HirNodeId>` |
| `Verdict` riche de la décharge de faute (le *pourquoi* de l'échec) | `relational/mod.rs:300` | `v.proven()` (`:302`) — le reste ne va qu'au trace |
| Environnement d'intervalles complet en tout point | `range/interp.rs` | 2 positions (cf. C9) |
| Résumés de sortie `Dbc` par fonction | `relational/whole_program.rs:258-262` | rien — recalculé **à chaque round** |
| `HelperPreconditions` | `relational/invariant.rs` | rien — non publiées |
| `granted_entry_facts` | `relational/whole_program.rs:372` | rien |
| `size_effect::size_effects(program)` | `relational/mod.rs:135` | rien — recalculé 3× |
| `grow::grow_helpers` / `method_table` | `relational/mod.rs:123-124` | rien — recalculés 5× (`mod.rs:427,441,460,485`, `fault_lower/mod.rs:105`) |

**Risque.** Trois effets, tous constatés dans le dépôt :

1. **Recalcul** — `relational/**` recalcule `size_effects`, `grow_helpers`,
   `method_table`, `node_kills` (`flow.rs:386` + `propose.rs:115,244`) et
   `index_keys` (`flow.rs:199`, à chaque round de chaque unité). Le coût est
   réel et invisible.
2. **Indébuggabilité** — quand une garde de bornes n'est pas élidée sur un
   programme où elle devrait l'être, il n'existe aucun moyen de le savoir
   depuis le HIR : le `Verdict` qui portait la raison a été réduit à un
   `bool` et la trace est derrière `AXLE_REL_TRACE`.
3. **Filtrage destructeur** — `termination/mod.rs:132` supprime les entrées
   égales au défaut. Un lecteur ne peut plus distinguer « prouvé non
   terminant » de « jamais analysé », ce qui est exactement la distinction
   dont dépend la sûreté de `willreturn`.

**Correction.** Le patron est déjà décidé pour ce chantier : `Stamped<T>` +
un enum riche à match total, avec une variante qui porte **la raison**.
Trois exemples complets :

```rust
// 1. loop_arena_scope — remplace le bool `arena_per_iteration`
/// Ce que sema a conclu du cycle de vie des allocations arena de ce corps
/// de boucle, et pourquoi. Codegen lit `Resettable` pour émettre le reset
/// par itération ; les autres variantes disent au lecteur humain ce qui a
/// bloqué.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArenaLoopScope {
    /// Aucune allocation arena dans le corps : rien à réinitialiser.
    NoArenaAlloc,
    /// Les allocations arena du corps ne survivent pas à l'itération.
    /// Codegen émet un `arena_reset` en fin de corps.
    Resettable,
    /// Une valeur arena s'échappe. La variante nomme par où, pour que le
    /// « pourquoi pas » soit lisible depuis le HIR.
    Escapes(ArenaEscapeReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArenaEscapeReason {
    /// Stockée dans un local déclaré hors de la boucle.
    StoredInOuterLocal(LocalId),
    /// Stockée dans un champ.
    StoredInField { class: TypeId, field: u32 },
    /// Retournée.
    Returned,
    /// Passée à un callee qui peut la retenir.
    PassedToRetainingCall(FunctionId),
    /// Atteint une position de capture (closure, spawn, await).
    Captured,
    /// Une variante `HirExprKind` non modélisée a été rencontrée. La
    /// variante existe pour que le défaut soit EXPLICITE et lisible, pas
    /// pour qu'un `_ => false` le cache (cf. C8).
    UnmodelledExpr,
}

// 2. termination — remplace les 2 bool, et surtout le filtrage
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Termination {
    /// Jamais analysée. DISTINCT de `MayNotTerminate` — c'est la
    /// distinction que le filtrage par défaut actuel détruit.
    Unanalysed,
    /// Prouvée terminante : `willreturn` + `mustprogress`.
    Terminates,
    /// Prouvée progressante mais pas terminante : `mustprogress` seul.
    ProgressesOnly,
    /// Non prouvée. La variante nomme ce qui a bloqué.
    Unproven(TerminationBlocker),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminationBlocker {
    /// Une boucle dont la borne n'est pas prouvée.
    UnprovenLoop,
    /// Un appel opaque (natif, indirect, vtable) dans une boucle.
    OpaqueCallInLoop,
    /// Un callee non prouvé.
    Callee(FunctionId),
    /// Une arête d'appel implicite (ctor / dtor) non modélisée.
    UnmodelledCallEdge,
}

// 3. mul_induction — remplace `AtMost(NonZeroU32)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MulTripBound {
    /// Non prouvée.
    Unknown,
    /// `cap` part de `start`, est multiplié par `factor` jusqu'à
    /// dépasser `need`, plafonné par la largeur du type. Les quatre
    /// composantes sont ce que `AtMost(n)` détruit — et ce dont un
    /// lecteur a besoin pour vérifier le calcul à la main.
    Geometric { start: i64, factor: u32, steps: u32, ty_bits: u32 },
}
```

**Garde.** Pour chacun, la règle du dépôt : le test doit changer de couleur
si le fait est faux, pas si le code change de forme.

- `test_arena_loop_scope_names_the_escape_position` — trois corps, trois
  variantes `ArenaEscapeReason` attendues. Un match total force le prochain
  ajout à passer ici.
- `test_termination_distinguishes_unanalysed_from_unproven` — assert qu'une
  fonction jamais visitée porte `Unanalysed` et **pas** `Unproven`. Rouge
  aujourd'hui : le filtrage `termination/mod.rs:132` les confond.
- `test_mul_trip_bound_carries_the_factor_and_the_start` — assert les quatre
  composantes sur `cap = 1; while (cap < n) cap = cap * 2;`.
- `test_relational_size_effects_are_computed_once` — un compteur de passage
  (ou une assertion sur `AnalysesRun`) prouvant que `size_effects` n'est
  calculé qu'une fois par programme.

---

### C13 — `P0` — `auto_vectorize` vectorise `d[i] = -s[i]` sans jamais vérifier les bornes de `s`

**Symptôme.** Ce n'est pas une bombe à retardement : c'est un miscompile
présent dans l'arbre. `auto_vectorize` refuse par contrat de vectoriser une
boucle dont un accès n'est pas prouvé en bornes — le module l'écrit
lui-même (`auto_vectorize/mod.rs:35-37`) : *« vectorising it would silently
replace that trap with a heap over-read/overflow »*. Le miroir chargé de
lister les receveurs à vérifier ne connaît pas la forme unaire que
l'émetteur, lui, accepte.

**Preuve.**

```rust
// hir_passes/auto_vectorize/legality.rs:105-120
// Le commentaire :
//   « The RHS shape is the one `Vectorizer::build_vec` admits (same-index
//     loads, splat leaves, `+ - *`), so this walk mirrors that structure. »
pub(super) fn collect_index_receivers<'e>(expr: &'e HirExpr, out: &mut Vec<&'e HirExpr>) {
    match &expr.kind {
        HirExprKind::Index(ix) => { out.push(ix.receiver.as_ref()); collect_index_receivers(&ix.idx, out); }
        HirExprKind::ArithBinary(ab) => { collect_index_receivers(&ab.lhs, out); collect_index_receivers(&ab.rhs, out); }
        _ => {}          // ← ligne 118
    }
}
```

```rust
// hir_passes/auto_vectorize/emit.rs:93 — ce que build_vec accepte RÉELLEMENT
HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) && !ctx.shape.elem.is_float() => { … }
```

Le commentaire est faux. La chaîne complète, sur `d[i] = -s[i]` en lanes
entières :

1. `mod.rs:297` — `build_vec(...)` **réussit** (l'arm `Neg` existe).
2. `mod.rs:311` — `collect_index_receivers(rhs, &mut sources)` tombe dans
   `_ => {}` : `sources` est **vide**.
3. `mod.rs:309-313` — `for src in sources { … index_bounds_proven_safe(src, …) }`
   ne s'exécute **jamais**. `s` n'est jamais soumis à la preuve.
4. La boucle est vectorisée. Le `VectorOp::Load` émis est `Elided` par
   contrat (`mod.rs:28-30`).

Si `s.static_buf_count < hi`, le load scalaire d'origine était `Checked` et
aurait trappé. Le load vectoriel lit hors du buffer, silencieusement.

**Aggravant — la doc du module est périmée et cache le bug.**
`auto_vectorize/mod.rs:78-79` affirme : *« Pure-unary maps (`d[i] = -s[i]`)
need a vector unary op the HIR has no node for and are left scalar »*. C'est
la description d'un état antérieur. L'arm `Neg` a été ajouté à `emit.rs:93`
sans que ni le miroir `collect_index_receivers` ni la doc ne suivent. C'est
exactement le motif que `CLAUDE.md` nomme : *« A justification that names a
mechanism dies with it. »*

**Risque.** Sur-lecture de tas / débordement, sans trap, sans diagnostic,
dans un binaire optimisé. La classe de bug la plus coûteuse du dépôt.

**Correction.** Le problème de fond n'est pas l'arm manquant : c'est
qu'**une reconnaissance de forme est écrite deux fois** (`build_vec` construit,
`collect_index_receivers` inspecte) et tenue en phase par un commentaire.
Le fix qui tient :

```rust
// hir_passes/auto_vectorize/emit.rs — build_vec collecte en construisant
/// Ce que la reconstruction vectorielle a produit, ET tous les receveurs
/// indexés qu'elle a lus. Les deux sortent du MÊME parcours, donc une
/// forme admise par la reconstruction ne peut pas échapper à la preuve
/// de bornes : il n'y a plus deux listes à tenir en phase.
pub(super) struct VecBuild<'e> {
    pub expr: HirExpr,
    pub index_receivers: Vec<&'e HirExpr>,
}

fn build_vec<'e>(ctx: &mut VecCtx, rhs: &'e HirExpr) -> Option<VecBuild<'e>> { … }
```

et `collect_index_receivers` **est supprimé**. `mod.rs:290-313` lit
`build.index_receivers` au lieu de rappeler un second walk. Bénéfice
secondaire : `build_vec` n'est plus exécuté deux fois par boucle (aujourd'hui
il l'est — `mod.rs:290-297` l'appelle uniquement pour son verdict `Some`/`None`
et **jette** le sous-arbre construit, `mod.rs:287-288`).

**Garde.** Trois tests, le premier obligatoirement rouge sans le fix :

- `test_auto_vectorize_refuses_a_negated_load_whose_source_is_not_proven_in_bounds`
  — sample `tests/samples/compile_pass/` : `let s = i32[4]; let d = i32[8];
  for (i of 0..8) { d[i] = -s[i]; }` ; assert que la boucle **n'est pas**
  vectorisée (aucun `VectorOp::Load` dans le HIR émis). **Rouge aujourd'hui.**
- `test_auto_vectorize_negated_load_traps_at_runtime_when_out_of_bounds` — le
  garde qui compte : un sample qui **tourne**, dont le code de sortie est
  celui du trap OOB. Une élision fautive change le code de sortie ; un
  comptage de lignes d'IR ne l'aurait pas vu.
- `test_build_vec_reports_every_index_receiver_it_consumed` — pour chaque
  forme admise par `build_vec` (`Index`, `ArithBinary`, `Unary(Neg)`, splat,
  FMA), assert que `index_receivers` contient exactement les receveurs lus.
  Le test qui empêche la prochaine divergence.

---

### C14 — `P0` — Les deux étages de reclaim ne voient pas `spawn`, et libèrent un buffer que le thread détient

**Symptôme.** `drop_insertion` réclame la valeur remplacée d'un local owned
réassigné. La décision « ce local a-t-il échappé ? » est prise par deux
walkers qui ne modélisent **pas** `HirExprKind::Spawn`, alors que le
collecteur frère `collect_moved_out` le modélise précisément parce qu'un
`spawn(local)` transfère la propriété au thread.

**Preuve.**

| Walker | Site | `Spawn` traité ? | `Throw` traité ? |
|---|---|---|---|
| `drop_insertion/collectors.rs:290-294` (`collect_moved_out`) | — | **oui** | oui |
| `drop_insertion/local_reclaim.rs:217` (`Scan::visit_expr`) | `_ =>` | **NON** | — |
| `drop_insertion/local_reclaim.rs:177` (`Scan::visit_stmt`) | `_ =>` | — | **NON** |
| `drop_insertion/local_cfg.rs:308` (`EscapeWalk::visit_expr`) | `_ =>` | **NON** | — |
| `drop_insertion/local_cfg.rs:194-197` | — | — | oui |

Et aucun des deux chemins de reclaim ne consulte `moved_out` :
`drop_insertion/mod.rs:476-477` remplit `reclaim_locals` / `reclaim_flow_sites`
depuis `local_reclaim` seul ; `handle_stmt.rs:202` ne teste que ces deux
ensembles.

**Le programme fautif.**

```
let s = <alloc frais>;   // T[] ou HeapOwned<T>, candidat au reclaim
spawn(s);                // ← ni Scan ni EscapeWalk ne le voient
s = <alloc frais>;       // ← reclaim émis : FreeArray / DropOwnedObject sur l'ancien s
```

Le `FreeArray` / `DropOwnedObject` préfixé au store libère un buffer que le
thread détient encore. `Throw` a exactement la même forme, avec une
divergence supplémentaire : `local_cfg.rs:194-197` le traite, `local_reclaim.
rs:177` non — les **deux étages du même mécanisme** ne sont pas d'accord.

**Couverture actuelle.** `local_reclaim.rs:323-419` et `local_flow.rs:208-263`
ne couvrent **ni `Spawn` ni `Throw`**.

**Risque.** Use-after-free / double-free cross-thread. Le pire cas du modèle
mémoire, sur le chemin où il est le plus difficile à reproduire.

**Correction.** Trois gestes, dont le troisième est le seul structurel.

1. `Spawn` et `Throw` deviennent des arms explicites dans les deux walkers.
2. Les deux chemins de reclaim consultent `moved_out` :
   `drop_insertion/mod.rs:476-477` intersecte `reclaim_locals` avec le
   complément de `moved_out`.
3. **Le geste qui empêche la récidive** — les quatre scanners de locaux
   échappants (`local_reclaim.rs:180-227`, `local_cfg.rs:292-317`,
   `reclaim_facts.rs:190-257`, `field_reclaim/eligibility.rs:215-282`) sont
   *le même code à quatre exemplaires avec quatre listes d'arms différentes*.
   Ils fusionnent en **un** walker exhaustif dans `hir_shared/`, sur le modèle
   littéral de `hir_shared/param_capture.rs:176-255` (énumération complète,
   zéro `_`, avec la politique injectée par le consommateur) :

```rust
// hir_shared/local_escape.rs — le pendant `LocalId` de param_capture
/// Le seul walk « ce local quitte-t-il le contrôle de cette frame ? ».
/// Énumération exhaustive de `HirExprKind` et `HirStmtKind` : un nouveau
/// variant casse la compilation ici, ce qui est le comportement voulu —
/// un variant avalé par un `_` a déjà produit un double-free (`Spawn`,
/// absent de deux des quatre copies qu'il remplace).
pub(crate) fn escaping_locals(body: &HirBlock, policy: &dyn LocalEscapePolicy)
    -> HashSet<LocalId>;

/// Ce que chaque consommateur décide seul, comme `param_capture` le fait
/// déjà pour ses arguments d'appel.
pub(crate) trait LocalEscapePolicy {
    /// Un argument passé à ce callee dans cette position est-il déplacé ?
    fn arg_is_moved(&self, target: &HirCallTarget, pos: u32) -> bool;
    /// Un `spawn` compte-t-il comme échappement pour ce consommateur ?
    /// (Réponse attendue : `true` partout. Le trait existe pour que la
    /// réponse soit ÉCRITE, pas pour qu'elle soit oubliée.)
    fn spawn_escapes(&self) -> bool { true }
}
```

**Garde.**

- `test_local_reclaim_does_not_reclaim_a_local_moved_into_spawn` — le
  programme fautif ci-dessus ; assert qu'aucun `FreeArray` /
  `DropOwnedObject` n'est inséré avant le store. **Rouge aujourd'hui.**
- `test_local_reclaim_does_not_reclaim_a_local_thrown` — le jumeau `Throw`.
- `test_spawn_then_reassign_exits_cleanly` — le sample qui **tourne** :
  `spawn` un buffer, réassigne, joint le thread et lit le buffer. Le code de
  sortie change si le reclaim libère trop tôt.
- `test_local_escape_policy_answers_spawn` — la cellule qui, une fois le
  trait en place, ne peut plus être oubliée en silence.

---

### C15 — `P0` — Un `RefcountDec` est émis inconditionnellement là où l'`Inc` jumeau est parfois refusé

**Symptôme.** Le module `refcount_balance` revendique l'égalité des
ensembles inc/dec (`refcount_balance.rs:44-55`), et cette égalité tient pour
la classe de sites qu'il traite. Mais le producteur du `Dec` n'est pas dans
ce module : c'est `drop_insertion`, et il ne pose pas la même condition.

**Preuve.**

```rust
// hir_passes/drop_insertion/handle_decl.rs:222-235
// Enregistre un RefcountDec de fin de portée pour TOUTE liaison
// strong-shared, sans condition.

// hir_passes/refcount_balance.rs:201-238  (aliased_shared_source)
// :209-211
if !src.is_read_only_expr() {
    return None;          // ← aucun Inc émis
}
```

Le commentaire `refcount_balance.rs:205-208` affirme que le pire cas est
« a leak rather than a double-free ». **La direction est inversée** : un
`Dec` sans `Inc` décrémente un compte qui n'a jamais été levé → libération
prématurée, pas fuite.

**Risque.** Le cas est étroit — il faut un `let q = <init impure qui aliase
une référence Shared existante>` — mais il est réel, et l'argument écrit ne
le couvre pas. Le motif est celui que `CLAUDE.md` nomme : *« Say which way
"conservative" runs. »* Ici la prose dit une direction et le code en fait
une autre.

**Correction.** Le fait « ce binding a-t-il reçu son inc de co-propriété ? »
doit être **stampé**, pas déduit deux fois par deux modules :

```rust
// axle_hir — sur HirVariableDecl
/// L'inc de co-propriété que `refcount_balance` a émis pour cette
/// liaison, ou la raison de son absence. `drop_insertion` LIT ce champ
/// pour décider s'il pose le dec de fin de portée : un dec sans inc
/// décrémente un compte jamais levé et libère trop tôt.
pub rc_coownership: Stamped<RcCoownership>,

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RcCoownership {
    /// Le type n'est pas strong-refcounted : ni inc ni dec.
    NotRefcounted,
    /// Un `RefcountInc` a été émis ; le dec de fin de portée est dû.
    IncEmitted,
    /// La liaison prend possession d'une allocation fraîche (pas d'alias) :
    /// pas d'inc, mais le dec de fin de portée EST dû.
    FreshOwner,
    /// L'initialiseur n'est pas prouvé lecture-seule, donc aucun inc n'a
    /// pu être émis. Le dec de fin de portée NE DOIT PAS l'être.
    IncRefusedImpureSource,
}
```

`handle_decl.rs:222-235` devient un `match` total sur cet enum. Le compilateur
Rust garantit alors que l'ajout d'une quatrième raison force une décision
explicite côté drop.

**Garde.**

- `test_no_scope_exit_dec_when_the_coownership_inc_was_refused` — un `let q =
  <init impure aliasant un Shared>` ; assert qu'aucun `RefcountDec` n'est
  posé. Rouge aujourd'hui.
- `test_shared_alias_from_impure_init_exits_cleanly` — le sample qui tourne,
  code de sortie vérifié (une libération prématurée le change).
- `test_rc_coownership_matrix` — les quatre cellules de l'enum, chacune
  associée au geste attendu côté drop (CONV-015).

---

### C16 — `P1` — Trois trous d'échappement supplémentaires de la même famille

Regroupés parce qu'ils ont la même cause (un `_ =>` dans un walk
d'échappement), la même correction (énumération exhaustive) et le même
garde structurel (le watchdog de C8).

**(a) `hir_analyses/ffi_string_ownership/mod.rs:337-388` — `_ => {}` (`:387`).**
Positions d'échappement énumérées : `Call`, `Assign` (2 formes), `Compound`,
`StructInit`, `ArrayInit`, `ArrayRepeat`, `EnumCtor`. **Manquent** :
`TupleInit`, `HeapArrayInit`, `ArrayConcat`, `Closure`, `Spawn`.
Conséquence : `let t = (s, 1)` ou `[...arr, s]` gare le pointeur candidat dans
un agrégat, le flag `owns_ffi_string` **survit**, et le free de fin de portée
laisse le tuple / l'array avec un pointeur pendant. C'est l'inverse exact de
la direction conservatrice que le module revendique (`:16-22`).

**(b) `hir_analyses/shared_weak_usage.rs:44-53` — `_ => continue` (`:48`).**
La boucle sur `program.types` matche `Struct | Class | Exception` et ignore
`HirTypeDef::Enum { variants }`. Un `Weak<T>` dans un payload de variante est
invisible → `program_weak_free = true` → le dernier drop strong saute le
décrément atomique du weak count → **UAF sur un `Weak` vivant**. Le module
jumeau `thread_locality/mod.rs:117-119` aplatit explicitement les payloads de
variantes pour cette raison exacte, avec un test dédié (`:681-706`).
Atténué en pratique par `WeakScanner` (`:109`, qui teste `ty_mentions_weak`
sur chaque expression), mais l'asymétrie entre deux modules gardiens du même
invariant refcount est structurelle, pas voulue. Son sibling
`shared_weak_usage.rs:93` (`_ => false` dans `ty_mentions_weak`) a la même
forme, face à `thread_locality/mod.rs:141-175` et `:189-228` qui énumèrent
sans wildcard.

**(c) `hir_analyses/param_abi_attrs.rs:132` — `_ => false` dans
`param_lowers_to_pointer`.** Ce n'est pas un walk mais il pilote le compteur
`pointer_params` (`:73-77`). Un type qui *lower* en pointeur mais tombe dans
le `_` fait passer une fonction à 2 pointeurs pour une fonction à 1 pointeur,
et lui accorde le `noalias` **structurel** sur un pointeur réellement aliasé.
LLVM réordonne ou supprime alors un load. **C'est le seul wildcard du
périmètre qui *ouvre* un canal de miscompile au lieu de le fermer** — tous
les autres refusent une optimisation.

**Correction.** Les trois deviennent exhaustifs (patron
`loop_arena_scope/checker.rs:178-244`). Pour (c), la bonne formulation n'est
pas un prédicat mais un fait porté par le type, comme le chantier l'a déjà
fait pour `alias_class` et `enum_payload_drop` :

```rust
// axle_hir/src/ty/classify.rs — à côté de enum_payload_drop()
impl HirType {
    /// Comment ce type se présente dans la signature LLVM. Match TOTAL :
    /// le compteur `pointer_params` de `param_abi_attrs` en dépend pour
    /// accorder ou refuser le `noalias` structurel, et un type mal classé
    /// accorde `noalias` à un pointeur aliasé.
    pub fn abi_form(&self) -> AbiForm { … }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiForm {
    /// Scalaire passé par valeur (i8..i64, f32/f64, bool, char).
    ByValueScalar,
    /// Pointeur : la valeur passée est une adresse.
    Pointer,
    /// Agrégat passé par valeur (tuple, petit struct).
    ByValueAggregate,
    /// Unit : aucun paramètre LLVM.
    Absent,
}
```

`param_lowers_to_pointer` devient
`matches!(ty.abi_form(), AbiForm::Pointer)` — une projection, comme
`enum_payload_owns_resource` l'est de `enum_payload_drop`.

**Garde.**

- `test_ffi_string_flag_dropped_when_the_string_enters_a_tuple` /
  `_an_array_concat` / `_a_closure_capture` — trois cellules, chacune rouge
  aujourd'hui.
- `test_shared_weak_usage_sees_a_weak_in_an_enum_payload` — assert
  `program_weak_free == false`. Le jumeau existe déjà côté
  `thread_locality` (`:681-706`) ; celui-ci manque.
- `test_abi_form_matrix` — une cellule par variante de `HirType`, sur le
  modèle des tests de `enum_payload_drop`.
- `test_noalias_refused_when_a_second_pointer_param_is_unclassified` — le
  garde de non-régression du compteur.

---

### C17 — `P1` — La famille boucles/scalaire de `hir_passes/**` ne pilote **aucun** moteur du kernel

**Symptôme.** Sur les 40 fichiers de la famille (`licm`, `cse`,
`auto_vectorize`, `array_idioms`, `monotonic_break`, `self_tail_call`,
`strength_reduce`, `realloc_idiom`, `peephole`, `const_fold`, `dce`,
`inline_trivial`, `ctor_inline`, …), le nombre d'occurrences de
`axle_sema_kernel` est **zéro**. Les moteurs existent, sont publics, sont
testés, et ne sont pas appelés.

**Preuve — ce qui est réécrit à la main, et l'API exacte qui le remplace.**

| Site fait main | Ligne | API kernel |
|---|---|---|
| `inline_trivial/mod.rs` `for _ in 0..MAX_ITERATIONS` + drapeau `substituted` | `:88-104` | `dataflow::iterate_to_fixpoint(init, max_iters, step) -> Fixpoint<S>` (`dataflow/mod.rs:216`) |
| `dce.rs` `for _ in 0..MAX_FIXEDPOINT_ITERATIONS` + « la longueur s'est-elle stabilisée » | `:66-73` | idem |
| `licm/invariance.rs` invariance de boucle syntaxique mono-passe | `:40-290` | `dataflow::loop_invariant::assume_verify_loop_invariants(n, max_rounds, solve) -> LoopInvariants` (`loop_invariant.rs:101`) — co-inductif, fail-closed, avec `converged` |
| `licm/mod.rs` + `peephole` + `const_fold` : le point fixe est déporté dans la **table d'ordonnancement** (`const_fold_cleanup` / `peephole_cleanup`) | `transforms_schedule.rs:147-157` | idem — un point fixe explicite au lieu d'une seconde ligne de table |

`Fixpoint<S>` et `iterate_to_fixpoint` sont exportés `pub` et **jamais
utilisés dans tout `hir_passes/`**. `assume_verify_loop_invariants` est
utilisé par `relational/whole_program.rs:389` — donc l'API est connue du
dépôt, mais pas de la famille qui en a le plus besoin.

**Le cas qui n'est pas cosmétique — `drop_insertion/local_flow.rs`.**

```rust
// hir_passes/drop_insertion/local_flow.rs:83-89
let max_iters = (preds.len() as u32).saturating_add(k as u32).saturating_add(4);
//                                                                          ^^^ nombre nu
let out = forward_dataflow(/* … */);   // ← et non forward_dataflow_converged
```

Deux défauts composés :

1. Le `+ 4` est un nombre nu, non nommé, non constante, non testé. Le
   commentaire (`:83-84`) justifie « diameter × height (height 3) » alors que
   la formule est `nodes + slots + 4`.
2. `forward_dataflow` **ne rapporte pas la convergence** ; le kernel expose
   `forward_dataflow_converged` (`forward.rs:155-167`) précisément pour ça.
   Si le cap s'épuise, la dernière ronde est consommée **comme si elle avait
   convergé**. Sur un treillis qui monte `Bottom → Unique → Aliased`, un cap
   prématuré laisse un slot en `Unique` avant que l'`Aliased` porté par la
   back-edge n'arrive → **un reclaim émis sur une valeur encore aliasée**,
   c'est-à-dire un use-after-free.

C'est exactement le geste que `range/interp.rs:228` et `relational/flow.rs:320`
font correctement (cf. C3), et que ce site ne fait pas.

**Correction.**

1. `local_flow.rs:89` passe à `forward_dataflow_converged` ; sur
   `!converged`, il retourne l'ensemble **vide** de sites prouvés uniques
   (aucun reclaim flow-sensible), pas l'état de la dernière ronde.
2. Le cap devient `axle_common::limits::DROP_FLOW_MAX_ROUNDS`, avec sa
   direction de conservativité documentée (cf. C3).
3. `dce` et `inline_trivial` passent à `iterate_to_fixpoint`, ce qui rend le
   « cap atteint » observable au lieu d'être avalé.
4. `licm/invariance.rs` : la migration vers `assume_verify_loop_invariants`
   n'est **pas** un prérequis (sa sur-approximation syntaxique est correcte
   pour la famille d'arbres restreinte qu'il traite). C'est un jalon P2, mais
   il faut noter ce qu'il débloque : aujourd'hui l'ordre de déclaration est
   porteur (`drain_hoistable` balaie en ordre programme, `licm/mod.rs:309-329`),
   donc `let b = a * s; let a = w * h;` — deux `let` dans le désordre — ne
   peut structurellement jamais être hissé.

**Garde.**

- `test_local_flow_reports_no_unique_site_when_the_dataflow_did_not_converge`
  — un CFG dont le point fixe dépasse le cap ; assert zéro site. **Rouge
  aujourd'hui** (le résultat non convergé est consommé).
- `test_dce_reports_when_its_fixpoint_cap_was_reached` — assert
  `Fixpoint::converged` sur une entrée pathologique.
- Le watchdog de C3 (`check_no_inline_threshold.sh` étendu) attrape le `+ 4`
  nu s'il est exprimé en constante ; pour un littéral inline, c'est
  `reviewer`.

---

### C18 — `P1` — Cinq lowerings HIR→CFG, et aucun n'utilise `StructuredCfg`

> Le §P4 de l'audit racine compte trois constructeurs de CFG. Il y en a
> **cinq**, et le diagnostic exact n'est pas celui qu'on croit : quatre des
> cinq utilisent **déjà** `CfgGraph` du kernel. Ce qui est réécrit cinq fois,
> c'est la **discipline de lowering structuré** — et le kernel l'offre aussi,
> sous le nom de `StructuredCfg`, avec **zéro consommateur**.

**Preuve.**

| Site | Lignes | `CfgGraph` ? | `StructuredCfg` ? | `break`/`continue` |
|---|---:|---|---|---|
| `hir_passes/drop_insertion/local_cfg.rs` | 370 | **oui** (`:34`, `:77`) | non | **bail global** (`:156-159`) |
| `hir_analyses/bounds_redundancy/scan.rs` | 515 | **oui** (`:88`) | non | `Vec::new()`, aucune arête (`:232`) |
| `hir_analyses/relational/cfg.rs` | 449 | **oui** (`:35`, `:54`) | non | via `stmt.rs`, bail (`:156`) |
| `hir_passes/async_lowering/segments.rs` | 745 | **oui** (`:103`) | non | — |
| `hir_analyses/bounds_dom.rs` | 876 | **non** — `ScopeStack` à la place | non | `clear_all` |

`axle_sema_kernel::graph::structured::StructuredCfg` (`structured.rs`, 414
lignes) existe et offre exactement ce que les cinq réinventent :
`open_loop(header, exit_join)` / `close_frame()` / `innermost_loop()` /
`loop_depth()` (`:120-141`), `jump(Jump::{Break,Continue}, frontier) ->
Result<Vec<usize>, NoEnclosingLoop>` (`:150`), `close_loop(header,
body_exits)` (`:173`), `record_exit` / `record_exits` / `exits()` (`:182-200`).
**Aucun appelant dans tout `crates/`.**

**Ce que la réinvention coûte, concrètement.**

- **`local_cfg.rs` — `break` fait échouer la fonction entière.** `Break` et
  `Continue` ne sont pas énumérés, donc ils tombent dans le `_ =>
  { self.bailed = true; … }` (`:156-159`). **Une seule boucle avec un `break`
  et le reclaim flow-sensible ne s'applique plus nulle part dans la
  fonction.** Idem `DoWhile`, `ForLoop`, `ForOf`, `TryCatch`, `TryResources`,
  `Synchronized`, `Defer`, `SuperCall`, `Free`, `ArrayFill/Copy/Move`.
- **`local_cfg.rs:151` — la sortie de boucle EST le header.** Le kernel
  documente précisément ce piège (`structured.rs:30-38`) : la sortie doit
  être un *join* distinct du nœud « garde fausse », sinon l'état post-boucle
  porte `¬c` sur un chemin où `c` tenait. Ici c'est sauf **uniquement** parce
  que `break` fait bailer — c'est-à-dire par accident.
- **`local_cfg.rs:146-148` — `.expect()` sur un `Result` rendu faillible
  exprès.** `CfgGraph::add_edge` renvoie `Result<(), CfgError>` avec la
  justification écrite (`graph/cfg.rs:83-87` : *« the `Result` exists so the
  impossible case is a value, not a panic »*). `StructuredCfg::close_loop`
  l'absorbe correctement (`structured.rs:173-177`).
- **`local_flow.rs:117-136` redéveloppe `in_state` et `meet_all`** — que le
  kernel exporte (`dataflow/mod.rs:45-48`). Non réutilisables tels quels
  parce que `State = Vec<Slot>` n'implémente pas `Lattice` ; **c'est
  précisément le trou** : implémenter `Lattice` pour `Slot` supprime les 20
  lignes et débloque `forward_dataflow_converged`.
- **`relational/flow.rs:88` et `whole_program/propose.rs:61-70`** exploitent
  hors du kernel une hypothèse de numérotation structurelle
  (`*pred >= node` ⟹ back edge, « exact pour le CFG structuré que ce builder
  produit »). Cette hypothèse est vraie **du builder de ce fichier** ; elle
  n'est écrite nulle part comme un contrat, et un cinquième builder qui
  numéroterait autrement la casserait en silence.

Le commentaire de `local_cfg.rs:19-23` demande de « keep their control-flow
modelling in step » avec `bounds_redundancy/scan.rs`. C'est un vœu, pas un
mécanisme — et c'est aussi le seul des cinq **sans aucun test**.

**Correction.** Un lowering, dans `hir_shared/`, piloté par `StructuredCfg` :

```rust
// hir_shared/hir_cfg.rs
/// Le seul lowering HIR → CFG. Le squelette de descente
/// (boucles, `break`/`continue`, joins de sortie) est
/// `axle_sema_kernel::graph::structured::StructuredCfg` ; ce qui reste ici
/// est la charge utile par nœud, décidée par l'appelant.
pub(crate) fn lower_body<N>(body: &HirBlock, payload: &mut dyn CfgPayload<N>)
    -> Result<StructuredCfg<N>, CfgLowerError>;

/// Ce que chaque consommateur décide seul : quelle charge utile porte un
/// nœud, et quels statements il refuse de modéliser.
pub(crate) trait CfgPayload<N> {
    fn leaf(&mut self, stmt: &HirStmt) -> N;
    fn condition(&mut self, cond: &HirExpr) -> N;
    /// La liste EXPLICITE des variantes que ce consommateur ne modélise
    /// pas. Elle remplace le `_ => bailed = true` : un nouveau variant
    /// n'est pas silencieusement refusé, il casse la compilation ici.
    fn unmodelled(&self, kind: &HirStmtKind) -> bool;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CfgLowerError {
    /// Un statement que ce consommateur ne modélise pas.
    Unmodelled { at: Span },
    /// `break` / `continue` hors de toute boucle — le kernel le rapporte
    /// (`NoEnclosingLoop`) au lieu de paniquer.
    NoEnclosingLoop { at: Span },
}
```

Les quatre consommateurs `CfgGraph` migrent un par un, chacun vert avant le
suivant. `bounds_dom.rs` reste sur `ScopeStack` (c'est un autre mécanisme,
volontairement — voir §Hors périmètre).

**Garde.**

- `test_hir_cfg_break_edges_to_the_loop_exit_join` — assert que la sortie de
  boucle est un nœud **distinct** du header. **Rouge aujourd'hui** sur
  `local_cfg`.
- `test_hir_cfg_continue_edges_to_the_loop_header` — le jumeau.
- `test_local_reclaim_still_applies_in_a_function_containing_a_break` — le
  garde qui mesure le gain : aujourd'hui `break` désactive le reclaim
  flow-sensible pour toute la fonction.
- `test_hir_cfg_back_edge_makes_the_body_a_predecessor_of_the_header` — sans
  cette arête, un slot réassigné dans la boucle est vu `Unique` → double-free.

---

### C19 — `P1` — Deux point-fixes d'escape écrits à la main, dont l'un divergent de l'autre

> Le §P4 nomme `escape/collector/mod.rs:204`. Le jumeau
> `escape/arena/escape.rs:143-173` fait le même travail, en pire, et avec des
> règles subtilement différentes.

**Symptôme.** `EscapeCollector::seal` (`collector/mod.rs:204-233`) est un
plus-petit-point-fixe naïf **par balayage répété** de la liste entière
d'arêtes de réassignation, sans worklist : chaque tour re-teste toutes les
arêtes, même saturées. `O(reassigns²)`, annoncé au doc-comment (`:202-203`).

`FrameWalker::seal_reassigns` (`arena/escape.rs:143-173`) est **le même
algorithme réécrit une seconde fois**, en pire : il `clone()`
`reassign_aliases` (`:146`) et re-matérialise tout `reassigned_into` en `Vec`
(`:157-161`) **à chaque tour**.

**Le détail qui compte — les deux ne calculent pas la même chose.**

- Le stack propage l'origine du *source* d'alias inconditionnellement
  (`collector/mod.rs:223-225`) ;
- l'arène ne le fait **que dans la branche `escaped_locals.insert(src)`
  réussie** (`arena/escape.rs:149-155`), donc **pas si le slot était déjà
  marqué**.

Divergence silencieuse entre deux gardiens du même invariant.

**Aggravant.** Le même fichier, 400 lignes plus bas (`arena/escape.rs:584-599`),
appelle **correctement** `axle_sema_kernel::dataflow::propagate` pour la phase
suivante. L'API est connue du module ; elle n'a simplement pas été appliquée
ici.

**Autres divergences entre les deux marcheurs d'escape**, chacune un trou
potentiel :

| Point | `collector/walk.rs` (pile) | `arena/escape.rs` (arène) |
|---|---|---|
| `retains_arg_async` **ou** `moves_into_container` | `:142-144` — les deux | `:385` — **seulement** `retains_arg_async` |
| argument de type `HirType::Function(_)` | `:152-154` — échappe | `:384-388` — **non** |
| pèle `HirExprKind::Block` dans la racine d'alias | `mod.rs:79-111` — **non** | `:81-85` — oui |
| `Closure` comme racine d'alias | `mod.rs:94-96` — oui | `:86` — **non** |
| `outlives_iteration` | `mod.rs:177-189` — oui | absent |
| `is_fn_body_tail` | absent | `:48`, `:305-309` |

La première ligne est la plus concrète : un `HeapAlloc` passé à un paramètre
`container_move == Consumes` est gardé heap par la passe pile (elle ne
réécrit rien), puis **la passe arène le voit toujours comme `HeapAlloc` et ne
le marque pas frame-escaped** → pointeur d'arène stocké dans un conteneur qui
survit à la frame.

**Correction.** Un seul scellage, piloté par `propagate`, sur un univers
d'ids **tagué** (le kernel documente que l'appelant possède l'univers,
`dataflow/mod.rs:105-110`) :

```rust
// hir_passes/escape/seal.rs — partagé par les deux étages
/// L'univers du point fixe d'échappement : deux familles d'ids
/// (allocations et slots locaux) aplaties dans le `u32` que le kernel
/// manipule. Le tag est le bit de poids faible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EscapeNode { Local(u32), Alloc(HirNodeId) }

impl EscapeNode {
    fn encode(self) -> u32 { match self {
        EscapeNode::Local(s) => s << 1,
        EscapeNode::Alloc(n) => (n.0 << 1) | 1,
    } }
    fn decode(raw: u32) -> Self { … }
}

/// Le scellage unique. `by_target` est l'inversion des arêtes de
/// réassignation, construite en UNE passe — c'est elle qui manque
/// aujourd'hui et qui force le re-balayage complet à chaque tour.
pub(super) fn seal(
    seeds: impl IntoIterator<Item = EscapeNode>,
    by_target: &HashMap<u32, Vec<ReassignSource>>,
    origins: &OriginMap,
) -> HashSet<u32> {
    axle_sema_kernel::dataflow::propagate(
        seeds.into_iter().map(EscapeNode::encode),
        |raw| match EscapeNode::decode(raw) {
            // Un nœud d'alloc échappé ne propage rien de plus.
            EscapeNode::Alloc(_) => Vec::new(),
            EscapeNode::Local(t) => by_target.get(&t).into_iter().flatten()
                .flat_map(|src| match src {
                    ReassignSource::Origin(n) => vec![EscapeNode::Alloc(*n).encode()],
                    // L'origine du SOURCE est propagée inconditionnellement
                    // — la règle du collecteur pile, qui est la correcte :
                    // l'arène la conditionne à une insertion réussie et
                    // rate le cas « slot déjà marqué ».
                    ReassignSource::Alias(s) => std::iter::once(EscapeNode::Local(*s).encode())
                        .chain(origins.lookup_local(*s).map(|o| EscapeNode::Alloc(o).encode()))
                        .collect(),
                })
                .collect(),
        },
    )
}
```

`O(V + E)` au lieu de `O(R²)`, `insert` invoqué au plus une fois par nœud, et
**une seule** règle de propagation pour les deux étages.

Puis, dans la foulée, les six divergences du tableau ci-dessus sont tranchées
une par une, chacune avec son test. La règle de décision : **le plus
conservateur des deux gagne**, sauf justification écrite au cas par cas.

**Garde.**

- `test_escape_seal_propagates_the_source_origin_when_the_slot_was_already_marked`
  — le cas exact où les deux divergent. Rouge sur l'arène aujourd'hui.
- `test_arena_does_not_promote_an_alloc_moved_into_a_container` — la
  divergence `moves_into_container`, avec un sample qui **tourne** (le
  pointeur d'arène lu après le reset change le code de sortie).
- `test_escape_seal_is_order_independent` — deux ordres d'insertion, même
  résultat.

---

### C20 — `P1` — Onze peleurs d'alias, et le peleur « canonique » est du code mort

**Symptôme.** `hir_passes/alias/mod.rs` se présente comme *« the single,
complete peeler »* (doc `:11-19`) et est **intégralement**
`#[allow(dead_code)]` (`:33-37`, `:59-60`). **Zéro consommateur.**

Pendant ce temps, onze peleurs coexistent avec des jeux de projections
différents :

`escape/collector/mod.rs:79-111` + `:240-249` · `escape/origin.rs:119-146` ·
`escape/arena/escape.rs:56-88` + `:100-120` · `escape/arena/frame_util.rs:18-25` ·
`drop_insertion/collectors.rs:426-432` + `:445-451` + `:466-473` ·
`refcount_balance.rs:412-429` · `field_reclaim/eligibility.rs:167-173` ·
`field_reclaim/emit.rs:182-189` · `param_rc_convention.rs:171-187` ·
`drop_insertion/returns_fresh.rs:76-85`.

**Même diagnostic pour `escape/positions.rs`** : il se présente comme
nommant l'ensemble des positions d'échappement *« once »* (doc `:8-11`) et
cite les deux marcheurs escape dans sa doc — qui ne l'utilisent pas.
**Un seul consommateur** (`hir_checks/ownership/borrow_escape.rs`), et deux
variantes de son enum (`EscapeKind::RetainingArg`, `::Spawn`) ne sont
**jamais construites** (`#[allow(dead_code)]` `:31-35`).

**Risque.** Ce n'est pas de la dette cosmétique. `drop_insertion/collectors.rs:
431` (`peel_to_local`), `:449` (`init_reads_projection`) et `:472`
(`receiver_root`) avalent chacun `Deref`, `AddrOf`, `Block` (et `SafeField`
pour le dernier) dans un `_ =>`. Un alias non détecté à ces trois endroits
enregistre un **deuxième cleanup sur la même allocation** — c'est-à-dire un
double-free. Et c'est exactement le trou que `alias/mod.rs` prétend fermer
(doc `:8-13`).

Deux modules « canoniques » morts, onze implémentations vivantes, trois trous
de double-free dans les implémentations vivantes : le motif est celui de
`CLAUDE.md` — *« A watchdog that has never been shown to fail is not a gate »*,
transposé à une abstraction que personne n'a jamais branchée.

**Correction.**

1. `alias/mod.rs` est **branché ou supprimé**. Il n'y a pas de troisième
   option : un module `#[allow(dead_code)]` qui se déclare canonique est un
   mensonge documentaire actif. La bonne réponse est de le brancher, en
   commençant par les trois sites de `collectors.rs` où l'absence de peel est
   un double-free.
2. `AliasRoot` gagne les variantes que les onze couvrent réellement, avec un
   match total :

```rust
// hir_passes/alias/mod.rs
/// La racine d'une chaîne d'accès, après pelage de tous les wrappers
/// transparents. Match TOTAL : trois sites de `drop_insertion` avalent
/// aujourd'hui `Deref` / `AddrOf` / `Block` dans un `_`, et chacun de ces
/// oublis enregistre un second cleanup sur la même allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AliasRoot {
    /// Une allocation fraîche, identifiée par son nœud.
    Alloc(HirNodeId),
    /// Un local, atteint à travers zéro ou plusieurs projections.
    Local { id: LocalId, projections: Vec<Projection> },
    /// Un paramètre, idem.
    Param { id: ParamId, projections: Vec<Projection> },
    /// Le receveur `self`.
    SelfRecv { projections: Vec<Projection> },
    /// La racine n'est pas une place adressable (littéral, appel, ternaire
    /// dont les branches divergent…). NOMMÉE, pas avalée par un `_`.
    NotAPlace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Projection {
    Field(u32),
    Index,            // l'indice n'est pas statiquement connu
    Deref,
    AddrOf,
}
```

`escape/positions.rs` reçoit le même traitement : soit ses variantes mortes
sont produites (`RetainingArg` et `Spawn` correspondent à des positions que
les marcheurs escape reconnaissent déjà, chacun de son côté), soit elles sont
retirées.

**Garde.**

- `test_alias_root_peels_a_deref_of_a_field_of_a_local` — la chaîne complète.
- `test_drop_insertion_registers_one_cleanup_for_two_spellings_of_the_same_place`
  — `let a = …; let b = *&a;` : assert **un seul** cleanup. Rouge
  aujourd'hui si `peel_to_local` rate le `Deref`/`AddrOf`.
- `test_alias_module_has_at_least_one_consumer` — un test de compilation :
  retirer `#[allow(dead_code)]` et laisser `dead_code` (déjà `deny` au
  niveau workspace pour `unused_must_use`) faire son travail. Le garde le
  plus simple et le plus définitif.

---

### C21 — `P1` — Chaque réécriture de boucle détruit les faits stampés sur la boucle qu'elle remplace

**Symptôme.** Neuf sites émettent une boucle neuve avec
`meta: Default::default()`. Treize sites émettent un `HirIndexExpr` neuf avec
`len_source: HirLenSource::Unknown`. Trois sites posent
`bounds_prechecks: Vec::new()`. À chaque fois, un fait qu'une passe amont a
prouvé et stampé est effacé.

**Preuve.**

| Fait effacé | Sites |
|---|---|
| `HirLoopMeta` (donc `vectorize_hint`, `unroll_directive`, `trip_count`, `arena_per_iteration` — `payloads.rs:131-158`) | `auto_vectorize/emit.rs:275,314` · `auto_vectorize/reduce.rs:306,358,544` · `array_idioms/mod.rs:446` · `array_idioms/for_loop.rs:265` · `monotonic_break/mod.rs:438` · `self_tail_call/mod.rs:226,631` |
| `HirIndexExpr::len_source` | `licm/mod.rs:662` · `licm/invariance.rs:560` · `cse/mod.rs:460` · `auto_vectorize/emit.rs:432` · `auto_vectorize/reduce.rs:463` · `array_idioms/{mod.rs:412,484,509 · for_loop.rs:239,432 · fission.rs:228,336,401 · array_move.rs:222}` |
| `bounds_prechecks` | `auto_vectorize/emit.rs:312` · `auto_vectorize/reduce.rs:356,542` |

**Risque, du plus visible au plus subtil.**

1. **Le hint `@vectorize` de l'utilisateur est détruit par l'auto-vectoriseur
   lui-même.** `auto_vectorize` est ordonnancé en `run_post_check` **après**
   `monotonic_break` (`transforms_schedule.rs:197-199`), donc c'est une boucle
   *déjà annotée* qui est remplacée par une paire d'anonymes. Une directive
   écrite à la main dans le source disparaît sans trace.
2. **`bounds_prechecks: Vec::new()` réintroduit un garde par accès + un bloc
   `axle_panic_oob` par accès** dans la boucle résiduelle, souvent prouvée
   vide. Le coût est mesuré et documenté (`legality.rs:60-65` : *« three such
   loops in the `nucleotides` benchmark, none of which can execute »*).
3. **`len_source: Unknown`** force un chargement d'en-tête là où une constante
   était disponible.

**Correction.** Le geste est le même partout : **une réécriture hérite des
faits de ce qu'elle remplace**, et le seul moyen de le garantir est de rendre
l'héritage explicite dans le type, pas d'espérer que chaque site y pense.

```rust
// axle_hir/src/stmt/payloads.rs
impl HirLoopMeta {
    /// Les faits qu'une boucle réécrite hérite de la boucle qu'elle
    /// remplace. `Default::default()` à un site de réécriture DÉTRUIT le
    /// `@vectorize` écrit par l'utilisateur et les stamps de
    /// `loop_unroll` / `trip_count` / `loop_arena_scope` ; cette méthode
    /// existe pour qu'un site de réécriture n'ait pas d'autre geste à sa
    /// disposition.
    pub fn inherited_from(src: &HirLoopMeta, shape: LoopRewriteShape) -> Self { … }
}

/// Ce que la réécriture a fait de la boucle d'origine — le seul paramètre
/// dont l'héritage dépend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopRewriteShape {
    /// La boucle principale d'une paire main/tail : hérite du hint et de
    /// la portée arène ; le trip-count est divisé par le facteur.
    VectorMain { lanes: u32 },
    /// Le résidu scalaire : hérite du hint et de la portée arène ; le
    /// trip-count devient `AtMost(lanes - 1)`.
    ScalarTail { lanes: u32 },
    /// Même corps, même bornes, contrôle réécrit (monotonic_break, TRE) :
    /// hérite tout.
    SameTrip,
    /// La boucle disparaît au profit d'une opération bulk : rien à
    /// hériter, mais le site doit le DIRE.
    ReplacedByBulkOp,
}
```

Et un watchdog, parce que c'est mécaniquement vérifiable :

```sh
# tools/watchdogs/check_no_default_loop_meta.sh
# `meta: Default::default()` est interdit dans hir_passes/ : une boucle
# réécrite hérite via HirLoopMeta::inherited_from. Le défaut détruit le
# `@vectorize` de l'utilisateur et trois stamps d'analyse.
```
avec sa fixture rejetée et sa fixture acceptée.

Même traitement pour `len_source` : `HirLenSource::inherited_from(src)` au
lieu de `Unknown`, et l'arm `Unknown` réservé aux nœuds réellement neufs.

**Garde.**

- `test_auto_vectorize_preserves_the_user_vectorize_hint` — un sample avec
  `@vectorize` explicite ; assert que le hint survit sur la boucle
  principale **et** sur le résidu. **Rouge aujourd'hui.**
- `test_auto_vectorize_tail_keeps_its_bounds_prechecks` — assert que le
  résidu porte les prechecks de la boucle d'origine.
- `test_array_idioms_preserves_arena_per_iteration` — le fait dont l'oubli
  coûte un `arena_reset` par itération.

---

### C22 — `P2` — Le pourquoi d'un refus n'existe nulle part

**Symptôme.** `auto_vectorize` refuse une boucle par **dix causes distinctes**,
toutes exprimées par un `return None` nu :

```
mod.rs:256  HirForPattern::Destructure(_)      mod.rs:278  VectorElem::from_hir_type(..)?
mod.rs:262  !is_pure_bound                     mod.rs:281  select_lanes(..)?
mod.rs:265  single_index_assign(body)?         mod.rs:297  self.build_vec(..)?
mod.rs:271  !is_local(idx, induction)          mod.rs:304  !index_bounds_proven_safe(dst,..)
mod.rs:274  !dst.ty.is_pointer_like()          mod.rs:311  !index_bounds_proven_safe(src,..)
```

Une seule sortie, aucun diagnostic, **aucun `--emit` ne peut les
distinguer**. Un utilisateur qui écrit `@vectorize` sur une boucle non
vectorisée n'a aucun moyen de savoir laquelle des dix causes a répondu — et
un développeur du compilateur non plus.

Le motif se répète : `relational/mod.rs:300` calcule un `Verdict` riche puis
n'en consomme que `.proven()` (`:302`), le reste ne va qu'à `trace::` derrière
`AXLE_REL_TRACE` ; `loop_arena_scope/checker.rs` réduit 248 lignes d'analyse
à un booléen (cf. C12).

**Risque.** Ce n'est pas un bug, c'est le plafond de tout le chantier. Le
but déclaré est *« le HIR doit permettre de comprendre pourquoi une
stratégie a été choisie »*. Aujourd'hui il ne le permet pour presque aucune
décision de boucle.

**Correction.** Le stamp existe déjà comme véhicule — `Stamped<T>` porte
`{ value, by: PassId, why: Reason }` (`axle_hir/src/stamp.rs`) et **aucun
champ ne le porte encore**. `HirLoopMeta` est le bon premier porteur :

```rust
// axle_hir/src/stmt/payloads.rs — sur HirLoopMeta
/// Ce que l'auto-vectoriseur a décidé de cette boucle, et pourquoi.
/// La variante `Refused` existe pour que `--emit=hir` réponde à
/// « pourquoi ma boucle @vectorize n'est-elle pas vectorisée ? » — dix
/// causes distinctes sont aujourd'hui un unique `return None`.
pub vectorization: Stamped<Vectorization>,

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vectorization {
    /// Jamais examinée (passe désactivée, corps de template, LSP).
    NotConsidered,
    /// Vectorisée en boucle principale + résidu.
    Applied { lanes: u32, form: VectorForm },
    /// Examinée et refusée. La cause est nommée.
    Refused(VectorRefusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorForm { ElementWise, Reduction, Fma }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorRefusal {
    /// Le pattern d'induction est un destructure, pas un identifiant.
    DestructuredInduction,
    /// Une borne de la plage n'est pas pure.
    ImpureBound,
    /// Le corps n'est pas un unique store indexé.
    BodyIsNotASingleIndexedStore,
    /// L'indice du store n'est pas l'induction elle-même.
    IndexIsNotTheInduction,
    /// La destination n'est pas indexable.
    DestinationNotIndexable,
    /// Le type d'élément n'a pas de forme vectorielle.
    ElementTypeHasNoVectorForm,
    /// Aucun nombre de lanes n'est profitable pour ce trip-count.
    NoProfitableLaneCount,
    /// L'expression source n'est pas reconstructible en vectoriel.
    RhsNotVectorisable,
    /// Un accès n'est pas prouvé en bornes — la destination.
    DestinationNotProvenInBounds,
    /// Un accès n'est pas prouvé en bornes — une source.
    SourceNotProvenInBounds,
    /// Le mode flottant de la fonction interdit la réassociation.
    FpModeForbidsReassociation,
}
```

Ce n'est pas seulement de la lisibilité : `SourceNotProvenInBounds` est
exactement la cellule que **C13 montre comme non atteignable aujourd'hui**.
Un enum de refus à match total aurait rendu le bug visible dès sa création,
parce qu'il aurait fallu écrire la ligne qui la produit.

**Garde.**

- `test_vectorization_refusal_matrix` — une cellule par variante de
  `VectorRefusal`, chacune avec le corps minimal qui la produit. Onze tests,
  et la garantie que la douzième cause ne peut plus être un `return None`
  anonyme.
- `test_hir_dump_renders_the_vectorization_refusal` — le rendu
  `--emit=hir`, qui est le point de tout l'exercice.

---

### C23 — `P2` — Le même travail interprocédural refait 3 à 5 fois par compilation

**Symptôme.** Plusieurs structures interprocédurales sont reconstruites de
zéro à chaque consommateur, alors qu'un résolveur partagé existe déjà sur
`HirProgram`.

**Preuve.**

| Structure | Reconstruite à | Résolveur existant ignoré |
|---|---|---|
| `ctor_lookup` (`fn_by_name` + `ctor_of(name)`) | `may_throw.rs:67-84`, `nofree.rs:116-135`, `call_graph.rs:71-90`, `termination/call_edges.rs:24` — **4 copies verbatim**, chacune commentée « mirrors may_throw::compute » | **`program.resolve_ctor_fid`** existe et est utilisé par `address_taken.rs:101,110` et `thread_locality/seed.rs:185,204` |
| Graphe d'appels concret | `may_throw.rs:204-300` (`BodyScanner`), `nofree.rs:206-348` (`FreeScanner`), `call_graph.rs:101-134` (`EdgeScanner`) — 3 walks complets, 3 traitements différents de `TraitMethod`/`Indirect`/`Import` (taint / taint / ignoré) | — |
| Scanner de `Spawn` | `address_taken.rs:83-207` (`SpawnScanner`), `thread_locality/seed.rs:115-140` (`SpawnWalker`) — `seed.rs:114` l'admet : « Mirrors `hir_analyses::address_taken`'s `SpawnScanner` » | — |
| Classes à destructeur | `owned_stack.rs:54`, `arena/mod.rs:67` (via `owned_util`), `field_reclaim/eligibility.rs:134`, `drop_insertion/mod.rs:287` (via `TypeIndices::compute`) — **4 sources dont une différente** | `program.destructor_classes()` |
| `OwnershipFacts::build` | `escape/mod.rs:100`, `drop_insertion/mod.rs:297`, `field_reclaim/mod.rs:41` — 3 fois ; chaque build reparcourt `program.functions` **quatre fois** et `program.types` une fois | — |
| `OwnedStringFacts::build` | `ffi_string_ownership/mod.rs:143`, `array_elems/mod.rs:107` — chaque build relance `non_retaining_params` (`facts.rs:208-241`), soit un `captured_params_with` complet sur **chaque corps du programme** | — |
| `purity::run` + `may_throw::compute` | **re-exécutées en pleine phase transform** par `licm/mod.rs:98-99`, tables clonées (`:100-101`), puis recalculées intégralement par `run_analyses` | assumé et documenté (`mod.rs:64-69`), mais c'est un double calcul complet de deux analyses interprocédurales |
| `local_reclaim::run_scan` | `eligible_reassigned_locals:91` **et** `flow_extra_sites:119` — le même walk complet du corps, deux fois par fonction | — |
| `size_effects` / `grow_helpers` / `method_table` (relational) | 3× / 5× (`relational/mod.rs:427,441,460,485`, `fault_lower/mod.rs:105`) | — |
| `AddressTaken` (`addr_taken.rs`) | `licm/mod.rs:108`, `cse/mod.rs:75`, et `slot_class/mutation_visitor.rs:80-84` qui **recalcule la même chose** autrement | — |
| `const_trip_count` | 4 sites par boucle candidate dans `auto_vectorize` seul (`legality.rs:48`, `:31` jusqu'à 3× via le halving, `:72`), plus `hir_analyses/trip_count.rs:105` qui **stampe déjà** `HirLoopMeta::trip_count` sur le nœud que `auto_vectorize` inspecte — et ne le lit pas | le stamp |

**Risque.** Coût CPU réel et invisible, mais surtout : trois traitements
différents de `TraitMethod`/`Indirect`/`Import` dans les trois constructeurs
de graphe d'appels signifie que `may_throw`, `nofree` et `inline_decision`
raisonnent sur trois graphes différents du même programme. Aucun test ne
compare les trois.

**Correction.** Un `ProgramIndex` construit **une fois**, avant la table des
analyses, et porté sur le programme :

```rust
// axle_hir/src/program/index.rs
/// Les résolutions interprocédurales que quatre passes reconstruisent
/// aujourd'hui chacune de son côté, avec trois traitements différents des
/// cibles non résolubles. Construit une fois, lu par tous.
pub struct ProgramIndex {
    /// `FunctionId` par nom qualifié.
    by_name: HashMap<String, FunctionId>,
    /// Le constructeur d'une classe.
    ctor_of: HashMap<TypeId, FunctionId>,
    /// Le destructeur d'une classe (synthétisé ou déclaré).
    dtor_of: HashMap<TypeId, FunctionId>,
    /// Les arêtes d'appel concrètes, avec la disposition explicite des
    /// cibles non résolubles — LA divergence actuelle entre les trois
    /// scanners.
    call_edges: Vec<CallEdge>,
}

/// Ce qu'une arête d'appel non résoluble vaut. Nommée, parce que
/// `may_throw` la taint, `nofree` la taint, et `call_graph` l'ignore —
/// trois réponses à la même question, aujourd'hui invisibles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEdgeTarget {
    Direct(FunctionId),
    /// Dispatch de trait : toutes les implémentations sont des cibles.
    TraitDispatch { trait_id: TypeId, method: u32 },
    /// Valeur de fonction : cible inconnue.
    Indirect,
    /// Symbole importé d'un autre crate.
    Import,
    /// Builtin du compilateur : effets connus par ailleurs.
    Builtin,
}
```

**Garde.**

- `test_program_index_ctor_of_agrees_with_resolve_ctor_fid` — sur tous les
  samples : l'index et le résolveur existant répondent la même chose.
  Aujourd'hui, quatre implémentations et aucune comparaison.
- `test_call_edge_target_disposition_is_the_same_for_may_throw_and_nofree` —
  le garde qui matérialise la divergence.

---

### C24 — `P2` — La coldness transitive de `cold_fn` est calculée puis rendue inatteignable

**Symptôme.** `cold_fn.rs` porte toute une machinerie de propagation de
« froideur » à travers les appels (`is_cold_call` `:111`, `:121`,
`:154-161`), et un pseudo-point-fixe (`:53-56`). Pour `program.cold_functions`,
cette machinerie est **morte**.

**Preuve.** `always_throws` (`cold_fn.rs:90-94`) appelle
`block_cold_exit(&f.body, &HashSet::new())` — avec un ensemble **vide**. Il
n'y a pas de seconde itération. Donc :

```
fn fail() { throw new E(); }   // froide : détectée
fn a()    { fail(); }          // froide en fait, JAMAIS dans le set
```

Seuls les bras `if` (`:61-72`) voient la coldness transitive.

**Risque.** Perf uniquement (l'attribut LLVM `cold` n'est pas posé). Mais
c'est une passe de 532 lignes dont la moitié du mécanisme ne s'exécute
jamais, et rien ne le dit.

**Correction.** Le point fixe existe déjà, ailleurs, correctement :
`may_throw.rs:134` et `nofree.rs:97` utilisent tous deux
`dataflow::propagate`. `cold_fn` fait le même travail sur le même graphe :

```rust
// hir_analyses/cold_fn.rs
let cold = axle_sema_kernel::dataflow::propagate(
    seeds.iter().map(|f| f.0),                       // fn qui throw sur tout chemin
    |raw| callers_of[raw].iter()
        .filter(|c| all_exits_of(*c).all(|e| e.is_cold_call(&cold_so_far)))
        .map(|c| c.0).collect::<Vec<_>>(),
);
```

**Garde.** `test_cold_fn_marks_a_caller_whose_only_exit_is_a_cold_call` —
le programme ci-dessus ; assert que `a` est dans `cold_functions`. **Rouge
aujourd'hui**, et c'est la démonstration que la machinerie existante n'a
jamais été exercée.

Corollaires à traiter dans le même geste :

- **`cold_fn.rs:87` — `Exit::Other`** est calculé et propagé dans tout le
  classifieur mais jamais distingué : tous les consommateurs testent
  `== Some(Exit::Throw)` (`:93`, `:182`, `:185`). L'enum est un `bool` déguisé.
- **`purity.rs:188-189` — `has_free` et `has_sync` sont morts** : `:169-170`
  calcule `no_free: !observed_side_effect && !has_free`, or `:216-221`
  posent **toujours** `observed_side_effect = true` en même temps que
  `has_free`/`has_sync`. Deux champs, deux branches, zéro effet.
- **`rtti_layout.rs:107-109`** re-étend avec `trait_impl_closure.values()`
  l'ensemble que `:103-106` vient d'insérer depuis `trait_vtables` — or
  `trait_impl_closure.rs:43-45` **construit** sa map depuis
  `trait_vtables.keys()`. La deuxième boucle est prouvablement redondante.
- **`thread_locality/mod.rs:87` — `reachable`** est un accumulateur
  write-only après `close_over_field_graph` (`seed.rs:261`) ;
  `mod.rs:100-104` ne le lit jamais.
- **`may_throw.rs:141-144` — commentaire périmé** : il affirme que
  `f.may_throw` « feeds only the HIR debug dump ». Faux : `ctor_init.rs:80`
  le lit, et c'est une dépendance de **correction** encodée dans
  `schedule.rs:94-99`.

---

### C25 — `P1` — Quatre tables indexées par la position d'un id, sans l'assertion qui le justifie

**Symptôme.** Plusieurs passes indexent un `Vec` par `FunctionId.0` ou
`TypeId.0`, en supposant `id.0 == index`. C'est vrai aujourd'hui
(`axle_hir/src/program/mod.rs:640-644`) et **aucun de ces sites ne l'assure**.

**Preuve.**

| Site | Indexation | Assertion ? |
|---|---|---|
| `hir_analyses/ctor_init.rs:49-60` | `type_layouts` construit par **position** dans `program.types` (`:49-52`), indexé `type_layouts.get(class.0 as usize)` (`:60`) | **non** |
| `hir_analyses/nofree.rs:152` | `program.functions.get(fid.0 as usize)` | **non** |
| `hir_analyses/zero_init.rs:47` | `program.functions.get(ctor_fid.0 as usize)` | **non** |
| `hir_analyses/ffi_string_ownership/facts.rs:88` | `non_retaining.get(fid as usize)` sur un `Vec<Vec<bool>>` | **non** |
| `hir_analyses/returns_owned_string.rs:69-72` | même schéma | **OUI — `debug_assert_eq!`** |

Le dernier est le contre-exemple à généraliser.

**Risque.** `ctor_init` est le cas coûteux : une table de types renumérotée
lirait le nombre de champs d'une **autre classe** → mauvais `ctor_inits_all`
→ memset pré-ctor sauté → slot `Shared<T>` non initialisé → **double-free sur
le chemin d'unwind**. C'est précisément le scénario que le `requires =
&["may_throw"]` de `schedule.rs:94-99` protège par ailleurs, avec sa
justification écrite.

Et deux passes renumérotent effectivement : `inline_trivial` prend
l'allocateur d'ids (`mod.rs:80`), `ctor_inline/substitute.rs` idem — pour les
`HirNodeId`, pas les `FunctionId`/`TypeId`. Le risque est donc latent, pas
actif ; ce qui manque, c'est la ligne qui le garde latent.

**Correction.** Un accesseur unique qui porte l'invariant, dans `axle_hir` :

```rust
impl HirProgram {
    /// `self.types[id.0]`, avec l'invariant « l'id EST l'index » vérifié.
    /// Quatre passes indexent aujourd'hui à la main sans le vérifier ; la
    /// plus coûteuse (`ctor_init`) lirait le nombre de champs d'une autre
    /// classe et sauterait le memset pré-ctor d'un `Shared<T>`.
    pub fn type_at(&self, id: TypeId) -> Option<&HirTypeDef> {
        let d = self.types.get(id.0 as usize)?;
        debug_assert_eq!(self.type_id_of(d), id, "TypeId is its own index");
        Some(d)
    }
    /// Le jumeau pour les fonctions.
    pub fn function_at(&self, id: FunctionId) -> Option<&HirFunction> { … }
}
```

Plus l'assertion de programme correspondante, appelée depuis
`assert_invariants` **et** depuis un test d'intégration en release :

```rust
pub fn assert_id_tables_are_positional(&self) { … }
```

**Garde.**

- `test_type_ids_are_their_own_index_on_every_sample` — sur tous les samples
  de `compile_pass`.
- `test_ctor_init_reads_the_right_class_field_count` — deux classes de
  tailles différentes ; assert que `ctor_inits_all` de la première n'est pas
  décidé sur le compte de la seconde.
- Un watchdog `check_no_positional_id_index.sh` interdisant
  `\.get\((\w+)\.0 as usize\)` sur `functions` / `types` hors de `axle_hir`,
  avec ses deux fixtures.




---

## Champs HIR à créer

Tout nouveau champ naît en `Stamped<T>` (`axle_hir/src/stamp.rs` — livré,
testé, **encore porté par aucun champ**) : `{ value: T, by: PassId, why:
Reason }`, avec `refine()` qui déplace la raison avec la valeur.

| Champ | Type | Nœud porteur | Passe écrivante | Lecteurs (aujourd'hui : ce qui recalcule) | Constat |
|---|---|---|---|---|---|
| `value_range` | `Stamped<ValueRange>` | `HirLocal`, `HirExpr` | `range` (étendu) | `index_signedness/stamp.rs:67-73`, `relational/nonneg.rs` (3 recalculs), `strength_reduce.rs:85,90`, `bounds_redundancy/mod.rs:86`, `positive_range.rs:57,78`, `assume_utility.rs:227` | C9 |
| `address_flow` | `Stamped<AddressFlow>` | `HirLocal` | nouvelle `address_flow` (depuis `addr_taken.rs`) | `range/mod.rs:246-252`, `loop_invariant_divisor.rs:38-42`, `termination/counted_for.rs:191-197`, `loop_bounds_hoist/scan.rs:223-227`, `slot_class/mutation_visitor.rs:80-84`, `licm/mod.rs:108`, `cse/mod.rs:75` | C10 |
| `div_guard` | `Stamped<DivGuard>` | `HirArithBinary` | `div_guard`, raffiné par `positive_range` | codegen `ops::arith` — **remplace `program.div_guard_safe`** | C4, C7 |
| `unwind_cleanups` | `Vec<HirStmt>` | `HirCallExpr` | `drop_insertion` | codegen — **remplace `program.call_site_unwind_cleanups`** | C4 |
| `discharge` | `Stamped<FaultDischarge>` | le nœud de garde de faute | `relational::fault_lower` | `fault_lower/mod.rs:120` — **remplace `program.discharged_faults`** | C4 |
| `escaped` | `Stamped<EscapeTier>` | `HirExpr` (nœud d'allocation) | `escape` (les deux étages) | `drop_insertion/handle_decl.rs:279-283` qui **re-déduit depuis la forme du nœud**, d'où le champ `Walker.is_async` (`mod.rs:659-669`) et la branche `handle_decl.rs:353-377` | C19 |
| `rc_coownership` | `Stamped<RcCoownership>` | `HirVariableDecl` | `refcount_balance` | `drop_insertion/handle_decl.rs:222-235` | C15 |
| `arena_scope` | `Stamped<ArenaLoopScope>` | `HirLoopMeta` | `loop_arena_scope` | codegen (`emit_arena_reset`) — **remplace le `bool` `arena_per_iteration`** | C12 |
| `termination` | `Stamped<Termination>` | `HirFunction` | `termination` | codegen (`willreturn`/`mustprogress`) — **remplace les 2 bools et le filtrage destructeur `mod.rs:132`** | C12 |
| `vectorization` | `Stamped<Vectorization>` | `HirLoopMeta` | `auto_vectorize` | `--emit=hir`, `loop_unroll/vector_main.rs` (qui reconnaît la boucle **par sa forme**) | C22 |
| `mul_trip` | `MulTripBound` | `HirLoopMeta` | `trip_count` via `mul_induction` | codegen (`!prof`) — **remplace `AtMost(NonZeroU32)`** | C12 |
| `abi_form` | méthode `HirType::abi_form()` | — | — (dérivé du type) | `param_abi_attrs.rs:132` `param_lowers_to_pointer` | C16 |
| `size_effect` | `Stamped<SizeEffect>` | `HirFunction` | `relational::size_effect` | `relational/mod.rs:136` + 2 recalculs | C12, C23 |
| `accessor` (existant) | à passer en `Stamped<HirAccessor>` | `HirFunction` | `accessor_shape` | `fault_lower` — le bit `analyses_run.accessor_shape` périme sans invalidation | C2 |

**Deux suppressions de miroir** dans la même famille :

- `program.tail_call_sites` / `program.inlined_ctor_sites` /
  `program.loop_invariant_divisors` / `program.assume_suppressed` /
  `program.cold_if_arms` / `program.call_interface_facts` — les six tables
  `HirNodeId` restantes après les quatre migrations critiques. Elles ne
  décident pas de la correction, mais elles portent le même risque de
  collision (C7) ; à traiter une fois l'assertion d'unicité posée.
- `program.nonneg_values` disparaît en tant que table : c'est
  `HirExpr::value_range` (C9).

---

## Plan algorithmique

Trois plans détaillés, dans l'ordre où ils doivent être exécutés. Chacun
donne l'arbre d'appel complet et traite **tous** les cas — y compris ceux
qui se soldent par « ne rien faire », parce que c'est justement ceux-là qui
sont aujourd'hui avalés par un `_`.

### Plan A — le fix de `auto_vectorize` (C13, `P0`, isolé)

```
auto_vectorize::run(program, caps)
└─ pour chaque fonction non-template, non-async
   └─ walk_stmt_rewrite
      └─ Vectorizer::try_rewrite(for_of) -> Option<VectorPlan>
         │
         ├─ 1. induction
         │     HirForPattern::Identifier(id)  → id
         │     HirForPattern::Destructure(_)  → Refused(DestructuredInduction)
         │
         ├─ 2. bornes
         │     lo/hi tous deux `is_read_only_expr`  → (lo, hi, inclusive)
         │     sinon                                → Refused(ImpureBound)
         │
         ├─ 3. corps
         │     [Assign{ target: LValue::Index(ix), value }]  → (ix, value)
         │     autre forme                                    → Refused(BodyIsNotASingleIndexedStore)
         │
         ├─ 4. indice du store
         │     ix.idx == Local(induction)  → ok
         │     sinon                        → Refused(IndexIsNotTheInduction)
         │
         ├─ 5. destination
         │     ix.receiver.ty.is_pointer_like()  → dst
         │     sinon                              → Refused(DestinationNotIndexable)
         │
         ├─ 6. type d'élément
         │     VectorElem::from_hir_type(elem)  → elem_kind
         │     None                              → Refused(ElementTypeHasNoVectorForm)
         │
         ├─ 7. lanes  (legality::select_lanes, descente 512→256→128)
         │     Some(n)  → n
         │     None      → Refused(NoProfitableLaneCount)
         │
         ├─ 8. RECONSTRUCTION + COLLECTE, en UN parcours   ← LE FIX
         │     emit::build_vec(ctx, value) -> Option<VecBuild>
         │       VecBuild { expr, index_receivers }
         │       │
         │       ├─ Index(ix')            → push(ix'.receiver) ; descend dans ix'.idx
         │       ├─ ArithBinary(ab)       → descend lhs ET rhs
         │       ├─ Unary(Neg) & !float   → descend l'opérande        ← l'arm que le
         │       │                                                      miroir ignorait
         │       ├─ FMA (3 args)          → descend les trois
         │       ├─ feuille splat         → aucun receveur
         │       └─ autre                 → None → Refused(RhsNotVectorisable)
         │
         ├─ 9. preuve de bornes — destination
         │     index_bounds_proven_safe(dst, ...)  → ok
         │     sinon                                → Refused(DestinationNotProvenInBounds)
         │
         ├─ 10. preuve de bornes — CHAQUE source de build.index_receivers
         │      toutes prouvées  → ok
         │      une échoue        → Refused(SourceNotProvenInBounds)   ← inatteignable
         │                                                                aujourd'hui
         ├─ 11. mode flottant (forme réduction uniquement)
         │      f.fp_mode == Fast || !elem.is_float()  → ok
         │      sinon                                   → Refused(FpModeForbidsReassociation)
         │
         └─ 12. émission
               main  = ForLoop { meta: HirLoopMeta::inherited_from(src, VectorMain{lanes}) }
               tail  = ForOf   { meta: HirLoopMeta::inherited_from(src, ScalarTail{lanes}),
                                 bounds_prechecks: src.bounds_prechecks.clone() }
               stamp : src.meta.vectorization = Stamped::new(
                           Applied { lanes, form }, PassId::AutoVectorize, Reason::…)

   Dans TOUS les cas `Refused(r)` ci-dessus :
       src.meta.vectorization = Stamped::new(Refused(r), PassId::AutoVectorize, …)
       et la boucle est laissée intacte.
```

Ce qui disparaît : `legality::collect_index_receivers` (le second parcours),
le double appel à `build_vec` (`mod.rs:290-297` puis `:297`), et les dix
`return None` anonymes.

### Plan B — un seul prouveur de plage (C9, `P1`, trois jalons)

**Jalon B1 — `range` stampe partout** (aucune suppression, aucun risque) :

```
range::run(program)
└─ pour chaque fonction (hors async sans carried_body)
   ├─ RangeCtx::new(f)
   │    ├─ poisoned   ← LIT HirLocal::address_flow (après le Plan C)
   │    │               au lieu du 5ᵉ collecteur maison
   │    └─ widen_thresholds ← modulus / masques du corps
   │
   ├─ passe 1 : interp::interpret(f, &ctx)  — fixpoint avec widening
   │    fx = iterate_to_fixpoint(head, limits::RANGE_WIDEN_ROUNDS, step)
   │    ├─ fx.converged == false → head := Env::new()   (⊤, rien n'est prouvé)
   │    └─ fx.converged == true  → head := fx.state
   │
   └─ passe 2 : interp::stamp(f, &ctx, head)
        pour chaque local l de f.locals :
          match env.get(l) :
            Interval::top()            → ValueRange::Unproven
            [lo, hi] tous deux finis   → ValueRange::Proven { lo, hi }
            [lo, +∞) avec lo >= 0      → ValueRange::NonNegUnbounded
            [lo, +∞) avec lo <  0      → ValueRange::Unproven
          l.value_range = Stamped::new(v, PassId::Range, Reason::IntervalFixpoint)

        pour chaque HirExpr e du corps : idem sur e.value_range
        (les deux positions déjà stampées aujourd'hui — opérandes de Div/Mod
         et arguments d'appel — deviennent un cas particulier de celle-ci)
```

**Jalon B2 — `relational/nonneg.rs` disparaît.** Ses trois sites de recalcul
(`fault_lower/mod.rs:127`, `relational/mod.rs:509`, `units.rs:68`) lisent
`l.value_range.lo >= 0`. Sa règle d'auto-induction (`slf + c`, `:169-171`) —
le seul point où il bat `range` — devient un transfert de `range` :

```
eval::arith(Add, lhs, rhs, ctx)
├─ les deux intervalles finis                → fit_or_top(l + r)
├─ lhs == Local(self_being_defined) && rhs == IntLiteral(c) && c >= 0
│     et le local est en cours de définition dans le fixpoint
│                                            → [lo(lhs), +∞)   ← la règle importée
├─ symétrique (c + slf)                      → idem
└─ sinon                                     → fit_or_top(l + r)
```

**Jalon B3 — `index_signedness/nonneg.rs` disparaît.**
`index_signedness/stamp.rs:67-73` lit `value_range`. `f.nonneg_locals` reste,
mais devient une **projection** recalculée à la demande :

```
impl HirFunction {
    /// Projection de `HirLocal::value_range` — jamais un second calcul.
    /// (Le précédent : `enum_payload_owns_resource` est la projection de
    /// `enum_payload_drop`, et les deux ne peuvent plus diverger.)
    pub fn nonneg_locals(&self) -> impl Iterator<Item = LocalId> + '_ { … }
}
```

### Plan C — la `Schedule` de niveau programme (C1, `P0`)

```
axle_sema_kernel::pass::Schedule::try_new(entries)
  pour chaque entrée e, dans l'ordre :
    1. pour chaque req de e.requires :
         seen.contains(req)     → ok
         sinon                  → Err(MissingRequire { pass: e.label, missing: req })
    2. pour chaque forb de e.forbids :          ← NOUVEAU
         seen.contains(forb)    → Err(ForbiddenPredecessor { pass: e.label, ran: forb })
         sinon                  → ok
    3. seen.insert(e.label)     → false → Err(DuplicateLabel { label: e.label })
    4. seen.extend(e.provides)                   ← NOUVEAU

hir_builder::pipeline::sema_schedule::sema_schedule() -> Result<_, OrderError>
  Schedule::try_new(vec![
    step ("lower",                 req [],                              …),
    step ("freeze",                req ["lower"],                       …),
    step ("synth_dtor",            req ["freeze"],                      …),
    step ("prim_bound_dispatch",   req ["synth_dtor"],                  …),
    gated("crate_symbols",         req ["synth_dtor"],  gate multi,     …),
    phase("pre_check",             req ["crate_symbols"],
                                   provides PRE_CHECK_LABELS,           …),
    step ("returns_owned_string",  req ["pre_check"],                   …),
    step ("materialize_temps",     req ["returns_owned_string"],        …),
    phase("checks",                req ["materialize_temps"],
                                   provides CHECKS_LABELS,              …),
    step ("ffi_string_ownership",  req ["returns_owned_string", "drop_insertion"],
                                   forbids ["async_lowering"],          …),  ← C1
    gate ("clean_program",         req ["checks"],                      …),
    step ("owned_string_elems",    req ["ffi_string_ownership", "drop_insertion"], …),
    gated("async_lowering",        req ["owned_string_elems"], gate !lsp, …),
    phase("post_check",            req ["async_lowering"],
                                   provides POST_CHECK_LABELS,          …),
    phase("analyses",              req ["uninit_alloc", "auto_vectorize",
                                        "drop_insertion", "alloc_routing"],
                                   provides ANALYSES_LABELS,            …),  ← C1
    gated("value_trait_check",     req ["analyses"], gate require_main,  …),
  ])
```

`orchestrate::run_on_clean_program` se réduit à un appel. Le gate
`clean_program` (« ne rien exécuter en aval si `errors` non vide ») devient
une entrée à part entière, avec sa propre ligne dans la table — au lieu d'un
`if self.errors.is_empty()` au milieu d'une fonction (`orchestrate.rs:223`).

---

## Ordre de bataille

Chaque phase verte (`cargo fmt --check`, `cargo clippy --workspace
--all-targets`, `cargo test --workspace -j 2`, les 30 watchdogs,
`test_watchdogs.sh`) avant la suivante. Sur ce poste : `-j 2` obligatoire
(manque de fichier de pagination, `os error 1455`).

### Phase 0 — les quatre bugs présents (`P0`, ~2 jours)

Aucun refactor. Quatre fixes, quatre tests rouges d'abord.

1. **C13** — `auto_vectorize` : `build_vec` collecte en construisant
   (Plan A, étapes 8 et 10). Le test
   `test_auto_vectorize_refuses_a_negated_load_whose_source_is_not_proven_in_bounds`
   est écrit **avant** le fix et doit être rouge.
2. **C14** — `Spawn` et `Throw` dans `local_reclaim/Scan` et
   `local_cfg/EscapeWalk`, plus la consultation de `moved_out`. Sample
   `spawn` + réassignation dont le **code de sortie** change.
3. **C15** — `rc_coownership` stampé, `handle_decl.rs:222-235` en match
   total.
4. **C16 (c)** — `HirType::abi_form()` (match total) remplace
   `param_lowers_to_pointer` ; le `noalias` structurel ne peut plus être
   accordé sur un type non classé.

> Pourquoi ces quatre-là d'abord : ce sont les seuls constats de ce document
> qui décrivent un comportement **fautif aujourd'hui**, pas un risque au
> prochain variant HIR.

### Phase 1 — rendre l'ordre vérifiable (`P0`, ~3 jours)

5. **C1, Plan C** — `PassEntry::{provides, forbids}` + `OrderError::
   ForbiddenPredecessor` dans `axle_sema_kernel::pass`. Trois tests kernel
   (`test_try_new_rejects_a_forbidden_predecessor`,
   `test_provides_satisfies_a_later_requires`,
   `test_provides_does_not_leak_across_a_duplicate_label`).
6. **C1** — `sema_schedule.rs` ; `run_on_clean_program` devient un appel.
   Les 9 arêtes inter-phases deviennent des données.
7. **C7** — `assert_node_ids_unique()` appelée depuis `assert_invariants`
   **et** depuis un test d'intégration en release. Selon son verdict :
   `bounds_redundancy` perd son compteur séquentiel, ou les quatre tables
   critiques deviennent des champs de nœud (phase 3).
8. **C25** — `HirProgram::{type_at, function_at}` + le watchdog
   `check_no_positional_id_index.sh`.

### Phase 2 — fermer les trous d'exhaustivité (`P0`/`P1`, ~3 jours)

9. **C8 + C16 (a)(b)** — les six `_ =>` mal orientés deviennent exhaustifs :
   `loop_bounds_hoist/scan.rs:228,315`, `loop_arena_scope/mod.rs:247`,
   `assume_utility.rs:153`, `ffi_string_ownership/mod.rs:387`,
   `shared_weak_usage.rs:48,93`, `termination/mod.rs:304-312`.
10. **C8** — le watchdog `check_no_hir_expr_walk_wildcard.sh`, jumeau
    expression du gate statement existant, avec ses deux fixtures.
11. **C21** — `HirLoopMeta::inherited_from` + le watchdog
    `check_no_default_loop_meta.sh`. Même traitement pour `len_source` et
    `bounds_prechecks`.

### Phase 3 — les faits qui déménagent sur le nœud (`P1`, ~1 semaine)

12. **C4** — les quatre migrations critiques, dans l'ordre du risque :
    `call_site_unwind_cleanups` → `HirCallExpr::unwind_cleanups`, puis
    `div_guard_safe` + `nonneg_values` → `HirArithBinary::div_guard` /
    `value_range`, puis `discharged_faults` → `FaultDischarge`.
    Chacune en `Stamped<T>` — **les premiers champs à le porter**.
13. **C9, Plan B** — les trois jalons B1/B2/B3, dans l'ordre. B1 seul est
    déjà un gain net (aucune suppression).
14. **C10** — la passe `address_flow` unique, avec sa variante
    `BorrowedReadOnly` (un fait neuf).
15. **C15/C19** — `escaped: Stamped<EscapeTier>` stampé par `escape` ;
    `drop_insertion/handle_decl.rs:279-283` lit le champ au lieu de re-déduire
    depuis la forme du nœud. Le champ `Walker.is_async` et la branche
    `handle_decl.rs:353-377` disparaissent.

### Phase 4 — piloter les moteurs (`P1`/`P2`, ~1 semaine)

16. **C19** — `escape/seal.rs` : un `propagate` pour les deux étages, et les
    six divergences du tableau tranchées, une par une, avec leur test.
17. **C17** — `local_flow.rs` passe à `forward_dataflow_converged` ; `dce` et
    `inline_trivial` à `iterate_to_fixpoint` ; les caps migrent dans
    `axle_common::limits` avec leur direction de conservativité écrite.
18. **C18** — `hir_shared/hir_cfg.rs` sur `StructuredCfg` ; les quatre
    consommateurs migrent un par un. Gain mesurable :
    `test_local_reclaim_still_applies_in_a_function_containing_a_break`.
19. **C23** — `ProgramIndex` construit une fois ; les 4 `ctor_lookup`, les 3
    graphes d'appels et les 2 `SpawnScanner` s'y branchent.

### Phase 5 — le HIR explique ses décisions (`P2`, ~1 semaine)

20. **C22** — `Vectorization` / `VectorRefusal` sur `HirLoopMeta`, rendu par
    `--emit=hir`.
21. **C12** — `ArenaLoopScope`, `Termination`, `MulTripBound` remplacent
    leurs booléens. Le test qui compte :
    `test_termination_distinguishes_unanalysed_from_unproven`.
22. **C2** — `PassEffect` sur `PassEntry` + l'invalidation de
    `accessor_shape` ; `hir_analyses/mod.rs:1-22` cesse de mentir.
23. **C20** — `alias/mod.rs` est branché (en commençant par les trois sites
    de `collectors.rs` où l'absence de peel est un double-free) ou supprimé.
    `escape/positions.rs` idem.

### Phase 6 — la couverture (`P1`, en continu)

24. **C5** — les tests des trois trous nommés : `ownership_facts.rs`,
    `escape/collector/mod.rs`, `drop_insertion/local_cfg.rs`. Chacun apparié
    à un sample front-end (leçon `ctor_init`).
25. **C5** — le watchdog `check_sema_pass_has_a_guard.sh`.
26. **C6** — l'entrée d'allowlist morte retirée, + la boucle de vérification
    des chemins dans `test_watchdogs.sh`.
27. **C24** — `cold_fn` passe à `propagate` ; les cinq faits morts
    (`Exit::Other`, `purity.has_free`/`has_sync`, `rtti_layout` redondant,
    `thread_locality.reachable`, le commentaire périmé de `may_throw`) sont
    retirés ou branchés.

### Ce qui doit rester vrai à chaque étape

- Un test qui n'a jamais été vu rouge ne prouve rien. Chaque fix de la Phase 0
  s'écrit test-d'abord.
- Pour un teardown ou une élision, le garde est un sample qui **tourne** et
  dont le **code de sortie** change si le fait est faux — jamais un comptage
  de lignes d'IR (`fast_float_reduction` a montré le contraire).
- Un test qui construit le HIR à la main ne prouve que l'accord du code avec
  votre modèle de sema. Chacun est apparié à un sample front-end.
- Tout nouveau watchdog vient avec sa fixture **rejetée** et sa fixture
  **acceptée**, câblées dans `test_watchdogs.sh`.
- Un défaut conservateur nomme la panne dont il protège **et** celle qu'il
  ouvre. C'est la règle que `refcount_balance.rs:205-208` viole (C15) et que
  `nofree.rs:174-183` respecte exemplairement.

---

## Hors périmètre

### Décidé — ne pas rouvrir

- **`bounds::Stores::intervals` vide n'est pas un trou.** Le §P4 de l'audit
  racine propose « soit on l'alimente, soit on l'assume ». C'est **déjà
  assumé, et argumenté** : `relational/mod.rs:84-95` explique que `diff_ub`
  prend le minimum de ce que disent les deux stores, donc re-énoncer les
  planchers de non-négativité en intervalles `[0, +∞)` ne change la réponse
  d'aucune requête ; la moitié interval du kernel gagne sa place pour un
  appelant qui tient un **plafond fini** par terme, et ce pass n'en tient
  aucun (le plafond `ContainerSize` passe par des edges de différence,
  `flow.rs:174-188`). Le seul geste utile serait de **retirer la ligne du §P4**
  et de citer ce commentaire à la place.
- **`bounds_dom.rs` reste sur `ScopeStack`, pas sur un CFG.** Il ne fait pas
  de dataflow : il maintient un ensemble de signatures dominantes le long
  d'un parcours textuel, avec `clear_all` aux barrières
  (`bounds_dom/sig.rs:56-58`). `ScopeStack` est le bon mécanisme kernel pour
  ça, et il l'utilise. Le migrer vers `StructuredCfg` (C18) coûterait de la
  précision pour rien.
- **`loop_invariant_divisor.rs` reste plus pauvre que `licm/invariance.rs`.**
  Son domaine est une heuristique de coût : le magic-multiply est une
  fonction pure du diviseur, LLVM le hisse lui-même, le résultat est
  bit-identique (`loop_invariant_divisor.rs:6-23`). Ce qu'il doit changer,
  c'est **d'où viennent ses écritures** (C11), pas ce qu'il accepte.
- **Le double calcul `purity`/`may_throw` de `licm/mod.rs:98-99`** est
  documenté et assumé (`mod.rs:64-69`) : LICM tourne dans la phase transform,
  avant la table des analyses, et a besoin des deux. Le vrai fix est
  l'ordonnancement (C1), pas une mise en cache locale.
- **`cse/key.rs:84` mémoïse par adresse (`HashMap<usize, _>`), pas par
  `HirNodeId`** — et c'est correct, avec sa justification écrite (`key.rs:
  10-18` : `HirNodeId::new(0)` est le placeholder partagé par tous les nœuds
  synthétisés). C'est un symptôme de C7, pas une violation à corriger : tant
  que l'unicité n'est pas garantie, l'adresse est le bon identifiant.
- **`auto_vectorize` n'a aucune analyse d'alias, par argument de langage**
  (`mod.rs:15-23` : « two buffers overlapping at a non-zero offset is not
  expressible from Axle source »). L'argument repose sur une propriété de la
  **surface du langage**, pas du code. Il tient tant que la surface ne change
  pas ; l'inscrire comme un invariant testé de la surface (un
  `compile_fail` qui rejette la construction correspondante) serait plus
  solide qu'une analyse d'alias — mais c'est une décision de langage, pas de
  passe.

### Hors tranche — traité par les audits frères du même chantier

- `hir_builder/**` (lowering AST→HIR, `LowerCtx`, monomorphisation).
- `hir_checks/**` (les 18 checks bloquants). Un seul point de contact noté :
  `hir_checks/ownership/flow/walk/branches.rs:75` utilise **correctement**
  `iterate_to_fixpoint` avec une constante nommée `MAX_LOOP_ITERS` — c'est le
  modèle que C17 demande d'appliquer à `local_flow.rs`.
- `axle_codegen/**`, `axle_runtime/**`, `axle_codegen_kernel/**` — audits
  `codegen-architecture-responsabilites-hir-codegen-2026-08-08.md` et
  `codegen-kernel-moteurs-et-metadata-llvm-2026-08-08.md`.
- `axle_hir/**` en tant qu'implémentation : ce document ne fait que **nommer**
  les champs à y créer.
- `axle_sema_kernel` en tant qu'implémentation : lu comme fournisseur d'API.
  Deux extensions lui sont demandées (`PassEntry::{provides, forbids}` en C1,
  `PassEffect` en C2) ; les deux sont des ajouts purs.

### Non couvert par cet audit — à traiter dans un passage ultérieur

- **`hir_passes/async_lowering/**` (6 fichiers, ~3 100 lignes)** : la
  cartographie détaillée n'a pas été produite. Les points d'entrée connus :
  `segments.rs:103` est le **cinquième** constructeur de CFG (C18) ;
  `async_result_drop` et `async_owned_string_fields` sont nommés par l'audit
  racine (§P2) comme des faits à stamper ; `segments.rs` est sur l'allowlist
  `check_file_lengths.sh` (452 lignes de production).
- **La précision des `Reason` de `Stamped<T>`** : ce document propose des
  variantes par famille de fait, mais l'énumération complète de `Reason` est
  une décision transverse au chantier, à trancher une fois pour toutes au
  premier champ migré (Phase 3, item 12).
