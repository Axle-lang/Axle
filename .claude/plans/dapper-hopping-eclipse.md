# Plan — Reliquat de l'audit `hir_builder` ↔ `hir_codegen` (sprint-02)

## Context

L'audit `.claude/audit/sprint-02/AUDIT_HIR_BUILDER_CODEGEN_18_05_2026.md` visait à rendre `axle_codegen` un pur transcripteur (« sema décide, codegen lit », CONV-001). Recherche faite dans l'arbre **actuel**, l'audit est **largement périmé** — une grosse moitié est déjà réalisée. Ce plan ne traite **que le reliquat réel**, re-séquencé et corrigé pour la structure de code d'aujourd'hui.

### Déjà fait (NE PAS refaire)
- **Auto-hint déplacé en sema** : les walkers vivent dans `crates/axle_sema/src/hir_analyses/loop_unroll/{nested,random_access,small_unroll}.rs` + `index_signedness/strided.rs`. Le dossier `hir_codegen/loops/auto_hint/` **n'existe plus** (§2.5 fait).
- **Dispatcher propre** : `hir_codegen/stmt/dispatcher.rs` lit `unroll_directive` via `super::loops::vectorize_hint_from_directive(...)` — routage pur, aucune décision (§2.1/§2.4 faits).
- **Pipeline d'analyses consolidé** : `hir_analyses::run_all(program)` appelé en une ligne depuis `pipeline/orchestrate.rs::run_analyses`. Les analyses sont dans le module séparé **`hir_analyses/`**, pas dans `hir_builder/analysis/` (réorg §6.2 caduque).
- **Nullness load-side stampé** : analyse `hir_analyses/load_abi_attrs.rs` → `LoadAbiAttrs.nonnull` sur `HirFieldExpr`, lu par `mem/field.rs` via `nonnull_md::attach_from_stamp` (§3.1 fait).
- **Splits déjà faits** : `type_def/` (dossier, travail en cours dans le working tree + `passes/field_layouts.rs`), `hir_passes/escape/arena/` (scope/promote/mod), `passes/` propre.

### Reliquat réel (ce plan)
Les 3 violations cœur (`coerce_numeric`, `call_is_pure`, `needs_zero_init`) **passent à travers** le watchdog `check_no_hir_walker_in_codegen.sh` (elles prennent `TypeId` / `&[HirExpr]` / `&HirType`, pas un `&HirExpr` nu) — ce sont donc des violations vivantes du *contrat*, pas des gates CI rouges. Objectif : les éliminer + nettoyer la dette listée, **sans changer aucun comportement observable** (samples `compile_pass`/`compile_fail` et `invariants.rs` identiques).

**Périmètre validé : tout le reliquat, séquencé** (réponse user).

---

## Précondition — baseline verte
Le working tree porte du travail non commité (split `type_def/`, `passes/field_layouts.rs`, `stdlib_class/synthesize.rs`, `invariants.rs`). **Le finaliser/committer et obtenir une baseline verte** (`cargo test --workspace`, `cargo clippy -- -D warnings`, `cargo fmt --check`, tous les `tools/check_*.sh`) **avant** d'entamer une phase. Chaque phase ci-dessous est *gated* : elle doit compiler + passer toute la suite avant la suivante.

---

## Phase A — Hygiène mécanique (zéro changement de comportement)

**A.1 — Supprimer le shim `ctx/runtime_attrs.rs`** (§4.1, 34 LOC)
- Le seul callsite (`ctx/program_codegen.rs`) appelle directement `optimization::runtime_attrs::apply(...)` au lieu de `apply_runtime_purity_attrs`.
- Supprimer le fichier + sa déclaration `mod` dans `ctx/mod.rs`.

**A.2 — Supprimer les compat re-exports** (§3.5)
- Bloc `hir_codegen/mod.rs:78-88` (`#[allow(unused_imports)] pub(crate) use ...` : `dispatcher as dispatch_expr`, `dispatcher as dispatch_stmt`, `free as free_stmt`, `heap as allocation`, `stack as alloca`, `calls`, `casts`, …).
- Search/replace mécanique des ~28 sites : `super::dispatch_expr` → `super::expr::dispatcher`, `super::dispatch_stmt` → `super::stmt::dispatcher`, `super::allocation` → `super::alloc::heap`, `super::alloca` → `super::alloc::stack`, `super::free_stmt` → `super::alloc::free`, `super::runtime_call` → `super::runtime::call_builder`, et les alias `numeric/calls/casts/...` repointés sur `super::expr::*`.
- Vérifier par `grep -rn` zéro résidu, puis retirer le bloc + `#[allow(unused_imports)]`.

**A.3 — `generic_instances` : virer le `&'static str` de la clé** (§3.6)
- `ctx/lower_ctx.rs:98` : `HashMap<(TypeId, Vec<&'static str>), TypeId>` → `HashMap<(TypeId, Vec<MonoDim>), TypeId>`.
- Définir `pub enum MonoDim { I32, I64, F64, String, … }` (set fini, cf. `crates/axle_stdlib/README.md`) à côté du site d'instanciation `hir_builder/stdlib_class/instantiate/mod.rs` (clé construite en `:216`, insérée en `:332`).
- Adapter la construction de `cache_key` pour mapper les dims source → `MonoDim`. Supprime le besoin de `Box::leak`/set hardcodé.

**A.4 — `ScopeGuard` RAII pour `with_scope`** (§4.6)
- Nouveau `hir_builder/ctx/scope_guard.rs` : guard `Drop` qui pop `null_scope`/`bounds_scope`/`scope` en ordre LIFO inverse de leur push.
- `with_scope(f)` devient un thin wrapper créant le guard. (`scope.rs::push/pop` restent ; le guard garantit l'appariement.)

*Gate A : tests verts + watchdogs verts. Aucun diff de comportement.*

---

## Phase B — Trio « stamp-and-read » (additif sur `axle_hir`, lu en codegen)

Pattern commun pour chaque item : (1) ajouter le champ/side-table sur `axle_hir` (additif, backward-compat LSP/doc), (2) écrire l'analyse dans **`hir_analyses/`** + la câbler dans `hir_analyses/mod.rs::run_all` (+ un bit `AnalysesRun`), (3) codegen **lit** le stamp et la fonction-décision codegen **disparaît**.

**B.1 — `tail_expr_returns` sur `HirFunction`** (§3.3)
- `axle_hir` : ajouter `tail_expr_returns: bool` à `HirFunction` (program/function.rs). Respecter CONV-026 : champ rempli par analyse ⇒ absorbé par `..Default::default()` dans les littéraux.
- `hir_analyses/tail_expr.rs` (nouveau) : `run(p)` calcule `f.body.result.is_some() && !matches!(f.return_type, Unit) && !matches!(f.effective_return_type, Unit)`. **Doit tourner après `main_signature`** (qui pose `effective_return_type`).
- codegen `functions/emit_body.rs::lower_body` : lit `f.tail_expr_returns` au lieu de recalculer (lignes ~169-172). Renommer `lower_body` → `lower_function_body_with_tail_return` (§8.3).

**B.2 — `requires_zero_init` sur les allocations** (§3.2)
- `axle_hir` : ajouter `requires_zero_init: bool` à `HirAllocation` **et** `HirArenaAllocation` (expr/payloads.rs).
- `hir_analyses/alloc_init.rs` (nouveau) : walk des exprs ; pour chaque alloc, `requires_zero_init = ctor absent || !ctor.ctor_inits_all`. Réutilise la logique de `heap.rs::needs_zero_init`. **Détail à confirmer à l'impl** : disposer côté sema d'un lookup `type → ctor FunctionId` (l'index `constructors` existe côté codegen via `TypeIndices` ; vérifier l'équivalent sema, sinon le construire dans l'analyse). Tourne après `ctor_init`.
- codegen `alloc/heap.rs` : lit `alloc.requires_zero_init` ; supprimer `needs_zero_init` (lignes 190-198) ; le callsite (ligne ~115) lit le champ.

**B.3 — Side-table `call_effects` sur `HirProgram`** (§2.3)
- `axle_hir` : `pub call_effects: HashMap<HirNodeId, HirCallEffects>` sur `HirProgram` (symétrique à `loop_shape`/`tail_call_sites` déjà présents) + `pub struct HirCallEffects { pub may_alias_caller_locals: bool }`.
- `hir_analyses/call_effects.rs` (nouveau) : pour chaque `HirExprKind::Call`, calcule `may_alias_caller_locals = !call_is_pure`. Réutilise **telle quelle** la logique de `expr/calls.rs::call_is_pure` (Function absent de `may_throw` + tous args by-value scalars ⇒ pur ; Builtin ⇒ pur ; reste ⇒ impur). Tourne après `may_throw`.
- codegen `expr/calls.rs` : supprimer `call_is_pure` ; nouveau helper `cache_invalidate::should_clear_local_load_cache` lisant `cg.hir.call_effects.get(&expr.id)`. Le callsite (ligne ~38) lit la side-table via le `HirNodeId` de l'expr Call.

*Gate B : chaque sous-item B.1/B.2/B.3 livré + testé indépendamment. Aucun changement d'IR (mêmes décisions, juste déplacées). Ajouter des tests sema unitaires pour chaque analyse (CONV-032/033).*

---

## Phase C — `noalias` dans `ParamAbiAttrs` (§3.7)
- `axle_hir` : déplacer `HirParameter::noalias` → `ParamAbiAttrs::noalias` (program/binding.rs).
- Migrer les ~15 sites de construction de `HirParameter` (sema : `function/lower_param.rs:63`, `passes/preregister_signatures.rs:78`, `stdlib_class/{register,native_fn,synthesize_interface}.rs`, `function/mod.rs`, `expr/ctrl/lambda.rs:89`) pour poser `noalias` dans `abi_attrs`.
- Codegen : l'applier param-attrs lit `p.abi_attrs.noalias` (au lieu du champ séparé). Une seule source de vérité ABI.
- ⚠️ Breaking interne pour lecteurs externes (LSP/doc) — purement additif/déplacement, à répercuter.

*Gate C : tests verts.*

---

## Phase D — `coerce_numeric` → Cast explicite en sema (§2.2) — **le plus risqué, isolé en dernier**

**Constat précis** : sema stampe déjà `unified_ty` sur `HirArithBinary`/`HirCmpBinary` (cf. `hir_builder/expr/binary/arith.rs:116`). `coerce_numeric` (codegen `expr/numeric.rs`, 131 LOC) ne *décide* rien : il émet mécaniquement sext/zext/trunc/sitofp/fpext/fptrunc pour amener l'opérande au `unified_ty`. La cible de l'audit est la **déduplication** avec `casts::lower` (`expr/casts.rs`), pas une fuite de décision.

- Sema : dans `expr/binary/arith.rs::check` (et `cmp.rs::check`), envelopper chaque opérande dont le type ≠ `unified_ty` dans un `HirExprKind::Cast { expr, target: unified_ty, kind: <CastKind approprié> }`. Réutilise la machinerie `Cast` existante (vérifier `CastKind` dans `axle_hir`). Les payloads `unified_ty` peuvent alors être retirés (ou conservés inertes le temps de la transition).
- Codegen : supprimer `expr/numeric.rs::coerce_numeric` ; `ops/arith.rs` (`:46-47`) et `ops/cmp.rs` (`:37-38`) n'appellent plus rien — les opérandes arrivent déjà au bon type LLVM via les nœuds `Cast` lowés par `casts::lower`.
- **Pièges à couvrir** (sinon régression) : (a) opérande SIMD `Vec` — pas de Cast, shapes déjà égales ; (b) le passage tolérant `null`/pointeur-dans-slot-numérique que `coerce_numeric` laisse passer (lignes 46-49, 59-61) — `casts::lower` doit reproduire ce pass-through ou sema ne pas insérer de Cast dans ce cas ; (c) `i1`/bool → zext (pas sext).
- **Tests** : snapshots `pretty/*` à régénérer (la HIR contient désormais des `Cast` explicites). Tous les `tests/samples/compile_pass/arith_*` doivent produire un binaire identique.
- **Fallback** : si l'insertion de Cast s'avère trop invasive (cas tolérants ci-dessus), conserver `coerce_numeric` et documenter que la décision (`unified_ty`) est déjà en sema — le contrat est alors respecté en esprit. Décision à prendre à l'impl selon l'ampleur du diff snapshot.

*Gate D : binaire/IR observable-identique ; samples arith verts.*

---

## Phase E — Dédup structurelle (optionnel, valeur moyenne)

**E.1 — `ForRangeView` pour `ForOf`/`ForIn`** (§5.1)
- L'or-pattern `ForOf | ForIn` (dispatcher + `loop_shape`) duplique le traitement de deux structs identiques (`axle_hir` hors périmètre ⇒ pas de fusion HIR). Introduire une vue commune `ForRangeView { pattern, iterable, body, vectorize_hint, has_outer_continue, unroll_directive }` consommée des deux côtés.

**E.2 — Enum `LoopShape` complet** (§4.4) — *nice-to-have*
- `hir_analyses/loop_shape.rs` ne stampe aujourd'hui que `has_outer_continue`. Enrichir vers `LoopShape { Affine | Strided | RandomAccess | Generic }` stampé sur les loops, factorisant les détecteurs `loop_unroll/*`. Gros chantier ; à évaluer seulement si E.1 le rend naturel.

*Gate E : tests verts.*

---

## Phase F — Splits de fichiers (polish, **pas de gate CI rouge**)

⚠️ Le cap CONV-017 / `check_file_lengths.sh` est **450 lignes de prod** (hors tests inline). Aucun fichier ne le dépasse aujourd'hui (`error/msg/invariants.rs` 450, `ctx/program_codegen.rs` 447, `expr/match_expr.rs` 445, `loops/range.rs` 412, `ctx/emit_state.rs` 397, `alloc/heap.rs` 361, `ctx/cache_api.rs` 359). Le seuil de 350 de l'audit est une préférence, pas la règle. **À faire uniquement si le temps le permet**, par sous-thème (cf. §8.2 de l'audit) : `range/{header,body,update,induction}`, `emit_state/{bindings,scopes,caches,cache_keys}`, `program/{new,compile,api}`, `cache_api/{locals,heap_ptr,gep,arith,cast}`, `alloc/{kinds,init,ctor,stdlib_handle}`, `error/msg/invariants/{expr,stmt,types,runtime}`.

---

## Fichiers critiques

| Zone | Fichiers |
|---|---|
| `axle_hir` (additif) | `program/function.rs` (tail_expr_returns), `expr/payloads.rs` (requires_zero_init, HirCallEffects), `program/mod.rs` (call_effects side-table), `program/binding.rs` (noalias→ParamAbiAttrs) |
| Nouvelles analyses sema | `hir_analyses/{tail_expr,alloc_init,call_effects}.rs` + câblage `hir_analyses/mod.rs::run_all` + bits `AnalysesRun` |
| Sema (Cast) | `hir_builder/expr/binary/{arith,cmp}.rs` |
| Codegen (lecture stamps, suppressions) | `functions/emit_body.rs`, `alloc/heap.rs`, `expr/calls.rs`, `expr/numeric.rs` (suppr.), `ctx/runtime_attrs.rs` (suppr.), `hir_codegen/mod.rs` (compat re-exports), `ops/{arith,cmp}.rs` |
| Sema (hygiène) | `ctx/lower_ctx.rs` + `stdlib_class/instantiate/mod.rs` (MonoDim), `ctx/scope_guard.rs` (nouveau) |

## Réutilisation (existant à ne pas réinventer)
- Side-tables : suivre le pattern `HirProgram.tail_call_sites` / `loop_shape: HashMap<HirNodeId, LoopShapeInfo>` pour `call_effects`.
- Stamp lu en codegen : modèle `LoadAbiAttrs.nonnull` → `nonnull_md::attach_from_stamp` (mem/field.rs) ; `unroll_directive` → `vectorize_hint_from_directive` (loops).
- `CastKind` + `casts::lower` (codegen `expr/casts.rs`) déjà en place pour Phase D.
- `hir_analyses/loop_unroll/*` montre comment une analyse déplacée-en-sema est structurée.

## Vérification (par phase, gated)
1. `cargo build --workspace && cargo test --workspace`
2. `cargo clippy --workspace -- -D warnings && cargo fmt --check`
3. Tous les `tools/check_*.sh` (notamment `check_no_hir_walker_in_codegen.sh`, `check_no_panic_family.sh`, `check_file_lengths.sh`, `check_layers.sh`, `check_no_handwritten_hir_function_literal.sh`).
4. `tests/samples/{compile_pass,compile_fail}` + `crates/axle_sema/tests/invariants.rs` : **identiques** (CONV-034).
5. Après Phase D : diff binaire/IR nul sur `arith_*` ; régénérer snapshots `pretty/*` et inspecter que seuls des nœuds `Cast` apparaissent.
6. Greps de non-régression finaux : `coerce_numeric`, `call_is_pure`, `needs_zero_init`, `apply_runtime_purity_attrs`, `dispatch_expr` ⇒ zéro hit (hors docs).
7. CONV-035 : mettre à jour la doc d'aire concernée (`.claude/docs/sema/analyses/*`, `codegen/*`) **dans le même commit** que le comportement.

## Risques
- **Phase D** (Cast) : seul changement de forme HIR ; risque snapshot + cas tolérants (null/SIMD/bool). Isolé en dernier, fallback documenté.
- **Phase C** (noalias) : breaking interne pour LSP/doc (déplacement de champ) — additif, à répercuter.
- **B.2** : besoin d'un lookup `type→ctor` côté sema ; à confirmer/implémenter.
- Tout le reste : additif / mécanique, faible risque.
