# Audit — `axle_codegen::hir_codegen::exceptions` (try/catch/finally, unwind, teardown sur throw)

**Thématique.** Sûreté du chemin d'erreur : routage `throw`, dispatch de `catch`, exécution de `finally` sur toutes les sorties, propagation frame-par-frame par polling (`axle_has_exception`), teardown des ressources (`defer` / `synchronized` / FFI-strings / arena) sur unwind, identité de classe cross-module.

**Sévérité dominante.** S2 (corruption potentielle du flot de contrôle : un `finally` requis silencieusement sauté, et un ré-déclenchement parasite d'exception déjà en vol). Aucune corruption mémoire directe (pas de `unsafe`, pas de cast pointeur, pas de double-free identifié), mais un trou d'invariant sur le chemin de propagation sans try-scope.

**Risque de régression des corrections proposées.** Faible à moyen. Le correctif central (finding 1) est iso-sémantique : il aligne le chemin « sans try-scope » sur le chemin « try-scope » déjà existant (prendre l'exception en SSA / vider le thread-local *avant* d'exécuter les `finally`). Les autres findings sont du durcissement (S3/S4) sans changement de comportement observable.

**Périmètre lu intégralement.** `mod.rs`, `try_layout.rs`, `try_catch.rs`, `dispatch.rs`, `unwind.rs`, `throw.rs`, `post_call_check.rs` + dépendances croisées : `ctx/emit_state.rs` (`TryScope::store_and_branch`), `ctx/cleanup_chain.rs` (`emit_finallies_above_depth`, `emit_cleanups_above_depth`), `ctx/cleanup/unwind_chain.rs`, `exit.rs`, `stmt/dispatcher.rs` (`lower_block`, frame `defer`), `axle_hir::program::queries::catch_closure`, et les samples `tests/samples/.../control_flow/try_*` + `compile_fail/exceptions/*`.

> **Re-vérification 2026-07-04 (HEAD).** Les 4 findings sont clos. F1 (le S2
> central) est corrigé exactement selon la proposition (helper
> `take_exception_into_ssa` partagé + re-stash avant propagation). Le seul trou
> résiduel — le 4e test recommandé par F4 (cas d'erreur `CATCH_NON_CLASS_TYPE`) —
> a été **ajouté ce jour** dans `exceptions/tests.rs`. Statut détaillé daté sous
> chaque finding ; texte d'origine conservé.

---

## Finding 1 — Le chemin d'unwind « sans try-scope » exécute les `finally` AVEC l'exception encore présente dans le thread-local runtime

> **RÉSOLU (constaté 2026-07-04).** Correctif conforme à la proposition, helper
> partagé compris : `take_exception_into_ssa(cg) -> (ptr, class)`
> (`post_call_check.rs:136-166`) est appelé sur le chemin d'unwind AVANT le
> branchement try-scope / sans-try-scope (`:74-81`, « on BOTH branches »), donc le
> thread-local est vide pendant tous les `finally`. La branche sans try-scope
> exécute `emit_finallies_above_depth(0)` sur slot vidé (`:98-102`), puis
> re-stashe l'exception via `emit_unwind_propagation(cg, ptr_val, class_val)`
> juste avant le terminator (`:115-121` — la signature a été étendue pour porter
> les valeurs SSA). L'ordre clear→finally→re-arm est verrouillé par le test IR
> `test_post_call_unwind_no_try_scope_clears_exception_before_finally`
> (`exceptions/tests.rs:180-237`).

### Le fait

Dans `post_call_check.rs`, le chemin d'unwind après un appel utilisateur a deux branches. La branche **try-scope** vide délibérément le thread-local *avant* d'exécuter le moindre `finally` :

```rust
// post_call_check.rs:72-97  (branche try-scope)
if let Some(scope) = cg.state.scopes.try_catch_stack.last().copied() {
    // Take the exception into SSA *first* … so the runtime thread-local is
    // clear before any `finally` body runs. Otherwise a call inside `finally`
    // would re-observe this still-pending exception via its own post-call
    // poll and spuriously unwind.
    let class_val = RuntimeCall::new(cg, symbol::CURRENT_EXCEPTION_CLASS_ID, …).build_basic(…)?…;
    let ptr_val   = RuntimeCall::new(cg, symbol::TAKE_EXCEPTION, …).build_basic(…)?…; // CLEARS slots
    cg.emit_finallies_above_depth(scope.finally_depth)?;   // <- finally AFTER clear
    …
}
```

La branche **sans try-scope** (propagation frame-par-frame) ne prend jamais l'exception et exécute les `finally` avec le thread-local **toujours armé** :

```rust
// post_call_check.rs:107-127  (branche sans try-scope)
} else {
    // No enclosing try-scope: run every active `finally`, …
    cg.emit_finallies_above_depth(0)?;                 // <- finally AVANT toute prise/clear
    if !cg.current_block_is_terminated() {
        emit_call_site_unwind_cleanups(cg, call_id)?;  // peut lowerer des stmts
    }
    if !cg.current_block_is_terminated() {
        emit_unwind_propagation(cg)?;                  // laisse le thread-local armé pour le caller
    }
}
```

Or `emit_finallies_above_depth` exécute les corps de `finally` via `lower_block` (`cleanup_chain.rs:235-255`), et un corps de `finally` peut contenir un appel utilisateur, un `await`, un `new Foo(...)` à constructeur, ou un dispatch d'interface — tous émettent leur propre `emit_post_call_unwind_check` (cf. `expr/calls.rs:147`, `concurrency/await_op.rs:63`, `alloc/heap.rs:245`, `expr/interface_dispatch.rs:123`). Le sample `compile_fail/exceptions/finally_throws_unhandled.axle` confirme qu'un appel `risky()` dans un `finally` est représentable (il n'est rejeté que parce qu'il *escape* non géré ; avec un `throws` ou un try englobant il compile).

### Pourquoi c'est un risque ou un bug

Quand un `finally` est exécuté inline sur ce chemin (parce qu'un appel a levé hors de tout try, mais à l'intérieur d'un `finally` encore actif d'un construct abandonné), tout appel à l'intérieur de ce `finally` re-poll `axle_has_exception()` → vrai (le thread-local n'a jamais été vidé). Son post-call check re-rentre dans la branche unwind et **termine le bloc courant** (`emit_unwind_propagation` → `ret undef` / abort). Conséquence en cascade dans `emit_finallies_above_depth` : la boucle `for body in detached.iter().rev()` voit `current_block_is_terminated()` et **s'arrête** — les `finally` restants (ceux des constructs englobants) sont **silencieusement sautés**, et le `emit_unwind_propagation` final de la branche est lui aussi sauté par le garde `if !cg.current_block_is_terminated()`.

C'est exactement la sémantique que la branche try-scope documente vouloir éviter (« would re-observe this still-pending exception … and spuriously unwind »). Le résultat observable : un `finally` qui doit *toujours* s'exécuter (libération de ressource, unlock manuel, log de fermeture) peut être **omis** parce qu'un appel placé plus tôt dans la chaîne de `finally` a court-circuité le flot. C'est une violation du contrat « finally runs on every exit path » annoncé dans `mod.rs:26-35`.

### Correction / durcissement proposé (iso-sémantique)

Aligner la branche sans try-scope sur la branche try-scope : prendre l'exception en SSA (`CURRENT_EXCEPTION_CLASS_ID` puis `TAKE_EXCEPTION`) **avant** `emit_finallies_above_depth(0)`, puis la re-stasher (`__axle_throw(ptr, class)`) juste avant `emit_unwind_propagation` (ou faire en sorte que `emit_unwind_propagation` re-stashe depuis les valeurs SSA). Le thread-local est alors vide pendant l'exécution des `finally` — un appel interne ne re-poll plus une exception fantôme — et l'exception est re-armée pile avant que le terminator `ret undef` ne rende la main au caller pour la propagation frame-par-frame. Comportement source inchangé (l'exception se propage toujours et les `finally` s'exécutent tous), seul le canal de fuite est fermé. Factoriser idéalement les deux branches autour d'un helper `take_exception_into_ssa(cg) -> (ptr, class)` partagé, pour que l'invariant « clear-before-finally » soit imposé en un seul endroit (cf. esprit CONV-001/SSOT).

### Sévérité
**S2** — corruption potentielle du flot de contrôle (finally requis sauté + ré-observation parasite). Pas de sûreté mémoire directe, donc pas S1, mais c'est le finding prioritaire de ce périmètre.

---

## Finding 2 — `match_any_id` masque un cas vide derrière `.expect(...)` au lieu d'un `internal_err`

> **RÉSOLU (constaté 2026-07-04).** Exactement le fix proposé :
> `acc.ok_or_else(|| internal_err(msg::CATCH_CLOSURE_EMPTY.to_string()))`
> (`dispatch.rs:130`), avec la const `CATCH_CLOSURE_EMPTY` ajoutée dans
> `error/msg/exception.rs:33-34`, à côté de `CATCH_NON_CLASS_TYPE`.

### Le fait

```rust
// dispatch.rs:133
Ok(acc.expect("catch_closure always returns at least `expected_id`"))
```

`acc` ne reste `None` que si `ids` est vide. L'invariant tient (`axle_hir::program::queries::catch_closure` retourne `[expected]` au minimum, doc + test `test_catch_closure_returns_stamped_set_and_falls_back_to_self`), donc le panic est aujourd'hui inatteignable.

### Pourquoi c'est un risque ou un bug

Le message *énonce* bien l'invariant, ce qui satisfait CONV-022. Mais l'ensemble du périmètre exceptions retourne ses erreurs comme données (`Result<_, CodegenError>`) ; un `.expect` est la seule survivance de la famille panic ici. Si une régression sema (closure dé-stampée, ou un futur multi-catch dont une branche aurait une closure vide) faisait passer `ids` vide, on obtiendrait un panic process plutôt qu'un `CodegenError` propre — incohérent avec le reste du module et avec l'esprit CONV-021/023.

### Correction / durcissement proposé (iso-sémantique)

Remplacer par une erreur typée propagée :
```rust
acc.ok_or_else(|| internal_err(msg::CATCH_CLOSURE_EMPTY.to_string()))
```
(ajouter `CATCH_CLOSURE_EMPTY` dans `error::msg`, à côté de `CATCH_NON_CLASS_TYPE` déjà présent et utilisé ligne 79). Iso-sémantique : le chemin nominal est identique, seul le cas « impossible » devient une donnée d'erreur au lieu d'un crash.

### Sévérité
**S4** — qualité / cohérence ; aucun impact runtime tant que l'invariant tient.

---

## Finding 3 — Chargement mort de `class_slot` quand `catches.is_empty()`

> **RÉSOLU (constaté 2026-07-04).** Le `build_load` de `class_val` est déplacé
> APRÈS le retour anticipé `catches.is_empty()` (`dispatch.rs:55-68`), avec un
> commentaire explicitant que « an empty chain emits no dead load ». Vérifié par
> `test_dispatch_chain_empty_catches_routes_to_rethrow`
> (`exceptions/tests.rs:119-134`).

### Le fait

```rust
// dispatch.rs:53-67
cg.mcg.builder.position_at_end(layout.dispatch_bb);
let class_val = cg.mcg.builder
    .build_load(i32_ty, layout.class_slot, labels::LL_TRY_CLASS_LOAD)?  // émis inconditionnellement
    .into_int_value();
// No catches: route the dispatch entry directly to the rethrow tail …
if catches.is_empty() {
    cg.mcg.builder.build_unconditional_branch(layout.rethrow_bb)?;
    cg.mcg.builder.position_at_end(layout.rethrow_bb);
    return Ok(());
}
```

Pour un `try { … } finally { … }` sans `catch` (sample `try_finally_no_catch.axle`), `class_val` est chargé puis jamais consommé : un `load` mort dans `try.dispatch`.

### Pourquoi c'est un risque ou un bug

Pas un bug de correction — LLVM élimine le `load` mort en -O1+. Mais en IR -O0 c'est une instruction inutile dans un bloc déjà froid, et c'est un mineur accroc de lisibilité (le code suggère que le load est nécessaire au routage alors qu'il ne l'est que pour les chaînes non vides).

### Correction / durcissement proposé (iso-sémantique)

Déplacer le `build_load` de `class_val` *après* le `if catches.is_empty()` (le retour anticipé n'en a pas besoin). Iso-sémantique strict.

### Sévérité
**S4** — dette mineure / IR -O0 plus propre.

---

## Finding 4 — Aucun test unitaire dans le module `exceptions/`

> **RÉSOLU (constaté + complété 2026-07-04).** `exceptions/tests.rs` existe
> (déclaré `#[cfg(test)]` dans `mod.rs:55-56`) et couvrait 3 des 4 tests
> recommandés : `test_dispatch_chain_empty_catches_routes_to_rethrow` (`:120`),
> `test_post_call_unwind_no_try_scope_clears_exception_before_finally` (`:181`),
> `test_match_any_id_unions_subclass_ids` (`:244`), plus deux tests finally
> (normal-completion / bodies vides). Le cas d'erreur manquant — `catch` sur type
> non-classe → `CATCH_NON_CLASS_TYPE` propagé — a été **ajouté ce jour** :
> `test_dispatch_chain_non_class_catch_type_is_internal_err`
> (catch `e : i32` → `compile_hir_to_module` doit échouer avec
> `CodegenError::Internal { message == msg::CATCH_NON_CLASS_TYPE }`).

### Le fait

`grep` sur tout `hir_codegen/exceptions/` ne retourne aucun `#[test]`, aucun `#[cfg(test)] mod tests`. La couverture du chemin d'erreur repose entièrement sur les samples end-to-end (`tests/samples/control_flow/try_*`, `compile_fail/exceptions/*`) et l'integration corpus.

### Pourquoi c'est un risque ou un bug

Les samples sont la *ground truth* (CONV-034) et couvrent bien les variantes `finally` (normal / return-in-try / return-in-catch / break / continue / nested / uncaught_rethrow / with_defer). Mais ils valident le résultat *observable*, pas la *forme* de l'IR ni les invariants internes du module (ordre clear-then-finally, exhaustivité de la chaîne de dispatch, unicité des labels par site). Le finding 1 ci-dessus est précisément le genre de défaut qu'un sample ne déclenche que sur une combinatoire rare (appel dans un finally sur le chemin de propagation sans try-scope) et qu'un test ciblé sur l'IR émise attraperait directement. CONV-032/033 demande happy-path + au moins un cas d'erreur par unité.

### Correction / durcissement proposé (iso-sémantique)

Ajouter, sans changer le code de production, un `tests.rs` ciblant l'IR via le harness codegen existant (cf. `stmt/tests.rs` qui sert déjà de modèle) :
- `test_dispatch_chain_empty_catches_routes_to_rethrow` (vérifie le branchement direct `dispatch → rethrow`).
- `test_post_call_unwind_no_try_scope_clears_exception_before_finally` (régression du finding 1 : vérifie l'ordre `take_exception` / `finally` sur la branche sans try-scope une fois corrigée).
- `test_match_any_id_unions_subclass_ids` (vérifie la chaîne `icmp eq … or`).
- un cas d'erreur : `catch` sur type non-classe → `CATCH_NON_CLASS_TYPE` propagé (`dispatch.rs:79`).

### Sévérité
**S3** — lacune de couverture sur un module critique pour la sûreté du flot d'erreur.

---

## Ce qui est SAIN (à ne pas « corriger »)

Calibrage honnête pour éviter une régression destructrice :

- **Pas de sûreté mémoire à risque dans ce périmètre.** Aucun `unsafe`, aucun cast pointeur ad hoc, aucun GEP manuel. Le seul deref brut est le chargement du champ `message` à l'offset 0 dans `emit_native_throw_and_unwind` (`throw.rs:146-150`), correctement gardé par le tripwire compile-time `const _: () = assert!(EXCEPTION_MESSAGE_FIELD_INDEX == 0)` (throw.rs:21) doublé du garde runtime `offset_of!` côté runtime. C'est le bon pattern.
- **La chaîne de teardown est SSOT.** `unwind_chain::run` (`ctx/cleanup/unwind_chain.rs`) centralise `defers → synchronized unlocks → FFI-string frees → arena reset` et son ordre est explicitement aligné sur la chaîne clean-exit de `exit.rs`. Un `synchronized (m) { defer X; throw }` observe la même séquence sur le throw que sur un `return`. Pas de double-unlock : `emit_cleanups_above_depth(target)` n'émet que les cleanups *au-dessus* du snapshot du try-scope, les cleanups englobants restant en attente pour leur propre fall-through — raisonnement correct et documenté (`TryScope::cleanup_depth`, emit_state.rs:112-120).
- **La ré-entrance des `finally` est bornée.** `emit_finallies_above_depth` détache les frames `>= floor` (`split_off`) pendant l'émission, ce qui empêche un `return`/`throw` dans un `finally` de re-rentrer le même frame (anti-récursion sur `try { return } finally { return }`) ; les frames sont ré-attachées après. La sémantique « un finally qui sort abruptement supersede le transfert en vol » est correctement réalisée via le garde `current_block_is_terminated`.
- **Le pop du `finally_stack` avant émission inline du finally (try_catch.rs:38-44) est correct** : il garantit qu'un `throw`/`return` dans le corps du `finally` se propage au construct *externe* et non à celui en cours.
- **L'identité de classe cross-module** est correctement gérée : un throw direct intra-module utilise le `TypeId` stampé ; un throw de classe d'exception stdlib traversant un appel passe par `axle_native_throw(name, message)` qui re-résout l'id côté runtime (registre name→id peuplé par le prologue de `main`), et le polling lit `CURRENT_EXCEPTION_CLASS_ID` (id côté user). Cohérent dans les deux directions.
- **Exhaustivité / conventions.** Le dispatcher `stmt/dispatcher.rs` route `TryCatch` / `Throw` sans bras `_` masquant (CONV-003). Tous les labels passent par `labels::LL_TRY_*` / `ll_try_*` (CONV-006), tous les symboles ABI par `axle_common::abi::symbol::*` (CONV-005), tous les messages par `error::msg` (CONV-008). Les `Span` ne sont pas concernés ici (codegen synthétise). Tous les fichiers < 200 lignes (cap 450, CONV-017). Docs `//!` présentes et précises sur chaque fichier.
- **Le `take_exception`-avant-`finally` de la branche try-scope** (post_call_check.rs:72-97) est exactement le bon design — c'est lui qui rend le finding 1 (l'absence du même soin sur l'autre branche) flagrant par contraste.

**Note de modèle mémoire hors-périmètre (pour info, pas un bug codegen-exceptions).** L'objet exception lié dans un `catch` (`emit_catch_handlers`, dispatch.rs:178-198) n'est pas libéré explicitement par ce module quand il n'est pas re-throw. C'est une décision du modèle mémoire / des passes sema (les exceptions sont rares et relèvent du tiering arena/heap décidé en amont), pas du transcripteur codegen. À tracer côté `memory/` si une politique de libération des exceptions captées est souhaitée — ne rien « corriger » ici sans décision sema.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression du fix |
|---|---------|---------------|----------|--------------------------|
| 1 | `finally` exécuté avec le thread-local exception encore armé sur le chemin de propagation sans try-scope → ré-observation parasite + `finally` englobants silencieusement sautés | `post_call_check.rs:107-127` | **S2** | Faible (aligne sur la branche try-scope existante) |
| 4 | Aucun test unitaire dans `exceptions/` (couverture uniquement par samples e2e) | tout le module | **S3** | Nul (ajout de tests) |
| 2 | `match_any_id` panique via `.expect` sur `ids` vide au lieu de propager `internal_err` | `dispatch.rs:133` | **S4** | Nul (chemin nominal inchangé) |
| 3 | `load` mort de `class_slot` quand `catches.is_empty()` | `dispatch.rs:53-57` | **S4** | Nul (déplacement) |

**Action recommandée en premier :** finding 1 — c'est le seul défaut de correction du périmètre, et le correctif est un alignement strict sur un pattern déjà présent et déjà commenté dans le même fichier.

---

## Statut au 2026-07-04

| # | Verdict | Preuve |
|---|---------|--------|
| 1 | **RÉSOLU** | `take_exception_into_ssa` partagé (`post_call_check.rs:74-81,136-166`), re-stash via `emit_unwind_propagation(cg, ptr, class)` (`:115-121`) ; test IR `tests.rs:181` |
| 2 | **RÉSOLU** | `acc.ok_or_else(internal_err(msg::CATCH_CLOSURE_EMPTY))` (`dispatch.rs:130` ; const `error/msg/exception.rs:33`) |
| 3 | **RÉSOLU** | load de `class_val` après l'early-return catches-vides (`dispatch.rs:55-68`) |
| 4 | **RÉSOLU (complété ce jour)** | `exceptions/tests.rs` (5 tests préexistants) + ajout `test_dispatch_chain_non_class_catch_type_is_internal_err` (cas d'erreur `CATCH_NON_CLASS_TYPE`) |
