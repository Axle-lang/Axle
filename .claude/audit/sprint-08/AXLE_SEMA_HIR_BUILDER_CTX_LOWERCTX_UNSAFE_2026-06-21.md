# Audit sprint-08 — `axle_sema::hir_builder::ctx` : LowerCtx / FunctionCtx, gate `unsafe`, cycle de vie des contextes

- **Thématique** : durée de vie du contexte de lowering (per-program vs per-function), équilibrage du compteur `unsafe_depth` / `with_unsafe`, réinitialisation de l'état per-fonction entre deux fonctions, scopes empilés (`bounds`/`null`/`type`).
- **Périmètre lu intégralement** : `ctx/lower_ctx.rs`, `ctx/function_ctx.rs`. Lus en appui (qui appelle qui) : `ctx/snapshot.rs`, `ctx/mod.rs`, `function/builder.rs`, `function/mod.rs`, `passes/lower_decls.rs`, `stmt/mod.rs`, `stmt/block.rs`, `scope.rs`, `null_scope.rs`, `bounds/mod.rs`, `type_scope.rs`, `expr/access_grp/pointer_ops.rs`.
- **Sévérité dominante** : S3 (dette / durcissement défensif). Aucun bug de sûreté mémoire ni de miscompile observable trouvé sur le chemin normal — le code est sain ; les findings ci-dessous sont des fragilités latentes et des écarts de convention.
- **Risque de régression des corrections proposées** : très faible. Toutes iso-sémantiques (réinitialisations supplémentaires sur des champs qui, sur le chemin équilibré actuel, valent déjà leur valeur de départ ; ajustements de commentaires/tests).

---

## Contexte : modèle de cycle de vie observé

`LowerCtx` sépare l'état per-programme (sur `LowerCtx`) de l'état per-fonction (sur `LowerCtx::fn_ctx : FunctionCtx`). Deux mécanismes réinitialisent le `fn_ctx` :

1. **Fonctions séquentielles (top-level, méthodes, ctor, dtor)** — chacune passe par `function::convert*` → `HirFunctionBuilder::build`, qui appelle `ctx.begin_function()` (`builder.rs:221`). `begin_function` (`snapshot.rs:92`) ne touche que **trois** champs : `scope.reset()`, `current_locals.clear()`, `reset_function_ids()` (`next_param_id`/`next_local_id` à 0). Le même `fn_ctx` est **réutilisé** d'une fonction top-level à la suivante (pas de `mem::take`).
2. **Fonctions imbriquées** — passent par `LowerFnCtx::new` (`snapshot.rs:136`) qui fait `mem::take(&mut self.fn_ctx)` → un `FunctionCtx::fresh()` complet (tous les champs neufs, `unsafe_depth = 0`), restauré au `Drop`. Ce chemin-là est intégralement propre.

Le point sensible est donc le chemin **(1)** : `begin_function` ne réinitialise PAS `unsafe_depth`, `bounds_scope`, `null_scope`, `type_scope`, `current_class`, `current_self_param`, `current_ctor_class`. Sur le chemin équilibré actuel ces champs reviennent bien à leur valeur de repos (voir finding #1 pour la démonstration), mais il n'y a aucune défense-en-profondeur : une seule désynchronisation `push`/`pop` (ou un `with_unsafe` non équilibré introduit plus tard) **fuit silencieusement dans la fonction suivante**, sans diagnostic.

---

## Finding #1 — `begin_function` ne remet pas l'état per-fonction « gardé en self » à neuf entre deux fonctions (fragilité latente, pas de défense-en-profondeur)

**Le fait.**

`begin_function` ne réinitialise que 3 champs sur les 11 de `FunctionCtx` :

```rust
// ctx/snapshot.rs:92
pub(crate) fn begin_function(&mut self) {
    self.fn_ctx.scope.reset();
    self.fn_ctx.current_locals.clear();
    self.reset_function_ids();           // next_param_id = 0; next_local_id = 0;
}
```

Champs **non** touchés : `unsafe_depth`, `bounds_scope`, `null_scope`, `type_scope`, `current_class`, `current_self_param`, `current_ctor_class` (`function_ctx.rs:36-63`). Or les fonctions top-level/méthodes se succèdent sur le **même** `fn_ctx` (`passes/lower_decls.rs:48,210,238,258` appellent `function::convert*` directement, sans `LowerFnCtx`). La doc d'en-tête affirme pourtant « Reset by `begin_function` » sur `unsafe_depth` (`function_ctx.rs:21` ; `lower_ctx.rs:82-83`), ce qui est **faux** : `begin_function` ne l'efface jamais.

Pourquoi ça ne casse pas aujourd'hui :
- `unsafe_depth` revient à 0 parce que `with_unsafe` est strictement équilibré (`+= 1` / `-= 1`, fermeture qui retourne par valeur, `lower_ctx.rs:251`) et qu'aucun `panic` n'existe en prod (CONV-023).
- `bounds_scope`/`null_scope`/`type_scope` : le corps de fonction passe par `block::convert` → `with_scope` (`block.rs:29`), qui `push` puis `pop` les 4 scopes de façon équilibrée (`lower_ctx.rs:222`). Au sortir d'une fonction, chaque pile est revenue à 1 frame racine.
- `current_class`/`self`/`ctor` : `builder.rs:258-270` fait un `replace` puis restaure la valeur précédente via `prev_*` — discipline locale correcte.

**Pourquoi c'est un risque.**

C'est une bombe à retardement, pas un bug actif. Le contrat « `begin_function` rend le contexte vierge » est documenté mais non tenu pour 8 champs sur 11. La seule garantie que `unsafe_depth` vaut 0 au début de la fonction N+1 est l'équilibrage parfait de `with_unsafe` dans la fonction N. Le jour où un futur lowerer manipule `unsafe_depth` à la main, ou ajoute un chemin `with_unsafe` qui court-circuite avant le `-= 1` (early `return` introduit dans la fermeture, `?` propagé), **le surplus fuit dans la fonction suivante** : ses opérations raw-pointer passeraient le gate E0707 hors de tout bloc `unsafe`. C'est précisément le type de drift sûreté-mémoire silencieux que le projet bannit. Le `mem::take` du chemin imbriqué offre déjà cette défense ; le chemin séquentiel ne l'a pas.

**Correction / durcissement proposé (iso-sémantique).**

Faire de `begin_function` une vraie remise à zéro per-fonction en réutilisant le mécanisme `fresh()` déjà existant et déjà exhaustif, au lieu d'énumérer 3 champs à la main :

```rust
pub(crate) fn begin_function(&mut self) {
    // Repart d'un FunctionCtx neuf : tout champ per-fn ajouté à
    // FunctionCtx est réinitialisé automatiquement (même garantie
    // que le chemin imbriqué via mem::take), donc unsafe_depth /
    // bounds_scope / null_scope / type_scope ne peuvent pas fuir
    // d'une fonction à la suivante.
    self.fn_ctx = FunctionCtx::fresh();
}
```

Iso-sémantique sur le chemin actuel : `scope.reset()` ≡ `ScopeEnv::new()` (root frame vide + tables vidées), `current_locals.clear()` ≡ `Vec::new()`, `reset_function_ids()` ≡ `next_*_id = 0`, et les autres champs valent déjà leur défaut au point d'appel. Bénéfice : suppression de la duplication (un seul endroit décrit « état per-fn neuf », CONV-026 / SSOT), alignement avec le commentaire d'en-tête, et défense-en-profondeur identique au chemin imbriqué. Si l'on tient à éviter de réallouer les `HashMap` des scopes à chaque fonction (micro-perf), variante minimale : ajouter `self.fn_ctx.unsafe_depth = 0;` + reset des 3 scopes dans `begin_function`, mais la version `fresh()` est la plus robuste et la moins sujette à oubli futur.

**Sévérité** : S3 (dette / durcissement ; pas de bug observable, mais supprime un canal de drift sûreté-mémoire latent et corrige une doc fausse).

---

## Finding #2 — `with_unsafe` / `with_scope` / `with_type_param_scope` non « panic-safe » ; le commentaire prétend l'inverse

**Le fait.**

```rust
// lower_ctx.rs:251
pub(crate) fn with_unsafe<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
    self.fn_ctx.unsafe_depth += 1;
    let r = f(self);                 // si f déroule (panic), le -=1 est sauté
    self.fn_ctx.unsafe_depth -= 1;
    r
}
```

Le commentaire dit : « Balanced so the depth is correct even if `f` short-circuits (it returns by value here). » Idem pour `with_scope` (`lower_ctx.rs:222`, « Both frames pop in the right order even if `f` short-circuits ») et `with_type_param_scope` (`lower_ctx.rs:176`, « can short-circuit without leaking the scope »). C'est exact pour un court-circuit *par valeur* (il n'y a pas de `return`/`?` possible dans une `FnOnce -> R` sans valeur de retour), mais **faux en cas de `panic` dans `f`** : le décrément/`pop` est sauté car ce ne sont pas des gardes `Drop`. Le seul chemin abrupt réellement neutralisé est l'absence de `return` anticipé — pas le panic.

**Pourquoi c'est un risque.**

En prod, le panic est banni (CONV-023), donc le contrat tient *de facto*. Mais : (a) le commentaire affirme une robustesse au court-circuit qui pourrait laisser croire au panic-safety, alors que `LowerFnCtx` (le pattern voisin, `snapshot.rs:155`) prend justement la peine d'être `Drop`-safe (« restored on Drop — even if the body lowering panics ») ; deux helpers du même module donnent des garanties opposées sous le même vocabulaire « short-circuit ». (b) Les tests sema tournent avec des `assert!`/`debug_assert!` (invariants), et un test qui déroule à l'intérieur d'un `with_unsafe` laisserait le `ctx` dans un état incohérent pour les assertions suivantes du même `ctx` réutilisé — angle mineur mais réel.

**Correction / durcissement proposé (iso-sémantique).**

Deux options, au choix :

1. **Documentation honnête (zéro changement de comportement)** : reformuler les trois commentaires pour ne plus suggérer la résistance au panic. Ex. : « Balanced for the normal (non-panicking) return path; production code never panics (CONV-023), so the decrement always runs. » Cela aligne la prose sur la réalité sans toucher au code.
2. **Garde `Drop` (plus robuste, toujours iso-sémantique)** : remplacer le décrément manuel par un petit garde RAII local qui décrémente sur `Drop`, sur le modèle déjà présent (`LowerFnCtx`). Le compteur redescend alors même sous panic — utile pour la stabilité des harnais de test/fuzz qui réutilisent un `ctx`.

Je recommande l'option 1 a minima (corrige une affirmation fausse, CONV-029/030), l'option 2 si l'on veut l'uniformité avec `LowerFnCtx`.

**Sévérité** : S4 (info / commentaire trompeur ; comportement correct sur le chemin prod).

---

## Finding #3 — `instantiate_depth` est borné par convention mais sa gestion vit hors périmètre ; à vérifier côté symétrie incr/decr

**Le fait.**

`lower_ctx.rs:110` documente `instantiate_depth` comme « Bumped at entry, decremented at exit; capped ». Ni l'incrément ni le décrément ni le cap ne sont dans `lower_ctx.rs`/`function_ctx.rs` (champ `pub`, manipulé ailleurs — `stdlib_class/instantiate/*`). Comme `unsafe_depth`, c'est un **compteur à équilibrer manuellement** : s'il est incrémenté sans garde RAII, un retour anticipé (`return Err(...)`, `?`) entre le `+=1` et le `-=1` le laisse non rééquilibré, et comme il vit sur `LowerCtx` (per-programme, jamais remis à zéro par `begin_function`) une fuite **persiste pour tout le reste de la compilation** → cap atteint prématurément → fausses erreurs E00xx « generic too deep » sur des instanciations légitimes ultérieures.

**Pourquoi c'est un risque.**

Risque réel uniquement si le site d'appel n'est pas équilibré ; ce site est hors de mon périmètre assigné, donc je le **signale** sans le trancher. Le motif (compteur per-programme jamais ré-initialisé) est intrinsèquement plus dangereux qu'un compteur per-fonction : il n'a aucun filet de remise à zéro entre fonctions.

**Correction / durcissement proposé (iso-sémantique).**

Hors périmètre pour la correction ; recommandation : auditer `stdlib_class/instantiate/*` (un finding séparé) pour confirmer que `instantiate_depth` est incrémenté/décrémenté via un garde RAII (ou un `with_instantiate_depth` analogue à `with_unsafe`) et qu'aucun `?`/`return` ne saute le décrément. Si oui, ajouter un test `test_instantiate_depth_restored_on_error`.

**Sévérité** : S3 (à vérifier ; signalé, non corrigé ici car hors fichiers assignés).

---

## Finding #4 — `walk_args_for_errors` jette le résultat avec `let _ =` (erreur potentiellement avalée)

**Le fait.**

```rust
// lower_ctx.rs:312
pub(crate) fn walk_args_for_errors(&mut self, args: &[axle_ast::Expression]) {
    for a in args {
        let _ = crate::hir_builder::expr::convert_expression(self, a);
    }
}
```

**Pourquoi c'est (presque) sain.** Le `let _ =` ici est volontaire et correct : `convert_expression` pousse ses diagnostics dans `self.errors` (effet de bord), et l'objectif documenté est précisément la *collecte d'erreurs* — le `HirExpr` produit est sciemment jeté car l'expression conteneur est abandonnée. Ce n'est donc pas un « silent error » au sens CONV (les erreurs ne sont pas avalées, elles sont accumulées dans le sink). Le checklist projet interdit `let _ = ...` quand il masque une `Result`, ce qui n'est pas le cas (`convert_expression` retourne un `HirExpr`, pas un `Result`).

**Correction / durcissement proposé.** Aucune correction de comportement. Optionnel : rendre l'intention plus explicite que `let _ =` en bouclant `for a in args { drop(convert_expression(self, a)); }` n'apporte rien ; le `let _` est idiomatique. Je le liste pour **calibrer** : c'est SAIN, ne pas « corriger ».

**Sévérité** : S4 (info — confirmé sain, anti-faux-positif).

---

## Finding #5 — `// SAFETY:` apposé sur un bloc non-`unsafe` (CONV-030) — adjacent au périmètre

**Le fait.**

Dans `scope.rs:107` (appelé par le cycle de vie du contexte, lu en appui), un commentaire `// SAFETY:` précède un `if let Some(top) = self.frames.last_mut()` — un bloc **sûr**, pas un `unsafe { }`.

**Pourquoi c'est un risque.** CONV-030 réserve le marqueur `// SAFETY:` aux blocs `unsafe`. L'employer sur du code sûr dilue le signal : un lecteur (ou un grep d'audit sûreté) qui cherche les invariants `unsafe` tombe sur un faux positif. Le raisonnement du commentaire (l'invariant ≥1 frame) est juste et utile ; seul le préfixe est inadéquat.

**Correction / durcissement proposé (iso-sémantique).** Renommer le préfixe en `// INVARIANT:` (ou retirer `SAFETY:` et garder la prose). Strictement documentaire.

**Sévérité** : S4 (convention ; fichier adjacent, signalé pour complétude).

---

## Ce qui est SAIN (calibrage anti-correction destructrice)

- **Snapshot/restore des fonctions imbriquées** (`LowerFnCtx`, `snapshot.rs`) : `mem::take` exhaustif + restauration `Drop`-safe. Solide, panic-safe, capture automatique des nouveaux champs. Ne pas y toucher.
- **`with_scope`** : ordre de `pop` inverse du `push` correct (type/null/bounds/scope), 4 piles équilibrées (`lower_ctx.rs:222`).
- **Compteurs d'ids** : `alloc_hir_node_id` (per-programme, monotone, jamais remis à zéro — voulu, transféré à `HirProgram::next_node_id` au `freeze`), `alloc_local_id`/`alloc_param_id` (per-fonction, remis à zéro par `reset_function_ids` — la convention `ParamId(0) == self` est tenue, `builder.rs:225-244`). Cohérent avec la dépendance codegen documentée (`snapshot.rs:78-88`).
- **`lookup_type_or_err`** : ne synthétise jamais `TypeId::new(0)`, émet E0014 et retourne `None` — respecte CONV-025 à la lettre (`lower_ctx.rs:293`).
- **Piles `pop`-safe** (`NullScope`/`BoundsScope`/`TypeScope`/`ScopeEnv`) : toutes gardent le frame racine (`if len > 1`), donc un `pop` parasite ne désynchronise pas la pile — bonne défense.
- **`with_type_param_scope`** : `truncate(prev_len)` rétablit exactement la longueur d'entrée même si `params` est vide (`lower_ctx.rs:176`). Correct.
- **Restauration `current_class/self/ctor`** via `prev_*` dans `builder.rs:258-270` : symétrique, gère le `None` (pas de `replace` ⇒ pas de restauration). Correct.

## Lacunes de tests (CONV-032/033) — précises

- **Aucun test ne vérifie qu'une fonction ne fuit pas `unsafe_depth` vers la suivante.** Ajouter `test_begin_function_clears_unsafe_depth_between_functions` : entrer `with_unsafe`, simuler une fin de fonction (`begin_function`), asserter `!in_unsafe()`. Avec le code actuel ce test **passe déjà** (depth équilibré), mais il verrouille l'invariant que le finding #1 veut rendre structurel — et il échouerait si quelqu'un cassait l'équilibrage de `with_unsafe` sans corriger `begin_function`.
- **Aucun test ne vérifie que `begin_function` remet `bounds_scope`/`null_scope`/`type_scope` à 1 frame.** Ajouter `test_begin_function_resets_per_fn_scopes_to_root` (pousser des frames, appeler `begin_function`, asserter `frame_count() == 1`). N.B. : avec l'implémentation actuelle (qui ne reset pas ces scopes) ce test **échouerait** si on a poussé sans pop — ce qui prouve la fragilité du finding #1 ; il devient vert avec la correction `fresh()`.
- **Pas de cas d'erreur pour `lookup_type_or_err`** dans le module de tests de `lower_ctx.rs` (seul le happy path implicite est couvert ailleurs). Ajouter `test_lookup_type_or_err_unknown_emits_e0014_and_returns_none`.
- `walk_args_for_errors` n'a pas de test direct (un arg invalide ⇒ une erreur accumulée). Ajouter `test_walk_args_for_errors_accumulates_diagnostics`.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | `begin_function` ne réinitialise que 3/11 champs per-fn ; doc affirme reset de `unsafe_depth` (faux) ; pas de défense-en-profondeur sur le chemin séquentiel | `ctx/snapshot.rs:92`, `ctx/function_ctx.rs:21,63`, `ctx/lower_ctx.rs:82` | S3 | `begin_function` → `self.fn_ctx = FunctionCtx::fresh();` |
| 2 | `with_unsafe`/`with_scope`/`with_type_param_scope` non panic-safe alors que le commentaire suggère la résistance au court-circuit | `ctx/lower_ctx.rs:176,222,251` | S4 | Reformuler la doc (option 1) ou garde `Drop` (option 2) |
| 3 | `instantiate_depth` : compteur per-programme jamais ré-initialisé, à équilibrer hors périmètre | `ctx/lower_ctx.rs:110` | S3 | Auditer `stdlib_class/instantiate/*` (finding séparé) ; test `restored_on_error` |
| 4 | `walk_args_for_errors` `let _ =` — confirmé SAIN (collecte d'erreurs voulue) | `ctx/lower_ctx.rs:312` | S4 | Aucune ; ne pas « corriger » |
| 5 | `// SAFETY:` sur bloc non-`unsafe` (adjacent) | `scope.rs:107` | S4 | Renommer `// INVARIANT:` |
| — | Lacunes de tests (unsafe_depth/scopes reset, E0014, walk_args) | `ctx/lower_ctx.rs` (mod tests) | S3 | Ajouter les 4 tests listés |

**Conclusion.** Aucun bug de sûreté mémoire ni de miscompile actif dans le périmètre assigné : le cycle de vie est correct sur le chemin équilibré, et le chemin imbriqué (`LowerFnCtx`) est exemplaire. Le seul durcissement à valeur réelle est le finding #1 — faire de `begin_function` une remise à zéro exhaustive via `FunctionCtx::fresh()`, ce qui ferme un canal de drift `unsafe_depth` latent, corrige une doc fausse, et supprime une duplication, le tout strictement iso-sémantique.
