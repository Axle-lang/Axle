# Audit — `axle_codegen::hir_codegen::concurrency` (spawn / thunk / coro / await)

**Thématique** : sûreté cross-thread du lowering `spawn` / `await` / `CoroCreate` — packing/unpacking de l'args-struct, fence de publication, free panic-safe, boxing/unboxing des retours composites, symétrie widen↔narrow, modèle Task/Future lu du HIR.

**Sévérité dominante** : S2 (un leak observable sur le chemin throw d'un retour composite ; une asymétrie de diagnostic widen/narrow ; des trous de couverture de type non gardés en amont).

**Risque de régression des corrections proposées** : faible. Les durcissements sont iso-sémantiques (free supplémentaire sur un chemin déjà mort côté valeur, harmonisation de message d'erreur, ajout de bras explicites). Aucun ne change le code généré du chemin nominal (happy path).

Périmètre lu intégralement :
`concurrency/{mod,spawn,thunk,spawn_args_layout,raw_alloc,await_op,coro_create}.rs`.
Contexte runtime lu pour étayer la sûreté mémoire :
`axle_runtime/src/{thread,frame_pool,coro/consume,coro_scheduler,task_table}.rs`.

> **Re-vérification 2026-07-04 (HEAD).** Les 7 findings sont clos : F1/F2/F3/F4/F5/F7
> résolus dans le code, F6 résolu côté codegen (un résidu doc hors périmètre signalé).
> Statut détaillé daté sous chaque finding ; texte d'origine conservé.

---

## Ce qui est SAIN (pour éviter une « correction » destructrice)

Avant les findings, je liste ce qui est correct et NE DOIT PAS être touché — plusieurs points sont des pièges classiques déjà bien gérés ici :

1. **Le free de l'args-struct EST atteint sur un throw du target spawné.** Le modèle d'exception Axle est *polling*, pas *unwinding* : un `throw` dans la fonction spawnée arme le slot thread-local et **retourne normalement** (`thread.rs:164` `let result = f(p);` puis `capture_pending()`). Le thunk n'émet donc aucun `emit_post_call_unwind_check`, le flot tombe linéairement sur `axle_spawn_args_free` (`thunk.rs:105`). Pas de leak d'args sur exception. La doc du thunk (`thunk.rs:16-28`) explique correctement pourquoi le terminator du thunk ne passe pas par `emit_function_exit`.

2. **Le fence Release avant `axle_thread_spawn` est correct et bien justifié** (`spawn.rs:95-97`). Les stores de `pack_args` précèdent le fence, qui précède le spawn ; la création du thread OS est un happens-before pour le child. Le commentaire sur le label vide du `build_fence` (void-typed) est exact et load-bearing.

3. **Le size threadé en `IntValue` (et non extrait en constante) est le bon choix** (`spawn.rs:243-252`). Le commentaire explique précisément pourquoi extraire `get_zero_extended_constant()` donnerait 0 sur un `size_of` non encore folded → `free(ptr, 1)` corrompt la freelist. C'est subtil et juste.

4. **`SpawnArgsLayout` rend l'invariant pack==unpack structurel** : un seul `struct_type(arg_llvm_tys, false)` partagé, idempotent. Pas de dérive de layout possible entre les deux côtés.

5. **Le frame_pool est sound.** Le parking est confiné au fast-path mono-thread (`!threads_spawned()`), keyé par le thread freeing ; dès qu'un thread est spawné, `free` désalloue directement. Le raisonnement (alloc thread A / free thread B sur le chemin spawn-args) est correct et le `debug_assert!` verrouille l'invariant. Pas de double-free, pas de cross-pool drift mémoire-fautif.

6. **Le nulling des owned-string fields du frame coro avant enregistrement** (`coro_create.rs:46-65`) évite le double-free sur recyclage de frame — correctement motivé.

7. **`teardown_coro_frame` borne chaque offset (`off + 8 <= frame_size`)** contre un descripteur drifté (`thread.rs:359`), avec un test dédié. Excellent durcissement.

8. **`narrow_i64_to_hir_type` / `widen_value_to_i64` sont déclarés explicitement symétriques** et le boxing composite est apparié par taille à `axle_spawn_args_free`. Sur le chemin nominal, la box vit exactement le temps de la copie out.

Les findings ci-dessous portent sur les **chemins d'erreur** et les **trous de couverture de type**, pas sur le happy path.

---

## Finding 1 — Leak de la box composite quand le target spawné/coro `throw` (S2)

> **RÉSOLU (constaté 2026-07-04).** L'Option B recommandée est implémentée dans
> `build_thunk` : pour un retour composite, le thunk polle `axle_has_exception()`
> AVANT de boxer (`thunk.rs:112-134`), route vers un `throw_bb` qui retourne
> `i64 0` sans allouer (`thunk.rs:149-155`), et merge via phi (`thunk.rs:157-162`) ;
> le `axle_spawn_args_free` de l'args-struct reste sur le chemin de merge commun
> (`thunk.rs:167-179`). Côté consommation, `await_timeout` documente et applique le
> poll avant narrow (`await_op.rs:163-168`) pour ne jamais déréférencer la box
> null-on-throw. Plus d'alloc orpheline sur le chemin exceptionnel.

### Le fait

`thunk::widen_value_to_i64` **alloue toujours** une box pour un retour composite, sans tenir compte d'une éventuelle exception en vol :

```rust
// thunk.rs:262-264
(Some(v), HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. }) => {
    box_composite_result(cg, v, result_ty)   // axle_raw_alloc(sizeof(T))
}
```

`box_composite_result` (`thunk.rs:281-297`) fait `alloc_raw_struct` + `build_store(box_ptr, value)` + `ptrtoint`. Le pointeur de box devient la valeur `i64` retournée par le thunk/coroutine.

Or, côté consommation, sur un throw le runtime **jette la valeur de retour** et renvoie `0` :

```rust
// coro/consume.rs:42-54
if let Some(exc) = exception {
    unsafe { /* re-stash */ }
    return Consume::Value(0);   // le `result` (= pointeur de box) est ignoré
}
```

```rust
// thread.rs:248-264 (chemin join)
if let Some(exc) = exception {
    unsafe { /* re-stash */ }
    return 0;                   // idem : value (= pointeur de box) jetée
}
```

Côté `await_expr`, l'unwind-check précède le narrow :

```rust
// await_op.rs:55-65
let raw_i64 = cg.call_basic_value(site, ...)?.into_int_value();   // == 0 sur throw
emit_post_call_unwind_check(cg, None)?;   // diverge AVANT le narrow
narrow_i64_to_hir_type(cg, raw_i64, result_ty)   // jamais atteint → pas de free de box
```

Donc, pour une coroutine/Task dont la fonction retourne un type composite (`Tuple` / struct `User` / `Array`) ET qui lève une exception : le thunk a alloué une box (`axle_raw_alloc(sizeof(T))`), stocké une valeur poison dedans, renvoyé son pointeur ; le runtime a jeté ce pointeur (`return 0`) ; l'`unbox_composite_result` (qui contient le `axle_spawn_args_free` apparié, `await_op.rs:306-315`) n'est **jamais** appelé. **La box fuit définitivement** — son pointeur n'existe plus nulle part.

### Pourquoi c'est un risque ou un bug

C'est un leak déterministe et silencieux, à chaque `await`/`join` d'un calcul composite-returning qui `throw`. Dans une boucle serveur (le cas d'usage que `frame_pool` cible explicitement), chaque requête qui échoue par exception fuit `sizeof(T)` octets, sans borne. Le contrat affiché du module (« the box exists exactly long enough for the await to copy out », `thunk.rs:198-200`) est rompu précisément sur le chemin exceptionnel.

### Correction/durcissement proposé (iso-sémantique)

Le throw rend la box inutile : on ne doit pas l'allouer du tout quand une exception est en vol. Deux options iso-sémantiques :

- **Option A (côté runtime, la plus propre) : free la box avant de jeter la valeur.** Le runtime sait qu'il s'apprête à `return 0` en présence d'une exception ; il détient `result` (le pointeur de box) à cet instant. Problème : le runtime ne connaît PAS la taille de la box (elle est côté codegen) → il ne peut pas appeler `axle_spawn_args_free(result, size)`. Cette option exigerait de threader la taille dans `TaskEntry::Done`, ce qui est invasif. À écarter pour l'iso-sémantisme.

- **Option B (côté codegen, recommandée) : ne pas boxer un retour composite quand le slot d'exception est armé.** Dans le thunk, après le `build_call` du target, poller `axle_has_exception()` ; si vrai, retourner directement `i64 0` (la box n'a pas lieu d'être — le consommateur jettera la valeur de toute façon). Cela rend la valeur retournée cohérente avec ce que le runtime fait déjà (`return 0` sur throw) et supprime l'alloc fuyante. Le chemin nominal (pas d'exception) reste identique au bit près. C'est l'inverse exact du raisonnement « le thunk n'a pas de cleanup » : ici il ne s'agit pas de cleanup de l'outer EmitState, mais d'éviter une alloc dont on sait qu'elle sera orpheline.

  Esquisse (dans `build_thunk`, uniquement pour le cas composite) : émettre un branchement conditionnel sur `has_exception` entre `result` et `0` *avant* `widen_value_to_i64`, et ne brancher vers `box_composite_result` que sur l'arête « pas d'exception ». Le `axle_spawn_args_free` de l'args-struct reste sur les deux arêtes (déjà le cas).

Si l'Option B est jugée trop lourde pour la fenêtre de consolidation, **a minima documenter le leak** comme limitation connue dans `mod.rs` (au même titre que la limitation de cancellation documentée dans `consume.rs:154-157`) et ouvrir une entrée `remaining.md`. Mais le leak est réel et mérite la correction.

**Sévérité : S2** (leak mémoire déterministe, non borné en boucle serveur ; pas un crash immédiat, donc pas S1).

---

## Finding 2 — Asymétrie de classe d'erreur entre `widen` (internal_err) et `narrow` (unsupported) sur types non couverts (S3)

> **RÉSOLU (constaté 2026-07-04).** Tranché conjointement avec le Finding 4, par la
> voie « gater en amont » (la réserve du finding) : sema gate désormais le type
> (E0729), donc les deux bras fourre-tout sont alignés sur `internal_err` —
> `thunk.rs:320-328` (widen, commentaire citant E0729) et `await_op.rs:289-294`
> (narrow, passé de `unsupported` à `internal_err` avec le même argumentaire).
> Le test `test_widen_narrow_unportable_types_are_rejected_by_both_sides`
> (`concurrency/tests.rs:179-210`) verrouille le rejet symétrique.

### Le fait

Pour un type de retour non couvert par les bras explicites, les deux côtés du round-trip i64 réagissent différemment :

```rust
// thunk.rs:269-272  (côté widen)
(Some(_v), _other) => Err(internal_err(msg::spawn_widen_value_unmatched(...)))
```

```rust
// await_op.rs:279  (côté narrow)
other => Err(unsupported(msg::await_cannot_produce(other))),
```

`internal_err` signifie « invariant interne rompu, sema aurait dû l'attraper » (bug compilateur), tandis que `unsupported` est une lacune de feature user-facing. Or les deux décrivent **exactement la même situation** : un type que le round-trip i64 ne sait pas porter et que sema ne gate pas.

### Pourquoi c'est un risque ou un bug

Pour un même programme — `spawn`/`await` d'une fonction retournant un type non supporté — l'utilisateur verra soit un message « erreur interne du compilateur » soit une « feature non supportée » selon l'arête atteinte en premier, ce qui est incohérent et trompeur. De plus, `internal_err` viole l'esprit de `check_unsupported_in_codegen.sh` à l'inverse : ici c'est une lacune feature déguisée en bug interne.

### Correction/durcissement proposé (iso-sémantique)

Aligner les deux sur la même classe. La bonne classe est **celle qui reflète la réalité** : sema ne gate PAS le type de retour de spawn/await (cf. Finding 4), donc ces types *peuvent* légitimement arriver depuis un programme valide-par-ailleurs → c'est une lacune de feature, pas un invariant rompu. Faire passer le bras `widen` `(Some(_v), _other)` de `internal_err` à `unsupported` avec un message parallèle à `await_cannot_produce`. Iso-sémantique (même `Err`, même bail-out), seul le libellé et la catégorie changent.

(Réserve : si la décision est plutôt de gater en amont — Finding 4 — alors les deux bras peuvent rester `internal_err` car le type deviendrait réellement inatteignable. Les deux findings doivent être tranchés ensemble.)

**Sévérité : S3** (cohérence de diagnostic / dette).

---

## Finding 3 — `HirType::Char` n'est pas couvert et déclenche un `internal_err` au lieu d'un retour valide (S2)

> **RÉSOLU (constaté 2026-07-04).** Exactement la correction proposée :
> widen — `Char` rejoint le bras zext de `Bool` (`thunk.rs:272-278`, commentaire
> « i32 Unicode codepoint, always ≥ 0 ») ; narrow — bras `Char` en
> `build_int_truncate` vers `i32_type()` (`await_op.rs:239-245`). Le round-trip
> `Char` est verrouillé par le test de symétrie
> (`concurrency/tests.rs:81` — `HirType::Char` dans la table `portable`).

### Le fait

`HirType::Char` est un scalaire 32 bits ordinaire (`ty/mod.rs:71-72`), produit par n'importe quelle fonction `fn f(): char`. Sema ne gate pas le type de retour d'un spawn (Finding 4). Dans `widen_value_to_i64`, les bras `IntValue` couvrent `Bool`, `I8|I16|I32`, `I64`, et le User-handle stdlib — **mais pas `Char`** :

```rust
// thunk.rs:221  — ne mentionne pas Char
(Some(BasicValueEnum::IntValue(v)), HirType::I8 | HirType::I16 | HirType::I32) => ... sext ...
```

Un `char` (i32 IntValue) tombe donc sur le catch-all `(Some(_v), _other)` → `internal_err` (`thunk.rs:269`). Côté narrow, `Char` n'a pas de bras non plus → `other => unsupported` (`await_op.rs:279`).

### Pourquoi c'est un risque ou un bug

`spawn fn(): char` / `await` d'un `Future<char>` est un programme parfaitement raisonnable. Il produit aujourd'hui une **erreur interne de compilateur** (widen) — ce qui ressemble à un bug du compilateur côté utilisateur — au lieu de compiler, alors que `char` est trivialement portable dans un i64 (zext, comme un entier non signé 32 bits ; le codepoint est ≥ 0).

### Correction/durcissement proposé (iso-sémantique)

Ajouter `Char` aux bras existants des deux côtés, traité comme un entier 32 bits **non signé** (un codepoint Unicode est toujours ≥ 0) :

- widen : ajouter `HirType::Char` au bras `Bool` (zext) plutôt qu'au bras I8/I16/I32 (sext) — un sext d'un codepoint > 0x7FFFFFFF n'arrive pas (max 0x10FFFF) mais le zext est sémantiquement correct et cohérent avec « pas de scalaire non signé sauf char/bool ».
- narrow : ajouter `HirType::Char` au groupe des `build_int_truncate` vers `i32_type()`.

C'est un ajout de capacité, donc strictement parlant un changement de comportement observable (de « internal_err » à « compile »). Si la contrainte « AUCUN changement de comportement » est lue au sens strict, alors la voie iso-sémantique est le **Finding 4** (gater `char` en amont avec un E0xxx propre). Dans tous les cas, l'état actuel — `internal_err` sur un type scalaire ordinaire — est anormal et doit être tranché.

**Sévérité : S2** (un programme valide-par-ailleurs déclenche une erreur interne ; pas de corruption mémoire, donc pas S1).

---

## Finding 4 — Le type de retour de `spawn`/`await` n'est gardé nulle part en sema (S3)

> **RÉSOLU (constaté 2026-07-04).** Le gate sema existe : **E0729**
> `handle_type_not_portable` (`crates/axle_sema/src/error/msg/concurrency.rs:58`),
> appliqué par `crates/axle_sema/src/hir_checks/async_check.rs` (doc `:45`, gate
> spawn `:196`) et référencé au point de dispatch
> (`hir_builder/expr/dispatch/concurrency.rs:57`). Tests sema dédiés
> (`async_check.rs:556-586` : portable n'émet pas E0729, non-portable l'émet).
> Conséquence : les bras fourre-tout codegen sont légitimement `internal_err`
> (Findings 2/3 tranchés par construction, comme prévu).

### Le fait

`hir_builder/expr/dispatch/concurrency.rs` gate la *forme* de l'opérande de spawn (call/method/new, `concurrency.rs:48-54`) et la capture de borrow (E0509), mais ne valide **jamais** que le type de retour `T` est portable par le round-trip i64. Les types `Ptr`, `Nullable`, `Vec`, `Function`, `Range`, `Char` peuvent tous atteindre `widen_value_to_i64` et y déclencher l'erreur fourre-tout.

### Pourquoi c'est un risque ou un bug

Le contrat « sema décide, codegen transcrit » (CONV-001) veut que codegen ne rencontre que des cas que sema a validés. Ici codegen porte la charge de rejeter (via `internal_err`/`unsupported`) des types que sema laisse passer — c'est la lacune que `check_unsupported_in_codegen.sh` cible. Les bras fourre-tout des deux côtés sont la preuve d'un gate manquant en amont.

### Correction/durcissement proposé (iso-sémantique)

Ajouter dans la passe de check async/concurrency un gate sur le type peelé de `spawn`/`await` : autoriser explicitement l'ensemble porté par le round-trip (scalaires entiers/flottants, pointeurs heap/borrow/string, handles stdlib, composites boxables Tuple/User/Array, + Char une fois traité) et émettre un E0xxx clair pour le reste (`Ptr` brut, `Vec` SIMD, `Function`, `Range`, `Nullable` selon décision). Ce gate rend les bras fourre-tout de codegen réellement inatteignables → Finding 2 et 3 se résolvent par construction (les deux bras peuvent rester `internal_err`, désormais légitimement « ne peut pas arriver »). Iso-sémantique pour tout programme aujourd'hui acceptant ces types (aucun ne compile actuellement — ils échouent en codegen) ; on remplace une erreur tardive/interne par une erreur tôt/propre.

**Sévérité : S3** (placement de responsabilité / qualité de diagnostic ; pas un bug d'exécution).

---

## Finding 5 — `widen_value_to_i64` : le bras `Bool` 64-bit est mort mais inoffensif (S4)

> **RÉSOLU (constaté 2026-07-04).** La voie « simplifier en zext inconditionnel »
> a été prise à l'occasion du Finding 3 : le bras `Bool` est fusionné avec `Char`
> en un unique `build_int_z_extend` sans garde `bit_width` (`thunk.rs:275-278`).
> La branche morte `bit_width == 64` a disparu.

### Le fait

```rust
// thunk.rs:210-220
(Some(BasicValueEnum::IntValue(v)), HirType::Bool) => {
    let bit_width = v.get_type().get_bit_width();
    if bit_width == 64 { Ok(v) } else { Ok(zext...) }
}
```

Un `HirType::Bool` lowered fait toujours `i1` (jamais `i64`) dans ce compilateur ; la branche `bit_width == 64` est inatteignable.

### Pourquoi c'est un risque ou un bug

Pas un bug — code défensif. Mais c'est une garde sur un état non représentable dans le modèle actuel, qui suggère faussement qu'un `Bool` peut être large. Très mineur.

### Correction/durcissement proposé (iso-sémantique)

Laisser tel quel (défensif, coût nul) OU simplifier en un zext inconditionnel si on veut alléger. Aucune urgence. Ne PAS « corriger » au-delà de ça : la garde ne nuit pas.

**Sévérité : S4** (info / micro-dette).

---

## Finding 6 — Doc de module `mod.rs` cite `axle_spawn_i64`, le code appelle `axle_thread_spawn` (S4)

> **RÉSOLU côté codegen / résidu hors périmètre signalé (2026-07-04).**
> Le `//!` de `concurrency/mod.rs` cite désormais les vrais symboles :
> `axle_thread_spawn` (`mod.rs:18-19`), `axle_coro_await` / `axle_thread_await`
> (`mod.rs:25-27`), avec les consts `symbol::*` canoniques. Le message de garde
> est corrigé : `spawn.rs:105` dit « axle_thread_spawn must return an i64 ».
> `grep axle_spawn_i64|axle_await_i64` sur `crates/` ne retourne plus qu'UN
> résidu : `crates/axle_runtime/README.md:27` cite encore
> `axle_spawn_i64` / `axle_await_i64`. Hors périmètre de correction de cette
> passe (codegen uniquement) — **signalé, non touché**.

### Le fait

Le `//!` de `mod.rs` décrit à trois reprises l'ABI comme `axle_spawn_i64(thunk_ptr, args_ptr) -> i64` / `axle_await_i64` (`mod.rs:18-24`), alors que le symbole réellement émis est `symbol::THREAD_SPAWN = "axle_thread_spawn"` (`spawn.rs:80`, `symbol.rs:173`) et `symbol::THREAD_AWAIT = "axle_thread_await"`. `spawn.rs:104` répète aussi `"axle_spawn_i64 must return an i64"` dans un message de garde.

### Pourquoi c'est un risque ou un bug

La doc de module est le premier point d'entrée d'un lecteur (CONV-030) ; un nom de symbole faux y envoie chercher un `axle_spawn_i64` qui n'existe pas dans le runtime. Viole CONV-035/036 (la doc doit dire la vérité). Aucune conséquence d'exécution.

### Correction/durcissement proposé (iso-sémantique)

Remplacer dans `mod.rs` les occurrences `axle_spawn_i64` → `axle_thread_spawn` et `axle_await_i64` → `axle_thread_await` (et les peeler éventuellement via une mention du symbole canonical `symbol::THREAD_SPAWN`). Corriger aussi la chaîne de garde `spawn.rs:104` pour ne pas nommer un symbole inexistant. Pur commentaire/message.

**Sévérité : S4** (doc obsolète).

---

## Finding 7 — Lacunes de tests unitaires sur le chemin codegen concurrency (S3)

> **RÉSOLU (constaté 2026-07-04).** Les deux ajouts demandés existent :
> 1. `spawn_args_layout.rs:48-93` — `test_spawn_args_layout_empty_is_empty`,
>    `test_spawn_args_layout_field_types_preserved`,
>    `test_spawn_args_layout_idempotent_struct_type` (unitaires purs).
> 2. `concurrency/tests.rs` — module de symétrie widen↔narrow complet, piloté sur
>    un `ProgramCodegen` probe avec `module.verify()` : round-trip de toute la
>    table portable (`:74-112`), Unit/void (`:118-143`), handle-class stdlib
>    pass-through (`:148-172`), et rejet symétrique des non-portables (`:179-210`).
>    `narrow_i64_to_hir_type` est passé `pub(super)` précisément pour ces tests
>    (`await_op.rs:209-212`).

### Le fait

Aucun des fichiers du périmètre codegen (`spawn.rs`, `thunk.rs`, `await_op.rs`, `coro_create.rs`, `raw_alloc.rs`, `spawn_args_layout.rs`) ne porte de `#[cfg(test)] mod tests`. La couverture concurrency vit côté runtime (`thread.rs`, `frame_pool.rs` ont des tests solides) et côté samples (`compile_pass/concurrency/spawn_struct_return.axle`). Mais les invariants purement codegen ne sont pas testés unitairement :

- la symétrie widen↔narrow type par type (la doc l'exige `thunk.rs:200` « every type one handles, the other must too ») n'a aucun test qui la verrouille ;
- `SpawnArgsLayout::from_arg_types` idempotent / `is_empty` (un test unitaire trivial manque) ;
- le cas zéro-arg → `(null, 0)` côté pack et l'absence de GEP côté unpack.

### Pourquoi c'est un risque ou un bug

CONV-032/033 : chaque unité couvre happy path + un cas d'erreur. La symétrie widen/narrow est précisément l'invariant dont la rupture cause le Finding 1/3 ; un test paramétré sur l'ensemble des `HirType` portés (assert que tout type accepté par widen l'est par narrow et inversement) attraperait toute future dérive à la compilation des tests, pas à l'exécution d'un binaire.

### Correction/durcissement proposé (iso-sémantique)

Ajouter au moins :
1. `test_spawn_args_layout_empty_is_empty` + `test_spawn_args_layout_idempotent` (unitaires purs sur `from_arg_types`, sans builder).
2. Un test de symétrie : pour chaque `HirType` de la liste portée, vérifier que `widen` et `narrow` acceptent ou rejettent *ensemble* (peut se faire via une table de types attendus + assertion croisée). À défaut d'un harnais codegen complet, au minimum une table statique des types supportés partagée par les deux fonctions, testée pour cohérence.

**Sévérité : S3** (dette de test sur un invariant critique).

---

## Observations négatives (axes inspectés, rien trouvé)

- **Double-free / use-after-free de l'args-struct** : non. Un seul `alloc` (spawn site) ↔ un seul `free` (thunk, toujours atteint), tailles appariées via l'`IntValue` threadé. Le cas zéro-arg passe `null`/`0` symétriquement.
- **Race sur l'args-struct** : non. Fence Release avant spawn ; lecture côté child après happens-before du `thread::spawn`.
- **Double-free de la box composite (chemin nominal)** : non. `alloc` côté thunk, `free` unique côté `unbox_composite_result`, tailles appariées par `size_of(T)` recalculé des deux côtés sur le même `target_ty`.
- **`match _` masquant un futur variant dans les dispatchers** : non. `widen`/`narrow` énumèrent explicitement les `HirType` et le `(Some(_v), _other)` est documenté comme garde de drift (le commentaire `thunk.rs:266-268` est correct). `resolve_target` énumère tous les `HirCallTarget`. Conforme CONV-003.
- **`unwrap()` / `panic!` masquant une erreur** : non trouvé dans le périmètre. Tout passe par `?` / `internal_err` / `unsupported` / `ok_or_else`.
- **GEP hors-borne** : les index de champ viennent du layout partagé (spawn) ou de sema (coro frame) ; `coro_create.rs:155` borne via `offset_of_element` et faillit fort (`internal_err`) plutôt que substituer 0.
- **Violation de couche** : non. Le périmètre lit `HirType`/`HirCoroCreate`/`AwaitRuntime` (champs stampés par sema, dont `a.runtime` lu sans ré-inspection — CONV-001 respecté `await_op.rs:43`), n'implémente aucun `HirVisit`, ne fait aucun `fn(&HirExpr) -> bool`.
- **Symboles ABI / labels hardcodés** : non. Tout passe par `symbol::*` et `labels::*`. Seul accroc : les *messages de garde* en clair (`spawn.rs:104`, `await_op.rs:56,135,160` etc.) ne sont pas dans `error::msg::` — mais ce sont les chaînes du helper `call_basic_value` (pattern transverse hors périmètre), pas des diagnostics user-facing au sens CONV-008. Le seul vraiment trompeur est `"axle_spawn_i64 ..."` (Finding 6).
- **Fichiers > 450 lignes** : non. Le plus gros est `thread.rs` (runtime, 470 l. mais avec tests inline) ; le périmètre codegen est largement sous le cap (`await_op.rs` ~318, `thunk.rs` ~298).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression corr. |
|---|---------|---------------|----------|------------------|
| 1 | Leak de la box composite quand le target spawné/coro `throw` (pointeur jeté côté runtime, `unbox`+free jamais atteint) | `thunk.rs:262-264,281-297` ↔ `consume.rs:42-54` / `thread.rs:248-264` / `await_op.rs:55-65` | **S2** | faible |
| 3 | `HirType::Char` (scalaire ordinaire) non couvert → `internal_err` au widen au lieu de compiler | `thunk.rs:221,269` ; `await_op.rs:279` | **S2** | faible |
| 2 | Asymétrie de classe d'erreur widen=`internal_err` vs narrow=`unsupported` pour le même cas | `thunk.rs:269` ↔ `await_op.rs:279` | S3 | nulle |
| 4 | Type de retour spawn/await non gardé en sema → codegen porte le rejet (CONV-001) | `hir_builder/expr/dispatch/concurrency.rs:48-59` | S3 | faible |
| 7 | Aucun test unitaire codegen ; symétrie widen↔narrow non verrouillée | tout le périmètre codegen | S3 | nulle |
| 6 | Doc `mod.rs` cite `axle_spawn_i64`/`axle_await_i64` (symboles inexistants ; réels = `axle_thread_*`) | `mod.rs:18-24` ; `spawn.rs:104` | S4 | nulle |
| 5 | Bras `Bool` 64-bit mort (état non représentable) | `thunk.rs:210-220` | S4 | nulle |

**Action prioritaire** : Finding 1 (leak déterministe sur le chemin throw d'un retour composite — l'unique défaut mémoire réel du périmètre), à trancher conjointement avec Findings 2/3/4 (couverture & gate des types de retour). Le reste est de la dette de doc/test sans conséquence d'exécution.

---

## Statut au 2026-07-04

| # | Verdict | Preuve |
|---|---------|--------|
| 1 | **RÉSOLU** | `thunk.rs:112-165` (poll `axle_has_exception` avant box, `throw_bb` → `i64 0`, phi merge, args-free commun) |
| 2 | **RÉSOLU** | `thunk.rs:320-328` ↔ `await_op.rs:289-294` — les deux bras alignés `internal_err`, légitimés par E0729 |
| 3 | **RÉSOLU** | `thunk.rs:275-278` (zext Bool\|Char) ; `await_op.rs:239-245` (trunc i32) ; test `tests.rs:81` |
| 4 | **RÉSOLU** | E0729 : `axle_sema/src/error/msg/concurrency.rs:58` + `hir_checks/async_check.rs:45,196,556-586` |
| 5 | **RÉSOLU** | `thunk.rs:275-278` — zext inconditionnel, branche `bit_width == 64` supprimée |
| 6 | **RÉSOLU (codegen)** / résidu signalé | `mod.rs:18-27`, `spawn.rs:105` corrigés ; reste `crates/axle_runtime/README.md:27` (hors périmètre, non touché) |
| 7 | **RÉSOLU** | `spawn_args_layout.rs:48-93` + `concurrency/tests.rs` (4 tests de symétrie) |
