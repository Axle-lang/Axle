# Audit de responsabilité — codegen, runtime, kernels, HIR

> Ledger de reprise. Branche `enrichssment`, partie de `main` (v0.7.0).
> Écrit pour être repris **sur un autre poste** : tout ce qu'il faut est ici,
> pas dans un fichier de plan local.

## Pourquoi ce chantier

Dix agents ont lu l'intégralité de `axle_codegen` (~230 fichiers),
`axle_codegen_kernel`, `axle_runtime`, `axle_hir` et `axle_sema_kernel` contre le
contrat du dépôt. Trois questions : ce que codegen/runtime **décident** au lieu
de **lire**, ce qui est bricolé à la main au lieu d'être un moteur kernel piloté,
et ce que le HIR devrait **porter** au lieu qu'on le recalcule.

Le résultat n'est pas une liste de violations dispersées, c'est **trois motifs
systémiques** :

1. **codegen re-classifie depuis `HirType`** — partout où il a besoin d'un fait
   sémantique, il le redérive par un `match` sur la forme du type.
2. **le moteur existe et n'est pas piloté** — `ElemGep`, `DenseMap`,
   `Diamond::seal`, `grow_fixpoint`, `CfgGraph` sont là et des dizaines de sites
   réécrivent l'équivalent à la main.
3. **le HIR perd ce qu'il sait** — des faits calculés puis jetés, ou calculés
   deux fois par deux passes qui ne se lisent pas.

Deux décisions actées avec l'utilisateur :

- **`Stamped<T>` partout** pour la provenance (choisi contre « enums riches sans
  wrapper » et contre « provenance debug-only »).
- **Livraison par phases sur une branche**, chaque phase verte avant la suivante.

---

## FAIT — commits sur `enrichssment`

```
4aa5e9f04 refactor(hir,sema,codegen): one place decides what the program's entry point is
ed6090454 refactor(hir,sema): one trip-count arithmetic, and a dead loop-shape carrier removed
7338abf60 feat(hir): a proven fact can carry what proved it
612e7edcf fix(codegen_kernel): PhiSeal enforces its own contract instead of asking for it
33b5e4ba7 fix(hir,codegen): the two classifications codegen re-derived move to the type model
```

### P0 — les trois défauts de sûreté ✅

- **`drop_enum::field_drop` supprimé.** Il redérivait la classification des
  payloads possédants avec sa propre chaîne `if matches!`, tenue en phase avec
  `enum_payload_owns_resource` par un **`debug_assert!`** — donc rien en release :
  un champ classé possédant en amont mais non matché là produisait un
  `DropEnumPayload` qui ne libérait rien. Remplacé par
  `HirType::enum_payload_drop() -> EnumPayloadDrop` (`ty/classify.rs`), match
  total ; le prédicat `enum_payload_owns_resource` en est une projection, donc
  les deux ne peuvent plus diverger.
- **TBAA `alias_class` déplacé dans `axle_hir`** (`ty/alias.rs`, nouveau) :
  `HirType::alias_class()` et `HirType::single_slot_alias_class()`, deux matchs
  totaux. Avant : `TbaaLeafKey::from_hir` dans codegen avec un `_ => Unknown`.
  Un tag TBAA est une affirmation de non-aliasing sur laquelle LLVM réordonne —
  une dérive silencieuse est un miscompile. Codegen ne garde que `leaf_label()`.
- **`PhiSeal` est `#[must_use]`** + `unused_must_use = "deny"` dans
  `[workspace.lints.rust]`. `cg.ir().phi_seal(ty, name)?;` en statement
  compilait et laissait un φ à zéro incoming dans l'IR.

### P1 — socle HIR (partiel) ⚠️

- **`Stamped<T>` existe** (`crates/0-base/axle_hir/src/stamp.rs`) :
  `{ value: T, by: PassId, why: Reason }`, avec `refine()` qui déplace la raison
  avec la valeur, `PartialEq` sur les trois champs, `provenance()` silencieux
  pour un défaut conservateur non revisité, `Deref` vers la valeur. Testé.
  **Aucun champ ne le porte encore** — c'est le porteur, les faits emménagent
  quand leur passe est touchée (voir P2).
- **`HirProgram::loop_shape` supprimé** (mort : zéro écriture, zéro lecture) et
  `LoopShapeInfo` avec. `axle_hir::const_trip_count` (`query/trip_count.rs`)
  énonce l'arithmétique une fois, en `i128` ; `auto_vectorize::legality` la lit.
  **Un comportement a changé** : `0..=i64::MAX` est maintenant *profitable*
  (avant refusé parce que le `+1` débordait en `i64`) — test mis à jour avec la
  justification.
  **`small_unroll::is_small_const_zero_to_n` volontairement NON migré** : il pose
  une autre question (le loop est-il syntaxiquement `0..K`), et le réécrire en
  trip-count élargissait à `1..4` et `0..=4`, changeant quels loops sont
  déroulés. Ses propres tests l'ont attrapé.

### P2 — codegen arrête de dériver (démarré) ⚠️

- **`HirFunction::is_program_entry()`** remplace `f.name == fn_name::MAIN` aux
  **8 sites** (sema + codegen + `axle_hir` lui-même). Méthode et non champ
  stampé : les chemins froids (fixture codegen sans sema) interrogent avant
  toute analyse, un champ répondrait `false`.

**État des portes au dernier run complet** : `cargo test --workspace` 128 suites
/ **5247 tests / 0 échec**, 30 watchdogs OK, fmt propre. Clippy : il restait
**un `unused import: fn_name`** dans
`crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/call_conv.rs:30`
au moment du commit — l'edit qui le retire n'a pas été appliqué. **Première
chose à faire demain** : retirer `fn_name` de ce `use`, puis `cargo clippy
--workspace --all-targets` doit être vide.

> Note environnement : ce poste manque de fichier de pagination —
> `cargo test --workspace` sans `-j 2` échoue en `os error 1455`. Utiliser
> `-j 2` systématiquement ici.

---

## RESTE À FAIRE

### P1 (fin) — les tables `HirNodeId` fragiles

Neuf tables `HashMap<HirNodeId, _>` sur `HirProgram`. L'inlining
(`inline_trivial`) et la monomorphisation renumérotent les nœuds : l'entrée
devient orpheline en silence, et `HirNodeId(0)` est un id **réel et mintable**,
pas une sentinelle (cf. mémoire `hir_node_id_zero_not_sentinel`). Migrer vers des
champs de nœud, en commençant par les trois dont la correction dépend :

- `div_guard_safe`
- `discharged_faults`
- `call_site_unwind_cleanups`

Précédent à imiter : `idx_signedness`, `len_source`, `atomicity` sont sur le nœud
exactement pour cette raison.

### P2 — les huit faits qui restent à stamper

Chaque nouveau champ naît en `Stamped<T>`.

| Fait | Champ | Écrit par | Remplace |
|---|---|---|---|
| index physique de champ | `phys_index: u32` sur `HirFieldExpr` / `HirLValue::Field` | `rtti_layout` | `cg.phys_field_index(...)`, **10 sites** (`assignment/lvalue.rs:96`, `mem/field.rs:67,170`, `mem/struct_init.rs:27`, `expr/match_expr.rs:226`, `mem/index/receiver.rs:132`, `optimization/metadata/tbaa/plan.rs:58,120`) |
| descendants d'une classe | `class_descendant_closure` sur `HirProgram` | nouvelle passe, jumelle de `subclass_closure.rs` (qui ne couvre que `Exception`) | `expr/rtti.rs:106` `collect_descendants`/`reaches` |
| nullabilité refcount | `nullability: PointerNullability` sur `RefcountInc`/`Dec` | `thread_locality` | `PointerNullability::of` (`alloc/refcount/mod.rs:169,255`, `transitions.rs:139`) |
| atomicité de capture | `atomicity` sur `Capture` / `OwnedEnvField` | passe d'escape | `cg.refcount_atomicity(...)` (`closures/mod.rs:79,205`, `array/concat.rs:104`) |
| drop du résultat async | `async_result_drop: AsyncResultDrop` sur `HirFunction` | `async_lowering` (à côté de `async_owned_string_fields`) | `coro_create.rs:186` `result_drop_descriptor` + 2 sites jumeaux |
| nom d'exception stdlib | `stdlib_exception_name` sur `HirThrowStmt` | `stmt::exceptions` (écrit déjà `thrown_class` par le même peel) | `exceptions/throw.rs:109` |
| routage SIMD | `dispatch: VectorDispatch` sur `HirCallTarget::VectorBuiltin` | résolveur vector | `vector_builtins/mod.rs:111` `has_runtime_kernel` |
| ABI du `self` natif | `self_abi: SelfAbiKind` sur `HirFunction` | passe handle-class | `functions/declare.rs:132` `abi_param_slice` — dérive d'un **suffixe de nom**, gardé par un `debug_assert_eq!` dans `bind_params.rs:34` |

Deux suppressions de miroir :

- `EmitState::current_fn_uses_arena` (CONV-004) — écrit à `emit_body.rs:81`,
  lu à `arena_scope.rs:35`. Doit lire `cg.hir.functions[fid].uses_arena`.
- `aggregates/array/alloc.rs:374` `static_size_bytes` — redérive la taille d'un
  scalaire en **imprimant le type LLVM en string** (`print_to_string()` comparé à
  `"float"`/`"double"`) alors que `HirType::storage_size_bytes()` existe. Un test
  dédié (`fill.rs:199`) existe uniquement pour empêcher les deux tables de
  diverger — c'est l'aveu.

Puis le **watchdog** `check_no_hirtype_classifier_in_codegen.sh` interdisant
`fn(&HirType) -> …` dans `axle_codegen`, avec sa fixture rejetée **et** sa
fixture acceptée, câblé dans `test_watchdogs.sh`.

### P3 — moteurs `axle_codegen_kernel`

Le kernel est sain (zéro `unwrap`/`panic` en production, vérifié) mais
**sous-piloté**. Par ordre de gain :

- **`ElemGep` partout** — **10 sites** en `gep_in_bounds` brut
  (`aggregates/array/concat.rs:249,298`, `alloc/arena_alloc.rs`,
  `alloc/array_free.rs`, `aggregates/array/{init,heap_init,fill}.rs`,
  `loops/idiom.rs`, `builtins/strings.rs`, `mem/malloc_array.rs`,
  `concurrency/join_resume.rs`, `expr/strings.rs`). Pas d'API nouvelle : adoption.
- **`BlockScopedCache`** — 9 caches montés à la main dans `ctx/block_caches.rs`
  (+ `cache_api.rs`, `cache_api_array_spill.rs`, `cache_keys.rs`) ;
  `rotate_for_new_block` (`block_caches.rs:52`) énumère les 9 champs à la main.
  Un cache oublié = valeur périmée réutilisée entre blocs.
- **`Diamond::seal`** pour les 8 joins φ écrits à la main
  (`alloc/transitions.rs:182`, `alloc/arena_alloc.rs:247`,
  `concurrency/await_op.rs:205`, `concurrency/thunk.rs:212`, `expr/control.rs:140`,
  `expr/logic.rs:76`, `loops/range/mod.rs:237`, `ops/cmp/strings.rs:135`).
- **`DenseMap`** pour les 4 caches `HashMap<u32,_>` (`emit_state.rs:325,374`,
  `types.rs:19`, `tbaa/tree.rs:59`) — le mécanisme est déjà prouvé dans `slot.rs`.
- **`AttrPlan`** — `plan_fn` / `plan_param` / `plan_load_md`. Aujourd'hui
  `functions/declare.rs` orchestre ~11 dérivateurs en séquence et
  `runtime_attrs::CATALOG` est une seconde table déconnectée pour le même concept.
- **`type_size_i64`** — `alloc/heap.rs:349` `struct_size_i64` normalise
  (`int_z_extend_or_bit_cast`), `alloc/transitions.rs:67,120` appellent
  `st.size_of()` cru pour le **même** argument de `axle_shared_alloc`.
- **`Abi64Encoding`** — `thunk.rs:295` `widen_value_to_i64` et
  `await_op.rs:219` `narrow_i64_to_hir_type`, deux matchs ~13 arms tenus
  symétriques par **commentaire**.
- **`HeapStructLayout`** — `SpawnArgsLayout` généralise déjà pack/unpack ; le
  même shape est réécrit à la main pour le join frame (`join_create.rs:64`,
  `join_resume.rs:70`) et le boxing de résultat composite (`thunk.rs:370`,
  `await_op.rs:303`).
- **`unwind_to_loop_edge`** — `stmt/break_continue.rs:21-69`, `lower_break` et
  `lower_continue` dupliquent verbatim la même séquence de 6 étapes, dont
  **l'ordre est porteur** (un `synchronized(m){ defer X; break; }` doit
  déverrouiller dans le bon ordre). `ctx/cleanup/unwind_chain.rs` existe
  précisément pour ça côté sortie de fonction.
- **`end_of_iteration_teardown`** — `loops/mod.rs:176` et `loops/range/mod.rs:300`
  dupliquent le teardown par itération.
- Étendre **`check_no_burst_builder.sh`** pour interdire `gep_in_bounds` hors du
  kernel : le gate actuel cherche `cg.mcg.builder` et les 10 sites passent par
  `cg.ir()`.

Aussi : `join_create.rs:126` `join_frame_type` construit un `{i64, ptr, i64, ptr}`
à la main alors que tout autre frame est un vrai `HirTypeDef::Struct` enregistré
par sema (`async_lowering/frame.rs:85`). À promouvoir en `__JoinFrame$n`.

### P4 — moteurs `axle_sema_kernel`

- **Un seul prouveur de non-négativité.** Trois aujourd'hui :
  `index_signedness::nonneg::compute_nonneg_locals` (syntaxique, stampé sur
  `HirFunction::nonneg_locals`), `range` (intervalles via le kernel, stampé sur
  `HirProgram::nonneg_values`), `relational::nonneg::nonneg_locals:32` (son
  propre point fixe). Arithmétiques différentes, aucun ne lit l'autre.
- **Un seul constructeur HIR→`CfgGraph`.** Trois :
  `drop_insertion/local_cfg.rs:19`, `bounds_redundancy/scan.rs:31`,
  `relational/cfg.rs:35`. Le premier demande en commentaire qu'on les « garde en
  phase » — c'est-à-dire à la main.
- **Les trois fixpoints faits main** passent par `grow_fixpoint` /
  `iterate_to_fixpoint` : `escape/collector/mod.rs:204` (`seal`),
  `relational/nonneg.rs:51`, `inline_trivial/mod.rs:88` (cap `MAX_ITERATIONS = 3`
  codé en dur).
- **Invariance de boucle calculée deux fois** : `licm/invariance.rs:40`
  (`LoopDeps`) et `loop_invariant_divisor.rs:33`.
- **`bounds::Stores::intervals` est toujours vide côté sema**
  (`relational/mod.rs:236`). La moitié « intervalles » du kernel n'est exercée
  que par ses tests. Soit on l'alimente (le `range` ci-dessus), soit on l'assume.

### P5 — runtime

- **Porter le tier d'allocation comme donnée.** `mem/memory.rs:285`
  `__axle_runtime_huge_free` déduit le tier de l'alignement du pointeur.
  ⚠️ **Ce n'est PAS un bug** — un agent a rapporté une corruption mémoire, j'ai
  vérifié : glibc rend `base + 16` pour un chunk mmap'é (en-tête de chunk), donc
  jamais 2 MiB-aligné, le commentaire du fichier a raison. Ce qui reste est une
  **dépendance non écrite au layout de glibc** (musl / jemalloc pourraient rendre
  un pointeur aligné). Un bit de tier dans l'en-tête, comme
  `STRING_STATIC_LEN_TAG` le fait déjà pour les strings.
- **`round_up_pow2` en SSOT** : trois copies avec **trois disciplines d'overflow
  différentes** — `arena.rs:289` (non checké), `shared_cache.rs:114` (non checké),
  `memory.rs:164` (saturant).
- **`BoundedFreeList`** : trois caches thread-local divergents —
  `arena.rs:102` (`MAX_FREELIST_CHUNKS=8`), `shared_cache.rs:84` (`DEPTH_CAP=64`),
  `frame_pool.rs:41` (`BUCKET_CAP=1024`), avec des politiques cross-thread
  différentes (`frame_pool` désactive tout dès qu'un thread est spawné,
  `shared_cache` laisse n'importe quel thread recycler).
- **La classe de taille du `shared_alloc`** est recalculée à l'exécution
  (`shared_cache.rs:114,119`) alors que `sizeof(T)` est une constante LLVM au
  site d'appel (`alloc/heap.rs:190`). Exposer la formule en `const fn` dans
  `axle_common::limits` et la plier côté codegen.

---

## Hors périmètre — décidé, ne pas rouvrir

- **`runtime_attrs.rs::CATALOG`** keye ses attributs par **nom de symbole**, ce
  qui ressemble au landmine recherché. Il décrit la bibliothèque runtime figée et
  la libc, pas un fait par programme : aucune passe sema ne peut être en
  désaccord avec « `malloc` retourne noalias ». Sa *golden matrix* recopiée à la
  main reste de la dette, pas un risque.
- **`loops/idiom.rs:230` `is_same_buffer`** teste l'identité SSA de deux
  pointeurs — inderivable en amont (sema ne voit que l'identité textuelle).
  Exception légitime, pas une violation.

## Vérification

Par phase : `cargo fmt --all --check`, `cargo clippy --workspace --all-targets`,
`cargo test --workspace -j 2`, les 30 watchdogs, `test_watchdogs.sh`.

Au-delà — un fait non gardé dérive :

- rendre les `match` exhaustifs **côté sema** : le compilateur devient le
  gardien, ce qu'un `_ => Unknown` dans codegen ne peut pas être ;
- pour un teardown / une élision, un sample qui **tourne** et dont le code de
  sortie change si le fait est faux — pas un compte de lignes d'IR ;
- tout nouveau watchdog vient avec sa fixture rejetée **et** sa fixture acceptée.
