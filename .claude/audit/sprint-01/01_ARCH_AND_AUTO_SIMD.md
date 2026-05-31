# Rapport de maintenance — `axle_sema` / `axle_codegen`

> **Périmètre.** Lecture directe de `crates/axle_sema/` (218 fichiers `.rs`), `crates/axle_codegen/` (167 fichiers `.rs`), de l'interface `crates/axle_hir/` qu'ils partagent, et des spécifications `.claude/docs/{sema,codegen,simd,memory}` + audits `.claude/audit/`.
>
> **Mandat.** Consolidation (zéro feature) : problèmes structurels / algorithmiques / de workflow, problèmes d'architecture / hiérarchie / responsabilité, bugs à anticiper dans sema **et** codegen, et **vectorisation automatique exhaustive** pilotée par `axle_sema`. Plus : centralisation des constantes, chasse aux doublons, découpe des gros fichiers, nommage, simplifications syntaxiques.
>
> **Contrat préservé (invariants non négociables).**
> - Layering R-01…R-08 : `axle_codegen` ne dépend ni de `axle_sema` ni de `axle_ast` (vérifié : `grep` zéro `use axle_sema::` dans codegen).
> - **Sema décide, codegen transcrit** : aucune analyse / décision ne migre vers codegen.
> - Exhaustivité des dispatchers HIR (aucun `_ =>` fourre-tout — vérifié sur `expr/dispatcher.rs` et `stmt/dispatcher.rs`).
> - Tests unitaires conservés ; les `tests/samples/compile_fail/` (75 sources) restent rejetés ; `tests/samples/compile_pass/` (267 sources) restent acceptés et au comportement runtime identique (ou plus rapide).

---

## Sommaire

| § | Sujet |
|---|---|
| 1 | Synthèse exécutive + méthodologie |
| 2 | État vérifié — ce qui est **déjà corrigé** (ne pas refaire) vs ce qui **reste** |
| 3 | Problèmes structurels & architecturaux |
| 4 | Problèmes algorithmiques & de workflow |
| 5 | Responsabilités mal placées |
| 6 | Bugs anticipés — prévention sema + codegen |
| 7 | Mémoire & pointeurs — garanties à durcir |
| 8 | **Vectorisation automatique** (section dédiée) |
| 9 | Architecture corrigée — schémas ASCII |
| 10 | Plan algorithmique — arbre d'appel complet |
| 11 | Constantes centralisées |
| 12 | Doublons → helpers |
| 13 | Classes / états à introduire |
| 14 | Découpe des fichiers |
| 15 | Tripwires & tests à préserver |
| 16 | Plan d'exécution séquencé |

---

## 1. Synthèse exécutive

### 1.1 Verdict global

L'**architecture macro est saine et même remarquable** pour un projet de cette taille : layering strict respecté, ABI centralisée (`axle_common::abi`), labels LLVM centralisés (`axle_codegen::labels`), dispatchers HIR exhaustifs garantis par `match` sans `_ =>`, batterie de watchdogs CI (`tools/check_*.sh`) qui interdisent par `grep` les régressions structurelles (pas de `Span::dummy()`, pas de `unwrap()`, pas de `kind`-match hors dispatcher, pas de visite HIR dans codegen…).

Les **trois bugs mémoire S1** signalés dans l'audit `sprint-02` du 18/05 ont été **corrigés et vérifiés en lecture** (cf. §2.1) — `refcount_dec → axle_shared_free`, ordering clean/unwind unifié, drop des `String` FFI. Le système refcount/drop est désormais complet et cohérent.

Le **passage à l'échelle reste néanmoins bloqué** par quatre familles de problèmes, du plus structurant au plus ponctuel :

1. **Vectorisation purement déléguée à LLVM.** Axle ne vectorise rien lui-même : `hir_analyses::loop_unroll` ne fait que *stamper des métadonnées* (`LoopUnrollDirective` → `!llvm.loop.vectorize.enable`). Aucune passe ne réécrit une boucle scalaire affine (`c[i] = a[i] + b[i]`) en chaîne d'opérations SIMD `VectorBuiltin`, alors que l'infrastructure HIR `VectorOp`/`VectorShape`/`VectorElem` **existe déjà** (utilisée uniquement par les builtins manuels `f32x8.fma(...)`). C'est l'écart n°1 par rapport au mandat.

2. **Pipeline d'optimisation HIR : niveaux indifférenciés + dead-wiring résiduel.** `for_opt_level(0)` ≡ `for_opt_level(3)` : aucune progression de niveau. Et deux champs `HirProgram::elided_bounds_checks` / `elided_null_checks` sont du **dead-wiring intégral** — définis, jamais remplis par sema, jamais lus par codegen (vérifié : `grep elided` ne ressort qu'à la *définition* + un faux positif sans rapport dans `malloc_array.rs`).

3. **Duplication massive de la traversée HIR.** Un trait visiteur complet existe (`HirVisit` / `HirVisitMut` + `walk_hir_*`), mais **~15 passes ré-implémentent un walk complet à la main** (`match` exhaustif sur `HirStmtKind` couvrant `While`/`ForOf`/`If`/…). Chaque ré-implémentation est un risque latent : un bras oublié = un sous-arbre **silencieusement non visité** = check de sécurité manqué ou optimisation perdue, sans aucun signal de compilation.

4. **Orchestrateur monolithique.** `hir_builder::build_with_ctx` fait **159 lignes** (corps), mélange synthèse stdlib, pré-passes, exécution inline des 11 checks bloquants, et déclenchement des transforms. Il viole la règle maison « fonctions < 40 lignes » et concentre une responsabilité d'orchestration qui mérite une classe dédiée à étapes nommées.

### 1.2 Top des actions (consolidées, hors-feature)

Légende effort : **S** ≤ 1 j · **M** 1-5 j · **L** 1-2 sem.

| # | Action | Catégorie | Effort | Pourquoi |
|---|---|---|---|---|
| 1 | Introduire la passe **`auto_vectorize`** dans `hir_passes/` (réécriture scalaire affine → `VectorBuiltin`), pilotée par `SimdCapabilities` | vectorisation | L | cœur du mandat ; gains 2-8× sur kernels élémentaires |
| 2 | Extraire **`SemaPipeline`** (classe orchestratrice à étapes nommées) hors de `build_with_ctx` | archi | M | lisibilité, testabilité, prévention de bugs d'ordre |
| 3 | Migrer les ~15 walks manuels complets vers `walk_hir_stmt`/`walk_hir_block` (override sélectif) | doublons / bugs | M | élimine la classe « bras oublié » |
| 4 | Soit **câbler** `bounds_check_elim` / `null_check_elim` (remplir + consommer `elided_*`), soit **supprimer** le dead-wiring | archi / dette | M | cohérence ; débloque la sûreté mémoire prouvée |
| 5 | Centraliser les **résultats d'analyse partagés** (`DominatorTree`, `AliasMap`, `IntRangeMap`) dans un `AnalysisCtx` lu par les passes | archi | M | pré-requis de CSE / LICM / BCE sans recalcul |
| 6 | Différencier réellement **`for_opt_level(0..3)`** une fois les passes livrées | archi | S | scaffold honnête des niveaux |
| 7 | Découper **`build_with_ctx`** + sortir la liste des checks dans un registre de checks | archi | S | inclus dans #2 |
| 8 | Durcir la **sûreté des accès indexés** : `bounds::infer` doit pouvoir *exiger* un check ou prouver la sûreté, pas seulement servir d'optimisation interne | mémoire | M | mandat « aucune merde mémoire » |

### 1.3 Méthodologie

Chaque finding ci-dessous a été **vérifié par lecture du code source réel** (pas seulement repris des audits antérieurs, dont une partie est obsolète). Les findings sont marqués :

- 🟥 **non implémenté** — absent de l'arbre.
- 🟧 **partiel** — existe mais couverture incomplète.
- 🟨 **mal câblé** — existe mais n'atteint pas son producteur/consommateur.
- 🟩 **vérifié sain** — landed et fonctionnel (listé pour éviter de refaire).

---

## 2. État vérifié

### 2.1 Déjà corrigé — NE PAS refaire 🟩

Ces points figuraient comme bugs S1 dans `.claude/audit/sprint-02/` ; la lecture du code actuel confirme leur **résolution** :

- **`RefcountDec` → `axle_shared_free`** (`hir_codegen/alloc/refcount.rs`). `emit_dec_with_drop` lit le `i32` de retour de `axle_refcount_decrement`, compare `== 1`, et émet le bloc conditionnel `rc.drop` (dtor de classe si enregistré → `axle_shared_free`) puis `rc.end`. Le drop refcount est **complet**.
- **Ordering clean-exit ≡ unwind-exit** (`hir_codegen/exit.rs` + `ctx/cleanup/unwind_chain.rs`). Les deux chaînes exécutent strictement `flush_pending_defers → emit_pending_cleanups → emit_owned_ffi_string_frees → emit_arena_reset_if_used`. L'incohérence d'ordre est éliminée et documentée.
- **Insertion de drop côté sema** (`hir_passes/drop_insertion/` + `refcount_balance.rs`). `refcount_balance` insère un `RefcountInc` à chaque site d'alias d'un binding `HeapShared`, et `drop_insertion::emit_dec` émet le `RefcountDec` au scope-exit. Le double-free / leak `shared<T>` est traité à la racine HIR.
- **Drop des `String` FFI** (`emit_owned_ffi_string_frees`, alimenté par `hir_analyses::ffi_string_ownership`).
- **God-structs déjà décomposés** : `EmitState` = `{ bindings: BindingState, scopes: ScopeStacks, caches: BlockCaches }` ; `LowerCtx` regroupe `naming: NamingCache` + `fn_ctx: FunctionCtx`. `axle_hir/src/program.rs` (939→496 LOC) et `visitor.rs` (926→414 LOC) ont été splittés.
- **Dispatchers HIR exhaustifs** : aucun `_ =>` fourre-tout dans `expr/dispatcher.rs` ni `stmt/dispatcher.rs` (le seul `_ =>` est dans un sous-`match` sur `expr.ty`, légitime).

### 2.2 Ce qui reste — vue d'ensemble

| Domaine | Statut | § détaillé |
|---|---|---|
| Auto-vectorisation HIR | 🟥 absente | §8 |
| `elided_bounds_checks` / `elided_null_checks` | 🟨 dead-wiring | §3.2 |
| `for_opt_level(0)==(3)` | 🟧 | §3.3 |
| Walks HIR dupliqués (~15) | 🟧 | §3.4, §12 |
| `build_with_ctx` 159 LOC | 🟧 | §3.1, §13 |
| `IntRangeMap` produit, non partagé | 🟨 | §3.5 |
| `MemoryEffect::{ReadOnly,ArgMemRead,…}` jamais produits | 🟨 surface morte | §3.7 |
| Sûreté accès indexé (pas de check, pas de preuve exigée) | 🟧 | §7 |
| Détecteurs vectorisation = hints LLVM seulement | 🟧 | §8.1 |


---

## 3. Problèmes structurels & architecturaux

### 3.1 `build_with_ctx` — orchestrateur monolithique 🟧

**Constat (vérifié).** `crates/axle_sema/src/hir_builder/mod.rs::build_with_ctx` = 159 lignes. Il enchaîne, en ligne, dans un seul `fn` :

```
synthesize_prelude → synthesize_imports → synthesize_user_class_bases
→ preregister_ids → preregister_signatures → lower_declarations
→ naming.ids.freeze() → next_node_id propagation
→ [si pas d'erreurs] run_pre_check
→ ownership::check → refcount_balance → drop_insertion → exception_check
→ flow::check → return_type::check → return_widening → range_check
→ double_await::check → closeable_check → unsupported_features → main_present
→ run_post_check → analysis::run_all → asserts debug → tri erreurs
```

**Problèmes.**
- Viole la règle maison « fonctions < 40 lignes » d'un facteur 4×.
- L'ordre des 11 checks est *implicite* (suite d'instructions). Une régression d'ordre (ex. déplacer `drop_insertion` après `exception_check`) compile sans broncher mais casse la sémantique (les `dec` insérés ne seraient plus comptés dans la propagation d'exceptions). Le commentaire le documente mais rien ne le **garantit**.
- La condition `if errors.is_empty()` enveloppe ~120 lignes : la lecture du flux nominal exige de tenir tout le bloc en tête.

**Direction.** Extraire une classe `SemaPipeline` (§13) dont les étapes sont des méthodes nommées (`synthesize`, `register_names`, `lower_bodies`, `freeze`, `optimize_pre_check`, `run_blocking_checks`, `optimize_post_check`, `run_analyses`, `assert_invariants`). Les checks bloquants deviennent un **registre ordonné** de `dyn HirCheck` (cf. §13.2), ce qui rend l'ordre *donnée* (testable) plutôt que *code*.

### 3.2 `elided_bounds_checks` / `elided_null_checks` — dead-wiring intégral 🟨

**Constat (vérifié).** `HirProgram` (program/mod.rs:149,154) déclare :

```rust
pub elided_bounds_checks: std::collections::HashSet<HirNodeId>,
pub elided_null_checks:   std::collections::HashSet<HirNodeId>,
```

`grep -rn elided crates/` ressort **uniquement** la définition. Aucune passe sema n'insère dans ces sets ; aucun site codegen ne les interroge. Les toggles `bounds_check_elim` / `null_check_elim` de `pipeline.rs` sont à `false` partout et marqués `// TBD`.

**Pourquoi c'est grave.** Deux symptômes opposés selon l'intention :
- Si l'intention est *« émettre un check par défaut, l'élider quand prouvé sûr »* : alors codegen devrait émettre un check et le sauter sur présence dans le set — or codegen **n'émet aucun bounds-check** (cf. §7), donc le set est inutile dans les deux sens.
- Si l'intention est *« pas de check, l'analyse sert juste à informer LLVM »* : alors les sets n'ont pas de raison d'être dans le HIR.

**Direction (choix d'architecture à trancher).**
- **Option A (recommandée pour « zéro merde mémoire »)** : faire de l'accès indexé un nœud qui *porte* son besoin de check (`HirIndexExpr.checked: BoundsCheckPolicy`), produit par une passe `bounds_check_elim` qui lit `IntRangeMap` (§3.5). Par défaut `Checked` ; `Elided` seulement sur preuve `idx ∈ [0, len)`. Codegen émet alors un check trap-on-fail sauf si `Elided`. Les `HashSet` globaux disparaissent au profit d'un champ local au nœud (plus robuste au renumérotage de `HirNodeId`).
- **Option B (minimale)** : supprimer les deux champs et les deux toggles jusqu'à ce qu'une passe les alimente, pour ne pas laisser de fausse surface d'API.

### 3.3 Pipeline d'optimisation : toggles morts + niveaux identiques 🟥🟧

**Constat (vérifié, `hir_passes/pipeline.rs`).**

- `for_opt_level`: `0 => {…}`, `1..=3 => Self::for_opt_level(0)`, `_ => for_opt_level(3)`. **Tous les niveaux sont identiques.** Conforme à la philosophie « -O0 optimise déjà » mais signifie que -O2/-O3 n'apportent strictement rien côté HIR.

**Problèmes.**
- Aucune montée en puissance par niveau : impossible aujourd'hui de réserver les passes coûteuses (CSE inter-bloc, LICM) à -O2+.

**Direction.** Garder la philosophie « -O0 riche » mais : une fois CSE/LICM/TCE livrées, les activer à partir de -O1/-O2 pour différencier les niveaux honnêtement.

### 3.4 Traversée HIR : un trait visiteur sous-utilisé 🟧

**Constat (vérifié).** `axle_hir::visitor` fournit `HirVisit`/`HirVisitMut` avec méthodes par défaut + `walk_hir_program/function/block/stmt/expr/lvalue/catch_clause/switch_case/match_arm/...`. **42 fichiers** sema le référencent, mais **53 fichiers** matchent `HirStmtKind::` à la main, et **~15** ré-implémentent un walk *complet* (couvrant `While`+`ForOf`+`If` etc.) :

```
dce.rs · refcount_balance.rs · drop_insertion/handle_stmt.rs · monotonic_break/mod.rs
flow/reachable_return.rs · ownership/flow/walk/stmt.rs · tail_call.rs
index_signedness/{stamp,nonneg}.rs · loop_arena_scope.rs · loop_shape.rs
alloc_routing/mod.rs · loop_unroll/{mod,nested,random_access}.rs
```

**Problème central — bugs silencieux.** Quand une passe ré-implémente le walk, l'ajout d'un nouveau `HirStmtKind` (ou d'un champ comme `else_if`, `Defer(inner)`, `Synchronized`) ne casse **pas** la compilation de cette passe si elle utilise un `_ => {}` ou oublie le bras. Le sous-arbre devient invisible à la passe → check de sécurité non exécuté, ou optimisation non appliquée, **sans diagnostic**. C'est précisément le type de bug que le mandat demande de prévenir.

Exemple concret de fragilité repérée : `loop_unroll::mod.rs::annotate_stmt` couvre `Defer(inner) => annotate_stmt(inner)` et `Synchronized` — mais c'est *manuel*. La moindre nouvelle construction wrapping (ex. un futur `Labeled(block)`) serait oubliée ici alors que `walk_hir_stmt` la traiterait automatiquement.

**Direction.** Migrer ces passes vers `impl HirVisitMut` en n'**override**-ant que les bras pertinents et en déléguant le reste à `walk_hir_*`. La descente devient *exhaustive par construction* (le walk central est l'unique point qui doit lister tous les kinds, et il est déjà garanti exhaustif). Détail des cas en §12.

### 3.5 `IntRangeMap` produit puis jeté 🟨

**Constat (vérifié).** `hir_builder::bounds::{infer, propagate}` calcule des intervalles d'entiers (`infer_range`, resserrement via les frames de boucle). Consommateurs actuels : `var_decl.rs`, `if_stmt.rs`, `loops.rs`, `null_propagate.rs`, `termination.rs` — **tous internes au hir_builder, pendant la construction**. Le résultat n'est ni matérialisé sur `HirProgram`, ni relu par une passe d'optimisation.

**Conséquence.** Toute passe future ayant besoin de bornes (BCE, élision d'overflow, vectorisation avec preuve d'absence d'aliasing/dépendance) devra **recalculer**. Et l'auto-vectorisation (§8) a besoin de prouver `lo..hi` constant ou borné — information que `bounds` détient déjà mais ne publie pas.

**Direction.** Introduire un `AnalysisCtx` (§13.3) calculé une fois après lowering, portant `IntRangeMap`, `DominatorTree`, `AliasMap`, partagé en lecture par les passes pré-check et post-check. C'est le pré-requis structurel commun à CSE / LICM / BCE / auto-vectorize.

### 3.7 `MemoryEffect` : variants définis, jamais produits 🟨

**Constat (vérifié).** `axle_hir::analysis::MemoryEffect` déclare 7 variants (`None`, `ReadOnly`, `WriteOnly`, `ArgMemRead`, `ArgMemWrite`, `InaccessibleMem`, `Unknown`) câblés sur les attributs LLVM `memory(...)`. Mais `hir_analyses::purity::classify_function` ne produit que **deux** d'entre eux : `None` (corps trivialement pur) ou `Unknown` (fallback conservateur). Les cinq variants intermédiaires sont une **surface d'API morte** — même nature de problème que `elided_*` (§3.2).

**Conséquences en cascade.**
- Codegen ne peut jamais émettre `memory(read)` / `memory(argmem: read)` (perte d'optimisation LLVM réelle : un `ReadOnly` autorise la CSE d'appels par LLVM).
- L'auto-vectorisation (§8) devra rejeter par excès de prudence tout corps de boucle contenant un appel, même `sqrt(x)` (pourtant `ReadOnly`), faute de classification fine.

**Direction.** Étendre `classify_function` : si le corps lit des champs/index/globals mais ne contient aucun `Assign` sur mémoire ni allocation ni `throw` ni appel non-pur → `ReadOnly` ; si toutes les lectures passent par `Param(i).*` → `ArgMemRead`. C'est un pré-requis partagé entre l'optimisation LLVM et l'auto-vectorisation.

### 3.8 Points sains à conserver 🟩

- `tools/check_layers.sh`, `check_no_kind_match_outside_dispatcher.sh`, `check_no_hir_visit_in_codegen.sh`, `check_no_unwrap.sh`, `check_no_dummy_span.sh` : garde-fous CI réels et efficaces — **à étendre**, pas à toucher.
- `axle_common::abi::{fn_name, symbol}` : source unique des symboles runtime, rigoureusement respectée.
- `axle_codegen::labels` : zéro littéral `"entry"`/`"then"` en dur (vérifié).
- `axle_common::limits` : constantes numériques déjà centralisées (`STACK_ALLOC_BYTES_MAX`, `MEMCPY_INLINE_MAX_BYTES`, `STACK_ARRAY_MAX_COUNT`, …).

---

## 4. Problèmes algorithmiques & de workflow

### 4.1 Ordre des passes : invariant documenté mais non vérifié 🟧

L'ordre `ownership → refcount_balance → drop_insertion → exception_check → may_throw` repose sur des préconditions précises (cf. doc `pipeline/overview.md`). Aujourd'hui l'ordre est garanti par la *position des lignes* dans `build_with_ctx`. **Aucun test ne casse** si on les permute.

**Direction.** Le registre de checks/transforms (§13.2) doit porter des **préconditions déclaratives** (`requires: &[PassId]`, `produces: &[Fact]`) vérifiées au démarrage de la pipeline (un `debug_assert` topologique). Un refactor qui viole l'ordre échoue alors *immédiatement* en test, pas en production.

### 4.2 `array_idioms` : reconnaissance d'idiomes en silo 🟧

`array_idioms::run` reconnaît `for i { arr[i] = c }` → `ArrayFill` et `dst[i] = src[i]` → `ArrayCopy`, et nettoie le zero-fill mort après `calloc`. Excellent, mais c'est un **cas dégénéré de vectorisation** (memset/memcpy) traité par une passe *ad hoc*. Les autres idiomes vectorisables (réductions, AXPY, map élément-à-élément) n'ont pas d'équivalent.

**Direction.** Faire de `array_idioms` un *cas particulier* du futur framework `auto_vectorize` (§8) : la détection « corps = un store affine » est partagée ; `ArrayFill`/`ArrayCopy` deviennent deux *patterns terminaux* parmi d'autres (fill, copy, map, zip-map, reduce).

### 4.3 Re-walks redondants entre passes 🟧

`run_post_check` enchaîne `inline_trivial → strength_reduce → dce → uninit_alloc → monotonic_break → slot_class`. Chaque passe re-traverse intégralement le programme. Sur de gros modules, c'est 6 traversées complètes là où certaines pourraient fusionner (ex. `strength_reduce` + `peephole` partagent la même granularité expression). Non bloquant, mais à garder en tête lors de la migration visiteur (§3.4) : un `CombinedExprRewriter` pourrait appliquer peephole+strength_reduce+const_fold en une passe.

### 4.4 `next_node_id` : allocateur d'ID partagé fragile 🟨

`build_with_ctx` fait `ctx.program.next_node_id = ctx.next_hir_node_id()` pour que `inline_trivial` puisse minter de nouveaux IDs lors du clonage de corps. Toute passe qui crée des nœuds (futur unroll, vectorize, TCE) devra suivre la même convention manuellement. Risque de collision d'`HirNodeId` si une passe oublie d'incrémenter le curseur partagé.

**Direction.** Encapsuler dans un `NodeIdAllocator` porté par `HirProgram` (`fn fresh_node_id(&mut self) -> HirNodeId`), unique point d'allocation, impossible à contourner.

---

## 5. Responsabilités mal placées

| Lieu actuel | Responsabilité | Devrait être |
|---|---|---|
| `build_with_ctx` (mod.rs) | orchestration + liste des checks + condition d'erreur | `SemaPipeline` (orchestration) + `CheckRegistry` (liste ordonnée) |
| `loop_unroll/strided.rs`, `nested.rs`, `random_access.rs` | détection de *forme* de boucle | OK dans sema, mais à **regrouper** sous `analyses/loop_shape` comme détecteurs réutilisables par `auto_vectorize` et `loop_unroll` (aujourd'hui dupliqués) |
| `array_idioms.rs` | reconnaissance memset/memcpy | cas terminal du framework `auto_vectorize` (§8) |
| `bounds::{infer,propagate}` (hir_builder) | inférence d'intervalles | produire un `IntRangeMap` *publié* dans `AnalysisCtx`, pas confiné au lowering |
| `HirProgram::elided_*` | sets globaux d'élision | champ local au nœud `HirIndexExpr` / `HirFieldExpr` (robuste, local) |

**Principe directeur respecté** : *toutes* ces corrections gardent la décision dans `axle_sema`. Codegen ne fait que lire des champs HIR stampés. Aucune logique ne migre vers le backend.

---

## 6. Bugs anticipés — prévention sema + codegen

Les bugs S1 historiques étant corrigés, voici les classes de bugs **latents** à neutraliser *structurellement* (pas par patch ponctuel) :

### 6.1 Sous-arbre HIR non visité (walk manuel incomplet) — §3.4
Neutralisé par la migration vers le visiteur central. **Tripwire CI à ajouter** : `check_no_manual_full_hir_walk.sh` — détecte un `match … kind` couvrant ≥ 3 variantes de boucle dans `hir_passes/`/`hir_checks/`/`hir_analyses/` hors d'un `impl HirVisit*`, et le signale.

### 6.2 Collision d'`HirNodeId` après clonage — §4.4
Neutralisé par `NodeIdAllocator`. **Tripwire** : un `debug_assert` dans `validate_references` qui vérifie l'**unicité** des `HirNodeId` après chaque passe mutante (déjà partiellement fait par `validate_references` — à étendre à l'unicité stricte).

### 6.3 Ordre de passes violé silencieusement — §4.1
Neutralisé par les préconditions déclaratives du registre + assert topologique.

### 6.4 Index hors limites = UB silencieux — §7
Le plus critique vis-à-vis du mandat « aucune merde mémoire ». Aujourd'hui `mem/index.rs` émet `build_in_bounds_gep` **sans aucune vérification** : un `arr[i]` avec `i ≥ len` est un comportement indéfini LLVM (le `inbounds` autorise LLVM à supposer la validité). Détail et remède en §7.

### 6.5 `MallocRuntimeCheck` : check de taille mais policy à confirmer 🟧
`mem/malloc_array.rs` honore `MallocRuntimeCheck::RequireNonZero` (émet le check) / `None` (sema a prouvé). Vérifier que **toute** allocation array dont la taille vient d'une expression non-constante reçoit bien `RequireNonZero` côté sema, sinon `malloc(0)` ou `malloc(négatif cast en énorme usize)` passe. À couvrir par un test `compile_pass` runtime + un `compile_fail` si la taille est prouvée négative.

### 6.6 Cast `i64 → i32` hors range — §11
`const_fold` ne plie pas les casts même quand `bounds::infer` prouve `a ∈ [-2³¹, 2³¹-1]`. Pas un bug de correction (le `trunc` LLVM est défini) mais une perte d'info qui empêche d'autres preuves. À traiter dans l'extension `const_fold` consommant `IntRangeMap`.

### 6.7 `RangeBinary` standalone — déjà gardé 🟩
`range_check::check` rejette un `a..b` hors position d'itérable (E0001), et codegen a un garde `internal_err(RANGE_BINARY_NON_RANGE_TYPE)`. Double garde : conserver.


---

## 7. Mémoire & pointeurs — garanties à durcir

> Mandat : « on ne veut aucune merde à propos de la mémoire, des pointeurs ».

### 7.1 Accès indexés sans vérification (UB latent) 🟧

**Constat (vérifié, `hir_codegen/mem/index.rs`).** Le lowering d'un `arr[i]` produit directement :

```
getelementptr inbounds <elem>, ptr %buf, <idx>   ; puis load/store
```

Aucun `icmp` contre `len`, aucun trap. Le qualificatif `inbounds` *autorise LLVM à supposer* que l'accès est valide : un `i` hors limites n'est pas « lit la mauvaise case », c'est **UB total** (LLVM peut supprimer le code autour, réordonner, etc.). Le `?.` (`SafeField`) émet bien un null-guard, et `obj.field` eager suppose non-null prouvé par le typage — cohérent. Mais l'**indexation** n'a aucun équivalent.

**Pourquoi c'est tolérable aujourd'hui et insuffisant demain.** Pour un langage bas niveau « TS-like sans GC », deux modèles sont défendables :
1. *Unsafe-by-default* (comme C) — alors il faut l'**assumer explicitement** dans la spec et fournir un mode `--checked`.
2. *Safe-by-default avec élision sur preuve* (comme Rust release+`get_unchecked` opt-in) — c'est ce que la présence de `bounds::infer` + `elided_bounds_checks` *suggérait*, mais le câblage n'a jamais été fait (§3.2).

**Direction recommandée (Option A de §3.2).**

```
HirIndexExpr { receiver, idx, idx_signedness,
               check: BoundsCheckPolicy }     // NOUVEAU champ

enum BoundsCheckPolicy { Checked, Elided }    // stampé par sema
```

- Par défaut `Checked`. Passe `bounds_check_elim` (lit `IntRangeMap` + longueur connue du receveur) → `Elided` **uniquement sur preuve** `0 ≤ idx < len`.
- Codegen : si `Checked`, émet `icmp uge idx, len → br trap` (trap = `axle_panic_oob`, déjà un candidat ABI à ajouter dans `abi::symbol`) avant le `gep`. Si `Elided`, `gep inbounds` direct.
- Les sources `compile_pass` existantes prouvables (boucles `for i of 0..len`) restent **sans check** (donc même perf) car la borne est triviale à prouver ; les accès non prouvés deviennent **sûrs** au lieu d'UB.

Cela satisfait le mandat sans sacrifier la performance des cas chauds, et réutilise l'infra `bounds` déjà écrite.

### 7.2 Allocation : surface déjà solide 🟩 + un angle mort 🟧

Le routage `alloc_routing` (stack / arena / heap / shared) + `escape` (promotion stack/arena) + `drop_insertion` + `refcount_balance` forme un système cohérent et vérifié. Angle mort : la **promotion stack des petits arrays non-escape** (`let a = i32[1024]` reste un `malloc` même si `size ≤ STACK_ARRAY_BYTES_THRESHOLD`). `limits::STACK_ARRAY_MAX_COUNT`/`STACK_ARRAY_BYTES_THRESHOLD` existent — vérifier que `escape::promoter` les consulte pour les `ArrayRepeat` non-escape. (Optimisation, pas correction.)

### 7.3 Invariant à formaliser
Ajouter à `validate_references` (debug) : tout `HirExprKind::Index` / `HirLValue::Index` doit avoir une `BoundsCheckPolicy` définie après la passe `bounds_check_elim`. Un `Checked` résiduel est sûr ; un champ non-initialisé doit être impossible (type non-optionnel).

---

## 8. Vectorisation automatique — section dédiée

> Mandat (intégral) : « identifie toutes les opportunités de vectorisation (de absolument tout), je veux que tout ce qui est vectorisable le soit (tant que c'est plus opti) […] vectoriser ce qui ne l'est pas actuellement. Ça doit être fait auto dans `axle_sema`. »

### 8.1 État réel de la vectorisation (vérifié)

Ce qui existe :

| Brique | Rôle | Type |
|---|---|---|
| `axle_hir::VectorOp` / `VectorShape` / `VectorElem` | classifieur d'op SIMD (lane elem + count), mapping vers `HirType` | **infra présente** |
| `HirCallTarget::VectorBuiltin { shape, op }` | un appel `f32x8.fma(...)`, `splat`, `reduce`, `blend`, `mask`, `cmp`, `memory` | **builtins manuels** |
| `hir_builder/expr/dispatch/calls/vector_builtins/*` | sema des builtins manuels | présent |
| `hir_codegen/vector_builtins/*` | lowering LLVM des builtins | présent |
| `hir_analyses::loop_unroll` (+ `strided`/`nested`/`random_access`/`small_unroll`) | **stampe `LoopUnrollDirective`** sur chaque boucle | **hints seulement** |
| `LoopUnrollDirective` = `Inherit\|Source(hint)\|Disable\|Boost(N)\|Scatter` | → métadonnées `!llvm.loop.*` au latch | **hints seulement** |
| `array_idioms` | `for{arr[i]=c}`→`ArrayFill`, `dst[i]=src[i]`→`ArrayCopy` | cas dégénéré (memset/memcpy) |

**Le point clé : Axle ne vectorise pas, il *demande* à LLVM de vectoriser.** Toute la chaîne `loop_unroll` se contente d'émettre `!llvm.loop.vectorize.enable`, `!llvm.loop.unroll.count`, etc. C'est efficace pour 99% du code « ordinaire » (la doc `simd/auto-vectorize.md` l'assume explicitement), mais cela laisse sur la table :

1. Les cas où LLVM **renonce** par prudence (cost model, aliasing non prouvé) alors que sema *sait* qu'il n'y a pas de dépendance.
2. La vectorisation **élément-à-élément explicite** (map / zip / reduce / AXPY) que sema pourrait matérialiser directement en `VectorBuiltin`, garantissant le SIMD indépendamment des humeurs du cost model LLVM.
3. L'exploitation de l'`IntRangeMap` (bornes connues) et de l'analyse d'escape/alias pour **prouver** l'absence de dépendance et lever les hints conservateurs.

### 8.2 Cible : une passe `auto_vectorize` dans `hir_passes/`

**Responsabilité.** Reconnaître les nids de boucles affines à corps « pur élément-à-élément » et les réécrire en une forme vectorisée HIR explicite (chaîne `VectorLoad → VectorOp → VectorStore`, + épilogue scalaire pour le reste `n % width`), en s'appuyant sur l'infra `VectorBuiltin` existante. Le **width** vient de `SimdCapabilities` (déjà porté par `AnalyzeOptions::simd_capabilities` / `LowerCtx`). Sema décide tout ; codegen ne fait que transcrire les `VectorBuiltin` (déjà supporté).

**Placement dans la pipeline.** Phase B', *après* les checks bloquants (comme `inline_trivial`) et *après* `array_idioms`/`monotonic_break`, *avant* `slot_class`. Raison : la vectorisation peut surfacer des formes que les checks de sécurité n'ont pas analysées (comme l'inliner) → elle doit suivre les walkers. Elle a besoin de l'`AnalysisCtx` (`IntRangeMap` + `AliasMap`).

### 8.3 Taxonomie exhaustive des patterns vectorisables

Le mandat demande « absolument tout ». Voici l'inventaire des classes, du plus simple au plus complexe, chacune avec sa condition de légalité et sa forme cible. **Chaque classe est un détecteur nommé** (cf. arbre d'appel §10.2).

| Classe | Forme source | Condition de légalité (prouvée par sema) | Forme cible HIR |
|---|---|---|---|
| **V0 — Fill** | `for i in 0..n { a[i] = c }` (c byte-replicable) | a non-aliasé dans le corps | `ArrayFill` (existant) |
| **V0 — Copy** | `for i in 0..n { d[i] = s[i] }` | d, s non-chevauchants (alias ou `d≠s`) | `ArrayCopy` (existant) |
| **V1 — Map** | `for i { d[i] = f(s[i]) }`, f ∈ {neg, abs, cast, op const} | d non-aliasé avec s sauf identité | `VectorLoad s → VectorOp f → VectorStore d` + épilogue |
| **V2 — Zip-map** | `for i { d[i] = s1[i] ⊕ s2[i] }`, ⊕ ∈ {+,-,*,/,&,\|,^,min,max,cmp} | d ∉ {s1,s2} ou identité prouvée sûre | `VectorLoad×2 → VectorBinary ⊕ → VectorStore` + épilogue |
| **V3 — AXPY/FMA** | `for i { d[i] = a*s1[i] + s2[i] }` | idem V2 ; a invariant de boucle | `VectorSplat a → VectorFma → VectorStore` + épilogue |
| **V4 — Reduction** | `for i { acc ⊕= s[i] }`, ⊕ associatif (+,*,min,max,&,\|,^) | acc non lu dans le corps hors accumulation ; ⊕ assoc | `VectorReduce` (accumulateur vectoriel + `reduce` final) + épilogue |
| **V5 — Conditional/select** | `for i { d[i] = cond(s[i]) ? x[i] : y[i] }` | branches sans effet de bord | `VectorCmp → VectorBlend` + épilogue |
| **V6 — Strided/gather-scatter** | accès `s[k*i+c]` | stride constant connu | `Boost`/`Scatter` hint (déjà) **ou** gather si capacité AVX2+ |
| **V7 — Nested élément-à-élément** | double boucle parfaite sur matrice contiguë | pas de dépendance inter-itération | vectoriser la boucle interne, hint sur l'externe |

**Note d'honnêteté technique** (le mandat dit « tant que c'est plus opti ») : V0/V1/V2/V3/V4/V5 donnent un gain quasi systématique sur types numériques contigus. V6 gather/scatter n'est gagnant qu'à partir d'AVX2 et selon le stride — donc **gardé derrière `SimdCapabilities::has_avx2`** et un seuil. V7 ne se justifie que si la boucle interne a un trip-count suffisant. La passe ne vectorise que lorsque la **preuve de légalité ET la condition de rentabilité** sont réunies ; sinon elle retombe sur le comportement actuel (hints LLVM). Aucune régression possible : pas de preuve ⇒ pas de réécriture.

### 8.4 Légalité — ce que sema doit prouver avant de réécrire

```
VECTORISABLE(loop) ⟺
   est_affine(loop)                       // induction i, pas 0..n step 1 (ou step const)
 ∧ corps_pur_elementwise(loop.body, i)    // chaque stmt = store indexé par i d'une expr
                                          //   dont tous les reads sont [i]-indexés ou invariants
 ∧ pas_de_dependance_portee(loop)         // ∀ store d[i], aucun read futur d[i±k] (k>0)
 ∧ pas_d_alias_conflit(stores, reads)     // AliasMap : buffers écrits ∩ lus ⊆ {identité sûre}
 ∧ pas_d_effet_de_bord(loop.body)         // purity : pas de call impur, throw, alloc, await
 ∧ rentable(loop, caps)                   // trip-count estimé ≥ width, type lane ∈ caps
```

Les briques existent **presque toutes** :
- `est_affine` / trip-count : `bounds::infer` + détecteurs `loop_unroll::small_unroll`.
- `corps_pur_elementwise` : nouveau, mais réutilise les classifieurs de `strided.rs`/`array_idioms.rs`.
- `pas_d_effet_de_bord` : `hir_analyses::purity`. **Nuance vérifiée** : l'enum `axle_hir::MemoryEffect` possède déjà `None`/`ReadOnly`/`WriteOnly`/`ArgMemRead`/`ArgMemWrite`/`InaccessibleMem`/`Unknown`, mais `purity::classify_function` ne produit aujourd'hui que `None` (pur) ou `Unknown` (conservateur) — les variants intermédiaires sont une **surface d'enum morte**, jamais émise (même symptôme que `elided_*` au §3.2). Il faut apprendre à `classify_function` à produire `ReadOnly` (lit champs/globals const, ne mute pas) et `ArgMemRead` (lectures via params uniquement) ; sinon l'auto-vectorisation devra rejeter par excès de prudence tout corps contenant un appel, même triv" + "ialement pur.
- `pas_d_alias_conflit` : **manquant** → nouvelle `analysis/aliasing.rs` produisant l'`AliasMap` de l'`AnalysisCtx` (§13.3).
- `rentable` : `SimdCapabilities` + seuils dans `limits.rs`.

### 8.5 Forme cible et épilogue

Pour `n` non multiple de `width`, sema émet la structure canonique (toujours la même, factorisée dans un helper `emit_vectorized_loop`) :

```
                 n_vec = (n / width) * width
   main:   for iv in 0..n_vec step width {        // corps VECTORISÉ
               v1 = VectorLoad(s1, iv, shape)
               v2 = VectorLoad(s2, iv, shape)
               vr = VectorBinary(⊕, v1, v2)
               VectorStore(d, iv, vr)
           }
   tail:   for i in n_vec..n {                     // épilogue SCALAIRE (corps original)
               d[i] = s1[i] ⊕ s2[i]
           }
```

L'épilogue réutilise *littéralement* le corps scalaire original (zéro duplication de logique). Les `VectorLoad`/`VectorStore`/`VectorBinary` se branchent sur les `VectorBuiltin` `memory`/arith existants → **codegen n'a rien de nouveau à apprendre**.

### 8.6 Pourquoi c'est dans sema (et pas en délégation LLVM seule)

1. Sema détient les preuves (bornes, alias, pureté) que LLVM doit *redécouvrir* ou *supposer prudemment*. En matérialisant la forme SIMD, on **garantit** la vectorisation indépendamment du cost model.
2. Conforme au mandat (« auto dans `axle_sema` ») et au principe « sema décide, codegen transcrit ».
3. Les hints LLVM (`loop_unroll`) restent en place comme **filet** pour tout ce que la passe ne réécrit pas (boucles complexes, appels) — les deux mécanismes sont complémentaires.

### 8.7 Récapitulatif des modules à créer/étendre pour la vectorisation

```
hir_passes/auto_vectorize/
├── mod.rs              run(program, &AnalysisCtx, caps)   — orchestrateur, visiteur
├── legality.rs         is_vectorizable(loop) → Option<VectorPlan>
├── patterns/
│   ├── map.rs          détecte V1
│   ├── zip_map.rs      détecte V2
│   ├── axpy.rs         détecte V3 (FMA)
│   ├── reduce.rs       détecte V4
│   └── select.rs       détecte V5
├── emit.rs             emit_vectorized_loop(plan) → (main_vec, tail_scalar)
└── cost.rs             rentable(plan, caps) → bool

hir_analyses/aliasing.rs   NOUVEAU — AliasMap (buffers disjoints / identité)
hir_analyses/purity.rs     ÉTENDU  — ReadOnly / ArgMemRead
```

`array_idioms` (V0) est conservé tel quel mais ses classifieurs sont remontés dans `legality.rs` pour partage.


---

## 9. Architecture corrigée — schémas ASCII

### 9.1 Vue d'ensemble (inchangée au niveau crates — déjà saine)

```
   L1 DOMAINE (pur, sans I/O)
   ┌───────────────────────────────────────────────────────────────┐
   │ axle_common   axle_diagnostics   axle_ast   axle_hir           │
   │ (NodeId, ABI,  (Span, Severity,   (AST +     (HIR + Visit +     │
   │  limits, SIMD   ErrorCode)         Visitor)   naming + meta)    │
   │  caps)                                                          │
   └───────────────────────────────────────────────────────────────┘
            ▲                                   ▲
            │ use                               │ use
   L2 APPLICATION                               │
   ┌───────────────────────────┐   ┌────────────┴───────────────────┐
   │ axle_lexer → axle_parser   │   │ axle_sema                       │
   │ (tokens → AST)             │──▶│ AST → HIR + checks + transforms │
   └───────────────────────────┘   │ + analyses  (DÉCIDE TOUT)       │
                                    └────────────┬───────────────────┘
                                                 │ HirProgram (stampé)
   L3 INFRASTRUCTURE                             ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │ axle_codegen   (HIR → LLVM IR → .o → binaire)  TRANSCRIT         │
   │ axle_runtime   (libaxle_runtime.a)                              │
   │ axle_stdlib                                                     │
   └─────────────────────────────────────────────────────────────────┘
                                                 ▲
   L4 HANDLERS                                   │ use
   ┌─────────────────────────────────────────────┴───────────────────┐
   │ axle_cli (orchestration)     axle_lsp     axle_bench             │
   └───────────────────────────────────────────────────────────────────┘

   RÈGLE : flèches toujours descendantes. axle_codegen n'importe JAMAIS
           axle_sema ni axle_ast. (vérifié par tools/check_layers.sh)
```

### 9.2 `axle_sema` — pipeline cible (avec `SemaPipeline` + `AnalysisCtx`)

```
                         build_hir_with_opts(ast, opts)
                                     │
                                     ▼
                        ┌────────────────────────┐
                        │   SemaPipeline::new      │  (porte LowerCtx + config)
                        └────────────┬───────────┘
                                     │ .run()
   ════════════════════════════════ ÉTAPES NOMMÉES ════════════════════════════
   0. synthesize()            prelude / imports / user_class_bases
   1. register_names()        preregister_ids → preregister_signatures
   2. lower_bodies()          lower_declarations
   3. freeze()                naming.ids.freeze() ; program.next_node_id ← curseur
                                     │
              [si errors vides] ─────┤
                                     ▼
   ┌──────────────────────── 4. build_analysis_ctx() ───────────────────────┐
   │  AnalysisCtx {                                                          │
   │     int_ranges : IntRangeMap   (← bounds::infer, PUBLIÉ)                │
   │     dom_tree   : DominatorTree (← nouveau, mini-CFG HIR)               │
   │     alias_map  : AliasMap      (← analyses/aliasing, nouveau)          │
   │  }   calculé UNE FOIS, partagé en lecture                              │
   └────────────────────────────────┬──────────────────────────────────────┘
                                     ▼
   5. optimize_pre_check()    const_fold → peephole(+abs+array_idioms) → escape_promote
                                     │  (ne créent aucune arête d'ownership)
                                     ▼
   ┌──────────────── 6. run_blocking_checks()  (CheckRegistry ordonné) ─────┐
   │  ownership → refcount_balance ⟂ → drop_insertion ⟂ → exception_check    │
   │  → flow → return_type → return_widening ⟂ → range → double_await         │
   │  → closeable → unsupported_features → main_present(cond)                │
   │  (⟂ = transform inséré dans le bloc check par précondition déclarée)    │
   └────────────────────────────────┬──────────────────────────────────────┘
                                     ▼
   7. optimize_post_check()   inline_trivial → strength_reduce → dce
                              → uninit_alloc → monotonic_break
                              → ★ auto_vectorize (NOUVEAU, lit AnalysisCtx) ★
                              → bounds_check_elim (NOUVEAU) → null_check_elim (NOUVEAU)
                              → slot_class
                                     ▼
   8. run_analyses()          may_throw · tail_call · purity · termination
                              · arena_usage · loop_arena_scope · ctor_init
                              · loop_shape · loop_unroll(hints) · main_signature
                              · param_abi_attrs · inline_decision · ffi_string_ownership
                                     ▼
   9. assert_invariants()     [debug] well_formed · analyses_ran · validate_references
                                     │
                                     ▼
                         Ok(HirProgram) | Err(sorted errors)
```

Légende :
- `★ … ★` = ajouts nets (zéro feature langage ; passes d'optimisation internes).
- `(NOUVEAU)` sur `bounds_check_elim`/`null_check_elim` = câblage des toggles morts existants.
- `⟂` = transform logé dans le bloc des checks par précondition (déjà le cas, désormais *déclaré* au registre).

### 9.3 Frontière sema → codegen (contrat de stampage)

```
   HirProgram stampé par sema                 │  axle_codegen lit (ne décide pas)
   ───────────────────────────────────────────┼──────────────────────────────────
   loop.unroll_directive : LoopUnrollDirective │→ !llvm.loop.* au latch
   index.check : BoundsCheckPolicy   (NOUVEAU) │→ émet/saute le check OOB
   field nonnull stamps                        │→ !nonnull / null-guard
   VectorBuiltin{shape,op}        (déjà + ↑)   │→ vector_builtins/* (load/op/store SIMD)
   ArrayFill / ArrayCopy                       │→ @llvm.memset / @llvm.memcpy
   tail_call_sites                             │→ tail call
   param_abi_attrs / inline_decision           │→ attrs LLVM (noalias, inlinehint…)
   may_throw / effects                         │→ post-call unwind check / cold paths
   ───────────────────────────────────────────┴──────────────────────────────────
   INVARIANT : aucune décision dans codegen. Tout champ ci-dessus est produit
               en amont par sema. check_no_kind_match_outside_dispatcher.sh +
               check_no_hir_visit_in_codegen.sh garantissent la frontière.
```


---

## 10. Plan algorithmique — arbre d'appel complet

Chaque fonction est nommée sémantiquement. L'objectif est qu'**aucun cas ne reste implicite** : chaque détecteur retourne un `Option<Plan>`/`bool` explicite, chaque dispatch couvre l'exhaustivité par construction (visiteur central).

### 10.1 Orchestration sema (`SemaPipeline`)

```
SemaPipeline::run() -> SemanticResult<HirProgram>
├── synthesize()
│   ├── synthesize_prelude(ctx)
│   ├── synthesize_imports(ctx, ast)
│   └── synthesize_user_class_bases(ctx, ast)
├── register_names()
│   ├── preregister_ids(ctx, ast)            // TypeId / FunctionId, sans corps
│   └── preregister_signatures(ctx, ast)     // signatures, sans corps
├── lower_bodies()
│   └── lower_declarations(ctx, ast)         // corps → HIR (peut enregistrer nested fns)
├── freeze()
│   ├── ctx.naming.ids.freeze()
│   └── program.adopt_node_id_cursor(ctx.next_hir_node_id())
├── if ctx.has_errors() → return Err(sorted)
├── build_analysis_ctx() -> AnalysisCtx
│   ├── IntRangeMap::from_bounds(program)     // publie bounds::infer
│   ├── DominatorTree::build(program)         // mini-CFG HIR par fonction
│   └── AliasMap::build(program)              // buffers disjoints / identité
├── optimize_pre_check(&analysis)
│   ├── const_fold::fold_program(program)
│   │   ├── fold_arith_literals(expr)
│   │   ├── fold_cmp_literals(expr)
│   │   ├── fold_cast_if_in_range(expr, ranges)   // ÉTENDU (lit IntRangeMap)
│   │   └── fold_bool_double_neg(expr)            // ÉTENDU
│   ├── peephole::run(program)
│   │   ├── abs_idiom::run(program)
│   │   └── array_idioms::run(program)            // V0 fill/copy
│   └── escape::promote_stack_allocations(program)
│       └── escape::promote_arena_allocations(program)   // chaîné (OriginMap partagé)
├── run_blocking_checks(&mut errors)          // CheckRegistry::run_in_order
│   ├── ownership::check
│   ├── refcount_balance::run                 // transform ⟂ (req: ownership done)
│   ├── drop_insertion::run                   // transform ⟂ (req: refcount_balance)
│   ├── exception_check::check
│   ├── flow::check
│   ├── return_type::check
│   ├── return_widening::run                  // transform ⟂ (req: return_type done)
│   ├── range_check::check
│   ├── double_await::check
│   ├── closeable_check::check
│   ├── unsupported_features::check
│   └── main_present::check                   // si require_main ∧ !stdlib
├── optimize_post_check(&analysis)
│   ├── inline_trivial::run                    // req: tous les checks ci-dessus
│   ├── strength_reduce::run
│   ├── dce::run
│   ├── uninit_alloc::run
│   ├── monotonic_break::run
│   ├── auto_vectorize::run(program, &analysis, caps)   // ★ NOUVEAU — cf. 10.2
│   ├── bounds_check_elim::run(program, &analysis)      // ★ stampe index.check
│   ├── null_check_elim::run(program, &analysis)        // ★ stampe nonnull
│   └── slot_class::run
├── run_analyses()
│   └── analysis::run_all(program)            // may_throw … ffi_string_ownership + loop_unroll(hints)
└── assert_invariants()                        // debug only
    ├── program.assert_well_formed()
    ├── program.assert_analyses_ran()
    └── program.validate_references()          // + unicité HirNodeId (durci)
```

### 10.2 Passe `auto_vectorize` — arbre détaillé

```
auto_vectorize::run(program, analysis, caps)
└── for f in program.functions:
    └── VectorizeVisitor{analysis, caps, id_alloc}.visit_function(f)
        // impl HirVisitMut : délègue au walk central, override visit_stmt
        └── visit_stmt(stmt)
            ├── match stmt.kind:
            │   ├── ForOf | ForIn | ForLoop  → try_vectorize_loop(stmt)
            │   └── _ → walk_hir_stmt(self, stmt)   // descente exhaustive garantie
            │
            └── try_vectorize_loop(loop) -> bool
                ├── plan = legality::analyze(loop, analysis, caps)?   // Option<VectorPlan>
                │   └── legality::analyze:
                │       ├── shape = classify_induction(loop)?         // affine i, step const
                │       ├── ensure corps_pur_elementwise(body, i)?    // chaque stmt store [i]
                │       ├── ensure purity::is_side_effect_free(body)?
                │       ├── ensure alias_map.no_write_read_conflict(body)?
                │       ├── ensure no_loop_carried_dependence(body, i)?
                │       └── pattern = first_match([                   // détecteurs ordonnés
                │              patterns::reduce::detect,              // V4
                │              patterns::axpy::detect,                // V3
                │              patterns::zip_map::detect,             // V2
                │              patterns::map::detect,                 // V1
                │              patterns::select::detect,              // V5
                │           ])?
                │       → VectorPlan{ shape, pattern, elem, width=width_for(elem,caps),
                │                     trip: int_ranges.trip_count(loop) }
                ├── if !cost::is_profitable(&plan) → return false     // retombe sur hints LLVM
                └── emit::rewrite_loop_in_place(loop, &plan, id_alloc)
                    ├── n_vec = floor_to(plan.trip, plan.width)
                    ├── main  = emit::vector_main(plan, 0..n_vec)
                    │   ├── for each input buffer: VectorLoad(buf, iv, shape)
                    │   ├── body  = emit::vector_body(plan.pattern, loaded)
                    │   │   ├── Map     → VectorOp(f, v)
                    │   │   ├── ZipMap  → VectorBinary(⊕, v1, v2)
                    │   │   ├── Axpy    → VectorFma(splat(a), v1, v2)
                    │   │   ├── Reduce  → VectorBinary(⊕, acc_vec, v)  (+ final reduce)
                    │   │   └── Select  → VectorBlend(VectorCmp(...), x, y)
                    │   └── VectorStore(dst, iv, body)   (sauf Reduce → store final)
                    ├── tail  = emit::scalar_tail(loop.body_original, n_vec..trip)
                    └── replace loop with Block{ main; tail }
```

**Garantie d'exhaustivité.** `VectorizeVisitor` n'override que `visit_stmt` pour les 3 types de boucle ; tout le reste passe par `walk_hir_stmt` → aucun sous-arbre ne peut être oublié. Si une boucle ne matche aucun pattern OU n'est pas rentable, `try_vectorize_loop` retourne `false` et le code reste tel quel (les hints `loop_unroll` s'appliqueront en aval). **Aucun chemin n'est laissé à l'imprévu** : chaque `?` court-circuite proprement vers « non vectorisé ».

### 10.3 Dispatch codegen (rappel — exhaustif, inchangé)

```
lower_expr(expr) -> Result<BasicValue, CodegenError>
└── match expr.kind:   // EXHAUSTIF, se termine par HirExprKind::Error → internal_err
    ├── littéraux/leaves → leaves::*
    ├── ArithBinary/CmpBinary/… → ops::*
    ├── Call{target} → calls::dispatch:
    │   ├── Function/Method/Constructor/Builtin → …
    │   ├── VectorBuiltin{shape,op} → vector_builtins::lower(op, shape, args)  // map/binary/fma/reduce/blend/cmp/load/store
    │   ├── Lambda  → stubs::lambda (rejet documenté)
    │   └── Import  → stubs (rejet documenté)
    ├── Index → mem::index:
    │   └── match expr.check (BoundsCheckPolicy):   // ★ NOUVEAU
    │        ├── Checked → emit_bounds_guard(idx, len) → gep inbounds
    │        └── Elided  → gep inbounds direct
    ├── RefcountInc/Dec → alloc::refcount::*   (drop complet vérifié)
    └── … → Error → internal_err(HIR_ERROR_REACHED_CODEGEN)
```


---

## 11. Constantes centralisées

Le projet centralise déjà bien (ABI, labels, limits, messages d'erreur par module). Compléments requis par les ajouts ci-dessus :

### 11.1 `axle_common::limits` (étendre)

```rust
/// Largeur SIMD plancher si aucune capacité détectée (SSE2 / NEON).
pub const SIMD_BASELINE_LANE_BITS: u32 = 128;
/// Trip-count minimal pour qu'auto_vectorize réécrive (sinon hints LLVM).
pub const AUTOVEC_MIN_TRIP_COUNT: u64 = 8;
/// Seuil de déroulage HIR plein (petites bornes constantes).
pub const FULL_UNROLL_MAX_TRIP: u64 = 8;
/// Stride max pour tenter un gather (au-delà : scatter hint only).
pub const GATHER_MAX_STRIDE: i64 = 16;
```

### 11.2 `axle_common::abi::symbol` (étendre)

```rust
/// Trap d'accès hors limites (si BoundsCheckPolicy::Checked).
pub const PANIC_OOB: &str = "axle_panic_oob";   // → diverge / abort
```

(À implémenter côté `axle_runtime` : fonction `noreturn cold` qui imprime l'index/longueur et abort.)

### 11.3 Messages d'erreur

- Sema : `error/msg/simd.rs` existe déjà (pour `vectorize_width_unsupported`). Y ajouter d'éventuels diagnostics de l'auto-vectorisation **uniquement si** elle rejette explicitement une annotation `@vectorize` impossible — la passe auto ne *diagnostique* pas (elle réécrit ou s'abstient en silence), donc surface minimale.
- Codegen : `error/msg/bounds.rs` (nouveau, ou dans `layout.rs`) pour les `internal_err` de cohérence si un `Index` arrive sans `BoundsCheckPolicy` (impossible si le type est non-optionnel, mais garde défensive).

### 11.4 Pas de nouvelle constante en dur ailleurs
La largeur de lane, les seuils et les noms de symboles **doivent** transiter par ces modules. Étendre `tools/track_hardcoded_strings.sh` pour couvrir les nouveaux symboles SIMD.

---

## 12. Doublons → helpers

### 12.1 Walks HIR complets dupliqués → migration visiteur (le plus gros gain)

| Fichier | État actuel | Cible |
|---|---|---|
| `hir_passes/dce.rs` | walk complet manuel | `impl HirVisitMut`, override `visit_stmt`/`visit_expr`, `walk_*` ailleurs |
| `hir_passes/refcount_balance.rs` | walk complet | idem |
| `hir_passes/drop_insertion/handle_stmt.rs` | walk complet | idem |
| `hir_passes/monotonic_break/mod.rs` | walk complet | idem |
| `hir_checks/flow/reachable_return.rs` | walk complet | idem (lecture seule → `HirVisit`) |
| `hir_checks/ownership/flow/walk/stmt.rs` | walk complet | idem |
| `hir_analyses/tail_call.rs` | walk complet | idem |
| `hir_analyses/index_signedness/{stamp,nonneg}.rs` | walk complet | idem |
| `hir_analyses/loop_arena_scope.rs` | walk complet | idem |
| `hir_analyses/loop_shape.rs` | walk complet | idem |
| `hir_analyses/alloc_routing/mod.rs` | walk complet | idem |
| `hir_analyses/loop_unroll/{mod,nested,random_access}.rs` | walk complet | idem |

**Helper transversal à introduire** dans `axle_hir::visitor` : un `LoopVisitor` (sous-trait) qui n'expose que `visit_loop(&mut self, loop: LoopRef)` et descend automatiquement partout ailleurs — la majorité des passes ci-dessus ne s'intéressent **qu'aux boucles**. Cela supprime ~12 copies du même squelette `match { While|DoWhile|ForLoop|ForOf|ForIn → … ; If → recurse then/else/elif ; Block|Switch|TryCatch|Synchronized|Defer → recurse ; _ => {} }`.

### 12.2 Classifieurs de forme de boucle dupliqués

`loop_unroll/strided.rs`, `loop_unroll/random_access.rs`, `array_idioms.rs` partagent la logique « le corps est-il un store indexé par l'induction ? », « le RHS est-il un littéral const ? », « le receveur est-il un buffer simple ? ». Extraire dans `hir_analyses/loop_shape/body_class.rs` :

```rust
pub fn classify_induction(loop) -> Option<InductionShape>
pub fn is_indexed_store_by(stmt, ind: LocalId) -> Option<IndexedStore>
pub fn is_const_literal(expr) -> bool
pub fn receiver_is_simple_buffer(expr) -> bool
pub fn reads_are_elementwise(body, ind) -> bool
```

Consommé par `array_idioms` (V0), `auto_vectorize::legality` (V1-V5), `loop_unroll` (hints). **Une seule définition, trois consommateurs.**

### 12.3 Allocation d'`HirNodeId` à la main
`inline_trivial`, `refcount_balance` (et les futures passes créatrices) répètent `let mut cursor = program.next_node_id; … cursor += 1`. → `program.fresh_node_id()` (§4.4).

### 12.4 Émission de chaîne de cleanup
Déjà factorisé (`unwind_chain::run` + `exit::emit_function_exit`). 🟩 Conserver — modèle à imiter pour les helpers ci-dessus.

---

## 13. Classes / états à introduire

### 13.1 `SemaPipeline` (orchestrateur)

```rust
struct SemaPipeline<'a> {
    ctx: LowerCtx,
    config: PipelineConfig,
    opts: AnalyzeOptions<'a>,
}
impl SemaPipeline {
    fn new(ast, opts) -> Self
    fn run(self) -> SemanticResult<HirProgram>   // chaîne les étapes nommées (10.1)
    // étapes privées : synthesize / register_names / lower_bodies / freeze
    //                  / build_analysis_ctx / optimize_pre_check
    //                  / run_blocking_checks / optimize_post_check
    //                  / run_analyses / assert_invariants
}
```
Bénéfice : `build_with_ctx` (159 LOC) éclate en 10 méthodes < 25 LOC, chacune testable isolément. L'état (`ctx`, `config`) vit dans `self` → appels chaînés, plus de passage de `&mut ctx.program, &mut errors` répété partout.

### 13.2 `CheckRegistry` (ordre déclaratif des checks)

```rust
trait HirCheck {
    fn id(&self) -> CheckId;
    fn requires(&self) -> &[CheckId];      // préconditions
    fn run(&self, program: &HirProgram, errors: &mut Vec<SemanticError>);
}
struct CheckRegistry { checks: Vec<Box<dyn HirCheck>> }
impl CheckRegistry {
    fn default_order() -> Self            // ownership … main_present
    fn run_in_order(&self, program, errors)
    #[cfg(debug)] fn assert_topological(&self)   // échoue si requires violé
}
```
Bénéfice : l'ordre des checks devient **donnée vérifiée** (§4.1). Une permutation illégale échoue en test, pas en prod.

### 13.3 `AnalysisCtx` (résultats partagés)

```rust
struct AnalysisCtx {
    int_ranges: IntRangeMap,     // publie bounds::infer (§3.5)
    dom_tree:   DominatorTree,   // mini-CFG HIR
    alias_map:  AliasMap,        // buffers disjoints / identité (§8.4)
}
```
Calculé une fois, emprunté en lecture par `auto_vectorize`, `bounds_check_elim`, `null_check_elim`, et les futures CSE/LICM. Évite N recalculs.

### 13.4 `NodeIdAllocator` (sur `HirProgram`)
`fn fresh_node_id(&mut self) -> HirNodeId` — unique point d'allocation (§4.4, §12.3).

### 13.5 `VectorPlan` (état d'une réécriture vectorielle)
```rust
struct VectorPlan {
    shape: VectorShape, elem: VectorElem, width: u32,
    pattern: VectorPattern,   // Map|ZipMap|Axpy|Reduce|Select
    trip: TripCount,          // Const(n) | Bounded(lo,hi) | Param(id)
}
```
Porte tout l'état nécessaire à `emit::rewrite_loop_in_place` → appels chaînés, pas de re-dérivation.

---

## 14. Découpe des fichiers

Les gros fichiers sema/codegen restent raisonnables (max 535 LOC). Cibles de découpe **par responsabilité** (pas par taille brute) :

| Fichier | LOC | Découpe proposée |
|---|---|---|
| `axle_sema/hir_builder/mod.rs::build_with_ctx` | 159 (fn) | → `SemaPipeline` (§13.1), répartie en `pipeline/{orchestrate,checks_run,analysis_ctx}.rs` |
| `axle_codegen/src/labels.rs` | 535 | regrouper par domaine : `labels/{control,exception,refcount,loop,vector}.rs` + `mod.rs` ré-export |
| `axle_sema/hir_analyses/loop_arena_scope.rs` | 506 | extraire le walk vers `LoopVisitor` (§12.1) → ~250 LOC |
| `axle_codegen/optimization/attrs/runtime_attrs.rs` | 495 | séparer le `CATALOG` (données) de la logique d'application |
| `axle_sema/hir_checks/flow/reachable_return.rs` | 488 | walk → visiteur ; règles de reachability isolées |
| `axle_sema/hir_builder/types/mod.rs` | 480 | par famille de type (prim / composite / generic) |

Règle générale : après migration visiteur (§12.1), une douzaine de fichiers `hir_analyses`/`hir_passes` perdront 30-50% de LOC (squelette de walk supprimé).

---

## 15. Tripwires & tests à préserver

### 15.1 À NE PAS casser (contrat)
- `tests/samples/compile_pass/` (267 `.axle`) : doivent compiler + tourner identiquement (ou plus vite). L'auto-vectorisation ne doit **jamais** changer un résultat numérique observable (attention aux réductions flottantes : V4 sur `f32`/`f64` réassocie l'addition → résultat bit-différent. **Gate** : V4 flottant uniquement si `@vectorize` explicite OU si un drapeau `fast-math` global est posé. Par défaut, réductions flottantes **non** réécrites — sûreté avant vitesse).
- `tests/samples/compile_fail/` (75 `.axle`) : doivent rester rejetés. Les nouvelles passes d'optimisation ne tournent qu'après `if errors.is_empty()` → aucun risque de masquer une erreur.
- `crates/axle_sema/src/tests/error_cases.rs` + `invariants.rs` : conserver tels quels.

### 15.2 Tripwires CI à AJOUTER
```
tools/check_no_manual_full_hir_walk.sh        # interdit un walk complet hors impl HirVisit* (§6.1)
tools/check_node_id_alloc_via_allocator.sh    # interdit `next_node_id += ` hors NodeIdAllocator
tools/check_index_has_bounds_policy.sh        # tout HirIndexExpr construit avec un BoundsCheckPolicy
tools/check_autovec_no_float_reduce_default.sh# V4 flottant gated (sûreté numérique)
```

### 15.3 Tests à ajouter (sans nouvelle feature langage — tests internes)
- `auto_vectorize` : un test par classe V1-V5 sur `compile_pass`, vérifiant (a) la réécriture HIR attendue (pretty-dump), (b) l'égalité runtime avec la version scalaire.
- `bounds_check_elim` : `for i of 0..len { a[i] }` → `Elided` ; `a[user_input]` → `Checked`.
- `CheckRegistry::assert_topological` : un test qui permute deux checks et attend le panic debug.

---

## 16. Plan d'exécution séquencé

Ordre pensé pour que chaque étape débloque la suivante sans jamais laisser l'arbre dans un état incohérent. Aucune étape n'introduit de feature langage.

```
PHASE 0 — Socle (prépare tout le reste)              [effort S→M]
  0.1  NodeIdAllocator sur HirProgram                 (§13.4)
  0.2  AnalysisCtx vide + IntRangeMap publié          (§13.3, §3.5)
  0.3  LoopVisitor + classifieurs partagés            (§12.1, §12.2)
        → migration des ~15 walks manuels             (§3.4 — élimine la classe de bug #6.1)
  0.4  Tripwire check_no_manual_full_hir_walk.sh

PHASE 1 — Orchestration                               [effort M]
  1.1  SemaPipeline (éclate build_with_ctx)           (§13.1)
  1.2  CheckRegistry + assert_topological             (§13.2, §4.1)

PHASE 2 — Sûreté mémoire                              [effort M]
  2.1  BoundsCheckPolicy sur HirIndexExpr             (§7.1)
  2.2  bounds_check_elim (remplit), codegen consomme  (§3.2 option A)
  2.3  abi::PANIC_OOB + runtime trap noreturn cold
  2.4  null_check_elim (câble le toggle mort)         (§3.2)
        → supprime le dead-wiring elided_* (HashSet → champ local)

PHASE 3 — Vectorisation                               [effort L]
  3.1  analyses/aliasing.rs → AliasMap                (§8.4)
  3.2  purity étendu (ReadOnly / ArgMemRead)
  3.3  auto_vectorize : legality + patterns V1,V2,V3  (§8, §10.2)
  3.4  patterns V4 (gated float), V5
  3.5  array_idioms (V0) rebranché sur le framework   (§4.2)
  3.6  tests par classe + égalité runtime             (§15.3)

PHASE 4 — Maturation des niveaux d'opti               [effort S→M]
  4.1  Différencier for_opt_level(0..3)               (§3.3)
  4.2  Élaguer les toggles encore morts (cse/licm/… ) ou les livrer
  4.3  Découpe des gros fichiers post-migration       (§14)
```

**Critère de sortie de chaque phase** : `cargo test` vert + `tools/check_*.sh` vert + `compile_pass`/`compile_fail` inchangés. La PHASE 3 ajoute son propre garde numérique (réductions flottantes non réécrites par défaut).

---

## Annexe — mapping « avant → après »

| Avant | Après | Réf |
|---|---|---|
| `build_with_ctx` 159 LOC monolithe | `SemaPipeline` 10 méthodes nommées | §13.1 |
| 11 checks en suite d'instructions | `CheckRegistry` ordre déclaratif vérifié | §13.2 |
| ~15 walks HIR manuels | `HirVisitMut` / `LoopVisitor` | §3.4, §12.1 |
| `bounds::infer` confiné au lowering | `IntRangeMap` publié dans `AnalysisCtx` | §3.5 |
| `elided_*: HashSet` jamais lus/écrits | `BoundsCheckPolicy` local au nœud, câblé | §3.2, §7.1 |
| accès indexé = UB silencieux | check trap-on-fail, élidé sur preuve | §7.1 |
| vectorisation = hints LLVM seulement | `auto_vectorize` réécrit V0-V5 en `VectorBuiltin` | §8 |
| `for_opt_level(0)==(3)` | niveaux différenciés une fois passes livrées | §3.3 |
| allocation `HirNodeId` ad hoc | `NodeIdAllocator` unique | §4.4 |

> **Conclusion.** L'ossature d'Axle est solide et les bugs mémoire critiques sont derrière nous. Le travail de consolidation restant est d'abord *structurel* (centraliser la traversée, l'orchestration et les analyses partagées pour rendre les bugs futurs impossibles par construction), puis *fonctionnel sur l'optimisation* (câbler ce qui est dé-câblé, et faire de la vectorisation un citoyen de première classe de `axle_sema` plutôt qu'une délégation passive à LLVM). Chaque action listée préserve le contrat « sema décide, codegen transcrit », le layering, et la totalité des tests existants.
