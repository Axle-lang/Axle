# HIR appauvri — champs manquants, faits perdus, et hygiène transverse

> Ledger de reprise. Branche `enrichssment` (base `main`, v0.7.0), 2026-08-08.
> **Audit seulement** — aucun fichier de `crates/`, `tools/`, `tests/` n'a été
> modifié. Ce fichier est le seul livrable.
>
> Ce document approfondit **§P1 (socle HIR)** de
> `.claude/roadmap/responsibility-audit.md`. Il ne réécrit pas les phases P3/P4/P5
> (moteurs kernel, runtime) — il les suppose lues.

---

## Périmètre & méthode

### Ce qui a été lu ligne à ligne

| Cible | Volume | Profondeur |
|---|---|---|
| `crates/0-base/axle_hir/**` | 67 fichiers, **20 037 lignes** | intégral — chaque type public, chaque champ |
| `crates/0-base/axle_common/**` | 27 fichiers | surface SSOT (`abi/`, `limits.rs`) sous l'angle « ce qui devrait y être » |
| `.claude/docs/sema/analyses/lowering-stamps.md` | 885 lignes | confronté au code champ par champ |
| `ARCHITECTURE.md`, `CONVENTIONS.md`, `tools/watchdogs/check_layers.sh` | — | contrat de couches R-01…R-09 |
| `axle_sema`, `axle_sema_kernel`, `axle_codegen`, `axle_codegen_kernel` | — | **inventaires chiffrés transverses uniquement** (§ Inventaires) |

### Méthode de la cartographie

Pour chaque champ public d'`axle_hir` :

1. **Extraction mécanique** — un `awk` sur les 67 fichiers, en excluant les
   modules `#[cfg(test)] mod tests`, produit la liste exhaustive
   `TYPE` / `FIELD` avec `fichier:ligne`.
2. **Cross-référence** — un `grep -rIn "\bchamp\b"` sur cinq périmètres
   disjoints (`axle_hir`, `crates/2-sema`, `crates/3-codegen`, `crates/6-tools`,
   le reste) donne le compte d'occurrences par couche.
3. **Verdict** — quatre valeurs :
   - **vivant** — écrit par une passe nommée, lu par ≥ 1 consommateur hors
     `axle_hir` ;
   - **mort** — zéro consommateur hors `axle_hir` (ou zéro écrivain) ;
   - **redondant** — le même fait existe ailleurs sous une autre forme, et rien
     n'empêche les deux de diverger ;
   - **fragile** — le fait est correct mais son *porteur* (une table latérale
     keyée par `HirNodeId`, un défaut qui double comme sentinelle) le rend
     silencieusement invalidable.

### Les trois thèses de ce rapport

1. **Le HIR doit être riche.** Un fait calculé une fois, écrit sur le nœud, lu
   par tout le monde. Aujourd'hui `axle_hir` porte ~120 champs stampés — c'est
   déjà beaucoup — mais **35 faits** restent hors du nœud : sur une table
   latérale (10 tables `HirNodeId`), dans un `HashSet<TypeId>` de programme, ou
   nulle part (recalculés par le consommateur).
2. **Un fait sans provenance n'est pas debuggable.** `Stamped<T>` existe
   (`stamp.rs`, 241 lignes, testé) et **zéro champ ne le porte**. Un
   `--emit=hir` d'aujourd'hui montre `check = Elided` sans dire qui l'a décidé
   ni sous quelle règle. C'est exactement l'information non-recouvrable.
3. **Un fait qui survit à la transformation qui l'invalide est un miscompile.**
   Le HIR n'a **aucun** mécanisme d'invalidation. `inline_trivial`,
   `monomorphisation`, `refresh_subtree_ids` renumérotent des nœuds ; les dix
   tables `HashMap<HirNodeId, _>` deviennent orphelines en silence, et
   `HirNodeId(0)` est un id **réel et mintable**, pas une sentinelle.

---

## Cartographie de `axle_hir` (champ par champ)

### 0. Vue d'ensemble des 67 fichiers

| Groupe | Fichiers | Lignes | Rôle |
|---|---:|---:|---|
| `program/` | 16 | 3 878 | conteneur `HirProgram`, `HirFunction`, bindings, type defs, tables |
| `expr/` | 13 | 3 616 | `HirExpr`, payloads, cibles d'appel, closures, projections |
| `ty/` | 6 | 2 213 | `HirType` + classifieurs (`classify`, `peel`, `alias`, `tier`, `dimension`) |
| `stmt/` | 4 | 1 158 | `HirStmt`, payloads, trip-count, unroll |
| `query/` | 7 | 1 809 | dérivations en lecture seule (control-flow, local_collect, indices, spans) |
| `visitor/` | 4 | 1 842 | `HirVisit` / `HirVisitMut` / `HirStmtRewrite` |
| `build/` | 3 | 1 552 | `NodeBuilder`, `HirTypeIdRewrite`, `refresh_*_ids` |
| `stdlib_metadata/` | 3 | 1 482 | codec du blob `stdlib_meta.bin` |
| racine (`lib`, `ids`, `ops`, `naming`, `pattern`, `analysis`, `stamp`) | 7 | 1 428 | ids, opérateurs, conventions de nommage, `Stamped<T>` |
| `tables/` | 4 | 520 | tables statiques (builtins, méthodes primitives) |

**Longueur des fichiers (CONV-017) — `axle_hir` est conforme.** Mesuré en
lignes de *production* (total moins le bloc `#[cfg(test)]`), 13 fichiers
dépassent 400 lignes ; **11 des 13** figurent déjà dans l'`ORGANIC_ALLOWLIST` de
`tools/watchdogs/check_file_lengths.sh` (lignes 34-53) avec une justification
d'une ligne chacun, et les 2 autres sont **sous** le cap :

| Fichier (`crates/0-base/axle_hir/src/`) | Total | Prod | Allowlisté | Verdict |
|---|---:|---:|:---:|---|
| `program/mod.rs` | 798 | **745** | oui (l.41) | légitime — ~540 lignes sont de la doc de champ |
| `ty/classify.rs` | 930 | **734** | oui (l.44) | légitime — table de prédicats |
| `stdlib_metadata/types.rs` | 722 | **659** | oui (l.34) | légitime — schéma bincode positionnel |
| `program/function.rs` | 686 | **632** | oui (l.40) | légitime — idem `program/mod.rs` |
| `expr/payloads.rs` | 545 | **545** | oui (l.38) | légitime |
| `visitor/visit.rs` | 486 | **486** | oui (l.49) | légitime — squelette de descente |
| `stmt/payloads.rs` | 480 | **480** | oui (l.53) | légitime |
| `visitor/visit_mut.rs` | 477 | **477** | oui (l.50) | légitime |
| `stmt/mod.rs` | 599 | **474** | oui (l.52) | légitime |
| `expr/mod.rs` | 517 | **467** | oui (l.39) | légitime |
| `program/queries.rs` | 849 | **449** | non | **sous le cap d'une ligne** — le prochain ajout le franchit |
| `expr/vector_op.rs` | 570 | 428 | non | conforme |
| `ty/peel.rs` | 409 | 409 | non | conforme |
| `build/type_id_rewrite.rs` | 1 407 | **335** | non | conforme — 1 072 lignes de tests, le meilleur ratio du crate |

> **Le seul point de vigilance : `program/queries.rs` à 449 lignes de
> production**, une ligne sous le cap. Le fichier mélange déjà quatre
> responsabilités (`class_implements`, `collect_trait_closure`,
> `trait_chain_reaches`, `NodeIdAllocator` + les accesseurs de lecture). Le
> découpage naturel — `queries/traits.rs`, `queries/lookup.rs`,
> `queries/node_ids.rs` — est à faire **avant** la migration des champs, parce
> que la migration y ajoutera des accesseurs.
>
> Note sur `build/type_id_rewrite.rs` : ses 20 `unreachable!` / `panic!` /
> `.unwrap()` sont **tous** au-delà de la ligne 336 (`#[cfg(test)]`), donc
> tolérés par CONV-033. Zéro violation CONV-021/023 dans `axle_hir`.

---

### 1. `HirProgram` — le conteneur (`program/mod.rs:59-596`)

**47 champs.** Classés par porteur.

#### 1.1 Tables id-adressées (write-once, gelées) — **vivant**

| Champ | Ligne | Écrit par | Lu par | Verdict |
|---|---:|---|---|---|
| `functions: Vec<HirFunction>` | 65 | `push_function` / `set_function` (sema) | tout | vivant |
| `types: Vec<(TypeId, HirTypeDef)>` | 81 | `push_type` / `set_type` / `types_def_mut` | tout | **fragile** — champ `pub`, la doc admet elle-même « mutating it skips the invariant guard » |
| `lambdas: Vec<HirLambda>` | 82 | `push_lambda` | codegen (rare) | vivant |
| `globals: Vec<HirGlobal>` | 84 | `push_global` | codegen | vivant |
| `strings: Vec<String>` | 86 | `intern_string` | codegen | vivant |
| `string_index` (privé) | 92 | `intern_string` | interne | vivant |
| `next_node_id: u32` | 142 | lowering + `alloc_node_id` | passes phase 2 | **fragile** — voir § Rendre le HIR optimisable |

> **Constat CONV-027 partiel.** `HirProgram` documente un contrat « write-once,
> frozen between passes » (`program/mod.rs:52-57`) mais **ne l'implémente pas** :
> il n'y a pas de `freeze()` côté `HirProgram`, contrairement à
> `ModuleCg::freeze` côté codegen. Le seul garde-fou est
> `program/invariants.rs::assert_well_formed`, `#[cfg(debug_assertions)]` — donc
> **rien en release**. C'est le même motif que le `debug_assert!` de
> `drop_enum::field_drop` déjà supprimé en P0.

#### 1.2 Les dix tables latérales keyées par `HirNodeId` — **fragile** (détail § Tables latérales fragiles)

| Champ | Ligne | Écrivain | Consommateur | Nature |
|---|---:|---|---|---|
| `cold_if_arms: HashMap<HirNodeId, ColdArm>` | 182 | `hir_analyses::cold_fn` | codegen `stmt::if_stmt` | advisory |
| `tail_call_sites: HashSet<HirNodeId>` | 213 | `analysis::tail_call` | codegen (via `CallEffect`) | **redondant** ‡ |
| `inlined_ctor_sites: HashSet<HirNodeId>` | 218 | `ctor_inline` | codegen `lower_alloc` | **correction** |
| `div_guard_safe: HashSet<HirNodeId>` | 230 | `hir_analyses::div_guard` | codegen `ops::arith` | **correction (UB)** |
| `loop_invariant_divisors: HashSet<HirNodeId>` | 241 | `loop_invariant_divisor` | codegen | perf |
| `nonneg_values: HashMap<HirNodeId, Interval>` | 260 | `hir_analyses::range` | codegen (`llvm.assume`) | **correction (UB)** |
| `assume_suppressed: HashSet<HirNodeId>` | 292 | `assume_utility` | codegen | perf (ensemble négatif) |
| `discharged_faults: HashSet<HirNodeId>` | 314 | `hir_analyses::relational` | `fault_lower` | **correction (bounds)** |
| `call_interface_facts: HashMap<HirNodeId, Dbc>` | 344 | `hir_analyses::relational` | relational (interne) | analyse |
| `call_site_unwind_cleanups: HashMap<HirNodeId, Vec<HirStmt>>` | 381 | `hir_passes::drop_insertion` | codegen unwind edge | **correction (fuite)** |

> ‡ **`tail_call_sites` est redondant avec `CallEffect::tail_position`.**
> `hir_analyses::call_effects` (`call_effects.rs:55`) recopie l'ensemble du
> programme sur le champ du nœud, et le seul lecteur codegen est
> `hir_codegen/expr/calls.rs:170` qui lit **le champ du nœud**, pas l'ensemble.
> L'ensemble programme survit uniquement comme source de la recopie : c'est un
> miroir intermédiaire à supprimer une fois `tail_call` écrivant directement le
> champ. **P1, sans risque.**

#### 1.3 Tables keyées par `TypeId` / `FunctionId` — **vivant**, mais mal placées

| Champ | Ligne | Verdict | Commentaire |
|---|---:|---|---|
| `stdlib_handle_classes: HashSet<TypeId>` | 106 | vivant | devrait être un **champ sur `HirTypeDef::Class`** — voir § Types HIR manquants |
| `stdlib_classes: HashSet<TypeId>` | 115 | vivant | idem |
| `stdlib_handle_teardowns: HashMap<TypeId, FunctionId>` | 126 | vivant | idem |
| `stdlib_exception_classes: HashSet<TypeId>` | 136 | vivant | idem |
| `synth_dtor_classes: HashSet<TypeId>` | 188 | vivant | idem |
| `tagless_classes: HashSet<TypeId>` | 419 | vivant | idem (ensemble **négatif** — piège documenté) |
| `requires_zero_init: HashMap<TypeId, bool>` | 432 | vivant | idem — un `HashMap<_, bool>` est un enum manqué |
| `thread_local_shared_classes: HashSet<TypeId>` | 595 | **redondant partiel** | la doc l'admet : le fait primaire est `RefcountAtomicity` stampé sur le nœud ; l'ensemble survit pour « the handful of codegen sites with no HIR refcount node » |
| `owned_string_array_fields: HashSet<(TypeId, u32)>` | 569 | vivant | clé composite = **`HirField` manque un champ** |
| `class_invariants: HashMap<TypeId, Vec<HirClassInvariant>>` | 326 | vivant | légitime sur le programme (relation inter-champs) |
| `subclass_closure`, `trait_impl_closure`, `trait_vtables` | 388/407/398 | vivant | légitime (fermetures transitives) |
| `may_throw: HashSet<FunctionId>` | 159 | **redondant** | doublé par `HirFunction::may_throw` — la doc dit « the two are kept in lockstep », c'est-à-dire *à la main* |
| `cold_functions: HashSet<FunctionId>` | 169 | **mal placé** | devrait être `HirFunction::is_cold: bool` (ou mieux, `CallHotness`) |
| `address_taken: HashSet<FunctionId>` | 542 | **mal placé** | devrait être `HirFunction::address_taken` |
| `purity: HashMap<FunctionId, PurityInfo>` | 202 | **mal placé** | devrait être `HirFunction::purity: PurityInfo` |
| `termination: HashMap<FunctionId, TerminationInfo>` | 207 | **mal placé** | idem |
| `fn_entry_facts` / `fn_exit_summaries: HashMap<FunctionId, Dbc>` | 358/368 | vivant | légitime (résumé interprocédural, `Dbc` est un type kernel) |
| `dtor_elided_containers: HashSet<(FunctionId, LocalId)>` | 196 | **mal placé** | devrait être `HirLocal::dtor_elided: bool` |

> **Le motif.** `HashSet<FunctionId>` / `HashMap<FunctionId, T>` sur le programme
> est *toujours* le signe d'un champ absent de `HirFunction` — et
> **`FunctionId` ne se renumérote pas** (contrairement à `HirNodeId`), donc la
> table est correcte ; le grief est l'indirection et la duplication, pas la
> sûreté. `may_throw` est le cas exemplaire : la même vérité existe aux deux
> endroits, et rien ne les tient synchronisées à part la discipline.

#### 1.4 Flags booléens de programme — **vivant** mais sous-typés

| Champ | Ligne | Écrivain | Verdict |
|---|---:|---|---|
| `uses_simd: bool` | 446 | `vector_builtins::make_vec_call` | vivant |
| `uses_hash_key: bool` | 466 | `hir_analyses::hash_key_usage` | vivant |
| `uses_exceptions: bool` | 475 | lowering (`throw`/`try`/`catch`) | vivant |
| `strict_error_model: bool` | 482 | `pipeline::orchestrate` | vivant — **entrée de configuration**, pas un fait analysé |
| `program_weak_free: bool` | 493 | `shared_weak_usage` | vivant |
| `is_stdlib_build: bool` | 501 | driver | vivant — **entrée de configuration** |

> Ces six `bool` sont cinq **prologues conditionnels** (`emit_simd_init`,
> `emit_hash_seed_init`, `emit_class_registry`, le choix
> `shared_dealloc`/`shared_free`) plus deux entrées de configuration. Un
> `ProgramPrologue { simd_init: bool, hash_seed: bool, class_registry: bool }`
> et un `BuildMode { Stdlib, User { strict_errors: bool } }` diraient la
> différence entre « ce que l'analyse a prouvé » et « ce que le driver a
> demandé » — aujourd'hui indistinguables sur le même struct.

#### 1.5 `AnalysesRun` (`program/analyses_run.rs:10-59`) — **fragile par conception**

33 champs `bool`, un par passe, consultés par `assert_well_formed` **en debug
uniquement**. La doc du champ le dit sans ambiguïté (`program/mod.rs:545-550`) :

> « without the bitmask we could not catch the case (every stamped enum has a
> valid default that doubles as a sentinel, so a missing analysis silently lets
> codegen consume the conservative-but-wrong default) »

C'est l'aveu exact du problème que `Stamped<T>` résout. **Un champ
`Stamped<T>` porte sa propre preuve de fraîcheur** : `by == PassId::Lowering &&
why == Reason::Conservative` signifie « aucune passe n'est passée ». Le bitmask
`AnalysesRun` est un miroir programme-global de 33 bits pour une information qui
devrait être locale au fait. **À terme : supprimable** — mais seulement une fois
la migration `Stamped<T>` faite (§ Ordre de bataille, phase 4).

---

### 2. `HirFunction` (`program/function.rs:185-518`) — 33 champs

| # | Champ | Ligne | Écrit par | Lu par (hors hir) | Verdict |
|---:|---|---:|---|---|---|
| 1 | `id: FunctionId` | 186 | `push_function` | tout | vivant |
| 2 | `name: String` | 187 | lowering | tout | vivant |
| 3 | `crate_id: CrateId` | 194 | `function/builder.rs:411` | sema (4 sites), **codegen : 0** | vivant (sema-only) |
| 4 | `kind: HirFunctionKind` | 198 | builder | sema + codegen | vivant |
| 5 | `params` / `return_type` / `body` / `throws` | 199-202 | lowering | tout | vivant |
| 6 | `is_async: bool` | 203 | lowering | sema + codegen | **redondant partiel** — la doc de `async_frame` (l.446) dit « `is_async` records the surface fact ; `async_frame.is_some()` is the "this body IS a machine" fact ». Deux vérités voisines sur deux champs |
| 7 | `is_native: bool` | 204 | lowering | tout | vivant |
| 8 | `is_inline: bool` | 209 | AST | `inline_decision` | vivant — fait source |
| 9 | `visibility: Visibility` | 225 | `HirFunctionBuilder` | relational | vivant |
| 10 | `accessor: Option<HirAccessor>` | 245 | `hir_analyses::relational` | relational, **codegen : 0** | vivant (sema-only), `#[serde(skip)]` justifié |
| 11 | `locals: Vec<HirLocal>` | 253 | lowering + passes | tout | **fragile** — « the table has holes » (doc l.248-252) |
| 12 | `next_local_id: u32` | 263 | lowering | minteurs | vivant — le correctif documenté des trous |
| 13 | `nonneg_locals: HashSet<LocalId>` | 292 | `index_signedness` | sema, **codegen : 0** | vivant (sema-only) |
| 14 | `span: Span` | 293 | lowering | diagnostics | vivant |
| 15 | `fp_mode: FpMode` | 299 | (défaut `Contract`) | codegen | **mort en écriture** — la doc l.25-27 dit « the `@fast` / `@strict` … annotations parse-side **will** drive `Fast` / `Strict` in a follow-up ». Zéro site écrit autre chose que le défaut |
| 16 | `may_throw: bool` | 315 | `may_throw::compute` | sema + codegen | **redondant** avec `HirProgram::may_throw` |
| 17 | `returns_owned_string: bool` | 335 | `returns_owned_string` | sema, **codegen : 0** | vivant (sema-only) |
| 18 | `returns_fresh_alloc: bool` | 355 | `drop_insertion` | codegen `return_attrs` | vivant |
| 19 | `uses_arena: bool` | 371 | `arena_usage` | codegen | **fragile** — miroité dans `EmitState::current_fn_uses_arena` (CONV-004, déjà au ledger) |
| 20 | `ctor_inits_all: bool` | 385 | `ctor_init` | `zero_init` → `requires_zero_init` | vivant |
| 21 | `effective_return_type: HirType` | 398 | `main_signature` | codegen | vivant |
| 22 | `tail_expr_returns: bool` | 413 | `tail_expr` | codegen `lower_body` | vivant |
| 23 | `inline_hint: InlineHint` | 418 | `inline_decision` | codegen | vivant |
| 24 | `link_name: Option<String>` | 426 | lowering (`@link_name`) | codegen mangling | vivant |
| 25 | `intrinsic: Option<IntrinsicLowering>` | 441 | `intrinsic_lowering` | codegen | vivant |
| 26 | `async_frame: Option<TypeId>` | 449 | `async_lowering` | codegen | vivant |
| 27 | `async_owned_string_fields: Vec<u32>` | 457 | `async_lowering` | codegen | vivant |
| 28 | `is_template_body: bool` | 473 | `template_body` | codegen (skip) | vivant |
| 29 | `carried_body: bool` | 494 | `stdlib_class::generic_template` | sema, **codegen : 0** | vivant (sema-only) |
| 30 | `type_params: Vec<String>` | 500 | lowering | `template_body` | vivant |
| 31 | `closure_env: Option<ClosureEnvLayout>` | 517 | `lambda_hoist` | codegen | **fragile** — « Stage 0 only ever stores `ClosureEnvLayout::default()` (empty) », donc le champ existe et son contenu est toujours vide |

**Ce qui manque sur `HirFunction`** (détail § Types HIR manquants) :
`self_abi: SelfAbiKind`, `async_result_drop: AsyncResultDrop`, `purity`,
`termination`, `is_cold`, `address_taken`, `entry_facts` / `exit_summary`.

---

### 3. `HirParameter` / `HirLocal` / `ParamAbiAttrs` (`program/binding.rs`)

| Champ | Ligne | Écrit par | Verdict |
|---|---:|---|---|
| `HirParameter.container_move: ContainerMove` | 114 | reclaim rewrite | vivant |
| `HirParameter.rc_convention: ParamRcConvention` | 122 | `param_rc_convention` | vivant |
| `HirParameter.slot_class: SlotClass` | 125 | `slot_class_annotate` | vivant |
| `HirParameter.abi_attrs: ParamAbiAttrs` | 133 | `param_abi_attrs` + `param_ref_attrs` | **fragile** — deux passes écrivent le même struct (voir ci-dessous) |
| `ParamAbiAttrs.{nonnull, noundef, noalias}` | 212/217/227 | `param_abi_attrs::run` | vivant |
| `ParamAbiAttrs.{readonly, nocapture, writeonly}` | 241/255/270 | `param_ref_attrs::run` | vivant |
| `HirLocal.slot_class` | 289 | `slot_class::run` | vivant |
| `HirLocal.owns_ffi_string` | 295 | `ffi_string_ownership` | vivant |
| `HirLocal.static_buf_count: Option<u64>` | 302 | `hir_builder::stmt::var_decl`, **réparé par `buf_count`** | **fragile** — deux écrivains (voir ci-dessous) |
| `HirLocal.load_nonnull` | 311 | `load_abi_attrs` | vivant |

> **`ParamAbiAttrs` : un struct, deux écrivains.** `param_abi_attrs::run` écrit
> `{nonnull, noundef, noalias}` ; `param_ref_attrs::run` écrit
> `{readonly, nocapture, writeonly}`. Rien dans le type ne dit qui possède quoi :
> une passe qui construirait un `ParamAbiAttrs { ..Default::default() }` complet
> écraserait silencieusement l'autre moitié. `Stamped<T>` par attribut rendrait
> l'écrasement visible dans un dump (`by: PassId` change) — c'est précisément
> le cas d'usage de `refine()`.

> **`static_buf_count` : deux écrivains, dont un correcteur.**
> `hir_builder::stmt::var_decl` le pose au lowering ; `hir_analyses::buf_count`
> le **remet à `None`** sur chaque local réassigné (`lowering-stamps.md:258`).
> Quatre consommateurs distincts s'appuient dessus, dont
> `codegen mem/index/gep.rs` pour la taille du GEP typé `[N x elem]` — un
> compte périmé y produit un `inbounds` GEP hors-borne, donc de l'UB, pas un
> trap (`lowering-stamps.md:267`). C'est le champ dont la provenance manque le
> plus cruellement : `Stamped<Option<u64>>` avec
> `by: PassId::BufCount, why: Reason::ReboundBufferHeader` rendrait l'effacement
> lisible dans un dump.

---

### 4. `HirExprKind` (`expr/mod.rs:102-466`) — 60 variantes, faits inline

Les faits stampés **dans les variantes** (pas dans un payload struct) :

| Variante | Champ | Ligne | Écrit par | Verdict |
|---|---|---:|---|---|
| `HeapArrayInit` | `strategy: HirAllocStrategy` | 212 | `alloc_routing` | vivant |
| `ArrayRepeat` | `uninit_ok: bool` | 228 | `uninit_alloc` | vivant |
| `ArrayRepeat` | `strategy` | 235 | `alloc_routing` | vivant |
| `ArrayRepeat` | `fill_byte: Option<u8>` | 244 | `alloc_routing` | vivant |
| `ArrayRepeat` | `headered: bool` | 257 | `hir_builder` (site de store) | vivant |
| `ArrayConcat` | `strategy` | 275 | `alloc_routing` | vivant |
| `ArrayConcat` | `copy_inc: Option<TypeId>` | 282 | `hir_builder` | vivant |
| `ArrayConcat` | `atomicity: RefcountAtomicity` | 290 | `thread_locality` | vivant |
| `RefcountInc` / `RefcountDec` | `class_id: Option<TypeId>` | 346/360 | construction | vivant |
| `RefcountInc` / `RefcountDec` | `atomicity` | 353/362 | `thread_locality` | vivant |
| `EnumCtor` | `variant_index`, `discriminant` | 151-152 | sema | vivant |

> **Le motif `ArrayRepeat`.** Cinq champs (`uninit_ok`, `strategy`, `fill_byte`,
> `headered`, + `value`/`count`) décrivant **une seule décision** : comment
> matérialiser ce buffer. Trois booléens/options orthogonaux dont les
> combinaisons ne sont pas toutes valides (`uninit_ok = true` **et**
> `fill_byte = Some(b)` est contradictoire ; la doc le dit en prose l.239-241
> « or is elided (`uninit_ok`) »). Un enum `ArrayInitPlan` à match total rendrait
> l'invalide inconstructible — § Types HIR manquants, enum **T-04**.

---

### 5. Payloads d'expression (`expr/payloads.rs`) — faits stampés

| Struct | Champ | Ligne | Écrit par | Verdict |
|---|---|---:|---|---|
| `HirArithBinary` | `unified_ty: HirType` | 95 | `promote_numeric` (lowering) | vivant |
| `HirArithBinary` | `signedness: ScalarSignedness` | 103 | `scalar_signedness` | **vivant mais inerte** — `ScalarSignedness::Unsigned` est « unreachable under the present type system » (doc `signedness.rs:110`). Le champ ne prend jamais qu'une valeur |
| `HirCmpBinary` | `unified_ty`, `signedness` | 114/119 | idem | idem |
| `HirRangeBinary` | `inclusive: bool` | 141 | lowering | **CONV-015** — un `bool` positionnel sémantique ; `RangeEnd::{Exclusive, Inclusive}` |
| `HirRangeBinary` | `signedness: RangeSignedness` | 153 | `range_signedness` | vivant |
| `HirFieldExpr` | `index: u32` | 161 | lowering | **fragile** — index **logique**, pas physique ; le physique est recalculé 10× en codegen (ledger P2) |
| `HirFieldExpr` | `load_attrs: LoadAbiAttrs` | 170 | `load_abi_attrs` | vivant |
| `LoadAbiAttrs` | `nonnull: bool` | 195 | `load_abi_attrs` | vivant |
| `LoadAbiAttrs` | `dereferenceable: Option<TypeId>` | 207 | `load_abi_attrs` | vivant |
| `HirIndexExpr` | `idx_signedness` | 219 | `index_signedness` | vivant |
| `HirIndexExpr` | `check: BoundsCheckPolicy` | 223 | `bounds::check_index_access` | **le candidat n°1 de `Stamped<T>`** |
| `HirIndexExpr` | `len_source: HirLenSource` | 229 | `bounds::check_index_access` | vivant, **défaut ambivalent** (doc `signedness.rs:52-68`) |
| `HirArrayLen` | `len_source` | 242 | lowering | vivant |
| `HirNullCoalesce` | `branchless: bool` | 259 | `hir_passes::peephole` | vivant |
| `HirCallExpr` | `callee_span: Span` | 331 | lowering | vivant (LSP) |
| `HirCallExpr` | `effect: CallEffect` | 335 | `call_effects` | vivant |
| `CallEffect` | `tail_position: TailPosition` | `call_effect.rs:39` | `call_effects` | vivant (1 lecteur codegen) |
| `CallEffect` | `preserves_caller_locals: bool` | `call_effect.rs:53` | `call_effects` | vivant (1 lecteur codegen) |
| `HirMallocArray` | `strategy`, `runtime_check` | 399/403 | `alloc_routing` | vivant |
| `HirMallocArray` | `zero_data: bool` | 415 | `alloc_routing` | vivant |
| `HirMallocArray` | `supersedes: Option<Box<HirReallocSource>>` | 439 | `realloc_idiom` | vivant, `#[serde(skip)]` justifié en détail |
| `HirCastExpr` | `signedness` | 454 | `scalar_signedness` | inerte (idem `HirArithBinary`) |
| `HirAwait` | `runtime: AwaitRuntime` | 523 | lowering | vivant |
| `HirJoinCreate` | `elem_result: HirType` | 492 | sema | vivant |
| `HirMatchTypeArm` | `unsupported: Option<String>` | 304 | lowering | vivant |

---

### 6. Payloads de statement (`stmt/payloads.rs`) — faits stampés

| Struct | Champ | Ligne | Écrit par | Verdict |
|---|---|---:|---|---|
| `HirLoopMeta` | `vectorize_hint: Option<VectorizeHint>` | 135 | AST (`@vectorize`) | vivant |
| `HirLoopMeta` | `arena_per_iteration: bool` | 139 | `loop_arena_scope` | vivant |
| `HirLoopMeta` | `unroll_directive: LoopUnrollDirective` | 142 | `loop_unroll` | vivant |
| `HirLoopMeta` | `trip_count: HirTripCount` | 157 | `trip_count` | vivant |
| `HirWhileStmt` / `HirForOfStmt` | `bounds_prechecks: Vec<HirBoundsPrecheck>` | 183/242 | `loop_bounds_hoist` | vivant |
| `HirBoundsPrecheck` | `len_source: HirLenSource` | 227 | `loop_bounds_hoist` | vivant |
| `HirForOfStmt` | `has_outer_continue: bool` | 258 | sema | vivant |
| `HirCatchClause` | `frame_field: Option<u32>` | 446 | `async_lowering` | vivant |
| `HirCatchClause` | `binding_owned: bool` | 457 | `drop_insertion` | vivant |
| `HirSuperCall` | `base_ctor: Option<FunctionId>` | 301 | sema | vivant |
| `HirThrowStmt` | `thrown_class: Option<TypeId>` | 22 | `stmt::exceptions` | vivant — **manque `stdlib_exception_name`** (ledger P2) |
| `HirArrayFillStmt` | `fill_byte: FillByte` | 327 | `array_idioms` | vivant |
| `HirArrayCopyStmt` | `lower_mode: ArrayBulkMode` | 369 | `array_idioms` | vivant |
| `HirArrayMoveStmt` | `dst_offset`, `src_offset: i64` | 412/415 | `array_idioms` | vivant |
| `HirVariableDecl` | `mutability: Mutability` | 32 | lowering | vivant — **type importé d'`axle_ast`** (voir § Dépendances) |

**`HirStmtKind` — faits inline dans les variantes de teardown :**

| Variante | Champs | Verdict |
|---|---|---|
| `FreeArray { ptr, element_cleanup }` | `ArrayElementCleanup` | vivant |
| `ReclaimSlot { place, cleanup }` | idem | vivant |
| `DropOwnedObject { class_id, ptr, nullable }` | `nullable: bool` | **CONV-015** — `PointerNullability` existe déjà côté codegen (`alloc/refcount/mod.rs:169`), c'est le même concept |
| `DropArray { ptr, has_header, free_size }` | `has_header: bool` + `free_size: Option<u64>` | **T-05** — deux champs pour une seule décision de tier de libération |
| `DropClosureEnv { env_local, tier, owned_fields, field_tys }` | `EnvTier` | vivant |
| `CloseStdlibHandle { handle, teardown }` | `FunctionId` copié | vivant — le bon motif (résolution copiée sur le nœud) |
| `StackDtor { class, ptr }` | | vivant |
| `DropEnumPayload { local, enum_ty }` | | vivant |

---

### 7. Ce qui est **mort**

| Élément | Chemin | Preuve |
|---|---|---|
| **`ExprFamily` (enum, 13 variantes) + `HirExprKind::family()`** | `crates/0-base/axle_hir/src/expr/family.rs:20` et `:65` | **28 occurrences dans `axle_hir`, 0 dans `axle_sema`, 0 dans `axle_codegen`, 0 dans `crates/6-tools`.** Toutes les occurrences hors définition sont dans son propre `mod tests`. Le module-doc affirme « so a pass that reasons by family routes through `HirExprKind::family` » — **aucune passe ne le fait**. Le `wildcard_enum_match_arm = "deny"` le maintient à jour au prix d'une friction à chaque nouvelle variante `HirExprKind`, pour zéro consommateur. |
| `HirFunction::fp_mode` en **écriture** | `program/function.rs:299` | Seul le défaut `Contract` est jamais posé ; la doc (l.25-27) annonce l'écrivain comme futur. Le champ est lu par codegen (3 sites) donc pas supprimable — mais c'est une **constante déguisée en champ**. |
| `ClosureEnvLayout::field_tys` en **contenu** | `expr/closure.rs:29` | « Stage 0 only ever stores `ClosureEnvLayout::default` (empty) » (`function.rs:513`). |
| `ScalarSignedness::Unsigned` | `expr/signedness.rs:121` | « Reserved for a future unsigned scalar type ; unreachable under the present type system. » Trois champs (`HirArithBinary`, `HirCmpBinary`, `HirCastExpr`) portent un witness à une seule valeur atteignable. |

> **Verdict `ExprFamily`.** Deux issues cohérentes, pas trois. **(a)** le
> supprimer, et avec lui le coût de maintenance ; **(b)** le *câbler* — c'est le
> bon socle pour les projections `PlaceRef` / `OperatorRef` / `ControlFlowRef` /
> `MutationRef` / `LiteralRef` (`expr/project.rs`) qui, elles, sont utilisées par
> sema (44 / 21 / 13 / 4 / 3 occurrences) et **jamais** par codegen. Ma
> recommandation : **(b)**, parce que la taxonomie est exactement ce dont une
> passe d'optimisation HIR a besoin (§ Rendre le HIR optimisable) — mais ne
> jamais laisser un troisième état « défini, documenté comme le chemin canonique,
> et emprunté par personne ».

### 8. Ce qui est **jamais lu par codegen** (légitime — faits sema-only)

`crate_id`, `accessor`, `nonneg_locals`, `returns_owned_string`, `carried_body`,
`ContainerMove`, `PurityInfo`, `TerminationInfo`, `AnalysesRun`,
`HirClassInvariant` / `HirFieldTerm`, `TraitBoxRow` / `WhenMethod` /
`TraitDefaultImpl` / `ImplSelfMethod`. Ces faits sont des entrées d'autres
analyses ; leur place sur le HIR est correcte (le HIR est le carnet partagé de
sema, pas seulement l'interface vers codegen).

---

## Doctrine des faits (champ nu / `Stamped<T>` / méthode)

`Stamped<T>` est en place (`crates/0-base/axle_hir/src/stamp.rs:139`), testé
(5 tests), et **porté par zéro champ**. Voici la règle qui décide, pour chaque
fait, laquelle des trois formes il prend.

### La règle en trois questions

```
Le fait est-il calculable depuis la signature seule, sans qu'aucune passe
n'ait tourné ?
├── OUI  → MÉTHODE calculée sur le type.
│          (un chemin froid — fixture codegen, test, LSP en mode dégradé —
│           interroge avant toute analyse ; un champ répondrait le défaut,
│           c'est-à-dire faux.)
│          Précédent : HirFunction::is_program_entry()  (function.rs:628)
│                      HirFunction::promoted_effective_return_type() (:602)
│                      HirType::enum_payload_drop()    (ty/classify.rs)
│                      HirType::alias_class()          (ty/alias.rs)
│
└── NON — une passe doit le prouver.
    Le fait est-il DÉRIVÉ (une passe a conclu) ou LU (la source l'a dit) ?
    ├── LU depuis la source / la forme construite → CHAMP NU.
    │     is_native, is_async, link_name, is_inline, inclusive, discriminant,
    │     variant_index, callee_span, type_params, arena (ArenaId)…
    │     Pas de provenance : il n'y a pas de règle, juste une transcription.
    │
    └── DÉRIVÉ par une analyse → Stamped<T>.
          Et parmi ceux-là, la PRIORITÉ de migration est donnée par :
          « si ce fait est faux, qu'est-ce qui casse ? »
          ├── UB / miscompile / double-free / fuite  → P0
          ├── une garde disparaît (borne, div, unwind) → P0
          ├── une optimisation est ratée              → P1
          └── un hint de layout est mauvais           → P2
```

### Pourquoi pas « `Stamped<T>` partout »

Trois raisons de ne **pas** l'appliquer à un champ :

1. **Le fait n'a pas de règle.** `is_native` n'est pas prouvé, il est déclaré.
   Un `by: PassId::Lowering, why: Reason::Conservative` sur chaque champ source
   ajouterait 2 octets et zéro information — et polluerait chaque dump avec des
   provenances muettes.
2. **Le fait traverse `stdlib_meta.bin`.** Chaque `Stamped<T>` sérialisé ajoute
   deux discriminants au blob bincode et **change le schéma** — donc bump de
   `CURRENT_SCHEMA_VERSION`. Les champs `#[serde(skip)]` (`accessor`,
   `nonneg_locals`, `supersedes`) sont gratuits ; les autres se paient.
   Regrouper les migrations par vague pour ne bumper le schéma qu'une fois par
   phase.
3. **Le fait est un id résolu, pas une conclusion.** `HirCatchClause.frame_field`,
   `CloseStdlibHandle.teardown` sont des **résolutions** copiées sur le nœud pour
   éviter un second lookup. Leur provenance est l'identité de la table, pas une
   règle.

### La liste ordonnée des champs à migrer

**Convention de lecture** : `PassId` doit exister dans
`stamp.rs::PassId` ; les variantes manquantes sont marquées **(+)** et à ajouter.
Idem pour `Reason` **(+)**.

#### Vague 1 — P0, les faits dont la fausseté est de l'UB ou une garde perdue

| # | Champ | Chemin | `PassId` | `Reason` attendue | Ce qui casse si faux |
|---:|---|---|---|---|---|
| 1 | `HirIndexExpr::check` | `expr/payloads.rs:223` | `BoundsDom` / `BoundsRedundancy` / `Relational` / `Range` / `LoopBoundsHoist` / `IntrinsicContract` | `StaticRangeBelowLength`, `SymbolicLengthGuard`, `RelationalUpperAndLower`, `DominatingGuard`, `HoistedPrecheck`, `ClassInvariant`, `CallerEntryFact`, `LoopInvariantVerified`, `IntrinsicUnchecked` | écriture hors-borne non gardée |
| 2 | `HirLValue::Index { check }` | `expr/call_target.rs` (même stamp côté écriture) | idem | idem | idem |
| 3 | `HirIndexExpr::len_source` | `expr/payloads.rs:229` | `LenSource` / `Lowering` | `ReceiverTypeStaticArray`, `ReceiverTypeDynamicArray`, `DeclaringInitConstCount`, `ReboundBufferHeader` | GEP `inbounds` hors-borne (UB, pas trap) |
| 4 | `HirArrayLen::len_source` | `expr/payloads.rs:242` | idem | idem | longueur lue du mauvais endroit |
| 5 | `HirBoundsPrecheck::len_source` | `stmt/payloads.rs:227` | `LoopBoundsHoist` | `HoistedPrecheck` | précheck contre la mauvaise longueur |
| 6 | `HirLocal::static_buf_count` | `program/binding.rs:302` | `Lowering` puis `BufCount` | `DeclaringInitConstCount` / `ReboundBufferHeader` | 4 consommateurs, dont un GEP typé → UB |
| 7 | `HirMallocArray::runtime_check` | `expr/payloads.rs:403` | `AllocRouting` | `StaticRangeBelowLength` **(+)** `ProvenNonNegativeCount` **(+)** | `count` négatif → underflow du produit de taille |
| 8 | `RefcountAtomicity` (`RefcountInc`/`Dec`/`ArrayConcat`/`ArrayElementCleanup`) | `expr/mod.rs:353,362,290` + `stmt/mod.rs:63` | `ThreadLocality` **(+)** | `ProvenThreadConfined` **(+)** | refcount non-atomique sur un handle qui traverse un `spawn` → double-free |
| 9 | `ParamRcConvention` | `program/binding.rs:122` | `ParamRcConvention` **(+)** | `NonRetainingAndCallerDominated` **(+)** | « a wrong `Borrows` is a use-after-free » (doc l.85-88) |
| 10 | `HirFunction::returns_fresh_alloc` | `program/function.rs:355` | `DropInsertion` **(+)** | `EveryReturnPathFreshAlloc` **(+)** | `noalias` en retour sur un pointeur aliasé → miscompile |
| 11 | `ParamAbiAttrs::{readonly, nocapture, writeonly}` | `program/binding.rs:241,255,270` | `ParamRefAttrs` **(+)** | `NoWriteThroughAndNoEscape` **(+)**, `ProvenNonEscaping` **(+)**, `WriteOnlyNoRead` **(+)** | attribut LLVM faux = miscompile ; **et** deux passes écrivent le même struct |
| 12 | `HirMallocArray::zero_data` | `expr/payloads.rs:415` | `AllocRouting` | `ElementNeedsTeardown` **(+)** | `RefcountDec` sur un slot jamais écrit (pointeur garbage) |
| 13 | `HirStmtKind::DropArray::{has_header, free_size}` | `stmt/mod.rs` | `DropInsertion` **(+)** | `HeaderedBuffer` **(+)** / `HugeTierExactSize` **(+)** | `free(ptr - 16)` sur un buffer sans header = corruption de tas |

#### Vague 2 — P1, les faits dont la fausseté coûte une optimisation

| # | Champ | Chemin | `PassId` | `Reason` |
|---:|---|---|---|---|
| 14 | `HirIndexExpr::idx_signedness` | `expr/payloads.rs:219` | `IndexSignedness` | `LiteralNonNegative` **(+)** / `InductionOfNonNegRange` **(+)** |
| 15 | `HirRangeBinary::signedness` | `expr/payloads.rs:153` | `IndexSignedness` | `BothBoundsNonNegative` **(+)** |
| 16 | `HirAllocStrategy` (4 porteurs) | `expr/payloads.rs:68,80,399` + `expr/mod.rs:212,235,275` | `AllocRouting` | `ProvenNonEscaping` **(+)** / `SizeBelowStackCap` **(+)** / `SizeAboveHugeThreshold` **(+)** / `DynamicCount` **(+)** |
| 17 | `HirExprKind::ArrayRepeat::uninit_ok` | `expr/mod.rs:228` | `UninitAlloc` **(+)** | `FullyOverwrittenBeforeRead` **(+)** |
| 18 | `HirExprKind::ArrayRepeat::fill_byte` | `expr/mod.rs:244` | `AllocRouting` | `ByteReplicableConstant` **(+)** |
| 19 | `HirLoopMeta::trip_count` | `stmt/payloads.rs:157` | `LoopShape` | `ConstRangeArithmetic` **(+)** |
| 20 | `HirLoopMeta::unroll_directive` | `stmt/payloads.rs:142` | `LoopUnroll` **(+)** | `SmallConstTripCount` **(+)** / `SourceDirective` **(+)** |
| 21 | `HirLoopMeta::arena_per_iteration` | `stmt/payloads.rs:139` | `LoopArenaScope` **(+)** | `AllocConfinedToIteration` **(+)** |
| 22 | `HirFunction::inline_hint` | `program/function.rs:418` | `InlineDecision` **(+)** | `TrivialSingleExpr` **(+)** / `BelowStmtThreshold` **(+)** / `SourceInlineKeyword` **(+)** |
| 23 | `HirNullCoalesce::branchless` | `expr/payloads.rs:259` | `Peephole` **(+)** | `RhsPureAndNonTrapping` **(+)** |
| 24 | `CallEffect::{tail_position, preserves_caller_locals}` | `expr/call_effect.rs:39,53` | `CallEffects` **(+)** | `TailPositionOfCaller` **(+)** / `NoLocalAddressEscapes` **(+)** |
| 25 | `HirArrayFillStmt::fill_byte` / `HirArrayCopyStmt::lower_mode` | `stmt/payloads.rs:327,369` | `ArrayIdioms` **(+)** | `MemsetShapeRecognised` **(+)** / `NonOverlappingCopy` **(+)** |
| 26 | `HirFunction::may_throw` | `program/function.rs:315` | `MayThrow` **(+)** | `DirectThrow` **(+)** / `DeclaredThrows` **(+)** / `TransitiveCallee` **(+)** / `NativeUnresolved` **(+)** |

#### Vague 3 — P2, les hints

| # | Champ | Chemin | `PassId` | `Reason` |
|---:|---|---|---|---|
| 27 | `SlotClass` (param + local) | `program/binding.rs:125,289` | `SlotClass` **(+)** | `ReadOnlyNotAddressTaken` **(+)** |
| 28 | `LoadAbiAttrs::{nonnull, dereferenceable}` | `expr/payloads.rs:195,207` | `LoadAbiAttrs` **(+)** | `TypeIsNonNullPointer` **(+)** / `StaticallySizedLiveClass` **(+)** |
| 29 | `ParamAbiAttrs::{nonnull, noundef, noalias}` | `program/binding.rs:212,217,227` | `ParamAbiAttrs` **(+)** | `TypeDerived` **(+)** / `SourceNoaliasAnnotation` **(+)** / `LoneOwnPointer` **(+)** |
| 30 | `HirFunction::{uses_arena, tail_expr_returns, is_template_body}` | `function.rs:371,413,473` | `ArenaUsage`/`TailExpr`/`TemplateBody` **(+)** | `ReachableArenaAlloc` **(+)** / `NonUnitTailWithPromotion` **(+)** / `UninstantiatedGenericClass` **(+)** |

### Ce qui doit rester une **méthode** (jamais un champ)

| Méthode | Chemin | Pourquoi |
|---|---|---|
| `HirFunction::is_program_entry()` | `program/function.rs:628` | déjà arbitré au ledger — chemin froid |
| `HirFunction::promoted_effective_return_type()` | `program/function.rs:602` | idem, appelable sans sema |
| `HirFunction::is_private()` | `program/function.rs:559` | projection de `visibility`, pas un fait |
| `HirType::enum_payload_drop()` / `alias_class()` / `single_slot_alias_class()` | `ty/classify.rs`, `ty/alias.rs` | fonctions du **type**, pas du programme ; deux instances du même type ont la même réponse |
| `HirType::type_tier()` / `HirExpr::alloc_tier()` | `ty/tier.rs` | projection sans wildcard des variantes d'allocation |
| `ArrayElementCleanup::classify()` | `stmt/mod.rs:118` | classifieur de type, partagé par deux appelants |
| `const_trip_count()` | `query/trip_count.rs` | arithmétique pure sur un `HirRangeBinary` |
| `HirFunctionKind::{class, self_param, is_static_method}` | `program/function.rs:134-170` | projections d'un enum |

### La cible : `--emit=hir` comme dossier d'instruction

Une fois la vague 1 posée, un dump doit ressembler à ça :

```text
fn ArrayList$string::get(self, index: i32) : string
  locals:
    tmp0 : ptr           static_buf_count = None   [BufCount: ReboundBufferHeader]
  body:
    Index(self.data, index)
      len_source     = Header      [LenSource: ReceiverTypeDynamicArray]
      idx_signedness = KnownNonNeg [IndexSignedness: InductionOfNonNegRange]
      check          = Elided      [Relational: RelationalUpperAndLower]
```

La ligne qui compte est la troisième. Aujourd'hui elle se lit `check = Elided`
et pour savoir **si c'est vrai**, il faut refaire à la main le raisonnement du
moteur relationnel. Avec la provenance, on sait quoi vérifier : la relation de
différence et l'arête κ0. Et si la ligne dit
`[Lowering: Conservative]` avec `Elided`, c'est **impossible** — une garde élidée
sans preuve, donc un bug lisible à l'œil.

---

## Champs & types HIR à créer

### 8.1 Grande table — les 35 faits absents du nœud

| # | Fait | Champ cible | Porteur | Écrit par | Remplace | Prio |
|---:|---|---|---|---|---|:---:|
| F-01 | index physique de champ | `phys_index: u32` | `HirFieldExpr`, `HirLValue::Field` | `rtti_layout` | `cg.phys_field_index()` ×10 (ledger) | **P0** |
| F-02 | garde div/mod élidable | `guard: DivGuard` | `HirArithBinary` | `div_guard` | `HirProgram::div_guard_safe` | **P0** |
| F-03 | faute conditionnelle déchargée | `fault: CallFaultDisposition` | `HirCallExpr` | `relational` | `HirProgram::discharged_faults` | **P0** |
| F-04 | nettoyages d'unwind au site d'appel | `unwind_cleanups: Vec<HirStmt>` | `HirCallExpr` | `drop_insertion` | `HirProgram::call_site_unwind_cleanups` | **P0** |
| F-05 | ctor inliné à ce site | `ctor: CtorDisposition` | `HirAllocation` | `ctor_inline` | `HirProgram::inlined_ctor_sites` | **P0** |
| F-06 | intervalle prouvé | `proven: Option<Interval>` | `HirExpr` (ou `HirCallExpr::args`) | `range` | `HirProgram::nonneg_values` | **P0** |
| F-07 | ABI du `self` natif | `self_abi: SelfAbiKind` | `HirFunction` | passe handle-class | dérivation d'un **suffixe de nom** + `debug_assert_eq!` (ledger) | **P0** |
| F-08 | drop du résultat async | `async_result_drop: AsyncResultDrop` | `HirFunction` | `async_lowering` | `coro_create.rs:186` ×3 | **P0** |
| F-09 | nullabilité refcount | `nullability: PointerNullability` | `RefcountInc`/`Dec` | `thread_locality` | `PointerNullability::of` ×3 (ledger) | **P1** |
| F-10 | atomicité de capture | `atomicity: RefcountAtomicity` | `Capture`, `OwnedEnvField` | escape | `cg.refcount_atomicity()` ×3 (ledger) | **P1** |
| F-11 | nom d'exception stdlib | `stdlib_exception_name: Option<StringId>` | `HirThrowStmt` | `stmt::exceptions` | `exceptions/throw.rs:109` (ledger) | **P1** |
| F-12 | routage SIMD | `dispatch: VectorDispatch` | `HirCallTarget::VectorBuiltin` | résolveur vector | `has_runtime_kernel` (ledger) | **P1** |
| F-13 | descendants d'une classe | `descendants: Vec<TypeId>` | `HirTypeDef::Class` | nouvelle passe | `expr/rtti.rs:106` (ledger) | **P1** |
| F-14 | classe stdlib / handle / exception | `origin: ClassOrigin` | `HirTypeDef::Class` | `stdlib_class` | 4 `HashSet<TypeId>` de programme | **P1** |
| F-15 | teardown natif de handle | `handle_teardown: Option<FunctionId>` | `HirTypeDef::Class` | `stdlib_class` | `stdlib_handle_teardowns` | **P1** |
| F-16 | en-tête RTTI | `rtti: RttiLayout` | `HirTypeDef::Class` | `rtti_layout` | `tagless_classes` (ensemble **négatif**) | **P1** |
| F-17 | memset pré-ctor | `zero_init: ZeroInitPolicy` | `HirTypeDef::Class` | `zero_init` | `requires_zero_init: HashMap<TypeId, bool>` | **P1** |
| F-18 | dtor synthétisé | `dtor: DtorOrigin` | `HirTypeDef::Class` | `synth_dtor` | `synth_dtor_classes` | **P2** |
| F-19 | champ `string[]` élément-possédant | `elem_ownership: StringElemOwnership` | `HirField` | `stdlib_class::instantiate` | `owned_string_array_fields: HashSet<(TypeId,u32)>` | **P1** |
| F-20 | pureté | `purity: PurityInfo` | `HirFunction` | `purity` | `HirProgram::purity` | **P2** |
| F-21 | terminaison | `termination: TerminationInfo` | `HirFunction` | `termination` | `HirProgram::termination` | **P2** |
| F-22 | froideur | `hotness: CallHotness` | `HirFunction` | `cold_fn` | `HirProgram::cold_functions` | **P2** |
| F-23 | adresse prise | `address_taken: bool` | `HirFunction` | `address_taken` | `HirProgram::address_taken` | **P2** |
| F-24 | dtor élidé (conteneur) | `dtor_elided: bool` | `HirLocal` | `escape::owned_stack` | `dtor_elided_containers: HashSet<(FunctionId, LocalId)>` | **P1** |
| F-25 | bras froid d'un `if` | `cold_arm: ColdArm` | `HirIfStmt` | `cold_fn` | `HirProgram::cold_if_arms` | **P2** |
| F-26 | diviseur invariant de boucle | (fusionné dans F-02 `DivGuard`) | `HirArithBinary` | `loop_invariant_divisor` | `loop_invariant_divisors` | **P2** |
| F-27 | assume inerte | (fusionné dans F-06 `ProvenRange`) | `HirExpr` | `assume_utility` | `assume_suppressed` | **P2** |
| F-28 | site d'appel en position terminale | (fusionné dans `CallEffect`) | `HirCallExpr` | `tail_call` | `tail_call_sites` | **P1** |
| F-29 | may-throw (fonction) | (déjà `HirFunction::may_throw`) | — | `may_throw` | `HirProgram::may_throw` (miroir) | **P1** |
| F-30 | mode de build | `build: BuildMode` | `HirProgram` | driver | `is_stdlib_build` + `strict_error_model` | **P2** |
| F-31 | prologue requis | `prologue: ProgramPrologue` | `HirProgram` | 3 passes | `uses_simd` + `uses_hash_key` + `uses_exceptions` | **P2** |
| F-32 | taille de stockage d'un scalaire | (méthode existante `HirType::storage_size_bytes()`) | — | — | `static_size_bytes` via `print_to_string()` (ledger) | **P0** |
| F-33 | arena utilisée (fonction) | (déjà `HirFunction::uses_arena`) | — | — | `EmitState::current_fn_uses_arena` (CONV-004, ledger) | **P0** |
| F-34 | classe confinée au thread | (déjà `RefcountAtomicity` sur le nœud) | — | — | `thread_local_shared_classes` (résidu) | **P2** |
| F-35 | invariants de classe | (déjà `HirProgram::class_invariants`) | — | — | — (légitime sur le programme) | — |

### 8.2 Les enums complets

Chaque enum ci-dessous est donné avec **toutes** ses variantes et le `_ =>` qu'il
fait disparaître.

---

#### T-01 — `DivGuard` (remplace `div_guard_safe` + `loop_invariant_divisors`)

```rust
/// Ce que codegen doit émettre autour d'un `Div` / `Mod` entier signé.
///
/// Le seul lieu où la décision « garde ou pas, idiv ou magic-multiply » est
/// prise. Un match total : ajouter une forme d'émission casse codegen à la
/// compilation.
pub enum DivGuard {
    /// Défaut conservateur : `divisor == 0` ET `INT_MIN / -1` gardés,
    /// instruction `idiv` matérielle. Correct partout, jamais optimal.
    Checked,
    /// Le diviseur est prouvé `>= 1` (littéral positif, ou local dont
    /// l'init est un littéral `>= 1` et dont toute écriture est un ajout
    /// monotone non négatif). Les deux gardes sont mortes.
    /// ⚠️ La preuve DOIT couvrir le wrap : l'addition Axle wrappe, donc un
    /// « local monotone croissant » peut atteindre -1 (mémoire
    /// `div_guard_elision_wrapping_landmine`).
    ProvenPositiveDivisor,
    /// Le diviseur est invariant de boucle ET l'op est dans une boucle :
    /// `axle_sdiv_magic(divisor)` hissé par LICM, multiplication en corps.
    /// Les gardes restent (l'invariance ne prouve pas la positivité).
    MagicMultiplyInvariant,
    /// Les deux : diviseur prouvé positif ET invariant de boucle.
    /// Magic-multiply sans garde — le cas optimal.
    MagicMultiplyProvenPositive,
    /// Non signé (`ScalarSignedness::Unsigned`) : `udiv` / `urem`, la garde
    /// `INT_MIN / -1` n'existe pas, seule `divisor == 0` demeure.
    UnsignedZeroGuardOnly,
}
```

**Le `_ =>` qui disparaît** : aucun, mais **deux `HashSet<HirNodeId>` disparaissent**,
et surtout la combinaison « guard élidée + magic multiply » devient
représentable au lieu d'être l'intersection implicite de deux ensembles.
Aujourd'hui codegen consulte `div_guard_safe.contains(id)` puis
`loop_invariant_divisors.contains(id)` : deux lookups, quatre combinaisons dont
aucune n'est nommée.

---

#### T-02 — `CallFaultDisposition` (remplace `discharged_faults`)

```rust
/// Ce que le site d'appel sait de la faute conditionnelle du callee.
pub enum CallFaultDisposition {
    /// Défaut fail-closed : rien n'est prouvé, la faute peut arriver.
    /// Codegen émet le box, le poll et la branche de borne.
    MayFault,
    /// Une garde dominante syntaxique prouve `¬P` au site (le chemin que
    /// `fault_lower` voit déjà).
    DischargedByDominatingGuard,
    /// Le moteur relationnel a déchargé la faute via une relation de
    /// différence que la garde syntaxique ne peut pas voir — invariant
    /// porté par la boucle, précondition d'appelant.
    DischargedByRelation,
    /// Le callee ne peut pas fauter : `may_throw == false`, retour non
    /// nullable, pas de trap. Rien à décharger.
    CannotFault,
}
```

**Le `_ =>` qui disparaît** : le `contains()` binaire actuel confond
`CannotFault` et `MayFault` — un callee non-throwing n'est simplement pas dans
l'ensemble, exactement comme un callee dont la preuve a échoué. Les deux
émettent le même code, mais pour des raisons opposées, et un dump ne les
distingue pas.

---

#### T-03 — `ClassOrigin` + `RttiLayout` + `ZeroInitPolicy` + `DtorOrigin` sur `HirTypeDef::Class`

Ces quatre remplacent **six** `HashSet<TypeId>` / `HashMap<TypeId, _>` de
programme (`stdlib_handle_classes`, `stdlib_classes`,
`stdlib_exception_classes`, `synth_dtor_classes`, `tagless_classes`,
`requires_zero_init`).

```rust
/// D'où vient cette classe, et sous quel contrat ABI ses instances vivent.
pub enum ClassOrigin {
    /// Déclarée dans le programme utilisateur. Layout décidé par ce build.
    User,
    /// Synthétisée depuis `stdlib_meta.bin` comme classe **valeur** : un
    /// struct heap ordinaire, mais dont le layout est GELÉ par le build
    /// stdlib et doit être reproduit à l'identique (pas de `tagless`).
    StdlibValue,
    /// Synthétisée comme classe **handle** : l'instance est un index de
    /// registre `i32`/`i64`, jamais un pointeur. Le côté natif consomme
    /// l'entier. `teardown` est le `close` natif, ou `None` si la classe
    /// n'en déclare pas (fuite assumée, jamais double-free).
    StdlibHandle { teardown: Option<FunctionId> },
    /// Synthétisée comme classe **exception** stdlib : son `TypeId` local
    /// diffère de celui du programme utilisateur pour la même classe, donc
    /// un `throw` passe par le registre nom→id du runtime.
    StdlibException,
    /// Boîte de coercion primitive→trait (`trait_box_synth`).
    TraitBox { trait_id: TypeId, value_ty: HirType },
    /// Frame de coroutine synthétisée par `async_lowering`.
    AsyncFrame { resume: FunctionId },
}

/// Le slot d'en-tête RTTI d'une instance.
pub enum RttiLayout {
    /// L'en-tête `{ i32 __type_id }` est présent. Défaut conservateur.
    Tagged,
    /// La classe est prouvée monomorphe (pas de base, pas de sous-classe,
    /// pas de trait, jamais receveur d'un `is` ni d'un dispatch trait) —
    /// l'en-tête est supprimé et le store du tag élidé.
    Tagless,
}

/// Le memset pré-constructeur.
pub enum ZeroInitPolicy {
    /// Défaut conservateur : `memset(self, 0)` avant le ctor.
    Required,
    /// Le ctor écrit chaque champ sur le chemin rectiligne
    /// (`ctor_inits_all`), donc le memset est mort.
    CtorInitialisesEveryField,
    /// La classe n'a aucun champ — rien à zéroer.
    NoFields,
}

/// D'où vient le destructeur de la classe.
pub enum DtorOrigin {
    /// Aucun destructeur.
    None,
    /// `drop()` écrit par l'utilisateur.
    UserWritten(FunctionId),
    /// Synthétisé par `synth_dtor` — donc élidable par la promotion de
    /// graphe possédé sur la pile.
    Synthesised(FunctionId),
}
```

**Les `_ =>` qui disparaissent** : `tagless_classes` est un ensemble **négatif**
(le défaut est « pas dedans » = `Tagged`), et `requires_zero_init` est un
`HashMap<TypeId, bool>` dont la clé absente vaut `true`. Deux conventions
inverses sur le même conteneur, chacune documentée en prose. En enum, le défaut
est le `#[default]` et la lecture d'une classe absente n'existe plus — la
classe *est* le porteur.

---

#### T-04 — `ArrayInitPlan` (remplace les 4 champs orthogonaux d'`ArrayRepeat`)

```rust
/// Comment matérialiser le buffer d'un `T[count]` / `T[count](value)`.
///
/// Un seul enum au lieu de `{ uninit_ok: bool, strategy: HirAllocStrategy,
/// fill_byte: Option<u8>, headered: bool }`, dont 4 des 32 combinaisons
/// sont contradictoires (`uninit_ok && fill_byte.is_some()`).
pub struct ArrayInitPlan {
    /// Où le buffer vit.
    pub tier: HirAllocStrategy,
    /// Le buffer porte-t-il le préfixe `[capacity | length]` ?
    /// (Un `T[N]` local est sans en-tête ; un buffer qui coule dans un
    /// `T[]` DOIT en avoir un, sinon `FreeArray` libère `ptr - 16`.)
    pub header: ArrayHeader,
    /// Comment le contenu initial est produit.
    pub fill: ArrayFill,
}

pub enum ArrayHeader {
    /// Sans en-tête : `HeapOwned<T>` local, libéré à `ptr`.
    Headerless,
    /// Avec en-tête `[capacity | length]` à `ptr - ARRAY_HEADER_SIZE`.
    Prefixed,
}

pub enum ArrayFill {
    /// Aucun remplissage : `uninit_alloc` a prouvé que la boucle suivante
    /// écrase chaque élément avant toute lecture. `malloc`, pas `calloc`.
    /// ⚠️ Exclusif avec toute autre variante — c'est ce que l'enum garantit.
    Uninitialised,
    /// Un `memset(b)` : la valeur est un constant réplicable octet à octet.
    MemsetByte(u8),
    /// Le tier alloue déjà zéroé (`calloc` / `huge_calloc`) et la valeur
    /// est zéro — rien à émettre après l'allocation.
    ZeroedByAllocator,
    /// Boucle élément par élément sur `value` (non réplicable en octet).
    ElementLoop,
    /// Zéroage explicite requis parce que les éléments portent un teardown
    /// par slot (le `zero_data` de `HirMallocArray`) : un slot jamais écrit
    /// doit être nul pour que le walk de teardown soit un no-op.
    ZeroedForElementTeardown,
}
```

**Le `_ =>` qui disparaît** : dans codegen, la séquence
`if uninit_ok { … } else if let Some(b) = fill_byte { … } else { … }` —
une chaîne `else if` dont l'exclusivité n'est vérifiée par personne. Avec
`ArrayFill`, c'est un `match` total.

---

#### T-05 — `ArrayFreePlan` (remplace `DropArray { has_header, free_size }`)

```rust
/// Comment libérer un buffer de tableau au sortir du scope.
///
/// Aujourd'hui : `has_header: bool` + `free_size: Option<u64>`, soit
/// quatre combinaisons dont la sémantique est en prose. Un `has_header`
/// faux sur un buffer préfixé libère `ptr` au lieu de `ptr - 16` : fuite
/// silencieuse. Vrai sur un buffer sans en-tête : `free(ptr - 16)`,
/// corruption de tas.
pub enum ArrayFreePlan {
    /// `libc::free(ptr)` — buffer sans en-tête (`T[N](v)`).
    LibcFlat,
    /// `libc::free(ptr - ARRAY_HEADER_SIZE)` — buffer `malloc<T>(n)` /
    /// `T[]` avec préfixe `[capacity | length]`.
    LibcPrefixed,
    /// `__axle_runtime_huge_free(ptr, size)` — munmap du buffer huge avec
    /// sa taille originale exacte, sans en-tête.
    HugeFlat { size: u64 },
    /// idem, préfixé : la base est `ptr - ARRAY_HEADER_SIZE` et la taille
    /// inclut l'en-tête.
    HugePrefixed { size: u64 },
    /// Rien à libérer : promu sur la pile ou dans l'arène.
    ReclaimedByFrame,
}
```

**Le `_ =>` qui disparaît** : le cas `ReclaimedByFrame` n'est aujourd'hui **pas
représentable** — l'absence de statement `DropArray` en tient lieu. Le rendre
explicite permet à une passe d'optimisation HIR de voir « ce buffer n'est pas
libéré, et c'est intentionnel » au lieu de devoir prouver l'absence.

---

#### T-06 — `SelfAbiKind` (F-07, ledger P2)

```rust
/// Comment le receveur `self` traverse l'ABI d'une méthode.
///
/// Aujourd'hui dérivé d'un SUFFIXE DE NOM dans
/// `functions/declare.rs:132 abi_param_slice`, gardé par un
/// `debug_assert_eq!` dans `bind_params.rs:34` — donc rien en release.
/// C'est le motif exact de `drop_enum::field_drop`, déjà corrigé en P0.
pub enum SelfAbiKind {
    /// Pas de receveur : fonction libre, ou méthode statique.
    None,
    /// `self` est un pointeur vers l'instance heap/stack — le cas normal.
    Pointer,
    /// `self` est un index de registre entier (classe handle stdlib) :
    /// le stub natif prend l'entier, PAS un pointeur, et le paramètre
    /// synthétique est retiré de la signature FFI.
    HandleIndex,
    /// `self` est passé mais ignoré par le corps natif (façade statique).
    IgnoredByNative,
}
```

---

#### T-07 — `AsyncResultDrop` (F-08, ledger P2)

```rust
/// Ce qu'il faut faire du résultat d'une coroutine quand sa frame est
/// détruite sur un chemin qui ne l'a pas consommé (annulation, exception).
pub enum AsyncResultDrop {
    /// Résultat scalaire : rien à libérer.
    None,
    /// Le résultat est un `AxleString` possédé — `axle_string_free`.
    OwnedString,
    /// Le résultat est un `Shared<T>` — `axle_refcount_decrement`, avec
    /// l'atomicité stampée et la classe pour le dtor de dernière référence.
    SharedRelease { class: Option<TypeId>, atomicity: RefcountAtomicity },
    /// Le résultat est un objet `HeapOwned<T>` — dtor puis `libc::free`.
    OwnedObject { class: Option<TypeId> },
    /// Le résultat est un tableau `T[]` — walk par élément puis free.
    OwnedArray { element: ArrayElementCleanup },
}
```

---

#### T-08 — `VectorDispatch` (F-12, ledger P2)

```rust
/// Comment un builtin vectoriel atteint son implémentation.
pub enum VectorDispatch {
    /// Une instruction LLVM native (`fadd <8 x float>`, un shuffle…).
    /// Pas d'appel, pas de dispatch CPU.
    NativeInstruction,
    /// Un intrinsèque `@llvm.*` sur le type vectoriel.
    LlvmIntrinsic,
    /// Un kernel runtime multi-versionné : `cpuid` au démarrage, un
    /// `AtomicPtr` par kernel, appel indirect. `symbol` est le rôle ABI.
    RuntimeKernel { symbol: RuntimeKernelRole },
    /// Émulation scalaire : la cible ne porte pas la largeur demandée,
    /// codegen déroule sur les lanes.
    ScalarFallback,
}
```

**Le `_ =>` qui disparaît** : `has_runtime_kernel(...) -> bool`
(`vector_builtins/mod.rs:111`) est un prédicat binaire là où il y a quatre
chemins d'émission ; les trois non-runtime sont aujourd'hui distingués **plus
bas**, par un second match sur le nom du builtin.

---

#### T-09 — `PointerNullability` (F-09, remonté depuis codegen)

```rust
/// Ce que le site sait de la nullité du pointeur qu'il incrémente /
/// décrémente. Le type existe DÉJÀ côté codegen
/// (`alloc/refcount/mod.rs:169 PointerNullability::of`) — c'est une
/// classification `HirType` faite dans codegen, donc une violation
/// CONV-001 en attente de son watchdog
/// (`check_no_hirtype_classifier_in_codegen.sh`).
pub enum PointerNullability {
    /// Peut être nul : codegen émet la garde `if ptr != null`.
    /// Défaut conservateur — une garde de trop coûte une branche.
    MaybeNull,
    /// Statiquement non nul (`HeapOwned` / `HeapShared` / `Borrow` /
    /// `ArenaRef`, jamais `Nullable<T>`) : la garde est morte.
    NonNull,
}
```

---

#### T-10 — `RangeEnd` (CONV-015 sur `HirRangeBinary::inclusive`)

```rust
/// La borne haute d'un range est-elle incluse ?
/// Un `bool` positionnel sémantique (CONV-015) : `range_binary(cg, lo, hi,
/// true, elem)` est indéchiffrable au site d'appel.
pub enum RangeEnd { Exclusive, Inclusive }
```

---

#### T-11 — `ProgramPrologue` + `BuildMode` (F-30, F-31)

```rust
/// Ce que le prologue de `main` doit émettre. Trois `bool` de programme
/// aujourd'hui, sans rien qui dise qu'ils décrivent le MÊME endroit.
pub struct ProgramPrologue {
    /// `__axle_simd_init` — un `cpuid` + 16 stores atomiques.
    pub simd_init: bool,
    /// `axle_hash_seed_lo/_hi` depuis `__axle_stdlib_random_nextI64`.
    /// ⚠️ Ordre porteur : DOIT précéder tout `hash_key`
    /// (`check_hash_seed_before_use.sh`).
    pub hash_seed: bool,
    /// `axle_register_exception_class` par classe throwable.
    pub class_registry: bool,
}

/// Ce que le DRIVER a demandé — à distinguer de ce qu'une analyse a prouvé.
pub enum BuildMode {
    /// Compilation du stdlib vers `stdlib.bc` : layouts gelés, modèle
    /// d'erreur permissif, `realloc_idiom` désactivé, `rtti_layout` no-op.
    Stdlib,
    /// Compilation utilisateur.
    User { strict_errors: bool },
}
```

---

#### T-12 — `CallHotness` (F-22)

```rust
/// Ce que l'optimiseur doit croire de la fréquence d'exécution.
pub enum CallHotness {
    /// Aucune information — le modèle de coût LLVM décide.
    Unknown,
    /// Le corps se termine en `throw` sur TOUS les chemins : helper
    /// d'erreur qui ne retourne jamais normalement. Attribut LLVM `cold`.
    AlwaysThrows,
    /// Atteinte uniquement depuis des bras froids.
    ColdPath,
    /// Corps de boucle chaud (réservé — pas d'écrivain aujourd'hui).
    Hot,
}
```

> **Note d'honnêteté** : `Hot` n'a pas d'écrivain. Le déclarer sans écrivain
> reproduirait exactement le défaut de `fp_mode` (un champ qui ne prend jamais
> qu'une valeur, documenté comme « a follow-up will drive it »). **Ne pas
> l'inclure** tant que `cold_fn` n'a pas de jumeau `hot_fn`.

---

## Tables latérales fragiles

### Le mécanisme de la panne, en une phrase

`HirNodeId` est un compteur (`HirProgram::next_node_id`) ; `refresh_subtree_ids`
/ `refresh_stmt_ids` (`build/id_refresh.rs`) **réattribuent** les ids d'un
sous-arbre cloné ; `inline_trivial` clone un corps trivial dans un site d'appel
et `stdlib_class::instantiate` clone un corps générique par instanciation. Une
table `HashMap<HirNodeId, T>` peuplée **avant** un clonage :

- ne contient pas les nouveaux ids → le fait est **perdu** ;
- contient l'ancien id, qui peut avoir été **réattribué** à un autre nœud → le
  fait est **transplanté**.

Et `HirNodeId(0)` est un id réel (mémoire `hir_node_id_zero_not_sentinel`), donc
un nœud synthétisé avec l'id par défaut **collisionne** avec le premier nœud
lowered.

### Table par table — la conséquence exacte

| Table | Entrée orpheline (fait perdu) | Entrée transplantée (fait sur le mauvais nœud) | Verdict |
|---|---|---|:---:|
| `div_guard_safe` (`program/mod.rs:230`) | garde conservée → **perte d'optim** | **la garde `divisor==0` / `INT_MIN/-1` est supprimée sur une division qui peut fauter → UB** | **P0** |
| `discharged_faults` (`:314`) | faute non déchargée → **perte d'optim** | **la borne est traitée comme déchargée sur un accès non prouvé → lecture/écriture hors-borne** | **P0** |
| `call_site_unwind_cleanups` (`:381`) | **l'arête d'unwind ne rejoue aucun cleanup → fuite de chaque local possédé** (`Shared` dec, `T[]` free, `DropOwnedObject`, `StackDtor`) | des cleanups d'un autre site rejoués → **double-free** | **P0** |
| `nonneg_values` (`:260`) | pas d'`llvm.assume` → perte d'optim | **`llvm.assume(arg >= lo)` sur une valeur qui ne respecte pas la borne → UB immédiate** (un `assume` faux autorise LLVM à tout) | **P0** |
| `inlined_ctor_sites` (`:218`) | `invoke_ctor` émis alors que le ctor est déjà splicé → **double exécution du constructeur** | `invoke_ctor` sauté alors qu'il ne l'a pas été → **objet non construit** | **P0** |
| `assume_suppressed` (`:292`) | assume émise inutilement → 4 instructions/appel | assume utile supprimée → perte de l'élision de borne | P1 |
| `loop_invariant_divisors` (`:241`) | `idiv` matériel conservé | magic-multiply sur un diviseur **non** invariant → **résultat faux** ‡ | **P0** ‡ |
| `cold_if_arms` (`:182`) | pas de `!prof` | poids de branche inversé → mauvais layout | P2 |
| `tail_call_sites` (`:213`) | pas de qualificatif `tail` | `tail` sur un appel non terminal → **corruption de frame** | P1 † |
| `call_interface_facts` (`:344`) | résumé interprocédural perdu | précondition d'entrée fausse → tout le raisonnement relationnel en aval est faux | **P0** |

> ‡ `loop_invariant_divisors` est classé P0 **non** parce que la table est
> susceptible d'être transplantée aujourd'hui, mais parce que la conséquence
> l'est : le magic-multiply calcule `(M, shift)` **une fois** ; si le diviseur
> change en cours de boucle, chaque itération après la première divise par la
> mauvaise valeur, **sans aucun signal**.
>
> † `tail_call_sites` est P1 parce que son consommateur réel est déjà le champ
> `CallEffect::tail_position` (§ 1.2, note ‡) : la table est un miroir
> intermédiaire. La supprimer est le geste le plus simple de la vague.

### Le champ de nœud qui remplace chacune

| Table | Champ de remplacement | Porteur | Enum |
|---|---|---|---|
| `div_guard_safe` + `loop_invariant_divisors` | `guard: Stamped<DivGuard>` | `HirArithBinary` | **T-01** |
| `discharged_faults` | `fault: Stamped<CallFaultDisposition>` | `HirCallExpr` | **T-02** |
| `call_site_unwind_cleanups` | `unwind_cleanups: Vec<HirStmt>` | `HirCallExpr` | — (pas un enum : une liste de statements) |
| `nonneg_values` + `assume_suppressed` | `proven: Stamped<ProvenRange>` | `HirExpr` | **T-13** ci-dessous |
| `inlined_ctor_sites` | `ctor: CtorDisposition` | `HirAllocation` | **T-14** ci-dessous |
| `cold_if_arms` | `cold_arm: ColdArm` | `HirIfStmt` | `ColdArm` existe déjà (`stmt/payloads.rs:82`) |
| `tail_call_sites` | `effect.tail_position` | `HirCallExpr` | existe déjà |
| `call_interface_facts` | `interface_facts: Option<Dbc>` | `HirCallExpr` | — |

```rust
/// T-13 — ce que le moteur d'intervalles a prouvé sur cette expression,
/// et si le fait mérite d'être annoncé à LLVM.
pub enum ProvenRange {
    /// Rien de prouvé. Défaut.
    Unknown,
    /// Un intervalle prouvé, à annoncer via `llvm.assume`.
    Proven(Interval),
    /// Un intervalle prouvé mais INERTE au site : le paramètre qu'il
    /// alimente n'est jamais comparé, branché, ni utilisé comme index,
    /// nulle part où les appels du callee peuvent le porter. Émettre
    /// l'assume coûte 4 instructions et n'achète rien.
    /// (Ce que `assume_suppressed` exprime aujourd'hui comme un ensemble
    /// NÉGATIF filtrant `nonneg_values` — deux tables pour un état.)
    ProvenButInert(Interval),
}

/// T-14 — ce que `ctor_inline` a fait de ce site d'allocation.
pub enum CtorDisposition {
    /// Le constructeur est appelé normalement (`invoke_ctor`).
    Invoked,
    /// Le corps du ctor a été splicé en statements d'init de champs au
    /// site ; codegen émet alloca / zero-init / RTTI mais PAS l'appel.
    InlinedAtSite,
    /// La classe n'a pas de constructeur enregistré.
    NoConstructor,
}
```

### Les trois tables à migrer d'abord (confirme et affine le ledger)

Le ledger nomme `div_guard_safe`, `discharged_faults`,
`call_site_unwind_cleanups`. **J'ajoute `inlined_ctor_sites` et `nonneg_values`
au même rang P0**, et voici pourquoi l'ordre exact importe :

1. **`call_site_unwind_cleanups`** — le seul dont la panne est une **fuite
   observable à l'exécution** (le corpus `cargo test -p axle_cli --test
   integration` est la tripwire anti-double-free ; une fuite y passe). Migrer
   d'abord parce que le champ est un `Vec<HirStmt>` : aucun enum à concevoir,
   et le clone du sous-arbre transporte naturellement les cleanups avec le nœud.
2. **`inlined_ctor_sites`** — panne = constructeur exécuté deux fois ou zéro
   fois. Champ trivial (`CtorDisposition`, 3 variantes), et
   `HirAllocation` est déjà le porteur de `strategy`.
3. **`div_guard_safe` + `loop_invariant_divisors`** — à migrer **ensemble** via
   `DivGuard`, sinon on paie deux fois la migration et on garde la combinaison
   implicite.
4. **`discharged_faults`** — dépend de `CallFaultDisposition`, dont
   `CannotFault` demande de lire `may_throw`. À faire après la vague `may_throw`.
5. **`nonneg_values` + `assume_suppressed`** — les plus lourds (`Interval` sur
   chaque `HirExpr` coûte de la mémoire). `Option<Stamped<ProvenRange>>` boxé, ou
   un champ uniquement sur `HirCallExpr::args` et les opérandes de `Div`/`Mod`
   — **les deux seules positions que codegen lit** (doc `program/mod.rs:245-253`).

---

## Rendre le HIR optimisable

L'utilisateur veut écrire des passes d'optimisation **sur le HIR**, avant LLVM.
Voici ce qui rend ça pénible ou dangereux aujourd'hui, et les correctifs
structurels — **sans ajouter de feature**.

### O-1. Aucune invalidation de fait après transformation

**Le problème.** Rien dans `axle_hir` ne relie un fait stampé aux
transformations qui l'invalident. Une passe qui déplace un `Index` hors d'une
boucle emporte son `check = Elided` avec lui — mais la garde dominante qui le
justifiait est restée dans la boucle. Le fait survit à sa preuve. C'est
**exactement** un miscompile silencieux, et rien ne le détecte.

Aujourd'hui trois passes évitent le piège **par abstention** :

- `hir_passes::realloc_idiom` `return`-early sur `is_stdlib_build`
  (`payloads.rs:436-437`) ;
- `accessor` et `nonneg_locals` sont `#[serde(skip)]` parce que la
  monomorphisation renumérote ;
- `inline_trivial` plafonne à `MAX_ITERATIONS = 3` en dur.

Trois abstentions codées à la main, chacune découverte par un bug.

**Le correctif.** `Stamped<T>` porte déjà `by: PassId`. Il suffit d'ajouter au
HIR une **matrice d'invalidation déclarative** :

```rust
/// Ce qu'une transformation détruit. Déclaré par la transformation,
/// consommé par le harnais de passes.
pub enum Invalidates {
    /// Rien : la passe est une analyse pure (n'écrit que des stamps).
    Nothing,
    /// La numérotation des nœuds change (clonage, splice, monomorphisation).
    /// Toute table keyée par HirNodeId est morte ; tout Stamped dont le
    /// PassId figure dans NODE_ID_DEPENDENT doit repasser à conservative().
    NodeNumbering,
    /// La structure de contrôle change (hissage, fusion, déroulage).
    /// Tout fait justifié par DominatingGuard / HoistedPrecheck /
    /// LoopInvariantVerified redevient conservative().
    ControlFlow,
    /// Une liaison est réassignée / réutilisée.
    /// len_source Const(n) → Header, static_buf_count → None.
    BindingIdentity,
    /// Un champ ou un layout de classe change (rtti_layout, tagless).
    /// phys_index et dereferenceable redeviennent conservative().
    Layout,
}
```

et **une fonction unique** `fn invalidate(program: &mut HirProgram, what:
Invalidates)` qui parcourt via `HirVisitMut` et remet en `Stamped::conservative`
tout fait dont le `Reason` figure dans le groupe touché. La règle devient :
**un `Reason` appartient à exactement un groupe d'invalidation**, et l'ajouter à
l'enum `Reason` force à choisir son groupe (match total).

C'est la raison la plus forte de faire `Stamped<T>` : sans le `Reason`,
l'invalidation ne peut pas être sélective, donc elle serait « tout jeter »,
donc personne ne l'appellerait.

### O-2. La renumérotation n'a pas de discipline

**Le problème.** Trois mécanismes minitent des `HirNodeId` :
`NodeBuilder` (`build/node_builder.rs`), `HirProgram::alloc_node_id`, et
`refresh_subtree_ids` / `refresh_stmt_ids` (`build/id_refresh.rs`, 42 lignes).
`HirProgram::next_node_id` est un `pub u32` — n'importe qui peut le lire, le
décrémenter, ou minter sans le bumper. Il n'y a pas d'assertion.

Et `HirNodeId(0)` est mintable : `HirExpr::new(HirNodeId::new(0), …)` apparaît
dans les tests **et** dans le code de synthèse (mémoire
`hir_node_id_zero_not_sentinel` — cause d'un miscompile CSE en sprint-11).

**Le correctif, en trois gestes sans feature nouvelle :**

1. **Réserver `HirNodeId(0)` comme sentinelle.** Faire démarrer
   `next_node_id` à `1` dans `HirProgram::default()`, et ajouter
   `HirNodeId::SYNTHETIC = HirNodeId(0)` documenté comme « jamais une clé de
   table ». Coût : une ligne. Gain : toute collision devient un id 0 explicite,
   et un `debug_assert!(id != HirNodeId::SYNTHETIC)` dans chaque `insert` de
   table la rend visible.
2. **Privatiser `next_node_id`** derrière `HirProgram::alloc_node_id()` et
   `HirProgram::node_id_watermark()`. Le champ est `pub` (`program/mod.rs:142`)
   pour une seule raison historique (les passes phase 2). Un accesseur suffit.
3. **`refresh_subtree_ids` retourne la carte `ancien → nouveau`.** Aujourd'hui
   elle renumérote en place et jette la correspondance. La retourner permettrait
   à `inline_trivial` de **remapper** les tables latérales au lieu de les laisser
   orphelines — un correctif immédiat, applicable **avant** la migration vers
   des champs de nœud, et qui sert de filet pendant la migration.

### O-3. Le visiteur ne sait pas réécrire

**L'état.** Trois traits : `HirVisit` (lecture), `HirVisitMut` (mutation en
place), `HirStmtRewrite` (`visitor/rewrite.rs`, 559 lignes — remplacement de
statements). Il n'y a **pas** d'équivalent expression : une passe qui veut
remplacer `HirExpr` par un autre `HirExpr` (constant folding, CSE, strength
reduction) doit descendre à la main.

C'est vérifiable : `hir_passes/cse/mod.rs` importe `MutationRef` et
`NodeIdAllocator` et fait sa propre descente ; `hir_passes/array_idioms/recognise.rs`
importe `LiteralRef` et refait la sienne. Les watchdogs
`check_no_hir_stmt_walk_wildcard.sh` et `check_no_manual_full_hir_walk.sh`
existent précisément pour empêcher que ça dérape — c'est-à-dire qu'ils
constatent que ça dérape.

**Le correctif.** Un `HirExprRewrite`, symétrique de `HirStmtRewrite` :

```rust
pub trait HirExprRewrite {
    /// Retourne Some(remplacement) pour substituer, None pour descendre.
    /// Le remplacement reçoit des ids frais du NodeBuilder fourni.
    fn rewrite_expr(&mut self, e: HirExpr, nb: &mut NodeBuilder)
        -> Option<HirExpr>;

    /// Ce que cette réécriture invalide (voir O-1).
    fn invalidates(&self) -> Invalidates;
}
```

Le second membre est l'essentiel : **une réécriture ne compile pas sans déclarer
ce qu'elle détruit**. Le compilateur devient le gardien, ce qu'un `_ => Unknown`
dans codegen ne peut pas être.

### O-4. `HirProgram` est un sac plat, sans dépendances de passes

`AnalysesRun` (33 `bool`) est consulté **en debug uniquement**. Les dépendances
d'ordre sont en prose (« it must run after `ctor_init` (it reads
`ctor_inits_all`) », `program/mod.rs:431` ; « which must run **after**
`main_signature` », `function.rs:409`). `axle_sema_kernel` fournit un
**ordonnanceur de passes** (`hir_analyses::schedule`) — mais rien ne relie une
passe aux champs qu'elle lit et écrit.

**Le correctif, sans feature :** une déclaration par passe
`fn reads(&self) -> &[PassId]` / `fn writes(&self) -> PassId`, et
l'ordonnanceur vérifie que chaque `reads` a tourné. C'est ce que `AnalysesRun`
fait déjà, mais à la main, sans lien avec les champs, et en debug seulement.
Avec `Stamped<T>`, la vérification devient **exacte** : lire un champ dont
`by == PassId::Lowering` alors qu'on attendait `PassId::LenSource`, c'est
détectable en release à coût nul si le consommateur le veut.

### O-5. Ce qui est déjà bon et qu'il ne faut pas casser

- **Les dispatchers exhaustifs.** `wildcard_enum_match_arm = "deny"` est actif
  dans `axle_hir` (`expr/family.rs:10-12`). Chaque nouvelle variante
  `HirExprKind` casse la compilation aux points de classification. C'est le
  meilleur mécanisme du crate.
- **Les classifieurs de type.** `HirType::enum_payload_drop()`,
  `alias_class()`, `type_tier()`, `ArrayElementCleanup::classify()` — matchs
  totaux, un seul lieu par question. C'est le modèle à répliquer.
- **La documentation « which way conservative runs ».** `assume_suppressed`
  (`program/mod.rs:276-286`) et `HirLenSource` (`signedness.rs:52-68`)
  nomment explicitement la panne protégée **et** celle ouverte. C'est
  exactement ce que CLAUDE.md exige, et c'est rare.
- **Les `#[serde(skip)]` argumentés.** `accessor` (l.238-243),
  `nonneg_locals` (l.282-290), `supersedes` (l.431-437) expliquent pourquoi la
  sérialisation est *impossible*, pas seulement déconseillée. Ces trois
  commentaires sont le meilleur exposé du problème de renumérotation dans le
  dépôt — ils devraient être promus en doc d'aire.

---

## Inventaires transverses

> Périmètre : `axle_sema` (465 fichiers, 137 560 l.), `axle_sema_kernel`
> (22 fichiers, 9 527 l.), `axle_codegen` (228 fichiers, 50 728 l.),
> `axle_codegen_kernel` (37 fichiers, 7 755 l.). Frontière « production »
> calculée avec **exactement** la logique de
> `tools/watchdogs/lib/test_boundary.sh` (un `#[cfg(test)]` ne compte que s'il
> garde un `mod`), exclusion de `*/tests/*`, `*tests.rs`, `*/test_*.rs`.

### A. Fichiers > 450 lignes de production

**12 fichiers** franchissent le seuil. **Les 12 sont dans l'`ORGANIC_ALLOWLIST`**
de `check_file_lengths.sh` → **zéro violation du watchdog**. Mais **4** ont une
justification d'allowlist qui ne décrit plus ce que le fichier fait — et une
justification qui ment vaut la même chose qu'une absente.

| # | Fichier | Tot. | **Prod.** | Responsabilités distinctes | Verdict |
|---:|---|---:|---:|---|---|
| 1 | `crates/3-codegen/axle_codegen/src/labels.rs` | 1401 | **1061** | 1 (592 `pub const &str`), mais ~15 sous-domaines juxtaposés | conforme |
| 2 | `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs.rs` | 2288 | **866** | 2 : `CATALOG` (l.116-727, données) + `RuntimeAttrSet`/`apply_set` (l.820+, mécanisme ~50 l.) | conforme |
| 3 | `crates/2-sema/axle_sema/src/hir_passes/drop_insertion/mod.rs` | 1683 | **721** | **≥5** : analyse « closure retournée » (l.155-245), table de prédicats de type, orchestration `run` (l.282), `ProgramTables`, `rewrite_function` (l.418), impls `NodeBuilder`/`HirStmtRewrite` | **justification dépassée** |
| 4 | `crates/2-sema/axle_sema/src/hir_passes/escape/arena/escape.rs` | 600 | **600** | 2 : `FrameWalker` (l.51-292) + énumération no-op `HirExprKind` (l.293-600) | conforme |
| 5 | `crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs` | 579 | **579** | 1 : 43 wrappers inkwell dans un `impl FnBuilder` | conforme |
| 6 | `crates/3-codegen/axle_codegen/src/error/msg/invariants.rs` | 724 | **540** | 2 : 11 `fn` de formatage (l.18-91) + ~120 `pub const &str` (l.97+) | conforme |
| 7 | `crates/2-sema/axle_sema/src/pretty/hir_dump/expr.rs` | 610 | **535** | 2 : dispatcher plat (l.20-313) + 20 helpers `write_*` (l.314-541) | conforme |
| 8 | `crates/2-sema/axle_sema/src/hir_builder/ctx/lower_ctx.rs` | 763 | **520** | **≥6** : état, scopes, erreurs, interning, **factory de nœuds** (l.329-389), **mini-résolveur/pretty de types** (l.396-514), résolution de crate | **justification dépassée** |
| 9 | `crates/2-sema/axle_sema/src/hir_passes/drop_insertion/collectors.rs` | 576 | **520** | 6 collecteurs `HirVisit` + helpers `PlaceRoot`/`AssignPairs` | conforme |
| 10 | `crates/2-sema/axle_sema/src/hir_analyses/param_ref_attrs.rs` | 979 | **518** | 3 : `run` + `RefWalk`/racines (l.127-282) + `ParamCollector` (l.283-527) | **partiellement dépassée** — l'énumération plate ne fait que ~225 l./518 |
| 11 | `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs` | 751 | **476** | 4 : littéral tableau, **répétition** (`array_repeat*`, l.237-401 ≈ 165 l. isolables), tuple, indexation | **justification inexacte** (« list / map / set literals » — le fichier ne fait ni map ni set) |
| 12 | `crates/2-sema/axle_sema/src/hir_passes/async_lowering/segments.rs` | 745 | **451** | 2-3 : `build_machine`/`Exit` + `Segmenter` | conforme (1 ligne au-dessus) |

**Découpages proposés (les 4 à justification dépassée) :**

| Fichier | Arborescence cible |
|---|---|
| `drop_insertion/mod.rs` | `drop_insertion/returned_closure.rs` (analyse `ClosureReturnWalk` + `reconcile`) · `drop_insertion/classify.rs` (`is_heap_array`, `is_drop_owned_object`, `drop_owned_object_nullable`, `is_returnable_pod` — **ou mieux : les remonter en méthodes de `HirType` dans `axle_hir/src/ty/classify.rs`**, cf. § Doctrine) · `drop_insertion/mod.rs` (orchestration + `ProgramTables`) · `drop_insertion/walker.rs` (impls) |
| `hir_builder/ctx/lower_ctx.rs` | `ctx/lower_ctx.rs` (état + scopes + erreurs) · `ctx/node_factory.rs` (`make_expr`, `make_error`, `make_call`, `push_local`, `intern_string`) · `ctx/type_view.rs` (`lookup_type_or_err`, `pretty_*`, `is_subclass_or_same`, `is_assignable_in`) · `ctx/crate_scope.rs` (`enter_crate`, `resolve_crate_item`) |
| `hir_analyses/param_ref_attrs.rs` | `param_ref_attrs/mod.rs` (`run`) · `param_ref_attrs/roots.rs` (`RefWalk`, `value_root`, `write_base_root`, `mark_*`) · `param_ref_attrs/collect.rs` (`ParamCollector` + `impl HirVisit`) |
| `hir_builder/expr/mem/collections.rs` | `mem/array_literal.rs` · `mem/array_repeat.rs` · `mem/tuple.rs` · `mem/index.rs` — et corriger la justification d'allowlist si un des quatre reste gros |

**Deux constats mécaniques :**

1. **Une entrée d'allowlist est morte.** `ORGANIC_ALLOWLIST` contient
   `crates/2-sema/axle_sema/src/hir_passes/escape/collector.rs` — **ce fichier
   n'existe plus** (éclaté en `escape/collector/mod.rs`, désormais < 450 prod).
   Une allowlist qui liste un fichier disparu ne protège rien et masque le jour
   où un fichier de ce nom réapparaît. **À retirer.**
2. **41 fichiers sont dans la zone 400-450 lignes**, dont **trois à 450 pile** :
   `axle_sema/src/hir_checks/flow/definite_assignment/mod.rs`,
   `axle_sema/src/hir_builder/types/mod.rs`,
   `axle_codegen/src/hir_codegen/ctx/cache_api.rs`. La prochaine addition dans
   l'un des trois rougit le gate. Puis 449 (`relational/cfg.rs`), 448
   (`range/eval.rs`), 447 (`licm/invariance.rs`, `ops/arith.rs`), 446
   (`drop_insertion/walker_ops.rs`, `hir_builder/tables.rs`), 444
   (`alloc/refcount/mod.rs`), 443 (`hir_analyses/schedule.rs`), 442
   (`exception_check.rs`), 440 (`hir_builder/function/builder.rs`), 439
   (`stdlib_class/instantiate/mod.rs`), 437 (`ctx/program_codegen.rs`), 436
   (`type_def/trait_default.rs`, `ctx/emit_state.rs`), 430
   (`refcount_balance.rs`), 428 (`termination/mod.rs`), 422
   (`relational/extract.rs`), puis 24 autres entre 401 et 421.

### B. Panics survivants en production

**Résultat : ZÉRO.**

| Crate | `.unwrap()` | `panic!` | `unreachable!` | `todo!` | `unimplemented!` | **Violations** | `.expect(` | `assert!` | `debug_assert*` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `axle_sema` | 0 | 0 | 0 | 0 | 0 | **0** | 6 | 2 | 12 |
| `axle_sema_kernel` | 0 | 0 | 0 | 0 | 0 | **0** | 0 | 0 | 2 |
| `axle_codegen` | 0 | 0 | 0 | 0 | 0 | **0** | 0 | 2 | 13 |
| `axle_codegen_kernel` | 0 | 0 | 0 | 0 | 0 | **0** | 0 | 0 | 0 |
| **TOTAL** | **0** | **0** | **0** | **0** | **0** | **0** | **6** | **4** | **27** |

Les 169 occurrences `unwrap_*` détectées sont toutes des formes non-paniquantes
(104 `.unwrap_or(`, 35 `.unwrap_or_else`, 31 `.unwrap_or_default`). Aucun
`.unwrap_err()` / `.expect_err()`.

**Les 6 `.expect(` — cinq nomment un invariant, un ne le fait pas :**

| Fichier:ligne | Message | Nomme un invariant ? |
|---|---|:---:|
| `crates/2-sema/axle_sema/src/hir_analyses/loop_unroll/mod.rs:99` | `"AUTOVEC_INTERLEAVE_FACTOR is nonzero"` | oui |
| `crates/2-sema/axle_sema/src/hir_analyses/loop_unroll/mod.rs:131` | `"RANDOM_ACCESS_UNROLL_FACTOR is non-zero"` | oui |
| `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/task_methods.rs:67` | `"timeout args: len checked == 1 above"` | oui |
| `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/walk/stmt.rs:133` | `"posts is seeded with try_state, never empty"` | oui |
| `crates/2-sema/axle_sema/src/hir_passes/drop_insertion/local_cfg.rs:148` | `"loop header was just pushed, so it is a valid CFG node"` | oui |
| **`crates/2-sema/axle_sema/src/hir_passes/mod.rs:58`** | `"LocalId u32 space exhausted while minting a pass temporary"` | **NON** |

> **Le sixième est une vraie violation de CONV-022.** Le message décrit la
> **cause d'échec**, pas un invariant qui rend le panic inatteignable. Et
> l'échec est atteignable : un programme d'entrée pathologique avec ≥ 2³²
> locaux le déclenche. Un compilateur qui panique sur une entrée qu'un
> utilisateur peut écrire doit produire un diagnostic. **Correctif : un
> `SemanticError` typé** (E0xxx « too many local bindings in one function »),
> pas un panic. C'est aussi la cible naturelle de `@fuzz`.

**Les 4 `assert!` (actifs en release) :**
`axle_sema/src/hir_builder/tables.rs:155`,
`axle_sema/src/hir_passes/pipeline.rs:238`,
`axle_codegen/src/hir_codegen/ctx/program_codegen.rs:147` (les trois sont des
gardes d'invariant runtime — CONV-027 les autorise explicitement pour le
contrat write-once), et
`axle_codegen/src/hir_codegen/exceptions/throw.rs:22` qui est un
`const _: () = assert!(EXCEPTION_MESSAGE_FIELD_INDEX == 0)` — **compile-time**,
donc pas un panic du tout, et le bon motif.

**Les 27 `debug_assert*`** se concentrent sur `ctx/emit_state.rs` (5),
`ctx/cache_api.rs` (2), `sema_kernel/relational/zone.rs` (2),
`passes/preregister_ids.rs` (2), puis 1 chacun sur 16 fichiers. Rappel du
doctrinal CLAUDE.md : **un `debug_assert!` qui tient deux classifications en
phase est ce que P0 a supprimé sur `drop_enum::field_drop`.** Les 27 méritent
un passage en revue avec la question « qu'est-ce qui protège ça en release ? » —
hors périmètre de cet audit, mais à ouvrir.

### C. Wildcards `_ =>` sur des variantes du domaine

**599 wildcards hors tests**, dont **433 (72 %) sur un enum de domaine Axle**.

| Crate | (a) domaine — CONV-003 | (b) externe / inkwell / tuple / Option |
|---|---:|---:|
| `axle_sema` | **402** | 119 |
| `axle_codegen` | **31** | 41 |
| `axle_sema_kernel` | **0** | 6 |
| `axle_codegen_kernel` | **0** | 0 |

> **Les deux kernels L0 n'ont aucun wildcard de domaine — ils ne manipulent
> aucun type HIR.** `check_l0_purity.sh` (R-09) tient parfaitement.

**Répartition (a) par enum, avec ce que le wildcard avale :**

| Enum | # | Corps du wildcard (distribution) |
|---|---:|---|
| **`HirExprKind`** | **204** | `None,` ×73 · **`{}` ×50 (no-op muet)** · `false,` ×34 · `return None,` ×10 · bloc ×6 · `return false,` ×4 · descente ×7 · 17 autres |
| **`HirType`** | **52** (+5 via `Option<&HirType>`) | `None,` ×19 · bloc ×6 · `return None,` ×4 · `false,` ×4 · `HirType::Unit` ×2 · divers |
| **`HirStmtKind`** | **52** | **`{}` ×16** · `None,` ×16 · `return None,` ×5 · `walk_hir_stmt` ×4 · `false` ×4 · divers |
| **`HirTypeDef`** | **42** (+4) | `None,` / `Vec::new()` / `HirType::Unit` / `String::new()` |
| **`HirLValue`** | 17 | `None` / `false` / no-op |
| **`HirCallTarget`** | 15 | `None` / `false` |
| **`ArithOp`** | 15 | `None` / `false` / `return None` |
| **`CmpOp`** | 9 | `None` / `false` |
| **`CastKind`** | 6 | dont 4 `_ if` en cascade (`type_ops.rs:370-384`) |
| `HirFunctionKind` 3 · `VectorOp` 3 · `Mutability` 2 · `HirPattern` 2 · `BitOp` 2 · `LogicOp` 2 | 14 | — |
| `BinaryOp`, `AxleType`, `CompoundOp`, `HirForPattern`, `HirAllocStrategy`, `HirTypeExportKind`, **`HirLenSource`** | 7 | 1 chacun |

**Le motif le plus dangereux : 66 arms `_ => {}` muets** — 50 sur
`HirExprKind`, 16 sur `HirStmtKind`. Ajouter une variante HIR ne provoque **ni
erreur de compilation, ni diagnostic** : la passe ignore silencieusement la
nouvelle construction. C'est exactement le mode d'échec que CONV-003 nomme, et
il est présent 66 fois. Un `_ => None` est au moins honnête (« je ne sais pas
répondre ») ; un `_ => {}` affirme « rien à faire ici » sans l'avoir vérifié.

**Les cinq wildcards à traiter en priorité** (ceux dont le silence est une
décision de forme, pas une abstention) :

| Site | Enum | Ce que le silence décide | Correctif |
|---|---|---|---|
| `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:196` | `HirType` | tout type non énuméré → `ASYNC_RESULT_DROP_NONE` = **rien à libérer** ⇒ fuite | F-08 / **T-07** `AsyncResultDrop` |
| `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/array_free.rs:163` | `HirType` | classification de cleanup par élément | déjà couvert par `ArrayElementCleanup::classify` — **le wildcard doit disparaître au profit de l'appel** |
| `crates/3-codegen/axle_codegen/src/hir_codegen/expr/rtti.rs:98,109` | `HirTypeDef` | fermeture de descendants | F-13 `descendants` sur `HirTypeDef::Class` |
| `crates/2-sema/axle_sema/src/hir_builder/bounds/mod.rs:85` | **`HirLenSource`** | une **source de longueur** non énumérée | `HirLenSource` n'a que 3 variantes — le wildcard est gratuit et masque le jour où une 4ᵉ arrive |
| `crates/2-sema/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:314` | `HirAllocStrategy` | un **tier d'allocation** non énuméré | 8 variantes — un tier ajouté doit casser le routage, pas être avalé |

> **Le vrai levier n'est pas de supprimer 433 wildcards.** Beaucoup sont
> légitimes (« cette passe ne s'intéresse qu'à `Index` et `Call` »). Le levier
> est de **fournir la taxonomie qui rend le wildcard exhaustif par
> construction** : `ExprFamily` (§ 7 — aujourd'hui mort) et les projections
> `PlaceRef` / `OperatorRef` / `ControlFlowRef` / `MutationRef` (`expr/project.rs`)
> existent précisément pour ça, et leur module-doc l'écrit
> (`project.rs:12` : « the trailing `_ => None` is the *non-family* case, the
> one place a wildcard is legitimate »). Une passe qui match sur `ExprFamily`
> — 13 variantes stables — a un `_ =>` légitime ; une passe qui match sur
> `HirExprKind` — 60 variantes en croissance — ne l'a pas. **Câbler
> `ExprFamily` est donc le correctif structurel de la table C**, pas un
> nettoyage cosmétique de 433 sites.

### D. Strings hardcodées à centraliser

`track_hardcoded_strings.sh` (informationnel, exit 0 toujours) rapporte
**2 113 lignes à littéraux sur 306 fichiers**, et seulement **3 des 25 pires**
appartiennent aux 4 crates du périmètre (`hir_analyses/schedule.rs` 65,
`hir_passes/transforms_schedule.rs` 31, `codegen_kernel/attributes.rs` 21).
**Sema et codegen sont déjà les crates les mieux centralisées du dépôt.** Ce qui
suit n'est donc pas un constat de laxisme, mais l'inventaire de ce que les gates
existants ne peuvent pas voir.

#### D.1 — Ce que les watchdogs ne couvrent pas (le vrai constat)

| Gate | Trou mesuré |
|---|---|
| `check_no_inline_abi_symbol.sh` | grep de `"__axle*"` uniquement ⇒ les symboles libm (`"sqrt"`, `"fabs"`…) et les kinds LLVM (`"align"`, `"dereferenceable"`) passent |
| `check_no_inline_ll_label.sh` | **`TARGET_DIR` = `axle_codegen/src` seulement — `axle_codegen_kernel/src` est hors périmètre** ; et la regex ne cible que `format!(`, donc les littéraux **directs** ne sont jamais vus |
| `check_no_format_in_diag.sh` | ne détecte que les `format!(` **multi-lignes** ⇒ les littéraux directs et les `format!` mono-ligne passent |
| `track_hardcoded_strings.sh` | compte des **lignes**, pas des **classes de littéral** ; aucune détection de duplication **inter-fichiers** ; exempte `axle_codegen/src/binary/` et `attr/names.rs` |

**La conséquence directe** : `crates/3-codegen/axle_codegen_kernel/src/metadata.rs:27`
redéclare `const BRANCH_WEIGHTS: &str = "branch_weights"` alors que
`axle_common::abi::llvm_md::BRANCH_WEIGHTS` existe (`llvm_md.rs:43`) et que le
kernel dépend déjà d'`axle_common`. Le fichier a 3 lignes à littéraux : invisible
dans un top-25, hors périmètre du gate labels. **Correctif structurel : étendre
`check_no_inline_ll_label.sh` à `axle_codegen_kernel/src` et lui faire voir les
littéraux directs.**

#### D.2 — Duplications exactes d'un SSOT existant (P1, correctif = suppression)

| Littéral | Site | SSOT déjà présent |
|---|---|---|
| `"branch_weights"` | `axle_codegen_kernel/src/metadata.rs:27` | `abi::llvm_md::BRANCH_WEIGHTS` |
| `"align"` | `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs:35` · `axle_codegen_kernel/src/attributes.rs:38-44` | `abi::llvm_md::KIND_ALIGN` |
| `"dereferenceable"` | `axle_codegen_kernel/src/attributes.rs:38-44` | `abi::llvm_md::KIND_DEREFERENCEABLE` |
| `"llvm.loop"` ×2 | `.../optimization/metadata/distinct_md.rs:104,147` | `abi::loop_hints::KIND_LLVM_LOOP` |
| `"sqrt"`,`"fabs"`,`"floor"`,`"ceil"`,`"trunc"` | `.../ops/float_intrinsic.rs:29-33` | `abi::libm_symbol::{SQRT,FABS,FLOOR,CEIL,TRUNC}` |
| `"malloc"` | `.../ctx/attr/names.rs:38` (`ALLOC_FAMILY_MALLOC`) | `abi::symbol::MALLOC` — **valeur identique, deux SSOT** |
| `"main"` ×2 | `hir_checks/main_present.rs:22` · `relational/interproc_fault/mod.rs:190` | `abi::fn_name::MAIN` — **et `HirFunction::is_program_entry()`** |
| `"__print"` / `"__println"` | `.../calls/signature.rs:30` | `abi::fn_name::PRINT` / `PRINTLN` |
| `"Shared"` ×2, `"Weak"` ×2 | `.../calls/static_call.rs:28,29,54,61` | `naming::SHARED_TYPE_NAME` / `WEAK_TYPE_NAME` |
| `"::"` ×4 | `pattern_lower.rs:196,265` · `type_ref.rs:159` · `free_function.rs:302` | `naming::QUALIFIED_SEP` |
| `.starts_with("__")` | `.../calls/method.rs:316` | `naming::INTERNAL_PREFIX` + `naming::is_internal()` |
| `format!("{}.{}", …)` | `hir_checks/exception_check.rs:190` | `naming::qualified_method_key()` |
| `format!("{}::{}", …)` | `scoped_path.rs:132` · `stdlib_class/mod.rs:114-116` | `naming::qualify()` |
| `".lib"` ×3 | `lib_lookup.rs:39` · `linker.rs:181,184` | à créer `abi::libraries::LIB_EXT_WINDOWS` |

> **Le premier de la liste est le plus révélateur** : `"main"` a **une constante
> ABI** (`fn_name::MAIN`) **et une méthode dédiée** (`is_program_entry()`, créée
> exprès en P1 pour remplacer les 8 sites), et il reste **deux** comparaisons
> littérales. Une SSOT que deux sites contournent n'est plus une SSOT.

#### D.3 — Noms Axle en dur sans SSOT (à créer)

Le motif le plus intéressant, et le plus systématique. Le **nom de méthode Axle**
n'a **aucun** module de constantes, alors que son symbole FFI en a un :

| Nom Axle en dur | Site | Le symbole FFI existe pourtant |
|---|---|---|
| `"downgrade"` | `.../calls/weak_call.rs` (via shared_call.rs:69) | `abi::symbol::SHARED_DOWNGRADE` (`symbol.rs:134`) |
| `"upgrade"` | `.../calls/weak_call.rs:23` | `abi::symbol::WEAK_UPGRADE` (`symbol.rs:139`) |
| `"isAlive"` | `.../calls/task_methods.rs:52` | `abi::symbol::TASK_IS_ALIVE` (`symbol.rs:247`) |
| `"wrap"`, `"try_unwrap"` | `.../calls/shared_call.rs:28,51` | — |
| `"join"` ×2, `"timeout"` ×2 | `.../calls/task_methods.rs:37,41,57,77` | — |
| `"all"` | `.../calls/async_call.rs:34` | — |
| `"concat"` | `.../calls/method.rs:56` | `abi::stdlib_text::STRING_CONCAT` (nom **manglé**, pas le nom Axle) |
| `"close"` ×2 | `closeable_check.rs:176` · `stdlib_class/synthesize.rs:297` | `naming::CLOSEABLE_TRAIT_NAME` existe, pas le nom de méthode |
| `"message"` | `stdlib_class/synthesize.rs:198` | `abi::EXCEPTION_MESSAGE_FIELD_INDEX` existe, **pas le nom du champ** |
| `"Exception"` | `passes/inheritance_check.rs:68` | `naming::EXCEPTION_CLASS_ROOTS` le contient, sans const nommée |
| `"Async"` | `.../calls/static_call.rs:69` | — (voisins `TASK_TYPE_NAME`, `FUTURE_TYPE_NAME` existent) |
| 13 noms de builtins vector (`"splat"`, `"fma"`, `"shuffle"`…) | `.../vector_builtins/mod.rs:180-192` | **la table inverse existe** : `VectorOp::method_name()` dans `axle_hir` |

> **Le cas `vector_builtins` est le motif exact que cet audit dénonce** : la table
> `nom Axle → VectorOp` est écrite à la main dans sema (13 littéraux,
> `mod.rs:180-192`), et la table `VectorOp → nom Axle` est écrite dans `axle_hir`
> (`VectorOp::method_name()`). **La même bijection, écrite deux fois, dans les
> deux sens, dans deux crates.** Rien ne les tient en phase. Correctif : une
> seule table dans `axle_hir` avec `VectorOp::from_method_name(&str) -> Option<Self>`
> comme inverse — le précédent existe déjà à côté : `IntrinsicLowering::for_link_name`
> (`program/function.rs:82`) est exactement cette forme.

**Trois vocabulaires de types primitifs, orthographes divergentes :**

| Site | Vocabulaire |
|---|---|
| `hir_builder/types/names.rs:26-35` | `"i8"`…`"f64"` (10 entrées) |
| `hir_builder/passes/global_const_eval.rs:16-25` | **duplicat** de la précédente |
| `hir_builder/passes/global_const_eval.rs:83-153` | `"float"`, `"bool"`, `"char"`, `"string"`, **`"integer"`** — *troisième* orthographe, incompatible avec `"i32"` |

**Trois familles de labels stringly-typed** (une faute de frappe = erreur
runtime, pas erreur de compilation) :

| Site | Contenu | Cible |
|---|---|---|
| `hir_analyses/schedule.rs:48-437` | **27 labels d'analyses** + colonne `requires = &["tail_call","may_throw"]` croisant les mêmes strings | `enum AnalysisId` ⇒ `Schedule::try_new` vérifierait l'ordre **à la compilation** au lieu d'un `OrderError` runtime |
| `hir_passes/transforms_schedule.rs:85-217` | 14 labels de transforms | `enum TransformId` |
| `hir_builder/pipeline/checks_schedule.rs:64-131` | 18 labels de checks + `requires` | `enum CheckId` |

> Ces trois-là sont **le pendant exact de O-4** (§ Rendre le HIR optimisable) :
> l'ordonnanceur connaît les dépendances entre passes, mais par des chaînes. Un
> `enum AnalysisId` les rend vérifiables par le compilateur — et devient
> naturellement le même vocabulaire que `stamp.rs::PassId`. **Les deux enums
> devraient être le même enum.**

#### D.4 — Mangling et env

| Catégorie | Sites |
|---|---|
| Préfixes de temporaires inline | `safe$recv$` (`safe_nav.rs:59`) · `$mono` (`free_fn.rs:117`) · `__ret{}` (`walker_ops.rs:28`) · `tre.{}` ×2 (`self_tail_call/mod.rs:249,263`) · `"lambda_"` (`lambda.rs:253`, à moitié centralisé) · `__catch_tmp`/`__catch_exc`/`__spread_src`/`__concat_result`/`__owning_array_buf` (5 consts locales qui recodent `INTERNAL_PREFIX`) |
| **Incohérence réelle** | `format!("{}<{}>", cls, dims.join(","))` (`method_clone.rs:87`) vs `format!("{}<{}>", name, args.join(", "))` (`instantiate/mod.rs:340`) — **`","` vs `", "`** pour le même nom de classe monomorphisée |
| Variables d'env | `AXLE_REL_TRACE` (`relational/trace.rs:17`) · `AXLE_DEBUG_OWNERSHIP_FIXPOINT` (`flow/walk/branches.rs:16`) · `AXLE_DEBUG_INFO` (`binary/linker/flags.rs:24`) — `abi::libraries` porte déjà `AXLE_STDLIB`/`AXLE_RUNTIME`/`AXLE_LIB_DIR` ⇒ créer `abi::env` |
| Flags de linker | `/LIBPATH:`, `-L`, `-l`, `/out:`, `-B` (`binary/linker.rs:178,193,196,204,310`) alors que `linker/flags.rs` est le module SSOT et porte déjà 10 consts `/DEFAULTLIB:` |

### E. Messages d'erreur construits sur place

**32 sites**, dont **28 dans `axle_codegen_kernel`** — le crate qui **n'a aucun
module `msg`**. C'est le constat structurel, pas les 32 sites : `axle_codegen`
a `error/msg/` (9 fichiers) et `axle_sema` a `error/msg/` (18 fichiers), tous
deux taxonomiques et exemplaires ; **le kernel n'en a pas**, donc chaque
`IrError::Shape(...)` porte son littéral.

**Quatre familles, avec leurs doublons :**

| Famille | Sites | Problème |
|---|---|---|
| `"X on an already-terminated block"` | **6** (`builder/mod.rs:147,163,175` · `ops.rs:41,388` · `gep.rs:96,127`) | **`gep.rs:96` et `gep.rs:127` sont un duplicat exact** ⇒ `msg::terminated_block(op)` |
| φ vide / type de φ | **4** (`builder/mod.rs:204,209` · `phi_seal.rs:92,97`) | **même invariant, wording divergent** entre `mod.rs` et `phi_seal.rs` — exactement le motif que CONV-008 interdit |
| `alloca_in_entry` | 3 (`ops.rs:111,113,116`) | ⇒ `msg::alloca_entry_*` |
| `fat_ptr` / `overflow` / `struct_gep` | 4+4+2 | ⇒ familles `msg::*` |

Plus un **doublon inter-crates** : `axle_codegen_kernel/src/diamond.rs:79`
`"diamond branch produced a value without a live exit block"` est le doublon
sémantique de `axle_codegen::error::msg::exception::diamond_branch_without_exit()`.

**Le sous-inventaire le plus intéressant : les 113 tags de site `expect_*`.**
`expect_pointer(site)` / `expect_int(site)` prennent un `&'static str` libre, et
**deux conventions incompatibles coexistent** :

| Convention | Exemple | Message rendu |
|---|---|---|
| tag court | `expect_pointer("free")` (`alloc/free.rs:26`) | `expected pointer at free, got IntType` |
| phrase assertive | `expect_pointer("axle_join_begin returns a pointer")` (`join_resume.rs:118`) | `expected pointer at axle_join_begin returns a pointer, got IntType` |

Le second est agrammatical dans le message final. **Cible : un `enum ExpectSite`**
(ou des consts `SITE_*` dans `error/msg/invariants.rs`) au lieu d'un `&'static str`
libre — le compilateur garantit alors qu'un site nouveau est nommé, pas décrit.
Concentration : `expr/casts.rs` 13 sites, `concurrency/join_resume.rs` 16
littéraux, `ops/cmp.rs` et `ops/arith.rs` 6 chacun.

**Enfin, 5 messages de panic runtime hors SSOT.** `abi/mod.rs:106-129` détient
4 messages de panic (`ARRAY_ALLOC_*`, `REFCOUNT_*`) ; les 5 gardes de division
vivent dans `axle_codegen/src/hir_codegen/ops/guard_msg.rs:12-26`. **Ces chaînes
finissent dans le binaire produit** (globale `.str` → `axle_panic_msg`) : même
statut ABI que les 4 autres, rangement différent. ⇒ `abi::panic_msg::*`.

### F. Chaînes `else if` à convertir en `match` exclusif

**13 chaînes ≥ 3**, dont **8 discriminent sur un enum HIR unique** et sont
mécaniquement convertibles.

| # | Long. | Site | Discriminant | Verdict |
|---:|---:|---|---|---|
| 1 | **9** | `crates/2-sema/axle_sema/src/hir_analyses/relational/fault_lower/mod.rs:241-296` | `&mut s.kind : HirStmtKind` (`If`, `While`, `ForLoop`, `DoWhile`, `ForOf`, `TryCatch`, `TryResources`, `Synchronized`, `Block`, `Defer`) | **P0** — voir ci-dessous |
| 2 | **7** | `crates/2-sema/axle_sema/src/hir_analyses/relational/size_effect/derive.rs:101-131` | `&s.kind : HirStmtKind` (8 bras) | **P0** — même motif |
| 3 | 3 | `crates/2-sema/axle_sema/src/hir_passes/refcount_balance.rs:313-326` | `&expr.kind : HirExprKind` + 1 test de méthode | partiel |
| 6,7,10 | 3×3 | `relational/size_effect/mod.rs:225-231` · `relational/interproc_fault/mod.rs:310-316` · `relational/fault_lower/recognise.rs:85-91` | `HirType` → largeur en bits | **3 copies d'`int_bits`** |
| 8,9 | 2×3 | `relational/interproc_fault/mod.rs:291-302` · `relational/size_effect/mod.rs:186-197` | `HirType` → `Option<TypeId>` | **2 copies de `class_of`** |
| 11,12,13 | 3×3 | `relational/fault_lower/kill.rs:34-40,95-109` · `relational/interproc_fault/mod.rs:266-272` | `&e.kind : HirExprKind` (`Assign`, `Compound`, `IncDec`, `AddrOf`) | **#13 est un quasi-duplicat de #11** |
| 4,5 | 2×3 | `hir_builder/tables.rs:298-304` · `hir_builder/exports.rs:73-79` | cascade de lookups à **priorité** | pas un `match` — un `enum NameSpace` + table ordonnée |

> **Les chaînes n°1 et n°2 sont le vrai constat de la table F.** Elles font
> `if let … = &mut s.kind { … } else if let … = &mut s.kind { … }` **dix fois
> sur le même discriminant**. Un `HirStmtKind` ajouté tombe silencieusement dans
> le `else` final — et **`check_no_hir_stmt_walk_wildcard.sh` ne peut pas le
> voir**, parce qu'il cherche un wildcard dans un `match`, et qu'ici il n'y a pas
> de `match`. **La chaîne `else if let` est le contournement structurel du
> gate.** C'est le motif `check_no_burst_builder.sh` à nouveau : un gate écrit
> contre une forme syntaxique, et le code écrit dans une autre.
>
> **Correctif du gate** : `check_no_hir_stmt_walk_wildcard.sh` doit aussi
> rejeter ≥ 4 `if let HirStmtKind::` consécutifs hors d'un `impl HirVisit*`.
> Avec sa fixture rejetée **et** sa fixture acceptée.

**Et cinq des treize disparaissent en factorisant trois fonctions** : `int_bits`
existe en 3 copies et `class_of` en 2, entre `relational/interproc_fault`,
`relational/size_effect` et `relational/fault_lower`. Leur place est
`axle_hir::HirType::int_bits()` et `HirType::peel_class_id()` (qui **existe
déjà** — les deux copies de `class_of` le réimplémentent).

### G. Dossiers « fourre-tout »

**32 dossiers** ont ≥ 8 `.rs` à plat. **7 sont déjà taxonomiques et légitimes**
(les deux `error/msg/`, `optimization/metadata/`, `exceptions/`,
`vector_builtins/` ×2, `tests/core/`) — ce sont les modèles.

**Les 8 vraies dettes = 164 fichiers à plat, 24 % des 695 `.rs` du périmètre :**

| Dossier | N | Arborescence cible (taxonomie du langage compilé, CONV-018) |
|---|---:|---|
| `crates/2-sema/axle_sema/src/hir_analyses/` | **41** | `effects/` (may_throw, purity, nofree, call_effects, call_graph, arena_usage) · `calls/` (tail_call, tail_expr, inline_decision, cold_fn, template_body, intrinsic_lowering) · `oop/` (rtti_layout, subclass_closure, trait_vtables, trait_impl_closure, trait_box_synth, ctor_init) · `memory/` (address_taken, zero_init, shared_weak_usage, returns_owned_string, buf_count, len_source) · `loops/` (loop_shape, loop_invariant_divisor, trip_count, mul_induction) · `numeric/` (scalar_signedness, nonneg_params, positive_range, bounds_dom, div_guard, assume_utility) · `abi/` (param_abi_attrs, param_ref_attrs, load_abi_attrs, main_signature) · `hashing/` — `mod.rs` + `schedule.rs` restent à plat |
| `.../hir_analyses/relational/` | **27** | `cfg/` · `domain/` (terms, units, nonneg, positivity, place_inv, decompose, size_ctx) · `invariant/` · `stamp/` (accessor_stamp, record, seed, extract) · `effects/` (consume, external_write, field_mutation, grow, fault_summary) — les 3 sous-dossiers existants (`fault_lower/`, `interproc_fault/`, `size_effect/`) restent |
| `.../hir_builder/expr/dispatch/calls/` | **20** | `receiver/` · `traits/` · `concurrency/` (async_call, task_methods) · `memory/` (shared_call, weak_call) · `functions/` · `aggregates/` — `vector_builtins/` existe déjà |
| `crates/3-codegen/axle_codegen/src/hir_codegen/expr/` | **18** | `calls/` (calls, args, super_call, fn_value, trait_dispatch) · `control/` (control, diamond, logic, match_expr, match_enum) · `values/` (numeric, strings, range_value) |
| `.../axle_sema/src/hir_checks/` | **15** | `concurrency/` · `oop/` · `exceptions/` · `flow/` · `closures/` — `ownership/` existe |
| `.../axle_sema/src/hir_passes/` | **15** | `folding/` (const_fold, peephole, abs_idiom, strength_reduce) · `memory/` (refcount_balance, param_rc_convention, addr_taken, materialize_temps) · `types/` (return_widening, safe_field_narrow, prim_bound_dispatch) |
| `.../axle_codegen/src/hir_codegen/ctx/` | **15** | `cache/` (cache_api, cache_api_array_spill, cache_keys, block_caches) · `resolve/` · `cleanup/` · `target/` — recoupe **directement** le P3 du ledger (`BlockScopedCache`, `rotate_for_new_block` énumérant 9 champs à la main) |
| `crates/3-codegen/axle_codegen_kernel/src/` | **13** | `ir/` (globals, intrinsics, metadata, attributes, native_ir) · `types/` (layout, builtins) · `target/` (link, target) · `opt/` (strength_reduce, diamond) · `support/` (dense_map) |

**Deux notes de placement, hors des huit :**

- `crates/3-codegen/axle_codegen/src/labels.rs` fait **1 061 lignes de
  production / 67 kio**, dont 592 `pub const &str` répartis en ~15 sous-domaines
  juxtaposés. Il est allowlisté et sa justification tient, mais un `labels/`
  (`labels/mem.rs`, `labels/loops.rs`, `labels/exceptions.rs`,
  `labels/refcount.rs`, `labels/vector.rs`, `labels/tbaa.rs`) rendrait la table
  navigable — et c'est le fichier que tout ajout de lowerer doit ouvrir.
- `.../axle_codegen/src/hir_codegen/ops/` : **4 des 9 fichiers portent sur la
  division** (`const_div`, `magic_div`, `guard_msg`, `vector_div_guard`) ⇒ un
  `ops/div/`. C'est aussi exactement le périmètre de l'enum **T-01 `DivGuard`** —
  le regroupement et la migration du fait sont le même geste.
- `.../axle_sema/src/hir_builder/stmt/misc.rs` : le seul nom **non taxonomique**
  du périmètre. « misc » est l'aveu d'un fourre-tout à l'échelle du fichier.

**`axle_sema_kernel` (22 fichiers, 0 dossier ≥ 8) est le seul des 4 crates déjà
conforme** — et c'est aussi celui qui n'a aucun wildcard de domaine (table C) et
aucun panic (table B). La corrélation n'est pas fortuite : c'est le crate qui ne
connaît pas le HIR.

### Ce que les tables D–G disent ensemble

Trois gates ont un **trou de périmètre ou de forme** mesuré :

| Gate | Trou | Correctif |
|---|---|---|
| `check_no_inline_ll_label.sh` | ne scanne pas `axle_codegen_kernel/src` ; ne voit que `format!(` | étendre le `TARGET_DIR` ; ajouter les littéraux directs passés à `build_*` / `append_basic_block` |
| `check_no_format_in_diag.sh` | ne voit que les `format!` multi-lignes | ajouter les littéraux directs dans `IrError::Shape(...)` / `unsupported(...)` |
| `check_no_hir_stmt_walk_wildcard.sh` | ne voit pas la chaîne `else if let HirStmtKind::` (pas de `match`, donc pas de wildcard) | rejeter ≥ 4 `if let HirStmtKind::` consécutifs hors `impl HirVisit*` |

**Chaque correctif de gate vient avec sa fixture rejetée ET sa fixture acceptée,
câblée dans `test_watchdogs.sh`.** Un gate élargi sans fixture est un gate dont
on ne saura pas s'il regarde la bonne forme — c'est la leçon exacte des 68
violations qu'a laissé passer `check_no_burst_builder.sh`.

---

## Dépendances & couches

### Le graphe réel, mesuré

Lu depuis les `Cargo.toml` (section `[dependencies]`, entrées `axle_*` seules) :

```
                       ┌─────────────────────────────────────────┐
   L4  DRIVERS         │ axle_cli · axle_lsp · axle_bench ·       │
                       │ axle_doc · axle_mcp                     │
                       └──────────────────┬──────────────────────┘
                                          │
   ─────────────────────────────────────  ▼  ────────────────────────────────

   L3  BACK-END      axle_codegen ─────────┬──────────┬────────────┐
                          │                │          │            │
                          ▼                │          │            │
                    axle_codegen_kernel    │          │            │
                          │                │          │            │
                          │                ▼          ▼            ▼
   ─────────────────────  │  ───────  axle_hir   axle_diagnostics  │  ─────
                          │             ▲  ▲  ▲                    │
   L2  FRONT-END          │             │  │  │                    │
                          │   axle_sema ┘  │  └── axle_parser ── axle_lexer
                          │      │  │      │            │
                          │      │  │      │            ▼
   ─────────────────────  │  ────│──│──────│────── axle_ast  ────────────────
                          │      │  │      │            │
   L1  DATA / CORE        │      │  │      └────────────┤  ◀── ⚠ ARÊTE
                          │      │  │                   │      LATÉRALE
                          │      │  ▼                   ▼
                          └──────┴──────────────▶ axle_common
   ─────────────────────         │                      ▲
                                 ▼                      │
   L0  KERNEL              axle_sema_kernel ────────────┘
                                 ▲
                                 │  ◀── ⚠ ARÊTE MONTANTE APPARENTE
                                 │      (axle_hir → axle_sema_kernel)
                            axle_hir
```

**Légende**
`A ──▶ B` : A dépend de B (l'arête pointe **vers le bas** = conforme).
`⚠ ARÊTE LATÉRALE` : dépendance entre deux crates de la **même** couche.
`⚠ ARÊTE MONTANTE APPARENTE` : une arête qui *semble* remonter, et ne remonte pas.

### Verdict : zéro violation de couche, deux arêtes à documenter

| Arête | Couches | Verdict |
|---|---|---|
| `axle_hir` → `axle_sema_kernel` | **L1 → L0** | **CONFORME.** L0 est *sous* L1 dans la pyramide (`ARCHITECTURE.md`). L'arête est nécessaire : `HirProgram::nonneg_values` porte un `Interval` et `call_interface_facts` un `Dbc`, deux types de domaine kernel. Elle est **justifiée explicitement** (`lib.rs:124-129`) : le re-export via `axle_hir` évite qu'`axle_codegen` prenne une dépendance directe sur `axle_sema_kernel` — un SSOT de type partagé. `check_l0_purity.sh` vérifie la direction inverse (le kernel ne connaît pas le HIR) et passe. |
| `axle_hir` → `axle_ast` | **L1 → L1** | **CONFORME mais indésirable.** Elle existe pour **exactement deux symboles** : `axle_ast::Mutability` (`stmt/payloads.rs:10`) et `axle_ast::SELF_RECEIVER_NAME` (`naming.rs:125`). Voir ci-dessous. |
| `axle_sema` → `axle_ast` | L2 → L1 | conforme (sema lit l'AST) |
| `axle_parser` → `axle_lexer` | L2 → L2 | conforme (chaîne du front-end) |
| `axle_codegen` → `axle_codegen_kernel` | L3 → L0 | conforme |
| `axle_codegen` → `axle_sema` | — | **inexistante** ✅ — la séparation la plus importante du dépôt tient |

### L'arête `axle_hir → axle_ast` est deux fois inutile

1. **`Mutability`.** `axle_ast/src/declaration/variable.rs:11` fait
   `pub use axle_common::lang::{Mutability, OwnershipKind};` — le type est
   **déjà** dans `axle_common`. `axle_hir/src/stmt/payloads.rs:10` importe
   `axle_ast::Mutability`, c'est-à-dire un re-export d'`axle_common`, en passant
   par un crate frère. Changer l'import en `axle_common::lang::Mutability` est
   une ligne, à ABI identique (c'est le même type).
   Corroboration : `HirParameter::ownership` (`program/binding.rs:108`) importe
   déjà `axle_common::OwnershipKind` — le jumeau du même module. **Deux imports
   du même module, par deux chemins différents.**

2. **`SELF_RECEIVER_NAME`.** `axle_ast/src/declaration/function.rs:14` définit
   `pub const SELF_RECEIVER_NAME: &str = "self";` et `axle_hir/src/naming.rs:125`
   le re-exporte en `SELF_PARAM_NAME`. La justification écrite est « the parser
   owns the spelling ». Mais **le nom du receveur est un fait ABI partagé par
   l'AST, le HIR, sema et codegen** — exactement ce que `axle_common::abi` porte
   déjà pour `fn_name::MAIN`. Sa place est
   `axle_common::abi::fn_name::SELF_RECEIVER`, et les deux crates L1 le lisent
   de là.

**Une fois ces deux imports repointés, `axle_hir` n'a plus aucune dépendance sur
`axle_ast`** — et la ligne `axle_ast.workspace = true` de
`crates/0-base/axle_hir/Cargo.toml:11` disparaît. Gain : `axle_hir` devient
compilable et testable sans l'AST, ce qui est exactement ce que la doctrine L1
promet (« pure data »), et le graphe L1 devient un arbre au lieu d'un DAG.

**Ce que ça n'est pas.** Ce n'est pas un bug — `check_layers.sh` ne l'interdit
pas et ne devrait pas (deux crates L1 peuvent légitimement se référencer).
C'est une **dette de placement** : deux constantes au mauvais étage, dont le
déplacement supprime une arête entière.

### Ce qu'un crate connaît et ne devrait pas

| Crate | Connaissance indue | Preuve | Correctif |
|---|---|---|---|
| `axle_codegen` | **classifie `HirType` lui-même** au lieu de lire un stamp | `hir_codegen/concurrency/coro_create.rs:193-196` — `match peeled { HirType::String => …, HirType::HeapShared(_) => …, HirType::HeapOwned(_) => …, _ => ASYNC_RESULT_DROP_NONE }` avec un **wildcard** sur un enum de domaine | F-08 `AsyncResultDrop` (T-07) |
| `axle_codegen` | **dérive l'ABI du `self` d'un suffixe de nom** | `functions/declare.rs:132` `abi_param_slice`, gardé par `debug_assert_eq!` dans `bind_params.rs:34` — **rien en release** | F-07 `SelfAbiKind` (T-06) |
| `axle_codegen` | **classifie la nullabilité d'un pointeur** | `alloc/refcount/mod.rs:169,255` + `transitions.rs:139` `PointerNullability::of` | F-09 (T-09) |
| `axle_codegen` | **recalcule l'index physique d'un champ** | 10 sites (ledger P2) | F-01 |
| `axle_codegen` | **dérive une taille scalaire en imprimant le type LLVM en string** | `aggregates/array/alloc.rs:374` `static_size_bytes` compare `print_to_string()` à `"float"`/`"double"` alors que `HirType::storage_size_bytes()` existe ; un test dédié (`fill.rs:199`) n'existe que pour empêcher les deux tables de diverger | F-32 |
| `axle_sema` | **compare un nom de fonction à un littéral `"main"`** | `hir_analyses/relational/interproc_fault/mod.rs:190` : `program.iter_user_functions().any(\|f\| f.name == "main")` | voir ci-dessous |

### Deux sites de `is_program_entry()` ont survécu

Le ledger annonce `HirFunction::is_program_entry()` posé aux **8 sites**. Il en
reste **deux**, et ils sont pires que les huit autres :

```
crates/2-sema/axle_sema/src/hir_analyses/relational/interproc_fault/mod.rs:190
    let has_main = program.iter_user_functions().any(|f| f.name == "main");

crates/2-sema/axle_sema/src/hir_checks/main_present.rs:22
    ... f.name != "main" ...
```

Aucun des deux n'utilise même `axle_common::abi::fn_name::MAIN` — ce sont des
**littéraux inline**, donc une violation CONV-005 en plus de la duplication de
dérivation. Le fait que `"main"` dispose à la fois d'une **constante ABI** et
d'une **méthode créée exprès pour supprimer ces comparaisons** et qu'il en
reste deux est le résumé de tout ce rapport : une SSOT que deux sites
contournent n'est plus une SSOT.

Leurs pannes divergent, ce qui explique qu'aucun test ne les attrape :

| Site | Panne si la convention change | Détectable ? |
|---|---|---|
| `interproc_fault/mod.rs:190` | `is_closed_world` → `false` : **tout** le raisonnement interprocédural relationnel se désactive | non — un fait conservateur de plus ne rougit rien |
| `main_present.rs:22` | le check « un `main` existe » ne trouve plus le point d'entrée ⇒ **faux positif** de diagnostic | oui — un sample `compile_pass` rougirait |

**Correctif : `.any(HirFunction::is_program_entry)` et `!f.is_program_entry()`.**
Deux lignes.

### Deux commentaires justifient un mécanisme mort

CLAUDE.md : « *A justification that names a mechanism dies with it. When you
remove a mechanism, grep for the comments that justified working around it.* »

| Site | Ce qu'il affirme | Réalité |
|---|---|---|
| `crates/3-codegen/axle_codegen/src/hir_codegen/functions/main_prologue.rs:20` | « The prologue is emitted only when `f.name == "main"` » | le code appelle `is_program_entry()` ; le commentaire décrit la comparaison supprimée |
| `crates/3-codegen/axle_codegen/src/hir_codegen/functions/return_policy.rs:58` | « no need to re-check `f.name == "main"` » | idem |
| `crates/0-base/axle_hir/src/analysis.rs:6` | « Each result is produced by the matching sema analysis (`purity`, `termination`, `loop_shape`, …) » | `LoopShapeInfo` a été **supprimé** (commit `ed6090454`) ; le module ne définit plus que `MemoryEffect`, `PurityInfo`, `TerminationInfo` |
| `.claude/docs/sema/analyses/shape.md:61` | « `axle_hir::analysis::LoopShapeInfo` exists as a placeholder struct but is not populated » | **le type n'existe plus.** Violation CONV-036 : « file references point to existing targets » |

Ces quatre-là sont le résidu direct de la phase P1 déjà livrée — à nettoyer
dans la même vague que la suite, pas plus tard.

---

## Plan algorithmique

L'arbre d'appel d'**une** migration de fait, du champ nu vers `Stamped<T>` sur
le nœud. Chaque cas est traité — c'est la procédure à appliquer 30 fois, pas
une esquisse.

```
migrer_fait(F)
│
├─ 1. QUALIFIER
│  ├─ 1a. Le fait est-il calculable sans passe ?          → MÉTHODE, STOP.
│  │       (test : un chemin froid l'interroge-t-il ?
│  │        grep le consommateur dans un `#[cfg(test)]` ou dans axle_lsp)
│  ├─ 1b. Le fait est-il lu, pas dérivé ?                 → CHAMP NU, STOP.
│  └─ 1c. Sinon → DÉRIVÉ. Continuer.
│
├─ 2. LOCALISER LE PORTEUR
│  ├─ 2a. Le fait est-il par NŒUD ?
│  │   ├─ le nœud existe-t-il déjà ? (HirIndexExpr, HirCallExpr, …)
│  │   │   ├─ OUI  → champ sur ce nœud.
│  │   │   └─ NON  → le fait est sur une VARIANTE nue de HirExprKind
│  │   │             ⇒ créer d'abord le payload struct (précédent :
│  │   │               ArrayRepeat devrait être HirArrayRepeat).
│  │   └─ le nœud SURVIT-IL aux transformations ?
│  │       ├─ OUI (le champ voyage avec le clone)   → OK.
│  │       └─ NON (le nœud est supprimé/remplacé)   → cf. 5c.
│  ├─ 2b. Par FONCTION ?      → champ sur HirFunction (FunctionId est stable).
│  ├─ 2c. Par TYPE / CLASSE ? → champ sur HirTypeDef::Class.
│  ├─ 2d. Par LOCAL ?         → champ sur HirLocal.
│  │       ⚠ PIÈGE : `f.locals` A DES TROUS (les inductions for-of n'ont
│  │         pas de HirLocal). Si le fait concerne une induction, il DOIT
│  │         rester un HashSet<LocalId> sur HirFunction — c'est exactement
│  │         la justification écrite de `nonneg_locals` (function.rs:272-275).
│  └─ 2e. Par PROGRAMME (fermeture transitive, résumé interproc) ?
│          → reste sur HirProgram. Légitime : subclass_closure,
│            trait_impl_closure, trait_vtables, class_invariants,
│            fn_entry_facts, fn_exit_summaries.
│
├─ 3. CHOISIR LE TYPE
│  ├─ 3a. bool → est-ce sémantique ? (CONV-015)
│  │   ├─ OUI → enum à deux variantes nommées.
│  │   └─ NON (un vrai prédicat interne) → bool.
│  ├─ 3b. Deux+ champs orthogonaux décrivant UNE décision ?
│  │       → un enum unique dont les combinaisons invalides
│  │         sont inconstructibles. (T-01, T-04, T-05.)
│  ├─ 3c. Un HashMap<K, bool> ?  → enum sur K. Toujours.
│  ├─ 3d. Un HashSet<K> NÉGATIF ? → enum à défaut explicite.
│  │       (tagless_classes, assume_suppressed : le défaut « pas dedans »
│  │        se lit à l'envers du sens de la variable.)
│  └─ 3e. Enveloppe → Stamped<T> si dérivé (cf. 1c), nu sinon.
│
├─ 4. DÉCLARER LA PROVENANCE
│  ├─ 4a. Ajouter le PassId manquant à stamp.rs::PassId, s'il n'existe pas.
│  │       Contrainte : « one variant per WRITER, not per pass » (stamp.rs:43).
│  ├─ 4b. Ajouter les Reason manquants à stamp.rs::Reason, groupés par
│  │       famille de fait (le commentaire de section, pas un préfixe).
│  ├─ 4c. Pour CHAQUE Reason, décider son GROUPE D'INVALIDATION (O-1) :
│  │       NodeNumbering | ControlFlow | BindingIdentity | Layout | Nothing.
│  │       ⚠ C'est CE choix qui rend l'invalidation sélective possible.
│  │         Le sauter = repayer toute la migration plus tard.
│  └─ 4d. Le défaut : Stamped::conservative(valeur_conservatrice).
│          Écrire dans la doc du champ « which way conservative runs » :
│          la panne PROTÉGÉE et la panne OUVERTE. (Précédent :
│          assume_suppressed, program/mod.rs:276-286.)
│
├─ 5. CÂBLER
│  ├─ 5a. ÉCRIVAIN — remplacer `program.table.insert(id, v)` par
│  │       `node.champ.refine(v, PassId::X, Reason::Y)`.
│  │       ⚠ Si la passe écrit via HirVisitMut, le nœud est accessible.
│  │         Si elle écrit depuis un index de nœuds, elle doit devenir
│  │         un HirVisitMut. C'est le vrai coût de la migration.
│  ├─ 5b. LECTEURS — remplacer `program.table.contains(&e.id)` par
│  │       `*node.champ` (Deref) ou `node.champ.value`.
│  │       Compter les sites AVANT : grep du nom de la table.
│  ├─ 5c. NŒUDS SUPPRIMÉS PAR UNE PASSE — si la passe qui écrit tourne
│  │       AVANT une passe qui remplace le nœud (peephole, CSE, DCE,
│  │       inline_trivial), vérifier que le remplacement transporte le
│  │       champ. Sinon : re-stamper après, ou déplacer la passe.
│  ├─ 5d. SÉRIALISATION — le nœud voyage-t-il dans stdlib_meta.bin ?
│  │       ├─ NON  → rien à faire.
│  │       ├─ OUI et le fait est body-scopé / renuméroté
│  │       │        → #[serde(skip)] + commentaire disant POURQUOI
│  │       │          (précédents : accessor, nonneg_locals, supersedes).
│  │       └─ OUI et le fait est portable
│  │                → #[serde(default)] + bump CURRENT_SCHEMA_VERSION.
│  │                  ⚠ REGROUPER par vague : un bump par phase, pas par champ.
│  ├─ 5e. AnalysesRun — retirer le bit si le Stamped le rend redondant
│  │       (by == Lowering ⇒ la passe n'a pas tourné). Sinon le garder.
│  └─ 5f. --emit=hir — ajouter la ligne de provenance dans
│          axle_sema/src/pretty/hir_dump/ via Stamped::provenance().
│          C'est le LIVRABLE de la migration, pas un extra.
│
├─ 6. PROUVER
│  ├─ 6a. Test unitaire du défaut : le champ non stampé vaut la valeur
│  │       CONSERVATRICE. (Précédent : les 8 tests de
│  │       expr/signedness.rs:161-241, qui verrouillent chaque défaut.)
│  ├─ 6b. Test de la provenance : refine() déplace by+why avec la valeur.
│  ├─ 6c. Sample END-TO-END qui TOURNE et dont le CODE DE SORTIE change
│  │       si le fait est faux. Pas un compte de lignes d'IR.
│  │       ⚠ CLAUDE.md : « A test must be shown to fail without the fix. »
│  │         Vérifier en inversant le stamp à la main que le sample rougit.
│  └─ 6d. Si le fait remplace une table HirNodeId : un sample qui passe
│          par inline_trivial ou une instanciation générique — c'est LÀ
│          que la table orpheline se manifestait.
│
└─ 7. FERMER
   ├─ 7a. Supprimer le champ HirProgram remplacé. Le compilateur trouve
   │       les lecteurs restants.
   ├─ 7b. grep les COMMENTAIRES qui justifiaient le contournement.
   │       (CLAUDE.md : « a justification that names a mechanism dies
   │        with it ».) Ex. les 4 sites listés en § Dépendances.
   ├─ 7c. Mettre à jour .claude/docs/sema/analyses/lowering-stamps.md
   │       DANS LE MÊME COMMIT (CONV-035).
   └─ 7d. Si le fait était re-dérivé en codegen : la fixture du watchdog
           check_no_hirtype_classifier_in_codegen.sh (à créer) doit
           REJETER l'ancienne forme et ACCEPTER la nouvelle.
```

### Les six cas particuliers, traités

| Cas | Réponse |
|---|---|
| **Le fait concerne une induction `for-of`** (pas de `HirLocal`) | Reste un `HashSet<LocalId>` sur `HirFunction`. Le trou dans `f.locals` est structurel (`function.rs:248-252`), pas réparable par un champ. `nonneg_locals` est le précédent et sa justification est déjà écrite. |
| **Le fait est un ensemble négatif** (`tagless_classes`, `assume_suppressed`) | L'enum doit rendre le défaut explicite (`RttiLayout::Tagged`, `ProvenRange::Unknown`) — et surtout **le sens de lecture ne doit plus s'inverser** : aujourd'hui « présent dans `tagless_classes` » ⇒ « PAS d'en-tête », un double négatif que chaque lecteur doit retenir. |
| **Deux passes écrivent le même struct** (`ParamAbiAttrs`) | `Stamped<T>` **par attribut**, pas par struct. `refine()` rend l'écrasement visible dans le dump. Coût : 6 × 2 octets par paramètre — négligeable devant un `HirParameter` qui porte déjà un `String` et un `HirType`. |
| **Le fait est un `Interval` (lourd)** | Ne pas le mettre sur chaque `HirExpr`. Le mettre **uniquement aux deux positions que codegen lit** : les arguments de `HirCallExpr` et les opérandes de `Div`/`Mod` (documenté `program/mod.rs:245-253`). Soit `Option<Box<Stamped<ProvenRange>>>` sur `HirCallExpr::args`, soit un champ sur `HirArithBinary`. |
| **Le fait est consommé par une passe sema, jamais par codegen** | Le migrer quand même si son porteur est une table `HirNodeId` (`call_interface_facts`). Le laisser sur le programme si son porteur est `FunctionId` / `TypeId` **et** que c'est une fermeture transitive. |
| **La migration casse `stdlib_meta.bin`** | Regrouper. Un `CURRENT_SCHEMA_VERSION` par phase, jamais par champ. Rappel du tripwire CLAUDE.md : « a new serialisable HIR field needs `#[serde(default)]` or `stdlib_meta.bin` breaks », et `stdlib_metadata()` **panique** sur un blob invalide. |

---

## Ordre de bataille

Sept phases. Chaque phase est **verte** (fmt + clippy + `cargo test --workspace
-j 2` + 30 watchdogs + `test_watchdogs.sh` + le corpus d'intégration) avant la
suivante. Aucune phase ne dépend d'une phase ultérieure.

### Phase 0 — Le nettoyage à coût nul (½ journée, **P0**)

Rien de structurel ; ce sont les résidus de la phase P1 déjà livrée. À faire
d'abord parce que chaque item est une ligne et que les laisser traîner rend
tout diff ultérieur illisible.

| # | Action | Chemin |
|---:|---|---|
| 0.1 | retirer l'`unused import: fn_name` (le ledger le nomme comme « première chose à faire ») | `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/call_conv.rs:30` |
| 0.2a | **9ᵉ site de `is_program_entry()`** : `.any(\|f\| f.name == "main")` → `.any(HirFunction::is_program_entry)` | `crates/2-sema/axle_sema/src/hir_analyses/relational/interproc_fault/mod.rs:190` |
| 0.2b | **10ᵉ site** : `f.name != "main"` → `!f.is_program_entry()` | `crates/2-sema/axle_sema/src/hir_checks/main_present.rs:22` |
| 0.3 | supprimer les 2 commentaires qui décrivent la comparaison `f.name == "main"` disparue | `.../functions/main_prologue.rs:20`, `.../functions/return_policy.rs:58` |
| 0.4 | retirer `loop_shape` du module-doc (il ne définit plus de `LoopShapeInfo`) | `crates/0-base/axle_hir/src/analysis.rs:6` |
| 0.5 | **corriger la doc qui référence un type supprimé** (CONV-036) | `.claude/docs/sema/analyses/shape.md:61` |
| 0.6 | retirer l'entrée d'allowlist morte (`escape/collector.rs`, fichier supprimé) | `tools/watchdogs/check_file_lengths.sh` |
| 0.7 | `axle_hir` → repointer `Mutability` sur `axle_common::lang` | `crates/0-base/axle_hir/src/stmt/payloads.rs:10` |
| 0.8 | déplacer `SELF_RECEIVER_NAME` en `axle_common::abi::fn_name::SELF_RECEIVER`, le lire depuis `axle_ast` **et** `axle_hir` | `axle_ast/src/declaration/function.rs:14`, `axle_hir/src/naming.rs:125` |
| 0.9 | **supprimer `axle_ast` des dépendances d'`axle_hir`** (rendu possible par 0.7+0.8) | `crates/0-base/axle_hir/Cargo.toml:11` |

**Porte de sortie** : `cargo tree -p axle_hir` ne montre plus `axle_ast`.

### Phase 1 — Trancher `ExprFamily` (½ journée, **P1**)

Une décision, pas un chantier. `ExprFamily` a **zéro consommateur** et coûte une
friction à chaque variante `HirExprKind` ajoutée.

- **Option A** — le supprimer (`expr/family.rs`, le re-export `lib.rs:80`).
- **Option B** — le câbler : `HirExprKind::family()` devient le socle des cinq
  projections `expr/project.rs` (qui, elles, sont utilisées 85 fois par sema),
  et les passes qui matchent 60 variantes pour en distinguer 4 familles passent
  par lui.

**Recommandation : B**, mais **seulement si la phase 6 (les 66 `_ => {}`) est
engagée**. Sinon A — un type documenté comme le chemin canonique et emprunté
par personne est pire qu'un type absent.

### Phase 2 — Les cinq tables `HirNodeId` de correction (2-3 jours, **P0**)

Dans **cet** ordre (justifié § Tables latérales fragiles) :

1. `call_site_unwind_cleanups` → `HirCallExpr::unwind_cleanups: Vec<HirStmt>`
   — pas d'enum à concevoir, panne = fuite observable par le corpus.
2. `inlined_ctor_sites` → `HirAllocation::ctor: CtorDisposition` (**T-14**).
3. `div_guard_safe` **+** `loop_invariant_divisors` → `HirArithBinary::guard:
   Stamped<DivGuard>` (**T-01**), **ensemble**.
4. `tail_call_sites` → supprimé (le champ `CallEffect::tail_position` est déjà
   le seul lecteur ; `tail_call` écrit directement le champ).
5. `discharged_faults` → `HirCallExpr::fault: Stamped<CallFaultDisposition>`
   (**T-02**) — après que `may_throw` soit lisible depuis `HirFunction` seul.

**Porte de sortie** : cinq champs de `HirProgram` supprimés ; un sample par
migration qui **tourne** et dont le code de sortie change si le fait est faux
(6c/6d du plan) ; un sample qui traverse `inline_trivial`.

### Phase 3 — Les faits que codegen re-dérive (3-4 jours, **P0**)

Le P2 du ledger, dans l'ordre de gravité :

| # | Fait | Enum |
|---:|---|---|
| 3.1 | `self_abi` (dérivé d'un **suffixe de nom** + `debug_assert` ⇒ rien en release) | **T-06** `SelfAbiKind` |
| 3.2 | `async_result_drop` (wildcard `_ => ASYNC_RESULT_DROP_NONE` ⇒ fuite) | **T-07** `AsyncResultDrop` |
| 3.3 | `phys_index` (10 sites) | F-01 |
| 3.4 | `static_size_bytes` via `print_to_string()` → `HirType::storage_size_bytes()` | F-32 |
| 3.5 | `EmitState::current_fn_uses_arena` → `cg.hir.functions[fid].uses_arena` (CONV-004) | F-33 |
| 3.6 | `nullability` sur `RefcountInc`/`Dec` | **T-09** `PointerNullability` |
| 3.7 | `atomicity` sur `Capture` / `OwnedEnvField` | F-10 |
| 3.8 | `stdlib_exception_name` sur `HirThrowStmt` | F-11 |
| 3.9 | `dispatch` sur `HirCallTarget::VectorBuiltin` | **T-08** `VectorDispatch` |
| 3.10 | `descendants` sur `HirTypeDef::Class` | F-13 |

**Porte de sortie** : le watchdog
`tools/watchdogs/check_no_hirtype_classifier_in_codegen.sh` — interdisant
`fn(&HirType) -> …` dans `axle_codegen` — **avec sa fixture rejetée ET sa
fixture acceptée**, câblé dans `test_watchdogs.sh`. Écrire le gate contre la
forme **formatée** de ce qu'il interdit (le précédent
`check_no_burst_builder.sh` : 68 violations invisibles parce que rustfmt coupe
la chaîne sur trois lignes).

### Phase 4 — `Stamped<T>`, vague 1 (3-5 jours, **P0**)

Les 13 faits de la vague 1 (§ Doctrine). Un `CURRENT_SCHEMA_VERSION` bump, un
seul, en fin de phase.

**Le livrable n'est pas les champs — c'est le dump.** Un `--emit=hir` qui
montre la provenance de `check`, `len_source`, `static_buf_count`,
`RefcountAtomicity` et `ParamAbiAttrs`. Sans ça, la phase n'a rien produit
d'observable et sera rationalisée comme du bruit.

### Phase 5 — Les six `HashSet<TypeId>` vers `HirTypeDef::Class` (2 jours, **P1**)

`ClassOrigin` + `RttiLayout` + `ZeroInitPolicy` + `DtorOrigin` (**T-03**), plus
`elem_ownership` sur `HirField` (F-19). Six champs de `HirProgram` supprimés.
Gain secondaire : `HirTypeDef::Class` devient le lieu unique de « ce qu'est
cette classe », donc les 42 wildcards `_ =>` sur `HirTypeDef` deviennent
justifiables ou supprimables un par un.

### Phase 6 — L'infrastructure d'optimisation HIR (4-6 jours, **P1**)

Ce que l'utilisateur a demandé. Ne peut pas venir avant la phase 4 (l'invalidation
sélective a besoin des `Reason`).

| # | Action | Réf. |
|---:|---|---|
| 6.1 | `HirNodeId(0)` devient sentinelle (`next_node_id` démarre à 1) | O-2.1 |
| 6.2 | `next_node_id` privatisé derrière `alloc_node_id()` / `node_id_watermark()` | O-2.2 |
| 6.3 | `refresh_subtree_ids` retourne la carte `ancien → nouveau` | O-2.3 |
| 6.4 | `enum Invalidates` + `fn invalidate(&mut HirProgram, Invalidates)` | O-1 |
| 6.5 | `trait HirExprRewrite` avec `fn invalidates(&self) -> Invalidates` obligatoire | O-3 |
| 6.6 | découper `program/queries.rs` (449 l., une sous le cap) | table A |
| 6.7 | les 4 fichiers à justification d'allowlist dépassée | table A |

**Porte de sortie** : une passe d'optimisation HIR **existante** (`peephole`,
`cse`, ou `strength_reduce`) réécrite via `HirExprRewrite` — la preuve que
l'API tient.

### Phase 6bis — Réparer les trois gates troués (1 jour, **P1**)

Indépendante des autres phases, à faire **tôt** : chaque jour où un gate regarde
la mauvaise forme est un jour où le code dérive sans signal.

| # | Gate | Correctif | Fixtures |
|---:|---|---|---|
| 6b.1 | `check_no_inline_ll_label.sh` | étendre `TARGET_DIR` à `axle_codegen_kernel/src` ; voir les littéraux **directs** passés à `build_*` / `append_basic_block`, pas seulement `format!(` | rejetée : `builder.build_int_mul(a, b, "mulhi.prod")` — accepte : `labels::LL_MULHI_PROD` |
| 6b.2 | `check_no_format_in_diag.sh` | voir les littéraux directs dans `IrError::Shape(...)` / `unsupported(...)` / `internal_err(...)` | rejetée : `IrError::Shape("ret on an already-terminated block")` — accepte : `msg::terminated_block(Op::Ret)` |
| 6b.3 | `check_no_hir_stmt_walk_wildcard.sh` | rejeter **≥ 4 `if let HirStmtKind::` consécutifs** hors d'un `impl HirVisit*` — la chaîne `else if let` contourne le gate par construction (pas de `match`, donc pas de wildcard à trouver) | rejetée : la chaîne de 9 de `fault_lower/mod.rs:241-296` — accepte : un `match &mut s.kind` exhaustif |
| 6b.4 | `check_no_inline_abi_symbol.sh` | ajouter les symboles libm et les kinds LLVM (`"align"`, `"dereferenceable"`, `"branch_weights"`, `"llvm.loop"`) | rejetée / acceptée |

**Chaque gate modifié rejoue `test_watchdogs.sh`.** Rappel : « a gate nobody has
watched fail proves nothing » — et le précédent `check_no_burst_builder.sh` (68
violations invisibles pendant des mois, parce que rustfmt coupait la chaîne sur
trois lignes) est exactement le motif que 6b.1 et 6b.3 reproduisent.

### Phase 7 — L'hygiène de fond (continu, **P2**)

| # | Action | Réf. |
|---:|---|---|
| 7.1 | `hir_passes/mod.rs:58` : le `.expect("LocalId u32 space exhausted…")` devient un `SemanticError` typé — c'est la **seule** violation CONV-022 des 4 crates, et elle est atteignable par une entrée utilisateur | table B |
| 7.2 | **Une seule table `nom Axle ↔ VectorOp`** : `VectorOp::from_method_name()` dans `axle_hir`, sur le modèle d'`IntrinsicLowering::for_link_name` (`program/function.rs:82`). Supprime 13 littéraux et la bijection écrite deux fois | table D.3 |
| 7.3 | **`enum AnalysisId` = `stamp.rs::PassId`** : fusionner les 27 labels string de `hir_analyses/schedule.rs` avec les variantes `PassId`. L'ordre devient vérifiable à la compilation, et la provenance d'un `Stamped<T>` parle le même vocabulaire que l'ordonnanceur | table D.3 + O-4 |
| 7.4 | factoriser `int_bits` (**3 copies**) et `class_of` (**2 copies**, alors que `HirType::peel_class_id()` existe) — supprime 5 des 13 chaînes `else if` | table F |
| 7.5 | créer `axle_codegen_kernel::msg` et y déplacer les 28 littéraux de diagnostic ; unifier les **deux wordings divergents** du même invariant φ (`builder/mod.rs:204,209` vs `phi_seal.rs:92,97`) | table E |
| 7.6 | `enum ExpectSite` au lieu du `&'static str` libre des 113 `expect_*` — supprime les deux conventions incompatibles (tag court vs phrase assertive) | table E.2 |
| 7.7 | les 8 dossiers fourre-tout (**164 fichiers à plat**), en commençant par `hir_analyses/` (41) et `relational/` (27) | table G |
| 7.8 | les 66 `_ => {}` muets, un fichier à la fois, via `ExprFamily` si phase 1 = B | table C |
| 7.9 | les 41 fichiers de la zone 400-450, avant qu'ils ne franchissent | table A |
| 7.10 | passer en revue les 27 `debug_assert!` : « qu'est-ce qui protège ça en release ? » | table B |
| 7.11 | `ProgramPrologue` + `BuildMode` (**T-11**) — 6 `bool` de programme vers 2 types | F-30, F-31 |
| 7.12 | `purity` / `termination` / `cold_functions` / `address_taken` vers `HirFunction` | F-20…F-23 |
| 7.13 | supprimer `AnalysesRun` (33 bits) une fois les vagues 1+2 de `Stamped<T>` posées | § 1.5 |
| 7.14 | `abi::env` + `abi::panic_msg` + `abi::method_name` : les 3 modules SSOT manquants d'`axle_common` | table D.4, E.3, D.3 |
| 7.15 | découper `labels.rs` (1 061 l. prod, 592 consts, ~15 sous-domaines) en `labels/` | table G |

### Le chemin critique en une phrase

**Phase 0 → 2 → 3 → 4** est la ligne de correction : tout y est P0, tout est de
l'UB, une garde perdue, un constructeur exécuté deux fois, ou une fuite.
**Phases 1, 5, 6, 6bis, 7** sont parallélisables et ne bloquent rien — mais
**6bis d'abord parmi elles**, parce qu'un gate troué laisse la dette rentrer
plus vite qu'on ne la sort.

### Trois choses que ce plan ne dit pas de faire

1. **Ne pas migrer un fait sans son sample.** L'étape 6c du plan algorithmique
   (« un sample qui **tourne** et dont le **code de sortie** change si le fait
   est faux ») n'est pas optionnelle. Un compte de lignes d'IR ne prouve rien :
   le précédent `fast_float_reduction` tenait ses deux assertions sur un corps
   vide.
2. **Ne pas fusionner deux migrations dans un commit.** Chaque champ migré est
   un commit, avec son sample et sa mise à jour de `lowering-stamps.md`. Un
   commit qui migre trois faits est un commit dont on ne peut pas bisecter le
   miscompile.
3. **Ne pas ajouter un `PassId` ou un `Reason` sans son groupe d'invalidation.**
   C'est le seul choix du plan qu'on ne peut pas repousser : le faire après coup
   demande de relire chaque `Reason` en se demandant ce qui l'invalide, sans le
   contexte qui l'a produit.

---

## Hors périmètre

Décidé, ne pas rouvrir dans ce chantier.

### Repris du ledger — inchangé

- **`runtime_attrs.rs::CATALOG`** keye par nom de symbole. Il décrit la
  bibliothèque runtime figée et la libc, pas un fait par programme : aucune
  passe sema ne peut être en désaccord avec « `malloc` retourne noalias ». Sa
  *golden matrix* recopiée à la main reste de la dette, pas un risque.
- **`loops/idiom.rs:230 is_same_buffer`** teste l'identité SSA de deux
  pointeurs — inderivable en amont (sema ne voit que l'identité textuelle).
  Exception légitime.

### Ajouté par cet audit

- **Les phases P3, P4, P5 du ledger** (moteurs `axle_codegen_kernel`,
  `axle_sema_kernel`, runtime). Elles sont orthogonales au socle HIR et ne
  sont pas re-cartographiées ici. Une seule interaction : `ProvenRange`
  (F-06 / T-13) porte un `Interval` du kernel — la migration de
  `nonneg_values` touche donc P4 (« un seul prouveur de non-négativité »).
  **À séquencer** : unifier les trois prouveurs *avant* de stamper leur
  résultat, sinon on stampe trois arithmétiques différentes.
- **`ScalarSignedness::Unsigned`.** Le witness ne prend jamais qu'une valeur
  parce qu'Axle n'a pas de scalaire non signé. Le champ n'est **pas** à
  supprimer : sa raison d'être est documentée (`signedness.rs:104-111`) et
  c'est le seul point où codegen basculerait d'instruction sans décision de
  forme. Le laisser tel quel, et ne pas le stamper (il n'y a rien à prouver).
- **`HirFunction::fp_mode`.** Écrit nulle part autre que son défaut. Le
  supprimer serait faux (`@fast` / `@strict` sont des mots-clés réservés dont
  le câblage est planifié), le stamper serait absurde (rien ne le dérive). Le
  laisser, mais **corriger sa doc** : elle dit « will drive `Fast` / `Strict`
  in a follow-up », ce qui est un marqueur temporel (CONV-031). Reformuler en
  timeless : « `Fast` / `Strict` sont produits par les annotations `@fast` /
  `@strict` ; aucune source n'en émet aujourd'hui. »
- **La sérialisation `stdlib_meta.bin`.** Cet audit ne propose aucun changement
  de format au-delà des bumps de `CURRENT_SCHEMA_VERSION` requis par les
  vagues. Le codec (`stdlib_metadata/`, 1 482 lignes) est sain et son schéma
  positionnel bincode est protégé par `decode_checked`.
- **Les 433 wildcards, un par un.** Cet audit fournit la taxonomie
  (`ExprFamily` + les projections) et les cinq sites prioritaires. Le nettoyage
  exhaustif est un chantier de fond (phase 7.2), pas une phase bloquante.
- **Les 41 fichiers de la zone 400-450.** Signalés, pas traités : aucun ne
  viole le gate aujourd'hui.

### Ce que cet audit n'a délibérément pas fait

- **Aucune mesure de performance.** L'argument « un HIR plus riche coûte de la
  mémoire » est réel (`Stamped<T>` = 2 octets/champ ; un `Interval` sur chaque
  `HirExpr` serait déraisonnable) et traité par placement (§ Plan algorithmique,
  cas particuliers), pas par mesure. Si une phase fait régresser le temps de
  compilation, c'est `@perf` qui tranche, mesure en main.
- **Aucune proposition de nouvelle capacité du langage.** Chaque enum proposé
  décrit une décision que le compilateur prend **déjà** ; aucun n'ouvre un
  comportement nouveau.
- **Aucun jugement sur l'ordonnancement des passes** (`hir_analyses::schedule`).
  Les dépendances d'ordre sont documentées en prose et l'`EXPECTED_ORDER`
  asserté ; les rendre déclaratives est proposé (O-4) sans être spécifié.
