# Codegen — Exceptions & Concurrency Audit

**Date:** 2026-06-29
**Auditor:** concurrency agent (sprint-11)

## Scope

Files read in full:

### Exceptions
- `crates/axle_codegen/src/hir_codegen/exceptions/mod.rs` (67 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/dispatch.rs` (201 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs` (189 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/try_catch.rs` (56 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/try_layout.rs` (93 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/unwind.rs` (132 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs` (191 lines)
- `crates/axle_codegen/src/hir_codegen/exceptions/tests.rs` (105 lines)

### Concurrency
- `crates/axle_codegen/src/hir_codegen/concurrency/mod.rs` (93 lines)
- `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs` (277 lines)
- `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs` (372 lines)
- `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs` (338 lines)
- `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs` (173 lines)
- `crates/axle_codegen/src/hir_codegen/concurrency/spawn_args_layout.rs` (93 lines)
- `crates/axle_codegen/src/hir_codegen/concurrency/raw_alloc.rs` (26 lines)

### Support context read
- `crates/axle_codegen/src/hir_codegen/ctx/cleanup_chain.rs` (272 lines)
- `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs` (partial, TryScope + ScopeStacks)
- `crates/axle_codegen/src/hir_codegen/ctx/cleanup/unwind_chain.rs`
- `.claude/docs/codegen/lowering/exceptions.md`
- `.claude/docs/codegen/lowering/concurrency.md`
- `.claude/docs/concurrency/README.md`
- `crates/axle_codegen/src/error/msg/invariants.rs` (partial)

---

## Résumé

| Sévérité | Nombre |
|----------|--------|
| S1 (double-free / UAF / miscompile) | 0 |
| S2 (logic bug / resource leak) | 2 |
| S3 (convention / dette / duplication) | 3 |
| S4 (nommage / message / idiome) | 4 |
| **Total** | **9** |

Aucune violation CONV-005 (symboles ABI), CONV-006 (labels), CONV-017 (taille fichiers), CONV-021/023 (unwrap/panic), CONV-024 (Span::dummy), CONV-028 (HirVisit dans codegen). Le modèle de polling EH est cohérent et le contrat sema-stamps-codegen-reads est respecté.

---

## Findings

### F-01 — S2 : Fuite mémoire de `self_ptr` quand le constructeur lève une exception dans un thunk `spawn new Class(args)`

**Fichier :** `concurrency/thunk.rs`, lignes 78-93 (dispatch par `SpawnKind::Constructor`) + lignes 110-173 (garde d'exception composite).

**Description :**  
Dans `build_thunk`, le chemin `SpawnKind::Constructor` appelle `emit_ctor_alloc_call` (lignes 88-93) qui :

1. alloue `self_ptr` via `emit_struct_malloc` (appel à `malloc` au runtime),
2. met le struct à zéro,
3. appelle `ctor(self, args…)`,
4. stamp le tag RTTI,
5. renvoie `self_ptr`.

Il n'y a aucun `post_call_unwind_check` à l'intérieur de `emit_ctor_alloc_call`. Si le constructeur lève une exception au runtime via `__axle_throw`, l'exception est dans le slot thread-local mais l'IR continue sans branche.

La garde d'exception composite (ligne 110) arrive ensuite : `axle_has_exception()` détecte l'exception, branche vers `throw_bb` (ligne 154) qui retourne `i64 0` — sans jamais libérer `self_ptr`. La structure allouée est perdue pour toujours.

**Chemin de réplication :**
```axle
class Fragile {
    fn new() ! IOError { throw IOError("boom"); }
}
let t : Task<Fragile> = spawn new Fragile();
// t.join() reçoit l'exception — mais la struct malloc'd fuit
```

**Impact :** Fuite mémoire runtime reproducible chaque fois qu'un constructeur lève dans une expression `spawn new`. Pas de double-free ni de UAF — la fuite est silencieuse.

**Correction suggérée :** Dans `build_thunk`, sur le chemin `SpawnKind::Constructor`, après avoir obtenu `self_ptr` et AVANT la garde composite, émettre un `axle_has_exception()` check : si vrai, appeler `axle_raw_free(self_ptr, size_of(struct_ty))` avant de brancher vers `throw_bb`. Alternativement, factoriser dans `emit_ctor_alloc_call` un post-call check qui libère `self_ptr` si le ctor a lancé.

---

### F-02 — S2 : Message d'erreur trompeur `CORO_CREATE_NOT_LOWERED` pour un index de champ hors-bornes dans `owned_string_offsets_global`

**Fichier :** `concurrency/coro_create.rs`, ligne 157 ; `error/msg/invariants.rs`, ligne 106.

**Description :**  
Dans `owned_string_offsets_global`, la ligne :

```rust
let off = td.offset_of_element(&frame_st, idx)
    .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
```

utilise `CORO_CREATE_NOT_LOWERED` dont le texte est :  
`"internal: CoroCreate reached codegen before the coroutine lowering is wired"`.

Ce message est sémantiquement faux pour ce site : ici l'erreur est qu'un `idx` de champ owned-string dépasse la taille du frame struct LLVM (invariant sema ↔ codegen brisé sur l'indice de champ). Le texte actuel indique au débogueur que le lowering coroutine n'est "pas câblé", ce qui est entièrement trompeur.

`CORO_CREATE_NOT_LOWERED` est aussi utilisé correctement en ligne 53 (HIR functions lookup) et ligne 94 (LLVM functions lookup) — c'est seulement le troisième usage qui est erroné.

**Impact :** Diagnostic interne trompeur. En cas de dérive sema ↔ codegen sur les indices de champs owned-string, le message renvoyé n'aide pas à localiser le problème.

**Correction suggérée :** Créer une constante dédiée, par exemple :
```rust
pub const CORO_OWNED_STR_FIELD_OUT_OF_RANGE: &str =
    "coro_create: owned-string field index out of range for frame struct — \
     sema and codegen frame layouts have drifted";
```
Et utiliser cette constante à la ligne 157 de `coro_create.rs`.

---

### F-03 — S3 : Duplication verbatim entre `rethrow_exception` (chemin sans try externe) et `emit_unwind_propagation`

**Fichier :** `exceptions/unwind.rs`, lignes 120-131 vs lignes 77-87.

**Description :**  
Le chemin "no outer try" de `rethrow_exception` (lignes 120-131) :

```rust
unwind_chain::run(cg)?;
let i32_ty = cg.context.i32_type();
RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
    .arg_ptr(value)
    .arg(BasicMetadataValueEnum::IntValue(class_id), ...)
    .build(labels::LL_THROW_CALL)?;
emit_unwind_terminator(cg)
```

est une copie exacte du corps de `emit_unwind_propagation` (lignes 77-87). Les deux appellent `unwind_chain::run`, stashent via `__axle_throw`, et terminent avec `emit_unwind_terminator`.

`emit_unwind_propagation` est déjà `pub(super)`, donc visible dans le même module. Le chemin no-outer-try de `rethrow_exception` pourrait simplement appeler `emit_unwind_propagation(cg, value, class_id)`.

**Impact :** Si une étape est ajoutée à la chaîne unwind (par exemple "libérer les arena_refs locaux"), elle doit être dupliquée manuellement. Risque de divergence silencieuse entre les deux chemins.

**Correction suggérée :**
```rust
// Dans rethrow_exception, chemin no-outer-try :
return emit_unwind_propagation(cg, value, class_id);
// (supprimer les 10 lignes dupliquées)
```

---

### F-04 — S3 : Label `LL_THROW_CALL` utilisé pour trois appels runtime distincts dans `post_call_check.rs`

**Fichier :** `exceptions/post_call_check.rs`, lignes 51-57 (`HAS_EXCEPTION`), 151-157 (`CURRENT_EXCEPTION_CLASS_ID`), 159-165 (`TAKE_EXCEPTION`).

**Description :**  
Les trois `RuntimeCall::new(...)` dans ce fichier utilisent tous `labels::LL_THROW_CALL` comme nom de résultat LLVM. LLVM auto-renomme les collisions (en `try.call`, `try.call1`, `try.call2`…), donc la correction est fonctionnellement inoffensive. Cependant, l'IR résultant est moins lisible et l'intention de chaque appel est masquée. CONV-006 prescrit des labels distincts pour des opérations distinctes.

**Correction suggérée :** Introduire dans `labels.rs` trois constantes séparées :
- `LL_HAS_EXCEPTION_CALL` pour `axle_has_exception`
- `LL_CLASS_ID_LOAD_CALL` pour `axle_current_exception_class_id`
- `LL_TAKE_EXCEPTION_CALL` pour `axle_take_exception`

---

### F-05 — S3 : Message `SPAWN_RETURN_NO_SIZEOF` mal appliqué en ligne 142 de `thunk.rs`

**Fichier :** `concurrency/thunk.rs`, ligne 142.

**Description :**  
```rust
let composite_val = result.ok_or_else(|| internal_err(msg::SPAWN_RETURN_NO_SIZEOF))?;
```

`SPAWN_RETURN_NO_SIZEOF` est défini comme `"spawn return composite has no computable size_of"`. Mais ici l'erreur n'est pas l'absence de `size_of` — c'est `result == None` sur le chemin composite (une fonction/constructeur composite qui renvoie aucune valeur LLVM). Ces deux conditions désignent des invariants différents : l'une sur le type LLVM (pas de taille statique), l'autre sur la valeur retournée (None au lieu d'un BasicValueEnum).

Le bon usage de `SPAWN_RETURN_NO_SIZEOF` est à la ligne 365 dans `box_composite_result` (`.size_of()` → None) — le site ligne 142 devrait avoir sa propre constante.

**Correction suggérée :**
```rust
pub const SPAWN_COMPOSITE_RESULT_NONE: &str =
    "spawn thunk: composite result is None on box path — target returned void \
     but HIR type is composite; sema return-type gate (E0729) should prevent this";
```

---

### F-06 — S4 : `task_is_alive` et `future_is_done` sans post-call exception check

**Fichier :** `concurrency/await_op.rs`, lignes 70-84 (`task_is_alive`) et 88-102 (`future_is_done`).

**Description :**  
Ces deux fonctions de peek non-consommant (`axle_task_is_alive`, `axle_future_is_done`) n'émettent aucun `emit_post_call_unwind_check` après leur appel runtime. Cela repose sur le contrat implicite que ces fonctions ne lancent jamais d'exception.

Ce contrat n'est pas documenté dans le code (aucun commentaire `// non-throwing by design`). Il est raisonnable (ce sont des opérations de lecture d'état), mais un futur ajout d'une erreur runtime (handle invalide, corruption du task_table) pourrait passer silencieusement sans ce check.

**Impact :** Nul aujourd'hui. Risque de dérive si le runtime évolue.

**Correction suggérée :** Ajouter un commentaire dans chaque fonction explicitant le contrat non-lancant :
```rust
// Non-throwing by design: axle_task_is_alive only reads the task state
// from the task_table without modifying it. No post-call poll needed.
```

---

### F-07 — S4 : Bras final de `narrow_i64_to_hir_type` et `widen_value_to_i64` : intention d'exhaustivité non respectée

**Fichier :** `concurrency/thunk.rs`, lignes 338-348 ; `concurrency/await_op.rs`, lignes 295-300.

**Description :**  
Dans `widen_value_to_i64` (thunk.rs), le commentaire explicite :
```rust
// Explicitly enumerate remaining `HirType` shapes so a new
// variant fails to compile here rather than silently matching this arm.
(Some(_v), _other) => Err(internal_err(...))
```

Malgré ce commentaire, l'implémentation utilise un wildcard `_other` : les variants non listés (`HirType::Vec`, `HirType::Range`, `HirType::Task`, `HirType::Future`, `HirType::Nullable`, etc.) tombent dans ce bras sans provoquer une erreur de compilation si un nouveau variant HIR est ajouté.

Même constat pour `narrow_i64_to_hir_type` (await_op.rs, ligne 295-300) : le bras final `other => Err(...)` est un wildcard en pratique.

L'intention déclarée dans le commentaire (exhaustivité compile-time) contredit l'implémentation (wildcard). Soit le commentaire doit être supprimé (le wildcard est le design réel), soit les variants doivent être listés explicitement pour honorer l'invariant CONV-003 en esprit.

**Impact :** Un nouveau variant `HirType::*` ajouté en sema passerait silencieusement dans le bras erreur au lieu de casser la compilation.

**Correction suggérée :** Soit supprimer le commentaire trompeur, soit effectivement lister explicitement les variants rejetés avec leurs raisons (Vec → SIMD, Range → non-portable, Task/Future → sema E0729, Nullable → non-portable).

---

### F-08 — S4 : Tests unitaires des exceptions couvrent uniquement la forme de l'IR, pas la dispatch chain avec catches réels

**Fichier :** `exceptions/tests.rs`.

**Description :**  
Les trois tests couvrent : routage empty-catch vers rethrow, finally sur normal-completion, vérification LLVM d'un try/finally vide. Aucun test ne couvre :
- La dispatch chain avec une ou plusieurs clauses catch (le cœur de `emit_dispatch_chain`)
- Le multi-catch (`catch e : X | Y`) et l'union des closures
- La propagation rethrow vers un try-scope externe (scénario `rethrow_exception` chemin with-outer-try)
- Le post-call check dans un try-scope (routage vers dispatch_bb vs propagation libre)

Ces scenarios sont couverts par les end-to-end samples (`tests/samples/control_flow/try_*`), mais l'IR-shape test unitaire manquant laisse le dispatcher de catch non testé à ce niveau d'isolation.

**Impact :** Régression possible sur `emit_dispatch_chain` ou `match_any_id` non détectée avant le test end-to-end.

**Correction suggérée :** Ajouter dans `tests.rs` :
1. Un test `test_dispatch_chain_single_catch_branches_to_handler` avec `HirCatchClause` et une vérification de présence du label `try.handler.0`.
2. Un test `test_dispatch_chain_no_match_routes_to_rethrow` avec un id qui ne correspond à aucun catch.

---

## Doublons

| Duplication | Localisation | Sévérité |
|---|---|---|
| `rethrow_exception` no-try path ≡ `emit_unwind_propagation` | `unwind.rs` lignes 120-131 vs 77-87 | S3 (F-03) |
| `SPAWN_RETURN_NO_SIZEOF` appliqué à deux conditions différentes (None vs size_of) | `thunk.rs` L142 vs L365 | S3 (F-05) |

Pas d'autres duplications significatives. `raw_alloc::alloc_raw_struct` centralise déjà le pattern d'allocation partagé par spawn args, composite box et coro frame — architecture correcte.

---

## Fichiers trop longs / découpage

Tous les fichiers sont dans la limite CONV-017 (≤450 lignes de production) :

| Fichier | Lignes prod. | Marge |
|---|---|---|
| `concurrency/thunk.rs` | 372 | 78 lignes restantes |
| `concurrency/await_op.rs` | 338 | 112 lignes restantes |
| `concurrency/spawn.rs` | 277 | 173 lignes restantes |
| `exceptions/post_call_check.rs` | 191 | large marge |
| `exceptions/dispatch.rs` | 201 | large marge |

`thunk.rs` (372 lignes) approche de la limite mais reste dans le budget. Son découpage naturel serait : `thunk_core.rs` (unpack + dispatch + free) + `thunk_composite.rs` (exception guard + box/unbox), mais le besoin ne se pose pas encore.

---

## Centralisation / SSOT

### CONV-005 (symboles ABI) — CONFORME

Tous les symboles runtime sont importés via `axle_common::abi::symbol::*` :
- `symbol::THREAD_SPAWN`, `symbol::THREAD_AWAIT`, `symbol::CORO_AWAIT`, `symbol::CORO_CREATE`
- `symbol::THROW`, `symbol::NATIVE_THROW`, `symbol::HAS_EXCEPTION`, `symbol::TAKE_EXCEPTION`
- `symbol::CURRENT_EXCEPTION_CLASS_ID`, `symbol::UNHANDLED_EXCEPTION`
- `symbol::SPAWN_ARGS_ALLOC`, `symbol::SPAWN_ARGS_FREE`, `symbol::TASK_IS_ALIVE`, etc.

Aucun littéral `"__axle_*"` codé en dur trouvé.

### CONV-006 (labels LLVM) — CONFORME (sauf F-04)

Tous les labels passent par `crate::labels::*`. Seule entorse : `LL_THROW_CALL` réutilisé pour trois appels distincts dans `post_call_check.rs` (F-04).

### CONV-001 (sema decides, codegen reads) — CONFORME

Trois sites vérifient explicitement la conformité :
- `await_op.rs` ligne 43 : lit `AwaitRuntime::Coro / Thread` du champ stamped sur `HirAwait`, sans ré-inspecter le type handle. Commentaire `// CONV-001`.
- `spawn.rs` ligne 64 : peel de `Task<T> / Future<T>` vers `T` avec commentaire `// CONV-001`.
- `coro_create.rs` : GEP des indices de champs du frame lu depuis `cc.args` (sema contract) sans re-dériver la disposition.

### `ASYNC_STATE_START` et `NO_CLASS_ID` — CONFORME

Utilisés depuis `axle_common::abi` (respectivement `coro_create.rs` ligne 44 et `throw.rs` ligne 67).

---

## Notes de bon fonctionnement (invariants vérifiés sains)

Les points suivants ont été examinés et ne présentent aucun problème :

**Exceptions :**

1. **Ordering `take_exception_into_ssa`** (`post_call_check.rs` lignes 140-166) : lecture de `class_id` (non-clearing) puis `take_exception` (clears both slots). Ordre correct — le slot est vide avant toute émission de `finally` body.

2. **`finally_stack` vs `TryCatchLayout::finally_bb`** : la division de responsabilités est correcte. `finally_stack` sert les sorties abruptes (return/break/continue/throw out of catch). Les `TryCatchLayout` blocks (`finally_bb`) servent le normal-completion et le rethrow path. Le doc dans `emit_state.rs` l'explicite.

3. **`emit_finallies_above_depth` detach-then-reattach** (`cleanup_chain.rs` lignes 250-270) : les frames sont détachés pendant l'émission pour prévenir la ré-entrée récursive (finally qui throw ou return). Réattachés après pour que l'invariant "la pile est cohérente" tienne après l'appel. Correct.

4. **`rethrow_exception` sans `emit_finallies_above_depth`** : examiné en profondeur. Pas de bug. Quand `rethrow_exception` est appelé depuis `emit_rethrow_tail`, le finally du try courant a déjà été émis inline par `emit_rethrow_tail`. Le try-scope courant a été dépilé par `emit_try_body_with_scope`. Les finallies restants sur la stack (au-dessus de `outer.finally_depth`) appartiennent aux constructs intermédiaires qui auront leur propre rethrow_bb pour les émettre. Design intentionnel et correct.

5. **Double-free guard sur `emit_cleanups_above_depth`** : la distinction `cleanup_depth` / `finally_depth` snapshottée au moment du push du try-scope garantit que les `synchronized` englobants ne sont pas déverrouillés deux fois.

**Concurrence :**

6. **Thunk hors de `mcg.functions`** (`thunk.rs` lignes 7-15) : les thunks spawn sont ajoutés directement au module LLVM via `add_function` sans passer par `declare_function` (qui pousserait dans `mcg.functions` et décalerait les index `FunctionId.0`). Commentaire exhaustif. CONV-027 conforme.

7. **Release fence avant `axle_thread_spawn`** (`spawn.rs` lignes 88-98) : fence `Release` émise avant le runtime call. Correct pour la visibilité parent → enfant au démarrage du thread. Le commentaire explique pourquoi `Acquire` n'est pas nécessaire côté parent.

8. **Null + size=0 pour zero-arg spawn** : `pack_args` renvoie `(null, 0)`, la free dans le thunk appelle `axle_raw_free(null, 0)` que le runtime traite comme no-op. Documenté. Correct.

9. **Exception guard composite dans le thunk** (`thunk.rs` lignes 110-173) : poll `axle_has_exception()` AVANT le boxing du résultat composite. Si exception : `throw_bb` → `i64 0` sans boxing (pas d'alloc à libérer sur ce chemin, sauf le cas ctor F-01). Si pas d'exception : `box_bb` → box + retour pointeur.

10. **Poll avant narrow dans `await_expr` et `await_timeout`** : les deux fonctions appellent `emit_post_call_unwind_check` AVANT `narrow_i64_to_hir_type`, évitant `inttoptr(0)` → load depuis null sur le chemin exception. Correct.

11. **Null-init des champs owned-string dans `coro_create`** (`coro_create.rs` lignes 48-65) : les champs owned-string sont nullés avant de stocker les args. Prévient le double-free si le frame est recyclé par `frame_pool` après un cancel avant assignation. Correct.

12. **`SpawnArgsLayout` structurellement garantie** : pack (spawn site) et unpack (thunk) passent par `SpawnArgsLayout::from_arg_types` avec le même slice `arg_llvm_tys`. inkwell interne les struct types identiques → même `StructType` reference → les GEP indices des deux côtés sont structurellement synchronisés. Tests unitaires dans `spawn_args_layout.rs` valident l'idempotence.

---

## Synthèse priorisée

### Priorité 1 — Corriger avant merge (S2)

**F-01** (`thunk.rs`) : Fuite de `self_ptr` quand un constructeur spawné lève une exception. Scénario utilisateur valide (`spawn new ThrowingClass()`). Correction : émettre `axle_raw_free(self_ptr, size_of(struct_ty))` sur le `throw_bb` path du guard composite, ou ajouter un post-ctor exception check inline dans `emit_ctor_alloc_call` qui libère avant de retourner.

### Priorité 2 — Message d'erreur trop trompeur (S2)

**F-02** (`coro_create.rs`, ligne 157) : `CORO_CREATE_NOT_LOWERED` pour un index de champ hors-bornes. La correction est triviale (nouvelle constante, une ligne dans `invariants.rs`), mais l'impact sur la débuggabilité en cas de dérive sema/codegen est important.

### Priorité 3 — Duplication à éliminer (S3)

**F-03** (`unwind.rs`) : Le chemin no-try de `rethrow_exception` est identique mot pour mot à `emit_unwind_propagation`. Remplacer les 10 lignes par un appel. Risque de divergence si la chaîne unwind évolue.

**F-05** (`thunk.rs`, ligne 142) : Mauvais message `SPAWN_RETURN_NO_SIZEOF` pour `result == None`. Créer `SPAWN_COMPOSITE_RESULT_NONE`. Correction triviale mais améliore la clarté du diagnostic interne.

### Priorité 4 — Dette mineure (S3/S4)

**F-04** (`post_call_check.rs`) : Trois appels runtime distincts avec le même label `LL_THROW_CALL`. Introduire `LL_HAS_EXCEPTION_CALL`, `LL_CLASS_ID_LOAD_CALL`, `LL_TAKE_EXCEPTION_CALL`.

**F-06** (`await_op.rs`) : Documenter le contrat non-lancant de `task_is_alive` / `future_is_done` par un commentaire.

**F-07** (`thunk.rs`, `await_op.rs`) : Aligner commentaire et implémentation sur l'exhaustivité de `widen_value_to_i64` / `narrow_i64_to_hir_type`.

**F-08** (`exceptions/tests.rs`) : Ajouter des tests IR-shape pour la dispatch chain avec clauses catch réelles.
