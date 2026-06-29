# Codegen bugs — Concurrence

**Date:** 2026-06-29
**Lens:** Deep bug hunt — spawn/await/coro/thunk. Focus : `self_ptr` leak ctor-throw, captured-arg layout & lifetime, await suspend/resume frame slot correctness, `coro_create` owned-string offset index drift, handle (i64) space coherence, data race on shared captures.

---

## Résumé

| Sévérité | Nombre | Nouveautés vs rapport joint |
|---|---|---|
| S1 (crash / UAF / leak garanti) | 1 | Reclassification de F-01 |
| S2 (logique / ressource) | 3 | 2 nouveaux, 1 extension |
| S3 (dette / convention) | 3 | 2 nouveaux |
| S4 (message / idiome) | 2 | confirmations |
| **Total** | **9** | |

Le rapport joint sprint-11 (`CODEGEN_EXCEPTIONS_CONCURRENCY_2026-06-29.md`) avait identifié la fuite `self_ptr` comme S2. Cette lecture approfondie reclasse ce bug en **S1** : la fuite est garantie pour le chemin `HeapOwned` (la quasi-totalité des `spawn new`) car la garde composite ne se déclenche même pas. Deux nouveaux bugs sont découverts : écriture `stamp_tag` inconditionnelle post-ctor throw, et `CORO_AWAIT` câblé en dur dans `await_timeout` en violation de CONV-001. Deux nouvelles zones de dette architecturale sont identifiées.

---

## Findings

### BUG-CONC-1 — S1 : Heap leak garanti de `self_ptr` sur `spawn new Class()` quand le constructeur lève

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:229-263` (`emit_ctor_alloc_call`)
- `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:78-93` (dispatch `SpawnKind::Constructor`)
- `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:110-173` (garde exception composite)

**Analyse précise (extension du F-01 du rapport joint) :**

Le rapport joint avait correctement identifié la fuite `self_ptr` mais en avait sous-estimé la portée. La garde composite (lignes 110-173) ne se déclenche **pas** pour le cas constructor typique.

Étape 1 — peeling du type dans `spawn_expr` (spawn.rs:64) :
```rust
let result_ty = match fut_ty {
    HirType::Task(t) | HirType::Future(t) => *t,
    t => t,
};
```
Pour `spawn new Dog(args)`, `fut_ty = Task<HeapOwned<Dog>>`, donc `result_ty = HirType::HeapOwned(User(dog_id))`.

Étape 2 — la garde composite en `build_thunk` (thunk.rs:110) :
```rust
let widened = if matches!(
    &result_ty,
    HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. }
) { … } else {
    widen_value_to_i64(cg, result, &result_ty)?
};
```
`HirType::HeapOwned(_)` n'est PAS dans `Tuple | User | Array`. La garde ne se déclenche donc **jamais** pour un spawn de constructeur standard. L'appel passe dans le `else` : `widen_value_to_i64` avec `PointerValue + HeapOwned → ptrtoint(self_ptr) as i64`.

Étape 3 — chemin exception complet :
```
thunk IR:
  %self = call ptr @malloc(sizeof Dog)
  call void @memset(%self, 0)
  call void @Dog__ctor(%self, args…)    ← ctor throw : exception dans TLS
  ; ZERO branche, ZERO check
  %gep  = gep %Dog %self 0 0            ← stamp_tag : écrit quand même
  store i64 <dog_type_id>, %gep
  %i64  = ptrtoint ptr %self to i64
  call void @axle_spawn_args_free(%args, %size)
  ret i64 %i64                          ← %self encodé, exception en TLS
```
Le runtime (`axle_thread_spawn`, thread.rs:161-174) capture l'exception via `capture_pending()` et stocke `(result=%i64, exception=Some(...))`. `axle_thread_await` (thread.rs:247-274) détecte `exception.is_some()`, re-stashe l'exception, **écrase `value`** avec `return 0`. La valeur `%i64 = ptrtoint(self_ptr)` est perdue. L'allocation heap est **permanente** — aucun chemin ne peut la libérer.

**Comparaison avec `heap.rs::invoke_ctor` (lignes 222-260) :**
Le chemin d'allocation normal émet un `emit_post_call_unwind_check(cg, Some(unwind_id))` conditionnel sur `callee_may_throw`. Dans `emit_ctor_alloc_call` (thunk.rs) : aucun `callee_may_throw`, aucun `emit_post_call_unwind_check`, aucune branche exception entre le call ctor et le stamp_tag.

**Cas User(id) (plus rare — struct valeur par valeur) :**
Si `result_ty = HirType::User(id)` (struct valeur sans wrapper HeapOwned), la garde composite se déclenche, et `throw_bb` retourne `i64 0`. Mais `self_ptr` est toujours alloué et non libéré — la fuite existe ici aussi, seulement masquée par le chemin de la garde.

**Reproduction :**
```axle
class Fragile {
    fn new() ! IOError { throw IOError("boom"); }
}
fn main() {
    let t : Task<Fragile> = spawn new Fragile();
    try { t.join(); } catch _ : IOError { }
    // à chaque appel : fuite de sizeof(Fragile) octets
}
```

**Correction :**
Dans `emit_ctor_alloc_call`, après `build_call(ctor, ...)`, émettre un check `axle_has_exception()` conditionnel sur `callee_may_throw(ctor_fid)`. Sur le chemin exception :
1. Appeler `axle_spawn_args_free(self_ptr, size_of(struct_ty))` pour libérer le shell.
2. Ne pas appeler `stamp_tag`.
3. Retourner une valeur sentinelle (`null` / `self_ptr` inchangé selon le design) pour que `build_thunk` sache passer en `throw_bb`.

Alternative : faire retourner `Result<Option<PointerValue>>` à `emit_ctor_alloc_call` où `None` signale une exception détectée ; `build_thunk` bifurque vers `throw_bb` directement.

---

### BUG-CONC-2 — S2 : `stamp_tag` s'exécute inconditionnellement après un ctor qui lève

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:258-262`

**Description :**
```rust
// thunk.rs:250-262
cg.mcg.builder.build_call(ctor, &call_args, labels::LL_CTOR_CALL)?;
if cg.class_def(class_id).is_none() {
    return Err(internal_err(msg::SPAWN_CTOR_CLASS_LOOKUP_MISS));
}
cg.stamp_tag(struct_ty, self_ptr, class_id)?;  // ← inconditionnelle
Ok(self_ptr)
```

Si le constructeur a levé, `stamp_tag` :
1. émet un GEP vers le slot `__type_id` de `self_ptr` (un objet partiellement construit, en cours de fuite),
2. y stocke le `TypeId` de la classe.

L'objet est de toute façon perdu (BUG-CONC-1), mais l'écriture RTTI dans un objet partiellement construit dans un état d'exception en vol présente deux risques :

- **Diagnostic trompeur** : si un futur mécanisme récupérait `self_ptr` via introspection, l'RTTI valide cacherait le fait que l'objet n'a jamais été correctement initialisé.
- **Fragilité structurelle** : si `stamp_tag` lui-même peut lever (hypothèse : lookup d'une classe absente → `internal_err` propagé), le `Err` propage depuis `emit_ctor_alloc_call` avant que la garde composite ne puisse nettoyer, laissant la fuite sans chemin de récupération.

**La correction de BUG-CONC-1 résout ce problème par construction** : un check exception avant `stamp_tag` le court-circuite sur le chemin d'erreur.

---

### BUG-CONC-3 — S2 : `await_timeout` câble `CORO_AWAIT` en dur — violation de CONV-001

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:155-163`

```rust
// consume_bb :
let await_ty = i64_ty.fn_type(&[i64_ty.into()], false);
let await_fn = cg.declare_runtime_fn(symbol::CORO_AWAIT, await_ty)?;   // ← CORO_AWAIT en dur
let v_site = cg.mcg.builder.build_call(await_fn, &[handle.into()], labels::LL_CORO_AWAIT_CALL)?;
```

Dans `await_expr` (lignes 43-46), le runtime est lu depuis le champ sema-stampé `AwaitRuntime` :
```rust
let (sym, label) = match runtime {
    AwaitRuntime::Coro => (symbol::CORO_AWAIT, labels::LL_CORO_AWAIT_CALL),
    AwaitRuntime::Thread => (symbol::THREAD_AWAIT, labels::LL_AWAIT_CALL),
};
```

Dans `await_timeout`, le nœud HIR `HirAwaitTimeout` devrait également porter un champ `runtime: AwaitRuntime` stampé par sema (puisque `.timeout(ms)` n'est légal que sur `Future<T>`, ce qui est le monde Coro). À la place, `CORO_AWAIT` est hard-codé.

**Conséquence immédiate :** aujourd'hui sema rejette `.timeout()` sur `Task<T>` (E0719), donc `CORO_AWAIT` est toujours correct. Mais :

1. Si `HirAwaitTimeout` reçoit un jour un `runtime` field (extension au monde thread, si jamais `.timeout()` est accepté sur `Task<T>`), le câblage dur serait un drift silencieux — exactement le cas CONV-001 prévient.
2. Le manque de cohérence entre `await_expr` (conforme CONV-001, champ lu) et `await_timeout` (non conforme, câblé en dur) introduit un invariant documenté que le lecteur doit vérifier manuellement plutôt que par la structure du code.

**Correction :** Faire porter `runtime: AwaitRuntime` sur le nœud `HirAwaitTimeout` dans `axle_hir`, le stamper dans sema lors de la construction de l'AwaitTimeout (même logique que pour `HirAwait`), et lire `cc.runtime` dans `await_timeout`. Si le nœud n'est jamais `Thread` par construction (gate sema), un `debug_assert_eq!(runtime, AwaitRuntime::Coro)` documente l'invariant sans le re-dériver.

---

### BUG-CONC-4 — S2 : `to_string_lossy()` pour construire `TargetData` dans `coro_create.rs`

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:144-148`

```rust
let data_layout = cg.mcg.module.get_data_layout();
let td = inkwell::targets::TargetData::create(
    data_layout.as_str().to_string_lossy().as_ref(),
);
```

`get_data_layout()` retourne un `DataLayout` dont `.as_str()` donne un `std::ffi::CStr`. `.to_string_lossy()` substitue `U+FFFD` pour tout octet non-UTF-8. En pratique, les data layout strings de LLVM sont ASCII pur — le risque est donc quasi nul.

**Cependant :**
1. Si `to_string_lossy()` produit un remplacement (même un seul `\xEF\xBF\xBD`), `TargetData::create` reçoit une chaîne corrompue. Les offsets calculés via `td.offset_of_element()` seraient incorrects. Ces offsets alimentent le descripteur `owned_str_offsets` de `axle_coro_create`. Le runtime les utilise dans `teardown_coro_frame` pour libérer les champs `AxleString`. Des offsets incorrects causeraient un double-free ou un free sur une adresse arbitraire — UAF silencieux.
2. `inkwell::targets::TargetData::create` est documenté comme prenant un `&str` — mais la valeur provient d'un `CStr` dont la validité UTF-8 n'est pas garantie. La conversion correcte est `data_layout.as_str().to_str().unwrap_or("e")` avec un fallback minimal, ou mieux, utiliser l'API inkwell qui prend directement `DataLayout` si disponible.

**À confirmer** : vérifier si une API inkwell 0.9 expose `TargetData::from_data_layout` ou équivalent évitant la conversion string.

---

### BUG-CONC-5 — S3 : Wildcard `_other` dans `widen_value_to_i64` contredit le commentaire d'exhaustivité

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:339-348`

```rust
// Explicitly enumerate remaining `HirType` shapes so a new
// variant fails to compile here rather than silently matching this arm.
(Some(_v), _other) => Err(internal_err(msg::spawn_widen_value_unmatched(
    std::any::type_name_of_val(&value),
    result_ty,
)))
```

Le commentaire prétend que l'exhaustivité compilateur bloquerait l'ajout silencieux d'un variant `HirType`. Ce n'est pas le cas : le wildcard `_other` absorbe tout variant non listé — c'est exactement le `_ =>` que CONV-003 proscrit hors dispatcher déclaré. Si `HirType::Vec` (SIMD) ou un futur `HirType::DynTrait` est ajouté à axle_hir, ce site produit une erreur runtime au lieu d'une erreur de compilation.

Même constat sur `narrow_i64_to_hir_type` (await_op.rs:295-300) : `other => Err(internal_err(...))`.

**Correction :**
Lister explicitement les variants rejetés avec leur raison, ou supprimer le commentaire si le wildcard est délibéré. La version correcte pour CONV-003 :
```rust
(Some(_), HirType::Vec { .. }) => Err(internal_err(msg::spawn_widen_value_unmatched(...))),
(Some(_), HirType::Range(_)) => Err(internal_err(msg::spawn_widen_value_unmatched(...))),
(Some(_), HirType::Task(_) | HirType::Future(_)) => Err(internal_err(...)),
// … tous variants
```
Ou, si un wildcard est voulu, supprimer le commentaire trompeur.

---

### BUG-CONC-6 — S3 : `type_name_of_val(&value)` dans le message d'erreur donne le type Rust de l'`Option`, pas du `BasicValueEnum`

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:344`

```rust
(Some(_v), _other) => Err(internal_err(msg::spawn_widen_value_unmatched(
    std::any::type_name_of_val(&value),   // ← `value` est Option<BasicValueEnum>, pas _v
    result_ty,
))),
```

`value` dans ce contexte est la variable `Option<BasicValueEnum<'ctx>>` du scope englobant, pas le `_v` extrait par le match. Le message d'erreur contiendra `"core::option::Option<inkwell::values::enums::BasicValueEnum>"` — pas le sous-type LLVM réel (IntValue, FloatValue, PointerValue…). Lors d'un drift sema/codegen menant à ce chemin, le message n'aide pas à identifier quelle forme LLVM inattendue a émergé.

**Correction :**
```rust
(Some(v), _other) => Err(internal_err(msg::spawn_widen_value_unmatched(
    std::any::type_name_of_val(&v),   // ← v, pas value
    result_ty,
))),
```

---

### BUG-CONC-7 — S4 : `task_is_alive` et `future_is_done` sans commentaire de contrat non-lancant

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:70-102`

Ces deux peeks non-consommants n'émettent pas de `emit_post_call_unwind_check`. Le contrat implicite "ces fonctions ne lèvent jamais" est correct aujourd'hui (lecture TLS/table), mais n'est pas documenté. Si le runtime évolue (handle invalide → raise, corruption task_table), la divergence serait silencieuse.

**Correction suggérée :** Ajouter un commentaire explicite dans chaque fonction :
```rust
// Non-throwing by design: axle_task_is_alive only reads task state
// from the task_table without modifying it; no post-call poll needed.
```

---

### BUG-CONC-8 — S4 : `CORO_CREATE_NOT_LOWERED` réutilisé pour un index de champ hors-bornes

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:157`

```rust
let off = td.offset_of_element(&frame_st, idx)
    .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
```

`CORO_CREATE_NOT_LOWERED` est défini comme `"internal: CoroCreate reached codegen before the coroutine lowering is wired"`. Ce message est sémantiquement faux pour ce site : l'erreur ici est qu'un index de champ owned-string dépasse la taille du frame struct LLVM, signalant une dérive sema/codegen sur la disposition du frame — non un problème de câblage du lowering.

**Correction :** Créer :
```rust
pub const CORO_OWNED_STR_FIELD_OUT_OF_RANGE: &str =
    "coro_create: owned-string field index is out of range for the frame struct — \
     sema and codegen frame layouts have drifted";
```
Et l'utiliser à la ligne 157.

---

## Responsabilités mal placées

### RESP-CONC-1 — `(i + 1)` index en dur dans `coro_create.rs` — CONV-001 frontière

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:68-77`

```rust
for (i, arg) in cc.args.iter().enumerate() {
    let value = cg.lower_expr(arg)?;
    let idx = (i + 1) as u32;   // ← offset hard-codé
    let gep = cg.mcg.builder.build_struct_gep(frame_st, frame_ptr, idx, ...)?;
    cg.mcg.builder.build_store(gep, value)?;
}
```

L'offset `+1` (params start at field 1, field 0 = `__state`) est une connaissance du contrat de disposition du frame qui vient de sema. CONV-001 dit : "le modèle est stampé sur le HIR par sema, codegen le lit".

Aujourd'hui ce +1 est toujours correct car la spec est fixe. Mais :
1. Si sema ajoutait un second champ fixe avant les params (ex. un pointeur de parent coro pour structured concurrency), le +1 serait silencieusement faux — aucun check compile-time.
2. La même logique est appliquée implicitement dans le runtime : `*(frame as *const i64)` lit `__state` en word 0 (coro/mod.rs:78-80 du runtime). Ces deux sites se synchronisent par convention humaine, non par un champ partagé.

**Recommandation :** Ajouter un champ `param_frame_start: u32` sur `HirCoroCreate` (valeur = 1 aujourd'hui, stampé par sema au moment de la construction du nœud), lire `cc.param_frame_start` dans `coro_create.rs`. Le runtime word-0 est documenté dans le HIR comme `ASYNC_STATE_WORD_INDEX` (déjà défini dans `axle_common::abi::ASYNC_STATE_START`) ; étendre avec `ASYNC_PARAM_START_FIELD = 1` comme constante partagée serait au moins une meilleure documentation.

---

### RESP-CONC-2 — `box_composite_result` : double chemin d'appel sans documentation de la bifurcation

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:143,336`
- `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:292`

`box_composite_result` est appelé depuis deux chemins :
1. **Dans `build_thunk`, explicitement**, à l'intérieur de la garde exception composite `box_bb` (ligne 143). Ce chemin est précédé d'un `axle_has_exception()` poll.
2. **Via `widen_value_to_i64`** (ligne 336-337), depuis le `else` de la garde. Mais `widen_value_to_i64` est aussi exporté `pub(in crate::hir_codegen)` pour l'utilisation par `exit.rs` (async resume path). Sur ce chemin async, pas de garde exception — mais c'est correct car le resume retourne via la valeur uniquement sur le chemin non-exception.

Le problème : la raison pour laquelle `build_thunk` court-circuite `widen_value_to_i64` pour les composites (au lieu d'appeler directement `widen_value_to_i64`) n'est pas documentée dans le code. Un futur mainteneur qui ajoute un arm composite à `widen_value_to_i64` sans savoir que `build_thunk` gère ses propres composites en amont pourra croire que la garde exception n'est pas nécessaire dans `widen_value_to_i64` — ce qui est vrai pour l'async resume, mais faux pour le spawn thunk.

**Recommandation :** Ajouter un commentaire dans `build_thunk` avant le `if matches!(...)` explicant pourquoi le chemin composite bypass `widen_value_to_i64` :
```rust
// Composite types need an exception guard before boxing: if the target
// threw, widen_value_to_i64 would call box_composite_result and allocate
// a box that is never freed (the runtime discards the i64 result on
// exception). Non-composite types allocate nothing, so they can go
// straight through widen_value_to_i64 without a guard.
// widen_value_to_i64's composite arm serves the async-resume path
// (exit.rs) where no exception is in flight on the valued-return path.
```

---

## Doublons

| # | Duplication | Localisation | Sévérité |
|---|---|---|---|
| D-01 | Bloc `unpack_args` reconstruit `SpawnArgsLayout` depuis `arg_llvm_tys` dans `thunk.rs:204` et `pack_args` le fait dans `spawn.rs:245` — idempotent (inkwell interne les struct types), testé, documenté. Pas un vrai doublon — design structurellement sain. | `spawn.rs:245` / `thunk.rs:204` | Aucune |
| D-02 | `alloc_raw_struct` centralise déjà le pattern alloc (spawn args + composite box + coro frame). Architecture correcte — pas de doublon. | `raw_alloc.rs:13` | Aucune |
| D-03 | `box_composite_result` est `fn(cg, value, target_ty)` privée dans `thunk.rs`. Son inverse `unbox_composite_result` est privée dans `await_op.rs`. Elles sont symétriques et pourraient être un `pub(super)` duo dans un module dédié (`concurrency/composite_box.rs`) — mais la symmétrie est déjà documentée dans les commentaires des deux fonctions et le couplage est fort. Tolérable. | `thunk.rs:356` / `await_op.rs:308` | S4 |
| D-04 | `widen_value_to_i64` (thunk.rs) et `narrow_i64_to_hir_type` (await_op.rs) partagent le même périmètre de types mais ne sont pas structurellement vérifiées comme symétriques. Un nouveau type ajouté à l'un sans l'autre (déjà noté dans le commentaire de `widen_value_to_i64`) causerait une asymétrie silencieuse. CONV-003 en esprit. | `thunk.rs:280` / `await_op.rs:216` | S3 |

---

## Synthèse priorisée

### Priorité 1 — Bloquer avant merge (S1)

**BUG-CONC-1** (`thunk.rs:229-263, 78-93`) : Heap leak garanti sur `spawn new Class()` quand le constructeur lève. La garde composite (lignes 110-173) ne se déclenche PAS pour `HirType::HeapOwned` (la quasi-totalité des cas), contrairement à l'analyse du rapport joint. La fuite est permanente et reproductible à chaque `spawn new ThrowingClass()`. Correction : émettre un `axle_has_exception()` check dans `emit_ctor_alloc_call` après le call ctor, libérer `self_ptr` sur le chemin exception, court-circuiter `stamp_tag`.

### Priorité 2 — Corriger rapidement (S2)

**BUG-CONC-2** (`thunk.rs:261`) : `stamp_tag` s'exécute inconditionnellement après un ctor throw. Conséquence directe de BUG-CONC-1 — résolu par la même correction.

**BUG-CONC-3** (`await_op.rs:156`) : `CORO_AWAIT` câblé en dur dans `await_timeout` au lieu de lire un champ `AwaitRuntime` stampé par sema. Violation de CONV-001. Correction : ajouter `runtime: AwaitRuntime` à `HirAwaitTimeout`, le stamper en sema, le lire en codegen.

**BUG-CONC-4** (`coro_create.rs:144-148`) : `to_string_lossy()` pour construire `TargetData`. Quasi-inoffensif en pratique mais potentiellement catastrophique si le data layout contient un non-UTF-8 (offsets `teardown_coro_frame` incorrects → double-free ou UAF). À confirmer en vérifiant l'API inkwell 0.9 pour une conversion sûre.

### Priorité 3 — Dette architecturale (S3)

**RESP-CONC-1** (`coro_create.rs:68`) : Offset `+1` hard-codé pour le début des paramètres dans le frame async. Ajouter `param_frame_start: u32` sur `HirCoroCreate` ou exposer `ASYNC_PARAM_START_FIELD` dans `axle_common::abi`.

**BUG-CONC-5** (`thunk.rs:339`) : Wildcard `_other` contredit le commentaire "exhaustivité compile-time". Lister les variants rejetés ou supprimer le commentaire.

**RESP-CONC-2** (`thunk.rs:140`) : Absence de documentation expliquant pourquoi `build_thunk` court-circuite `widen_value_to_i64` pour les composites. Risque de dérive future lors de l'ajout d'un nouveau type composite. Ajouter un commentaire.

### Priorité 4 — Messages et idiomes (S4)

**BUG-CONC-6** (`thunk.rs:344`) : `type_name_of_val(&value)` donne le type de l'`Option`, pas du `BasicValueEnum`. Changer en `type_name_of_val(&v)`.

**BUG-CONC-7** (`await_op.rs:70-102`) : `task_is_alive` et `future_is_done` sans commentaire de contrat non-lancant.

**BUG-CONC-8** (`coro_create.rs:157`) : `CORO_CREATE_NOT_LOWERED` réutilisé pour un index hors-bornes — sémantiquement faux. Créer `CORO_OWNED_STR_FIELD_OUT_OF_RANGE`.

---

## Points vérifiés sains (invariants confirmés)

1. **Fence `Release` avant `axle_thread_spawn`** (`spawn.rs:96-98`) : correcte — les writes des args sont visibles au thread enfant.
2. **Null + size=0 pour zero-arg spawn** : `pack_args` retourne `(null, 0)`, `axle_raw_free(null, 0)` est no-op. Correct.
3. **`SpawnArgsLayout` structurellement garantie** : pack et unpack passent par `from_arg_types` avec le même slice. inkwell interne les struct types identiques. Tests validant l'idempotence présents (`spawn_args_layout.rs:48-93`).
4. **Thunk hors `mcg.functions`** : les thunks spawn sont ajoutés directement au module LLVM via `add_function`, jamais via `declare_function` — CONV-027 conforme. Commentaire exhaustif en tête de `thunk.rs`.
5. **Null-init owned-string fields avant args dans `coro_create`** (`coro_create.rs:48-65`) : correct — les champs string sont d'abord nuls, puis les args les écrasent. Ordre garanti.
6. **Null frame guard dans `axle_coro_create`** (`coro/mod.rs:85-91`) : frame null ou frame < 8 octets → raise IllegalStateException + return 0. Guard correcte.
7. **Poll avant narrow dans `await_expr` et `await_timeout`** : `emit_post_call_unwind_check` émis AVANT `narrow_i64_to_hir_type` dans les deux fonctions. Évite `inttoptr(0)` sur le chemin exception.
8. **Handle counter partagé avec abort sur wraparound** (`thread.rs:123-129`) : `NEXT_HANDLE.fetch_add(1, Relaxed)`, abort si négatif. Le wraparound depuis `i64::MAX` est détecté.
9. **Lock-before-teardown dans `axle_future_cancel`** (`coro/consume.rs:164-190`) : le remove est fait sous lock, le teardown (free owned strings + frame) se fait lock-free. Correct — le teardown ne peut pas courir en parallèle avec une résumption.
10. **`synchronized` cleanup stack balance** (`runtime/synchronized.rs:33-59`) : push avant body, pop après (même sur Err du body), unlock émis uniquement si le block n'est pas terminé. La branche de sortie anormale évite un unlock double avec les cleanups déjà émis.
