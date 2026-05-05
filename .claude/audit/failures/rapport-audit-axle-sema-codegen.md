# Rapport d'audit complet — `axle_sema`, `axle_hir`, `axle_codegen`

**Mission** : audit de maintenance (pas d'ajout de feature) sur les trois crates qui forment le pipeline post-parser du compilateur Axle. Le scan a couvert l'intégralité des fichiers source — hiérarchie, types, signatures, corps, tests inline, attributs LLVM, stratégie de cleanup, ordre des passes, invariants entre passes, et chaque cas de chaque match exhaustif sur `HirExprKind` / `HirStmtKind`.

**Périmètre** : `axle_hir` (les types de l'IR partagé), `axle_sema` (la pipeline d'analyse sémantique HIR-first et la production du `HirProgram`), `axle_codegen` (la lower vers LLVM IR via inkwell).

**Hors périmètre** : `axle_parser`, `axle_ast`, `axle_diagnostics`, `axle_common`, `axle_runtime`, `axle_stdlib`, `axle_cli`. Ces crates sont supposés stables et ne sont touchés que par leurs interfaces publiques (signatures consommées par sema/codegen).

**Contraintes maintenues** :

1. Aucune nouvelle fonctionnalité n'est ajoutée. Toute la refactorisation est à isofonctionnalité — les diagnostics existants, les codes d'erreur, les invariants `assert_well_formed`, les stratégies d'allocation actuelles, restent identiques bit-pour-bit.
2. Les tests unitaires existants (y compris ceux marqués `is_failed` / `should_panic` / `must_compile_without_warning`) doivent tous continuer à passer. Aucun test n'est supprimé, seuls certains sont déplacés depuis les modules `mod tests { … }` inline vers des fichiers `tests/` thématiques.
3. Aucun bug mémoire ou pointer introduit. Toute manipulation de `PointerValue`, `BasicValueEnum`, `current_this`, ou des stacks (`defer_stack`, `cleanup_stack`, `arena_stack`) doit rester sound vis-à-vis des règles d'ownership et de la stratégie RAII.
4. Découpage thématique strict — chaque fichier porte une responsabilité unique et nommée, regroupé en sous-dossiers. Les constantes magiques sont centralisées. Les motifs dupliqués deviennent des helpers. L'état partagé sur plusieurs sites est porté par une `struct` avec `self`, jamais par des champs publics épars d'un contexte fourre-tout.
5. La structure HIR doit faciliter les optimisations futures **avant** la génération LLVM. C'est une contrainte forte : la sema produit un `HirProgram` qui est ensuite transformé par des passes HIR-mut (déjà présentes : `const_fold`, `escape::promote_stack_allocations`, `inline_trivial`, `slot_class`, `may_throw`). Le rapport propose comment renforcer cette infrastructure pour que d'autres passes (DCE, CSE, hoisting de `len()`, propagation de constantes inter-procédurale) puissent s'y greffer sans toucher au codegen.

**Format** : ce rapport est rédigé en prose technique dense. Les schémas ASCII annotés représentent les flux de données et de contrôle, avec flèches `→`, `↓`, et légendes inline. Les arbres d'appel utilisent l'indentation. Les plans de refactorisation sont numérotés par étape avec dépendances explicites.

---

## Table des matières

```
0.  Synthèse exécutive
1.  Problèmes identifiés
    1.1  Bugs latents — codegen
    1.2  Bugs latents — sema/HIR
    1.3  Problèmes structurels (architecture, responsabilités)
    1.4  Problèmes de workflow (passes, invariants, ordre)
    1.5  Doublons et code dupliqué
    1.6  Tests inline et organisation
    1.7  Codes d'erreur — incohérences
2.  Architecture corrigée
    2.1  Vue d'ensemble du pipeline
    2.2  Découpage cible de `axle_sema`
    2.3  Découpage cible de `axle_codegen`
    2.4  Schémas de flux des stacks et caches LLVM
    2.5  Découpage cible de `axle_hir`
3.  Plan algorithmique — arbre d'appel exhaustif
    3.1  Sema — `analyze_with_opts` jusqu'aux passes terminales
    3.2  Codegen — `compile_hir_to_module_with_meta` jusqu'à `emit_body`
    3.3  Cleanup chain unifiée — `emit_function_exit` corrigé
    3.4  Traitement par cas exhaustif (HirExprKind, HirStmtKind, HirCallTarget, HirLValue)
4.  Bugs latents anticipés et préventions
5.  Plan de refactorisation par étapes
6.  Annexes
    A.1  Catalogue des codes d'erreur sema (existants, retirés, à renuméroter)
    A.2  Tableau des invariants HIR ↔ codegen
    A.3  Liste des helpers à factoriser
```

---

## 0. Synthèse exécutive

Le pipeline est globalement sain et bien architecturé pour un compilateur de cette taille (≈ 18 000 lignes côté sema+codegen+hir). Le découpage HIR-first est un choix robuste : chaque pass terminale (`flow::check`, `return_type::check`, `exception_check::check`, `escape::promote_stack_allocations`, `const_fold::fold_program`, `inline_trivial::run`, `slot_class::run`, `may_throw::compute`, `ownership::check`) a sa propre responsabilité claire, et la séparation entre la production du HIR (`hir_builder::build_with_ctx`) et les transformations HIR-mut est nette.

**Trois familles de problèmes se dégagent** :

**(1) Bugs latents bien identifiés** — au moins six bugs sérieux ou latents existent dans le code actuel. Les plus critiques : (a) la chaîne de cleanup `defer/pending_cleanups/arena_reset` est implémentée dans **trois sites différents avec trois ordres différents** (`emit_function_exit`, `throw_stmt`, `rethrow_exception`, `synchronized_stmt`), ce qui produit des comportements observables différents selon le chemin de sortie ; (b) `synchronized_stmt` peut leak son frame de cleanup si le body retourne `Err` ; (c) `flow/reachable_return.rs::stmt_terminates` traite chaque `Expression(_)` comme une tail expression, ce qui peut faire passer une fonction non-Unit qui se termine sur un statement-expression sans valeur — c'est un faux-négatif sur E0001 ; (d) le `loop tracker` du flow ownership a des dédupes mais peut produire des faux-positifs sur boucles disjointes.

**(2) Dette d'architecture sans bug fonctionnel** — `LowerCtx` expose 14 champs publics, `program_codegen.rs` fait 826 lignes, `EmitState` 280 lignes avec 4 caches LLVM aux invariants subtils ; `exceptions.rs` côté codegen fait 567 lignes et mélange try/catch + throw + post-call check + dispatch chain + rethrow ; le module `expr/` côté sema a 24 fichiers à plat sans sous-dossiers. Le HIR ne tracke pas certaines informations (args du `super(...)` côté sema) que le codegen reconstitue au prix d'une duplication.

**(3) Code dupliqué et constantes éparses** — au moins six patterns sont répétés sur 3–5 sites (lookup local par `LocalId`, peeling de pointer/array, ctor-of-class, cleanup chain, type-pretty), une partie des messages d'erreur du codegen ont leurs templates centralisés dans `error/msg/*.rs` mais d'autres restent inlinés ; les constantes de séparateurs HIR (`"::"`, `".", "__"`) sont dans `axle_hir::naming` (bon) mais des chaînes parallèles côté sema (`"new"`, `"_new"`, `"__init__"`) ne le sont pas systématiquement.

**Le rapport propose une refactorisation en 8 étapes**, ordonnées par dépendance, qui consolident l'architecture sans changer le comportement observable du compilateur. Chaque étape est isolable, testable indépendamment via les tests existants, et n'introduit aucune feature.

---

## 1. Problèmes identifiés

Cette section liste de manière exhaustive tous les défauts repérés. Chaque entrée porte une catégorie (bug / structurel / workflow / doublon / cosmétique), une localisation précise (fichier + numéro de ligne quand pertinent), une description du symptôme, et — quand applicable — un exemple de scénario qui le déclenche.

### 1.1 Bugs latents — codegen

**B-CG-01 : `synchronized_stmt` peut leaker son frame de cleanup sur une erreur du body**

Localisation : `crates/axle_codegen/src/hir_codegen/synchronized.rs`

Symptôme : la fonction pousse `Cleanup::MutexUnlock` sur `cleanup_stack` ligne 30, puis appelle `lower_block(body)?`. Si `lower_block` retourne `Err(...)`, le `?` propage l'erreur **sans pop le frame**. Conséquence : le `assert_per_function_state_clean` à la fin de `emit_body` panique avec un message générique sur les stacks non vides ; pire, si l'assert n'est plus actif (release build, `debug_assertions` off), la prochaine fonction héritera d'un frame de cleanup orphelin et émettra un `axle_mutex_unlock` sur un pointer null à la première sortie.

Reproducer théorique : un `synchronized(lock) { body }` dont le body contient un cas que codegen rejette (ex: un `lambda` qui n'est pas encore lowered, un `try-with-resources`). L'`Err(unsupported(...))` propagé via `?` quitte la fonction sans pop.

Fix : envelopper le `lower_block` dans une struct RAII (`SyncFrameGuard`) dont le `Drop` pop le frame inconditionnellement, ou un wrapper de pattern `with_pushed(frame, |cg| { body })` qui garantit le pop sur tout chemin.

**B-CG-02 : trois ordres différents pour la cleanup chain `defers / pending_cleanups / arena_reset`**

Localisation : `hir_codegen/exit.rs::emit_function_exit`, `hir_codegen/exceptions.rs::throw_stmt`, `hir_codegen/exceptions.rs::rethrow_exception`.

Symptôme observé en lisant les trois sites :

```
emit_function_exit (exit.rs)        : flush_pending_defers → emit_pending_cleanups → emit_arena_reset_if_used → ret
throw_stmt (exceptions.rs)          : emit_pending_cleanups → flush_pending_defers → emit_arena_reset_if_used → call __axle_throw → unreachable
rethrow_exception (exceptions.rs)   : emit_pending_cleanups → flush_pending_defers → emit_arena_reset_if_used → call __axle_throw → unreachable
synchronized_stmt (synchronized.rs) : pas de chain — body se termine, pop son propre frame, fall through
```

Trois ordres distincts pour ce qui devrait être *une seule* chaîne canonique de sortie de fonction. Conséquences potentielles : un `defer free(ptr)` dans une fonction qui throws s'exécute **avant** un `synchronized_stmt` qui voudrait unlock le mutex, alors qu'un `return ptr` exécute le defer **après** l'unlock. C'est une asymétrie de comportement observable depuis le programme utilisateur.

Fix : centraliser dans une fonction `emit_canonical_exit_chain(cg, ExitReason)` qui choisit l'ordre une fois pour toutes. L'`ExitReason` enum existe déjà (`Return { value }`, `Throw`, `Rethrow`, `Synchronized { unlock_only }`) — il suffit de router toutes les sorties par cette fonction.

**B-CG-03 : `flush_pending_defers` ne nettoie pas son state sur `Err`**

Localisation : `hir_codegen/exceptions.rs::emit_unwind_propagation` (≈ ligne 290), `hir_codegen/exit.rs::flush_pending_defers`.

Symptôme : la fonction itère sur `defer_stack.last_mut()`, pop chaque entry et la lower. Si le lowering d'un defer retourne `Err`, le pattern actuel re-push l'entry pour ne pas perdre le state. Mais d'autres entries déjà pop ne sont pas remises ; et le `pending_cleanups` adjacent (qui a déjà été partiellement consommé) reste dans un état mi-consommé. Sur la fonction suivante, l'`assert_per_function_state_clean` panique avec un message qui ne pointe pas vers la cause racine.

Fix : adopter une discipline transactionnelle. Snapshotter l'état avant le flush (longueur des stacks + caches), si une étape `?`-fail, restaurer l'état au snapshot avant de propager. Comportement utilisateur identique mais state cohérent pour le `assert`.

**B-CG-04 : `lower_llvm_call` pour `HirCallTarget::Method` perd l'optim de pureté**

Localisation : `hir_codegen/calls.rs::lower_llvm_call` (≈ ligne 380).

Symptôme : la fonction prend en paramètre un `callee_id: Option<FunctionId>` qui sert à déterminer si le callee est `pure` (info venant de `may_throw::compute`) et donc s'il faut sauter le `post_call_unwind_check`. Le branche `HirCallTarget::Method` passe `None` :

```rust
HirCallTarget::Method { class, method } => {
    let fid = ...; // résolution
    lower_llvm_call(cg, llvm_fn, args, callee_id: None /* BUG: should be Some(fid) */, span)
}
```

Conséquence : tous les appels de méthode émettent un `landingpad`-like check même quand sema a prouvé `may_throw == false` pour cette méthode. Pas de bug fonctionnel — juste de l'IR mort qui sera DCE'd à -O1+, mais à -O0 le binaire est plus gros et les benchmarks plus lents.

Fix : trivial, passer `Some(fid)` après résolution.

**B-CG-05 : `for-of-range` peut effacer un local externe par shadowing d'id**

Localisation : `hir_codegen/loops/range.rs` (≈ ligne 380, fin de `for_of_range`).

Symptôme : la fonction fait `cg.state.locals.remove(&local_id.0)` à la fin pour libérer le slot d'induction. Mais `LocalId.0` est un `u32` du même espace que toutes les variables locales de la fonction ; si sema a alloué un `LocalId(N)` à une variable utilisateur **qui se trouve avoir le même `N`** que l'induction (ce ne serait pas le cas avec la numérotation actuelle, mais le code ne le garantit pas explicitement), le `remove` casserait l'accès à cette variable.

Aujourd'hui c'est sound parce que `alloc_local_id` est strictement monotone par fonction et la sema n'autorise pas de collision. Mais le code suppose ça implicitement, sans assert. Une refacto future qui réutiliserait des ids (par ex. après un `Unset` qui libérerait un id) introduirait silencieusement un bug.

Fix : changer en `cg.state.locals.remove(&local_id.0).expect("induction local must be bound")` au minimum. Mieux : envelopper dans un `LocalSlotGuard` RAII qui pop l'entry sur `Drop`, sans dépendre du chemin de sortie.

**B-CG-06 : `lower_if` met `unreachable` sur le merge_bb sans vérifier les sibling**

Localisation : `hir_codegen/stmt.rs::lower_if`, ligne ≈ 370.

Symptôme : après avoir lowered both branches, le code teste `if merge_bb.get_first_use().is_none() { build_unreachable() }`. C'est correct dans le cas isolé. Mais si l'`if` est imbriqué dans un autre `if` qui partage le même `merge_bb` (ce qui n'arrive pas avec le code de génération actuel mais reste théoriquement possible si une refacto introduit du sharing de BB pour économiser des nœuds), le `unreachable` casserait le branchement du sibling.

C'est un bug latent — pas activé par le code actuel, mais nourrissant une dette de fragilité.

Fix : audit explicite et commentaire « `merge_bb` n'est jamais partagé : l'`if` en alloue un frais à chaque appel ». Si un jour le sharing devient intéressant, refactorer en passant un flag `is_owned_merge_bb`.

**B-CG-07 : `decl_types::Aliases` LLVM gaspille un slot sans détecter la récursivité**

Localisation : `hir_codegen/decl_types.rs::declare_all`.

Symptôme : un `HirTypeDef::Alias { name, target }` se traduit par une struct LLVM à 1 champ contenant `target` (`{ inner_ty }`). Ce wrapper est inutile au sens LLVM (`%MyInt = type { i32 }` au lieu de directement utiliser `i32`), gaspille un slot dans l'allocation, et ne détecte pas la récursivité (`type A = A` produirait une boucle infinie dans `set_body`).

Aujourd'hui sema rejette les alias récursifs en amont. Mais le rejet n'est pas localement vérifié dans codegen, c'est une dépendance fragile.

Fix : (a) déplier l'alias avant `set_body` (réécrire chaque référence à `User(alias_id)` par son `target`), supprimant le wrapper ; (b) ajouter un `assert!(visited.insert(alias_id), "alias cycle")` au cas où sema laisse passer.

**B-CG-08 : `string_concat` retourne `null` ptr sur `parts.is_empty()` sans `internal_err`**

Localisation : `hir_codegen/strings.rs::string_concat`.

Symptôme : la branche `if parts.is_empty() { return Ok(opaque_ptr_type().const_null()) }` est codée comme un fallback silencieux, alors que sema garantit `parts.len() >= 2` pour tout `HirExprKind::StringConcat`. Si un bug futur produit un `StringConcat` vide, le code génère un null pointer qui crashera le runtime au premier dereference.

Fix : remplacer par `Err(internal_err("StringConcat with no parts — sema invariant violated"))`. Le crash devient une erreur de compilation propre.

**B-CG-09 : `aliasing` dans `for-of-range` idiom peut lower un memcpy sur des buffers identiques**

Localisation : `hir_codegen/loops/idiom.rs::is_same_buffer`.

Symptôme : la fonction `is_same_buffer` essaie de prouver que `src` et `dst` ont le même `LocalId`. Elle ne couvre que le cas où les deux receivers sont des `HirExprKind::Local(id)`. Mais une expression comme `dst[i] = src.field[i]` où `src.field` et `dst` désignent la même mémoire (via aliasing du field, par exemple un struct avec deux pointeurs vers le même heap) passerait le check `is_same_buffer == false` et émettrait un `memcpy` sur des buffers chevauchants — UB selon LLVM.

C'est un faux-négatif d'analyse d'aliasing — pas un bug actif (le code utilisateur normal ne tombe pas dedans), mais une dette potentielle.

Fix : être conservateur. Si l'analyse d'alias n'est pas certaine, fall back sur la boucle scalaire. Aujourd'hui le check est *trop strict* pour le passage à `memcpy` (rejette les vrais cas safe), mais *trop laxiste* pour rejeter les cas dangereux. Inverser : require une preuve positive de non-aliasing (deux LocalId distincts ET pas de field-shared), sinon scalar loop.

### 1.2 Bugs latents — sema/HIR

**B-SEMA-01 : `flow/reachable_return.rs::stmt_terminates` accepte tout `Expression(_)` comme "tail = implicit return"**

Localisation : `crates/axle_sema/src/hir_builder/flow/reachable_return.rs`, dernière clause de `stmt_terminates`.

```rust
fn stmt_terminates(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        // ...
        HirStmtKind::Expression(_) => true,  // ← BUG
        _ => false,
    }
}
```

Symptôme : dans le HIR, `HirStmtKind::Expression(e)` représente une expression-statement, par exemple `42;` ou `func();`. Une vraie *tail expression* (Axle accepte la syntaxe Rust `{ stmts; result }` où `result` n'a pas de `;`) est stockée dans `block.result: Option<HirExpr>`, **pas** dans `stmts`. Le code ci-dessus considère donc qu'une fonction qui se termine sur `42;` est valide, alors que ça devrait fire E0001 (missing return statement).

Reproducer :

```axle
fn f() : i32 {
    42;  // pas de "return", pas de tail (a un `;` final qui le fait Expression-statement)
}
```

Aujourd'hui sema accepte. Codegen lower la function comme tombant en bas du body sans `ret`, ce qui à -O0 produit un `unreachable` automatique inséré par `emit_function_exit`. À -O1+ LLVM peut le poison-undef et retourner n'importe quoi.

Fix : retirer la branche `HirStmtKind::Expression(_) => true`. Une fonction non-Unit qui se termine sur un statement-expression doit fire E0001. Le cas où l'expression EST la valeur de retour passe par `block.result`, qui est déjà géré dans `block_terminates` (`block.result.is_some()` accepte).

**B-SEMA-02 : `consume::check` est branch-blind**

Localisation : `crates/axle_sema/src/hir_builder/ownership/consume.rs`.

Symptôme : la pass E0280 (`own<T>` consommé plus d'une fois) compte les sites de consommation linéairement, sans tenir compte du flow de contrôle. Code utilisateur :

```axle
fn f(own<Box> b) {
    if (cond) { consume(b); }
    else      { consume(b); }
}
```

Ici `b` est consommé exactement une fois sur tout chemin (chaque branche en fait une consommation). Mais le compteur de `consume::check` voit deux occurrences de `consume(b)` et fire un faux-positif E0280.

Le tracker flow-sensitive `ownership/flow/*.rs` couvre ce cas correctement, mais il est gated derrière un flag `--check-flow-ownership` (dans `AnalyzeOptions`). En default, c'est `consume::check` qui tourne et qui fire le faux-positif.

Aujourd'hui le code utilisateur évite ce pattern. Mais c'est une limitation documentée seulement dans des commentaires épars.

Fix : soit (a) faire de `flow` le check par défaut et retirer `consume`, soit (b) garder les deux et faire que `consume` ne fire que sur des cas "trivialement linéaires" (no branching) avec un message d'erreur qui dit "use flow-sensitive check for branchy code". Option (a) recommandée.

**B-SEMA-03 : `function.rs` met `Mutability::Mutable` sur tous les params sans corrélation avec `mut<T>`**

Localisation : `crates/axle_sema/src/hir_builder/function.rs::convert_params`.

Symptôme : le code construit un `Symbol { mutability: Mutability::Mutable, ... }` pour chaque param, sans regarder si le param a été déclaré `mut<T>` ou pas. Conséquence : un param `borrowed<T>` qui ne devrait PAS être mutable accepte quand même les writes (`p = ...`, `p.field = ...`, `*p = ...`).

Le check E0281 (mut never mutated) est tracké dans `ownership/mutate.rs` qui se base sur `f.mut_params()` (qui filtre par `OwnershipKind::Mutable`). Donc la diagnostic est correcte sur "mut not used", mais la *réjection* d'un write sur un param non-mut est manquante. C'est un faux-négatif.

Fix : dans `convert_params`, mapper `OwnershipKind` vers `Mutability` :
- `Owned` / `Mutable` → `Mutability::Mutable`
- `Borrowed` / `Shared` → `Mutability::Const`

Et la pass d'assignment lvalue (déjà existante dans `expr/assignment.rs`) rejettera les writes sur les `Const`-mutability params via le mécanisme existant (E0004 immutable_assignment).

**B-SEMA-04 : `ImportId::new(0)` placeholder hardcodé dans `expr/calls.rs`**

Localisation : `crates/axle_sema/src/hir_builder/expr/calls.rs`, branche `OpaqueImport`.

Symptôme : quand un nom est résolu comme un import opaque (provient d'un `use` mais pas connu par la metadata), le code génère `HirCallTarget::Import(ImportId::new(0))`. Tous les imports opaques partagent donc le même id, ce qui rend impossible toute optimisation ou diagnostic per-import (par ex. "import X jamais utilisé"). Pas de bug fonctionnel — codegen lower `Import(_)` en `Unsupported` quoi qu'il arrive — mais c'est une fausse information dans le HIR.

Fix : allouer un `ImportId` réel via une table d'imports sur le `LowerCtx`, ou, si on veut rester minimaliste, marquer le HIR pour que `validate_references` reject les `ImportId(0)` non-sentinelles.

**B-SEMA-05 : `IdTable::freeze()` panique en release**

Localisation : `crates/axle_sema/src/hir_builder/ctx.rs::IdTable::freeze` et les sites qui assertent post-freeze.

Symptôme : la sema appelle `ctx.naming.ids.freeze()` après `lower_declarations`, et toute insertion ultérieure passe par un `assert!(self.frozen == false, ...)`. C'est un `assert!` (pas `debug_assert!`), donc actif en release. Si une pass terminale (un nouveau check qu'un mainteneur ajouterait sans connaître l'invariant freeze) tente d'insérer une fonction synthétique tardivement, le compilateur **panique en release**, dropping le programme utilisateur dans une stack trace Rust.

Fix : remplacer par une `Result<(), SemanticError>` retournée depuis `insert_function`/`insert_type`. La pass appelante propage le `SemanticError` via le pipeline normal, qui produit une erreur de compilation propre. Conserve le comportement en debug (panic via `expect`) si on veut garder le filet.

**B-SEMA-06 : `loop tracker` du flow ownership peut produire des faux-positifs**

Localisation : `crates/axle_sema/src/hir_builder/ownership/flow/walk.rs::walk_loop_body_fixpoint`.

Symptôme : le fixpoint itère 8 fois max, dédupe les errors par `(code, span)`, et `meet` la state à chaque tour. Le `meet` est conservatif : si une iteration consume une variable et la suivante la lit, l'état devient `MaybeConsumed`. Mais sur une boucle qui consume + rebind sur chaque iteration (`while (cond) { let new_b = make_box(); consume(new_b); }`), le fixpoint peut converger sur `MaybeConsumed` pour `new_b` parce que la rebind ne réinitialise pas la state d'un *binding différent à chaque iteration*. Faux-positif E0505.

C'est un cas connu (commentaire dans `walk.rs` mentionne "le binding du body ne survit pas entre iterations"). Mais le commentaire admet aussi que le code dans son état actuel ne distingue pas un rebind vs. une mutation.

Fix : lors du `meet`, traiter les `LocalId` introduits par un `VariableDecl` *à l'intérieur* du body comme "scope-local" et les retirer de l'état au sortir d'une iteration. Demande une analyse de scope locale dans le walker, mais sound.

**B-SEMA-07 : `passes/lower_decls.rs::on_impl_block` accède `naming.ids.functions_by_name` en direct**

Localisation : `crates/axle_sema/src/hir_builder/passes/lower_decls.rs`, ≈ ligne 156.

Symptôme : au lieu d'utiliser le helper `lookup_function`, le code fait `ctx.naming.ids.functions_by_name.get(&qualified_name)`. C'est un détail de discipline — le helper centralise la logique (notamment le check `frozen` et le sentinel pour les fonctions marquées synthétiques). Sauter le helper rend le code fragile aux changements futurs de la table.

Fix : remplacer par `ctx.naming.ids.lookup_function(&qualified_name)` partout. Trivial.

**B-SEMA-08 : `SemaProgram` façade créée mais jamais utilisée**

Localisation : `crates/axle_sema/src/hir_builder/program.rs`.

Symptôme : un wrapper `SemaProgram` existe avec une API publique (`new`, `into_hir`, `add_function`, …) mais aucun call site dans la codebase. Reste de refactor incomplet.

Fix : soit terminer la migration et faire passer `build_with_ctx` par `SemaProgram` (recommandé — meilleur encapsulation), soit supprimer le fichier.

### 1.3 Problèmes structurels (architecture, responsabilités)

**S-01 : `LowerCtx` mélange état per-fonction et état per-programme**

Localisation : `crates/axle_sema/src/hir_builder/ctx.rs`.

Symptôme : la struct expose 14 champs publics, mélangeant :
- État per-programme : `program`, `naming` (ids+sigs), `errors`, `stdlib_meta`, `is_stdlib_module`, `analyze_opts`.
- État per-fonction : `current_function_name`, `current_class`, `current_locals`, `scope`, `bounds_scope`, `next_local_id`, `next_param_id`.
- État per-expression : `next_hir_node_id`.

Les RAII guards `LowerFnCtx::new(ctx)` puis `drop` font la save/restore du state per-fonction, mais le pattern est manuel et propice aux bugs si on oublie d'inclure un nouveau champ.

Fix : extraire trois structs :
- `ProgramCtx` : tout ce qui survit toute la sema run.
- `FunctionCtx<'p>` : référence à `ProgramCtx` + l'état per-fonction. Construit en début de `convert_function`, dropped à la fin.
- `ExprCtx<'f>` : référence à `FunctionCtx` + counter local. Pour le HIR-id allocation.

Avec cette structure, le pattern RAII devient automatique : pas de save/restore manuel, le borrow checker enforce l'isolation.

**S-02 : `program_codegen.rs` à 826 lignes, responsabilités multiples**

Localisation : `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs`.

Le fichier porte :
1. La struct `ProgramCodegen<'ctx, 'hir>` et son construction (`new`, `from_meta`).
2. La pipeline de compilation (`compile`, `compile_hir_to_module_with_meta`).
3. 8 caches LLVM (`functions`, `decl_cache`, `runtime_fn_cache`, `printf_d_cache`, `printf_pd_cache`, `string_global_cache`, `arena_alloc_cache`, `runtime_purity_cache`).
4. Les helpers utilitaires (`current_function`, `opaque_ptr_type`, `const_bool`, `const_int_…`, `unit_placeholder`).
5. Les helpers d'extern declaration (`declare_runtime_fn`, `apply_runtime_purity_attrs`).
6. La gestion des cleanup stacks (`flush_pending_defers`, `emit_pending_cleanups`).

Fix : éclater en :
- `ctx/program_codegen.rs` (≈ 200 lignes) — la struct et sa construction + la pipeline.
- `ctx/llvm_caches.rs` (≈ 200 lignes) — les 8 caches et leurs helpers de lookup/insert.
- `ctx/runtime_decls.rs` (≈ 150 lignes) — `declare_runtime_fn` et `apply_runtime_purity_attrs`.
- `ctx/cleanup_orchestrator.rs` (≈ 150 lignes) — la gestion centralisée des stacks (cf. B-CG-02).
- `ctx/llvm_helpers.rs` (≈ 100 lignes) — les `const_*` / `opaque_ptr_type` / `unit_placeholder`.

**S-03 : `EmitState` à 280 lignes, 4 caches à invariants subtils**

Localisation : `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs`.

`EmitState` porte :
- `locals: HashMap<u32, LocalSlot>`
- `params: HashMap<u32, ParamSlot>`
- `current_class: Option<u32>`, `current_this: Option<u32>`
- `defer_stack: Vec<Vec<HirStmt>>`
- `cleanup_stack: Vec<Vec<Cleanup>>`
- `arena_stack: Vec<ArenaFrame>`
- `loop_stack: Vec<LoopTarget>`
- `local_load_cache: HashMap<u32, BasicValueEnum>`
- `param_load_cache: HashMap<u32, BasicValueEnum>`
- `heap_ptr_cache: HashMap<HeapPtrSlot, PointerValue>`
- `current_block: Option<BasicBlock>` (pour invalidate_caches_for_block)
- `local_slot_classes: HashMap<u32, SlotClass>`

Les invariants entre ces structures sont subtils :
- Les caches `local_load_cache` / `param_load_cache` se vident à chaque changement de BB et à chaque appel qui peut leak des aliases (`clear_local_load_cache`).
- `heap_ptr_cache` survit cross-BB pour les locals déclarés dans le BB d'entry (dominator-stable), mais pas pour ceux mid-block.
- `cleanup_stack` et `defer_stack` doivent rester équilibrés (push/pop) sur tout chemin de sortie.
- `loop_stack` ne contient que des entries du loop courant (les loops nested empilent).

Aucun de ces invariants n'est testé directement. `assert_per_function_state_clean` à la fin de `emit_body` vérifie que les stacks sont vides, mais pas l'équilibre des caches en cours.

Fix : 
1. Diviser `EmitState` en deux : `EmitStateLong` (locals/params/class/this/slot_classes) qui survit toute la fonction, `EmitStateScoped` (les 5 stacks et 3 caches) avec une RAII guard par scope.
2. Ajouter `debug_assert_eq!(self.cleanup_stack.len(), self.defer_stack.len())` à chaque entrée/sortie de bloc — invariant que codegen maintient implicitement.
3. Ajouter une fonction `EmitState::snapshot() -> EmitSnapshot` et `restore(snap)` pour la transactionnalité (cf. B-CG-03).

**S-04 : `exceptions.rs` à 567 lignes, 5 responsabilités**

Localisation : `crates/axle_codegen/src/hir_codegen/exceptions.rs`.

Couvre :
1. `try_catch_stmt` — le try-block + dispatch sur les catch clauses.
2. `throw_stmt` — l'évaluation du operand + appel runtime.
3. `emit_unwind_propagation` — la propagation après un call qui peut throw.
4. `dispatch_chain` — le chain de comparaisons de type pour les multi-catch.
5. `rethrow_exception` — `throw e;` dans un catch body.

Fix : éclater en `exceptions/{try_catch.rs, throw.rs, unwind.rs, dispatch.rs, rethrow.rs, mod.rs}`. Le fichier `mod.rs` re-exporte et garde les types partagés (`CatchClauseLowering`, `DispatchChain`).

**S-05 : `expr/` côté sema à 24 fichiers à plat**

Localisation : `crates/axle_sema/src/hir_builder/expr/`.

Les 24 fichiers sont thématiques mais sans hiérarchie : `arith_binary`, `bit_binary`, `cmp_binary`, `logic_binary`, `range_binary` sont 5 binaires séparés ; `literals`, `identifier`, `this_expr`, `scoped_path` sont 4 leaves. Ça rend la navigation lourde.

Fix : créer `expr/binary/` (5 fichiers), `expr/leaves/` (4 fichiers), `expr/control/` (`control`, `match_expr`, `lambda`), `expr/calls/` (`calls`, `concurrency`), `expr/access/` (`access`, `pointer_ops`, `lvalue`), `expr/mem/` (`allocation`, `collections`), `expr/coerce/` (`type_ops`, `unary`, `string_concat`, `assignment`).

**S-06 : `hir_codegen/mod.rs` re-exporte `ctx::*` au super:: pour rétrocompat**

Localisation : `crates/axle_codegen/src/hir_codegen/mod.rs`.

Symptôme : le fichier fait `pub(super) use ctx::{ProgramCodegen, EmitState, ...}` puis `use super::*` dans les sous-modules, ce qui crée un namespace plat fragile. Si une refacto renomme un type dans `ctx/`, tous les sous-modules cassent.

Fix : forcer chaque sous-module à `use super::ctx::ProgramCodegen` explicitement. Suppression des re-exports flottants.

**S-07 : `HIR ne tracke pas certaines informations`**

Symptôme : le HIR `HirSuperCall { args }` ne porte pas la classe parente résolue. Le codegen recalcule à chaque site via `cg.indices.class_bases[current_class]`. Idem pour le ctor du parent, recalculé via `cg.indices.constructors[base_id]`.

Fix : enrichir `HirSuperCall { base_class: TypeId, base_ctor: FunctionId, args: Vec<HirExpr> }`. Sema résout une fois, codegen lit. Bonus : le HIR devient self-validating (un `validate_references` peut vérifier `base_class` est une class et `base_ctor` est dans son `methods`).

**S-08 : `callee_keeps_arg` dans escape/collector trop conservateur**

Localisation : `crates/axle_sema/src/hir_builder/escape/collector.rs::callee_keeps_arg`.

Symptôme : la fonction retourne `true` (= "le callee keep le pointer, donc l'arg doit être heap") pour tout callee dont la signature n'est pas connue (ex: un import, un lambda). C'est sound mais empêche la promotion stack pour beaucoup de cas légitimes.

Fix : raffiner — par défaut `true`, mais distinguer :
- Constructor → toujours `true` (le `this` lui-même garde l'arg)
- Method sur class où la signature est connue → consult `OwnershipKind` du param correspondant
- Free function où la signature est connue → idem
- Import / Lambda → `true` (no info)
- Builtin → consult un table (par ex. `print` keep ses args parce que printf, mais `exit` n'en keep aucun)

### 1.4 Problèmes de workflow (passes, invariants, ordre)

**W-01 : `assert!` au lieu de `debug_assert!` sur le freeze de `IdTable`**

Cf. B-SEMA-05.

**W-02 : ordre des passes terminales documenté dans `mod.rs` mais pas testé**

Localisation : `crates/axle_sema/src/hir_builder/mod.rs::build_with_ctx`.

Symptôme : l'ordre est `const_fold → escape → ownership → exception_check → flow → return_type → range_check → inline_trivial → slot_class → may_throw`. Cet ordre matters :
- `const_fold` doit tourner avant `range_check` (sinon `arr[2+3]` n'est pas reconnu out-of-bounds).
- `escape` doit tourner avant `slot_class` (la promotion stack change le `slot_class` calculé).
- `ownership` doit tourner après le HIR built mais avant `flow` qui dépend de la conformité ownership pour ses bool-condition checks.
- `inline_trivial` doit tourner avant `may_throw` (l'inlining peut changer la conclusion `may_throw`).

Aucun test ne fixe cet ordre. Une refacto qui inverse deux passes pourrait casser silencieusement les diagnostics.

Fix : ajouter un test dans `tests/invariants.rs` qui : (a) construit un programme déclenchant un cas de chaque dépendance, (b) tourne la pipeline avec les passes shuffled (par ex. `slot_class` avant `escape`), (c) assert qu'un diagnostic ou un attribut est manquant. Documente l'ordre par construction.

**W-03 : Errors accumulés sans ordre déterministe entre passes**

Localisation : `LowerCtx::err`, et les passes terminales qui pushent dans `program.errors` ou `errors: Vec<SemanticError>`.

Symptôme : la pipeline accumule errors dans un même `Vec`, mais l'ordre dépend de l'ordre des passes. Un test qui vérifie le contenu d'un `Vec<SemanticError>` est sensible à des refactos triviales.

Fix : trier les errors par `(span, code)` à la fin de `analyze_with_opts`. Tests deviennent stables. Bonus : facilite la consommation par les LSPs et les CLIs.

**W-04 : `is_failed` dans les tests inline**

Localisation : un nombre significatif de tests dans `crates/axle_sema/src/tests/error_cases.rs` sont marqués `is_failed` ou utilisent `should_panic`.

Symptôme : ces tests sont des fixtures négatives qui doivent rester négatives. Mais ils sont mélangés aux tests positifs dans le même fichier. Un mainteneur peut les confondre.

Fix : organiser `tests/` en :
- `tests/core/positive/` — tests qui doivent passer.
- `tests/core/negative/` — tests `is_failed` / `should_panic`.
- `tests/invariants.rs` — invariants cross-pass.

### 1.5 Doublons et code dupliqué

**D-01 : Lookup de local par `LocalId` répété sur 4+ sites**

Pattern :
```rust
cg.state.locals.get(&local_id.0)
    .ok_or_else(|| internal_err(msg::local_not_bound("ctx", local_id.0)))?
```

Sites : `expr.rs::load_local`, `mem/index.rs`, `assignment/lvalue.rs`, `aggregates/this_expr.rs`, `loops/range.rs`, `match_expr.rs`.

Fix : helper sur `ProgramCodegen` :
```rust
fn resolve_local(&self, id: LocalId, ctx: &str) -> Result<LocalSlot<'ctx>, CodegenError>
fn resolve_param(&self, id: ParamId, ctx: &str) -> Result<ParamSlot<'ctx>, CodegenError>
```

**D-02 : Pattern de cleanup chain répété 3 fois avec ordres différents**

Cf. B-CG-02. Fix unifié.

**D-03 : Pattern de receiver peeling répété**

Pattern : `peel_pointer / peel_array / peel_indexable / receiver_type_id` apparaissent dans `expr/access.rs`, `mem/field.rs`, `mem/index.rs` avec des variantes mineures.

Fix : helper `HirType::peel_to_addressable_root() -> &HirType` qui peel `HeapOwned`, `HeapShared`, `Borrow`, `ArenaRef` jusqu'à toucher un `User`, `Array`, `Tuple`, ou primitive.

**D-04 : Lookup de ctor par `ctor_of(name) → lookup_function`**

Pattern :
```rust
let qualified = naming::ctor_of(&class_name);
let fid = ctx.naming.ids.lookup_function(&qualified)?;
```

Sites : `sema may_throw`, `sema indices` (en fait directement dans `axle_hir::indices::TypeIndices::compute`), `codegen TypeIndices`. Plus indirectement dans `escape/collector.rs`.

Fix : `axle_hir::indices::TypeIndices` est déjà la centralisation côté HIR. Faire que sema l'utilise plutôt que de re-lookup. Côté codegen, c'est déjà fait via `cg.indices.constructors`.

**D-05 : `LowerCtx::is_assignable_in` vs `assignability::is_assignable_with_class_base` vs `walk_class_base`**

Trois entrées API pour la même question "is X assignable to Y" :
- `LowerCtx::is_assignable_in(from, to, ctx)` — façade méthode
- `assignability::is_assignable_with_class_base(from, to, ctx, class_base)` — function libre
- `assignability::walk_class_base(types, sub, sup)` — pour le cas spécifique des classes

Le fichier `assignability.rs` documente déjà la rationale de chaque API, mais le nommage prête à confusion.

Fix : renommer en :
- `is_assignable_in_ctx(from, to, ctx)` (méthode) — pour le call site qui a un `LowerCtx`
- `is_assignable_with_classes(from, to, ctx, &[(TypeId, HirTypeDef)])` — pour les late passes
- `is_subclass_of(types, sub, sup)` — primitive de hiérarchie

**D-06 : `pretty_type` accessible via `LowerCtx` ET via free function**

Localisation : `LowerCtx::pretty_type(&self, ty: &HirType) -> String` dans `ctx.rs`, et `pretty::pretty_type(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> String` dans `pretty.rs`.

C'est intentionnel (les late passes n'ont pas de `LowerCtx`), mais la duplication dans la documentation/comments est lourde.

Fix : `LowerCtx::pretty_type` devient un one-liner `pretty_type(&self.program.types, ty)`. Une seule implémentation, un seul lieu de maintenance.

### 1.6 Tests inline et organisation

**T-01 : Tests inline dans presque tous les fichiers**

Pratiquement chaque fichier de sema/codegen a un `#[cfg(test)] mod tests { ... }` à la fin, parfois jusqu'à 50% des LOC du fichier. Exemples : `assignability.rs` (590 lignes dont ≈ 250 de tests), `program.rs` (619 lignes dont ≈ 60 de tests).

Conséquences :
- Lecture du code mélange code de production et code de test.
- Compile time augmenté pour le release (les `cfg(test)` sont dropped, mais le parser doit tout traverser).
- Refacto plus lourd : déplacer une fonction nécessite déplacer ses tests.

Fix : extraire chaque `mod tests` dans un fichier sibling `xxx_tests.rs` quand il dépasse 50 lignes. Pour les modules organisés en sous-dossier (par ex. `expr/`), créer `expr/tests/` avec un fichier par module testé.

**T-02 : Pas de séparation positive vs négative**

Cf. W-04.

**T-03 : Tests cross-pass dispersés**

Localisation : les tests qui vérifient l'interaction entre passes (par ex. "const_fold avant range_check fait que `arr[2+3]` est diagnostiqué") sont éparpillés selon où ils ont été écrits initialement.

Fix : centraliser dans `tests/invariants.rs`. Cf. W-02.

### 1.7 Codes d'erreur — incohérences

Cf. annexe A.1 pour le détail. Résumé :

- E0007, E0010, E0011, E0012 sont retirés mais leurs numéros sont réservés (créant des trous).
- E0517 est mentionné dans `04-SEMA.md` mais absent de `error/code.rs`.
- E0001 est utilisé pour 25+ rules différentes (anciennement "type mismatch generic", devenu un fourre-tout).
- Les codes E0501–E0508 sont consacrés au flow ownership mais E0502, E0503, E0507 sont skipped (réservés pour des règles non-encore implémentées).

Fix recommandé : documenter explicitement les trous dans `error/code.rs`, garder la stabilité (pas de renumérotation des codes existants), mais éclater les usages d'E0001 en sous-codes plus spécifiques quand le diagnostic est suffisamment distinct (ex: E0001 type-mismatch sur arith → E0030, E0001 deref non-pointer → E0031, etc.). Ce dernier point est un changement observable utilisateur — à proposer comme une étape distincte du refacto, optionnel.

---

## 2. Architecture corrigée

Cette section présente l'architecture cible — le découpage que la refactorisation doit produire. Les schémas ASCII annotés montrent les flux de données et de contrôle. Les flèches `→` représentent un flux de données (X produit, Y consomme), `↓` un flux de contrôle (X tourne, puis Y), `╳` une dépendance bloquée (X ne peut pas accéder à Y), `═══` une barrière forte (par ex. après le freeze d'IdTable).

### 2.1 Vue d'ensemble du pipeline

```
                          ┌─────────────────────────────────────────┐
                          │   axle_parser (hors périmètre)          │
                          │   AST = axle_ast::Program               │
                          └──────────────────┬──────────────────────┘
                                             │ AST
                                             ▼
            ┌════════════════════════════════════════════════════════════┐
            ║                       axle_sema                              ║
            ║                                                              ║
            ║   ┌─────────────────────────────────────────────────────┐   ║
            ║   │  hir_builder/passes  (ordre fixe, voir 3.1)          │   ║
            ║   │                                                       │   ║
            ║   │  Pass 0   synthesize_prelude  ─┐                     │   ║
            ║   │  Pass 1   synthesize_imports   │ AST → HIR           │   ║
            ║   │  Pass 2   preregister_ids      │ skeleton            │   ║
            ║   │  Pass 3   preregister_signats  │ + tables            │   ║
            ║   │  Pass 4   lower_declarations  ─┘                     │   ║
            ║   │  ════ FREEZE IdTable ════════════════════════════    │   ║
            ║   │  Pass 5   const_fold            ─┐                   │   ║
            ║   │  Pass 6   escape::promote        │ HIR-mut           │   ║
            ║   │  Pass 7   ownership::check       │ (passes           │   ║
            ║   │  Pass 8   exception_check        │  tournent dans    │   ║
            ║   │  Pass 9   flow::check            │  cet ordre        │   ║
            ║   │  Pass 10  return_type::check     │  exact —          │   ║
            ║   │  Pass 11  range_check            │  cf. § 2.6 et W-02)│  ║
            ║   │  Pass 12  inline_trivial         │                   │   ║
            ║   │  Pass 13  slot_class             │                   │   ║
            ║   │  Pass 14  may_throw::compute    ─┘                   │   ║
            ║   └─────────────────────────────────────────────────────┘   ║
            ║                              │                               ║
            ║                              │ Result<HirProgram,            ║
            ║                              ▼          Vec<SemanticError>>  ║
            ╚════════════════════════════════════════════════════════════╝
                                             │
                                             ▼
            ┌════════════════════════════════════════════════════════════┐
            ║                     axle_codegen                             ║
            ║                                                              ║
            ║   ┌─────────────────────────────────────────────────────┐   ║
            ║   │  hir_codegen/ProgramCodegen::compile                 │   ║
            ║   │                                                       │   ║
            ║   │  Step 1   decl_types::declare_all                    │   ║
            ║   │            (opaque struct + set_body)                │   ║
            ║   │  Step 2   functions::declare_all                     │   ║
            ║   │            (LLVM FunctionValue par HIR fn)           │   ║
            ║   │  Step 3   mcg.freeze_functions                       │   ║
            ║   │            (lock l'index function_id ↔ FunctionValue)│   ║
            ║   │  Step 4   TypeIndices::compute                       │   ║
            ║   │  Step 5   functions::emit_body  (par fonction)       │   ║
            ║   │            ├─ EmitFnCtx::new                         │   ║
            ║   │            ├─ bind_parameters                        │   ║
            ║   │            ├─ lower_block                            │   ║
            ║   │            └─ emit_function_exit (si pas terminé)    │   ║
            ║   └─────────────────────────────────────────────────────┘   ║
            ║                              │                               ║
            ║                              │ inkwell::Module               ║
            ╚══════════════════════════════│═══════════════════════════════╝
                                           │
                                           ▼
                          ┌──────────────────────────────────┐
                          │  Compiler::run_ir_passes (-O1+)  │
                          │  → bitcode / object / link       │
                          └──────────────────────────────────┘
```

**Légende** :
- Cadre `═══` : périmètre du crate.
- Une passe ne peut consommer qu'une dépendance d'un cadre supérieur (ou d'un crate déjà compilé). Le HIR est produit par sema, consommé par codegen ; la barrière est franchie via `&HirProgram`.
- Le freeze de l'`IdTable` est une **frontière interne sema** : avant freeze, les passes 0–4 peuvent insérer des fonctions / types ; après freeze, les passes 5–14 lisent uniquement.

### 2.2 Découpage cible de `axle_sema`

```
crates/axle_sema/src/
│
├── lib.rs                           — point d'entrée `analyze_with_opts`, type SemanticResult
├── error/
│   ├── mod.rs                       — re-export ErrorCode + SemanticError
│   ├── code.rs                      — l'enum ErrorCode (intact)
│   ├── diag.rs                      — struct SemanticError + macro def_error!
│   └── msg/
│       ├── mod.rs
│       ├── access.rs                — call-site / member-access / visibility
│       ├── arith.rs                 — arith / cmp / logic / bit / unary / div-by-zero
│       ├── bounds.rs                — index OOB / negative / unprovable / overflow
│       ├── exception.rs             — checked-exceptions
│       ├── flow.rs                  — break/continue/return placement, conditions
│       ├── name.rs                  — undefined / duplicate / shadowing / reserved
│       ├── ownership.rs             — E0280 / E0281 / E0501-E0508
│       ├── types.rs                 — type-mismatch family
│       └── internal.rs              — invariant violations
│
├── pretty.rs                        — pretty_type + pretty_type_id (intact)
├── span_index.rs                    — SpanIndex pour LSP (intact)
├── assignability.rs                 — is_assignable / walk_class_base / numeric_rank
│                                       (renommages cf. D-05, comportement identique)
│
└── hir_builder/
    │
    ├── mod.rs                       — build_with_ctx, AnalyzeOptions, build_hir_with_opts
    ├── ctx/                         — NOUVEAU : éclate `ctx.rs` 
    │   ├── mod.rs                   — re-exports
    │   ├── program_ctx.rs           — struct ProgramCtx (état per-program)
    │   ├── function_ctx.rs          — struct FunctionCtx<'p> (état per-fn, RAII auto)
    │   ├── expr_ctx.rs              — struct ExprCtx<'f> (counter HIR-id)
    │   ├── id_table.rs              — struct IdTable + insert/lookup/freeze
    │   ├── signature_table.rs       — struct SignatureTable (method_tables, layouts, …)
    │   ├── helpers.rs               — méthodes is_assignable_in / make_expr / make_error
    │   └── err.rs                   — méthode err / errs accessor
    │
    ├── tables.rs                    — FieldLayoutEntry, MethodEntry (data types pures)
    ├── scope.rs                     — ScopeEnv (intact)
    ├── builtins.rs                  — re-export axle_hir::builtins (intact)
    │
    ├── declaration_visitor.rs       — DeclarationVisitor trait + walk_declarations
    │
    ├── passes/                      — passes 0–4 (build HIR skeleton + bodies)
    │   ├── mod.rs
    │   ├── synthesize_prelude.rs    — extrait depuis mod.rs
    │   ├── synthesize_imports.rs    — extrait depuis mod.rs
    │   ├── preregister_ids.rs
    │   ├── preregister_signatures.rs
    │   └── lower_declarations.rs
    │
    ├── function.rs                  — convert_function (driver per-fn)
    ├── function_builder.rs          — HirFunctionBuilder (lower body)
    │
    ├── stmt/                        — AST stmt → HIR stmt
    │   ├── mod.rs                   — dispatcher convert_statement
    │   ├── block.rs
    │   ├── exceptions.rs
    │   ├── if_stmt.rs
    │   ├── loops.rs
    │   ├── misc.rs
    │   ├── return_stmt.rs
    │   ├── switch.rs
    │   └── var_decl.rs
    │
    ├── expr/                        — AST expr → HIR expr (RÉORGANISÉ — cf. S-05)
    │   ├── mod.rs                   — dispatcher convert_expression
    │   ├── leaves/
    │   │   ├── mod.rs
    │   │   ├── literals.rs
    │   │   ├── identifier.rs
    │   │   ├── this_expr.rs
    │   │   └── scoped_path.rs
    │   ├── binary/
    │   │   ├── mod.rs               — dispatch_binary
    │   │   ├── arith.rs
    │   │   ├── bit.rs
    │   │   ├── cmp.rs
    │   │   ├── logic.rs
    │   │   └── range.rs
    │   ├── unary.rs
    │   ├── coerce/
    │   │   ├── mod.rs
    │   │   ├── type_ops.rs           — cast / type_check
    │   │   └── string_concat.rs
    │   ├── access/
    │   │   ├── mod.rs
    │   │   ├── field.rs              — extrait depuis access.rs
    │   │   ├── pointer_ops.rs
    │   │   └── lvalue.rs
    │   ├── mem/
    │   │   ├── mod.rs
    │   │   ├── allocation.rs
    │   │   └── collections.rs
    │   ├── control/
    │   │   ├── mod.rs                — block_expr / async_block / ternary / if_expr
    │   │   ├── match_expr.rs
    │   │   └── lambda.rs
    │   ├── calls/
    │   │   ├── mod.rs
    │   │   ├── function_call.rs
    │   │   ├── method_call.rs
    │   │   ├── constructor.rs
    │   │   └── concurrency.rs        — spawn / await
    │   └── assignment.rs
    │
    ├── types/                       — AST types → HIR types
    │   └── mod.rs
    │
    ├── type_def.rs                  — declarations de types → HirTypeDef
    │
    ├── stdlib_class/                — synthèse des classes stdlib
    │   ├── mod.rs
    │   ├── free_function.rs
    │   ├── native_fn.rs
    │   └── type_ref.rs
    │
    ├── ownership/                   — Pass 7
    │   ├── mod.rs
    │   ├── consume.rs                — E0280 (linéaire)
    │   ├── mutate.rs                 — E0281 (mut never used)
    │   └── flow/                    — E0501-E0508 (flow-sensitive)
    │       ├── mod.rs
    │       ├── state.rs
    │       ├── tracker.rs
    │       ├── walk.rs
    │       └── diagnostics.rs
    │
    ├── escape/                      — Pass 6
    │   ├── mod.rs
    │   ├── collector.rs
    │   ├── promoter.rs              — extrait : la phase de réécriture
    │   └── tests.rs
    │
    ├── flow/                        — Pass 9
    │   ├── mod.rs
    │   ├── bare_return.rs
    │   ├── bool_condition.rs
    │   ├── break_continue.rs
    │   └── reachable_return.rs
    │
    ├── exception_check.rs           — Pass 8
    ├── return_type.rs               — Pass 10
    ├── range_check.rs               — Pass 11
    ├── const_fold.rs                — Pass 5
    ├── inline_trivial.rs            — Pass 12
    ├── slot_class.rs                — Pass 13
    ├── may_throw.rs                 — Pass 14
    │
    ├── bounds/                      — helpers consultés par Pass 11 et stmt/loops
    │   ├── mod.rs
    │   ├── infer.rs
    │   └── propagate.rs
    │
    ├── int_eval/
    │   ├── mod.rs
    │   └── limits.rs
    │
    └── tests/                       — TESTS RÉORGANISÉS (cf. T-01..T-03)
        ├── mod.rs
        ├── invariants.rs            — invariants cross-pass (W-02, W-03)
        ├── core/
        │   ├── mod.rs
        │   ├── positive/
        │   │   ├── mod.rs
        │   │   ├── declarations.rs
        │   │   ├── control_flow.rs
        │   │   ├── operators.rs
        │   │   ├── types.rs
        │   │   ├── scope.rs
        │   │   └── imports.rs
        │   └── negative/
        │       ├── mod.rs
        │       ├── name_errors.rs
        │       ├── type_errors.rs
        │       ├── flow_errors.rs
        │       ├── ownership_errors.rs
        │       └── exception_errors.rs
        └── per_module/              — tests extraits depuis les `mod tests` inline
            ├── assignability_tests.rs
            ├── escape_tests.rs
            ├── ownership_consume_tests.rs
            ├── ownership_flow_tests.rs
            ├── const_fold_tests.rs
            ├── range_check_tests.rs
            └── ...
```

**Points clés du découpage** :

1. **`ctx/` est éclaté** : la struct fourre-tout `LowerCtx` devient `ProgramCtx + FunctionCtx + ExprCtx`, chacune avec une frontière de propriété claire. Le `LowerFnCtx::new` actuel (RAII manuel) disparaît au profit du borrow-checker qui fait respecter automatiquement l'isolation.

2. **`expr/` gagne une hiérarchie** : 7 sous-dossiers thématiques au lieu de 24 fichiers à plat. Navigation, search-and-replace et code review tous accélérés.

3. **`tests/` séparé positif/négatif/per-module** : chaque cas a sa place, plus de mélange. Les tests inline restent dans les fichiers où l'invariant testé est strictement local (ex: `is_assignable` sur `assignability.rs`), mais quand un test couvre plusieurs fichiers ou un comportement cross-pass, il migre vers `tests/`.

4. **Constantes centralisées** : `axle_hir::naming` reste la source de vérité pour `"::"` / `"."` / `"__"` / `__ctor` / `__dtor` / `self` / `Future` / `AsyncFuture`. Tout fichier qui formate un nom de fonction qualifié doit passer par `naming::ctor_of`, `naming::qualify`, etc. Audit grep pendant le refactor pour traquer les hardcodes.

### 2.3 Découpage cible de `axle_codegen`

```
crates/axle_codegen/src/
│
├── lib.rs                           — re-exports (intact)
├── compiler.rs                      — Compiler builder (intact, hors `run_ir_passes` cleanup)
├── target.rs                        — TargetSpec (intact)
├── abi_resolver.rs                  — AbiResolver (intact)
├── runtime/mod.rs                   — shim legacy (intact)
├── labels.rs                        — constantes de label LLVM (intact, à auditer)
│
├── error/
│   ├── mod.rs                       — CodegenError (intact)
│   └── msg/
│       ├── mod.rs                   — re-exports
│       ├── builtin.rs
│       ├── cast.rs
│       ├── exception.rs
│       ├── invariants.rs
│       ├── layout.rs
│       ├── linker.rs
│       └── runtime.rs
│
├── binary/
│   ├── mod.rs
│   ├── lib_lookup.rs
│   ├── linker.rs
│   └── object.rs
│
└── hir_codegen/
    │
    ├── mod.rs                       — re-exports + entry compile_hir_to_module_with_meta
    │                                   (ne re-exporte PAS ctx::* — cf. S-06)
    │
    ├── ctx/                         — éclate program_codegen.rs (S-02, S-03)
    │   ├── mod.rs
    │   ├── program_codegen.rs       — struct ProgramCodegen + new + compile pipeline (200L)
    │   ├── module_codegen.rs        — struct ModuleCodegen (functions table, type_mapper) — déjà split
    │   ├── llvm_caches.rs           — les 8 caches LLVM + helpers
    │   ├── runtime_decls.rs         — declare_runtime_fn + apply_runtime_purity_attrs
    │   ├── llvm_helpers.rs          — opaque_ptr_type / const_bool / const_int_…
    │   │                                / unit_placeholder / call_basic_value
    │   ├── emit_state.rs            — EmitState, mais éclatée :
    │   │                              ├─ struct EmitStateLong (locals/params/class/this/slot_classes)
    │   │                              └─ struct EmitStateScoped (stacks + caches scoped, RAII guard)
    │   ├── emit_fn_ctx.rs           — EmitFnCtx (intact, mais consume les deux états ci-dessus)
    │   └── cleanup_orchestrator.rs  — emit_canonical_exit_chain (B-CG-02 unifié)
    │
    ├── decl_types.rs                — opaque struct + set_body
    │                                   (alias depliés inline — cf. B-CG-07)
    ├── types.rs                     — HirTypeMapper (intact)
    │
    ├── functions/
    │   ├── mod.rs
    │   ├── declare.rs
    │   ├── emit_body.rs
    │   ├── bind_params.rs
    │   ├── return_policy.rs
    │   └── arena_reset.rs
    │
    ├── stmt.rs                      — lower_block + lower stmt dispatcher
    ├── expr.rs                      — lower_expr dispatcher
    │
    ├── stmt_tests.rs                — extrait inline tests
    │
    ├── exit.rs                      — ExitReason, mais maintenant un thin wrapper sur
    │                                   cleanup_orchestrator::emit_canonical_exit_chain
    ├── exceptions/                  — éclate exceptions.rs (S-04)
    │   ├── mod.rs
    │   ├── try_catch.rs             — try_catch_stmt
    │   ├── throw.rs                 — throw_stmt
    │   ├── unwind.rs                — emit_unwind_propagation (post-call)
    │   ├── dispatch.rs              — dispatch_chain (multi-catch)
    │   └── rethrow.rs               — rethrow_exception
    │
    ├── synchronized.rs              — synchronized_stmt corrigé (B-CG-01)
    │                                   utilise SyncFrameGuard RAII
    │
    ├── loops/
    │   ├── mod.rs                   — while_stmt / do_while / for_loop
    │   ├── range.rs                 — for_of_range
    │   └── idiom.rs                 — memset/memcpy idiom
    │
    ├── match_expr.rs                — lowering match
    ├── control.rs                   — ternary / if_expr / block_expr (diamond)
    ├── logic.rs                     — && ||
    ├── misc.rs                      — refcount_inc/dec / free / super_call
    │
    ├── calls.rs                     — lower_call dispatcher (par HirCallTarget)
    │                                   — corrigé pour passer callee_id sur Method (B-CG-04)
    │
    ├── allocation.rs                — StackAlloc / HeapAlloc / SharedAlloc / ArenaAlloc
    ├── casts.rs                     — Cast (CastKind dispatch)
    │
    ├── mem/
    │   ├── mod.rs
    │   ├── field.rs
    │   ├── index.rs
    │   ├── struct_init.rs
    │   ├── malloc_array.rs
    │   └── tests.rs
    │
    ├── assignment/
    │   ├── mod.rs
    │   ├── assign.rs
    │   ├── compound.rs              — extrait depuis mod.rs
    │   ├── inc_dec.rs
    │   ├── lvalue.rs
    │   └── tests.rs
    │
    ├── aggregates/
    │   ├── mod.rs
    │   ├── array.rs
    │   ├── tuple.rs
    │   ├── this_expr.rs
    │   └── scoped_path.rs
    │
    ├── builtins/
    │   ├── mod.rs
    │   ├── print.rs
    │   └── system.rs
    │
    ├── concurrency/
    │   ├── mod.rs
    │   ├── spawn.rs
    │   ├── await_op.rs
    │   └── thunk.rs
    │
    ├── strings.rs                   — string_concat (B-CG-08 fix : Err sur empty)
    ├── numeric.rs                   — coerce_numeric
    ├── runtime_call.rs              — RuntimeCall builder
    ├── srem_abs_peephole.rs         — peephole `srem + if<0 then neg`
    │
    ├── slot.rs                      — LocalSlot / ParamSlot enums
    ├── spill.rs                     — as_ptr_or_spill helper
    ├── alloca.rs                    — entry_alloca / memset_zero / zero_of / entry_alloca_init
    ├── array_storage.rs             — narrow / widen pour Bool i1↔i8
    ├── pending.rs                   — stubs Unsupported
    ├── lowering.rs                  — lower_args / lower_args_prepended helpers
    ├── inline_hint.rs               — alwaysinline pour fonctions triviales
    ├── param_attrs.rs               — noalias param attribute
    ├── termination.rs               — current_block_is_terminated / current_function
    │
    └── ops/                         — opérateurs binaires côté codegen
        ├── mod.rs
        └── tests.rs
```

**Points clés** :

1. **`ctx/` est éclaté** comme côté sema : `program_codegen.rs` à 826 lignes devient 5 fichiers de 100–200 lignes chacun.

2. **`exceptions/` est un sous-dossier** : 5 fichiers thématiques au lieu d'un fichier 567 lignes.

3. **`exit.rs` est simplifié** : il devient un thin wrapper sur `cleanup_orchestrator`. La logique de chain est dans un seul lieu (B-CG-02 fix).

4. **`synchronized.rs` utilise un RAII guard** : `SyncFrameGuard` qui pop le frame sur `Drop`, garantissant la balance même sur `Err` (B-CG-01 fix).

5. **`assignment/` éclaté** : `assign.rs` + `compound.rs` + `inc_dec.rs` + `lvalue.rs`, plus le `tests.rs` séparé.

### 2.4 Schémas de flux des stacks et caches LLVM

Ces schémas montrent comment l'état codegen évolue pendant le lowering d'une fonction. Le but est de fixer les invariants pour éviter les bugs des sections 1.1 et 1.3.

**Schéma 1 : EmitState scoped (push/pop du cleanup_stack et defer_stack)**

```
                    Entry de fonction
                          │
                          ▼
            ┌─────────────────────────────────┐
            │  EmitFnCtx::new(cg, hir_fn)     │
            │  → push frame initial sur :     │
            │     defer_stack    [[]]          │
            │     cleanup_stack  [[]]          │
            │     arena_stack    [Top]         │
            │     loop_stack     []            │
            └────────────┬────────────────────┘
                         │
                         ▼
                ┌────────────────────┐
                │  bind_parameters   │ (allocs en entry BB,
                └─────────┬──────────┘  remplit state.params)
                          │
                          ▼
                ┌────────────────────┐
                │   lower_block(body)│
                └─────────┬──────────┘
                          │
                          │  Pendant le walk :
                          │
                          │  • VariableDecl : bind state.locals
                          │  • Defer(s)     : push state.defer_stack[-1].push(s)
                          │  • Synchronized : push frame cleanup_stack [Unlock]
                          │                    ┌── lower body ──┐
                          │                    └── pop frame ───┘  ← RAII (B-CG-01)
                          │  • If           : pas de push (un BB par branche)
                          │  • Loop         : push loop_stack [target]
                          │                    ┌── lower body ──┐
                          │                    └── pop ─────────┘
                          │  • TryCatch     : push frame try_scope (cf. exceptions)
                          │  • Return       : appel emit_function_exit
                          │                    └─→ cleanup chain CANONIQUE (B-CG-02)
                          │  • Throw        : appel emit_function_exit (Throw)
                          │  • Free(e)      : génère call __axle_free(ptr)
                          ▼
              ┌──────────────────────────────┐
              │  fall-through end of body    │
              │  si pas terminé :            │
              │  emit_function_exit(Return   │
              │     { value: None })         │
              │  └─→ cleanup chain CANONIQUE │
              └────────────┬─────────────────┘
                           │
                           ▼
              ┌──────────────────────────────┐
              │  EmitFnCtx::drop             │
              │  → assert_per_function_state │
              │       _clean :               │
              │   defer_stack.len()    == 1  │
              │   cleanup_stack.len()  == 1  │
              │   arena_stack          [Top] │
              │   loop_stack           []    │
              │   et défrm tous []           │
              └──────────────────────────────┘
```

**Légende invariants** :

- À l'entrée d'une fonction, le frame initial des stacks est pushé.
- Tout `push` doit avoir un `pop` correspondant sur **tous** les chemins de sortie (succès, `?`-fail, panic). C'est ce que les RAII guards (`SyncFrameGuard`, `LoopFrameGuard`, `TryFrameGuard`, `DeferFrameGuard`) garantissent par construction.
- À la sortie de la fonction, après que `emit_function_exit` a tourné, l'`assert_per_function_state_clean` vérifie que les stacks sont au baseline (frame initial inchangé).

**Schéma 2 : Cleanup chain canonique unifiée**

```
   emit_function_exit(reason: ExitReason)
     │
     ▼
   ┌──────────────────────────────────────────────┐
   │  cleanup_orchestrator::emit_canonical_chain  │
   │                                              │
   │  Étape A : flush_pending_defers()            │
   │    └─→ pop defer_stack[-1] LIFO              │
   │        ├─ pour chaque defer stmt :           │
   │        │   lower(stmt) (peut Err)            │
   │        └─ snapshot/restore en cas d'Err     │
   │           (B-CG-03 fix)                      │
   │                                              │
   │  Étape B : emit_pending_cleanups()            │
   │    └─→ pop cleanup_stack[-1] LIFO            │
   │        ├─ MutexUnlock      → call __unlock   │
   │        ├─ ArenaPop         → call arena_reset│
   │        ├─ HeapDealloc(ptr) → call __free     │
   │        └─ RefcountDec(ptr) → call __dec      │
   │                                              │
   │  Étape C : emit_arena_reset_if_used()        │
   │    └─→ si arena_stack.top.dirty :            │
   │        call axle_arena_reset                 │
   │                                              │
   │  Étape D : terminator                        │
   │    │                                         │
   │    └─ match reason :                         │
   │       ├─ Return { value }                    │
   │       │   └─ build_return(value)             │
   │       ├─ Throw                               │
   │       │   ├─ call __axle_throw(exc)          │
   │       │   └─ build_unreachable               │
   │       ├─ Rethrow                             │
   │       │   ├─ call __axle_throw(current_exc)  │
   │       │   └─ build_unreachable               │
   │       └─ Synchronized { unlock_only: true }  │
   │           └─ call __axle_mutex_unlock        │
   │              (sans terminator — fall through)│
   └──────────────────────────────────────────────┘
```

**Différence clé** : aujourd'hui Throw / Rethrow font B → A → C, Return fait A → B → C. La proposition fixe **A → B → C → terminator** dans tous les cas. C'est l'ordre que `emit_function_exit` (Return) fait déjà ; Throw / Rethrow s'y alignent.

Justification de l'ordre A → B → C :

- A (defers) en premier : un `defer free(ptr)` doit s'exécuter avant que les cleanups `MutexUnlock` ne tournent — sinon le defer pourrait observer un mutex relâché et se comporter différemment. C'est l'invariant Axle classique (defer LIFO).
- B (cleanups) en second : les `MutexUnlock` / `RefcountDec` / `HeapDealloc` poussés par les structures de scope (synchronized, try-catch) tournent après les defers utilisateur.
- C (arena reset) en dernier : l'arena est la barrière d'allocation la plus large ; elle se reset après que tous les autres cleanups aient eu le temps d'utiliser ses allocations.

**Schéma 3 : Caches LLVM et leur invalidation**

```
ProgramCodegen possède 8 caches LLVM (ctx/llvm_caches.rs) :

  ┌────────────────────────────────────────────────────────────┐
  │  Cache (clé → valeur)             | Survie       | Invalid │
  ├────────────────────────────────────────────────────────────┤
  │  functions       : FunctionId      | toute compile│ jamais  │
  │                  → FunctionValue  |              |  (frozen)│
  │  decl_cache      : &str           | toute compile│ jamais  │
  │                  → FunctionValue  |              |  (extern)│
  │  runtime_fn_cache: &str           | toute compile│ jamais  │
  │                  → FunctionValue  |              |          │
  │  printf_d_cache  : (variant)      | toute compile│ jamais  │
  │                  → FunctionValue  |              |          │
  │  printf_pd_cache : (variant)      | toute compile│ jamais  │
  │                  → FunctionValue  |              |          │
  │  string_global_  : interned str   | toute compile│ jamais  │
  │   cache          → GlobalValue    |              |          │
  │  arena_alloc_    : current_class  | toute compile│ jamais  │
  │   cache          → fn_for_alloc   |              |          │
  │  runtime_purity_ : symbol         | toute compile│ jamais  │
  │   cache          → bool           |              |          │
  └────────────────────────────────────────────────────────────┘

EmitState (per-fonction) possède 3 caches scoped :

  ┌────────────────────────────────────────────────────────────┐
  │  Cache                              | Survie  | Invalidé   │
  ├────────────────────────────────────────────────────────────┤
  │  local_load_cache: LocalId          | per-BB  | • change BB│
  │                  → BasicValueEnum  |         | • alias-leaking call
  │                                     |         | • &local taken    │
  │                                     |         | • re-store dans le BB
  │  param_load_cache: ParamId          | per-BB  | idem ↑     │
  │                  → BasicValueEnum  |         |            │
  │  heap_ptr_cache  : HeapPtrSlot      | fn-wide | • re-bind  │
  │                  → PointerValue    |         |   du local  │
  │                                     |         | • alias-leaking call (clear)│
  └────────────────────────────────────────────────────────────┘

Helper : rotate_caches_for_current_block(cg)
  └─ Appelé à chaque builder.position_at_end(new_bb).
     local_load_cache.clear();
     param_load_cache.clear();
     heap_ptr_cache survit (dominator-stable).
```

**Invariants vérifiables** :

- `state.current_block` doit toujours égaler `builder.get_insert_block()` après tout `position_at_end`. C'est le seul guard qui empêche un cache stale d'être consulté avec la mauvaise position.
- Tout call site qui peut leak des aliases (passage d'un pointer à une fonction non-pure) doit appeler `clear_local_load_cache(cg)`. Aujourd'hui c'est dispersé ; un helper `cg.invalidate_caches_for_call(callee_purity)` qui décide centralisera la règle.

### 2.5 Découpage cible de `axle_hir`

`axle_hir` est déjà bien organisé. Les changements sont mineurs :

```
crates/axle_hir/src/
│
├── lib.rs                   — re-exports
├── ids.rs                   — typed newtypes (intact)
├── ops.rs                   — operator enums (intact)
├── ty.rs                    — HirType (intact)
│
├── expr.rs                  — HirExpr et compagnons
├── stmt.rs                  — HirStmt et compagnons
├── pattern.rs               — HirPattern (intact)
├── program.rs               — HirProgram (intact, hors enrichissement HirSuperCall — S-07)
│
├── visitor.rs               — HirVisit / HirVisitMut
│
├── naming.rs                — constantes de séparateur (intact)
├── builtins.rs              — BUILTIN_NAMES (intact)
├── indices.rs               — TypeIndices (intact)
│
└── stdlib_metadata.rs       — schéma serializable (intact)
```

Changements proposés :

1. **`HirSuperCall` enrichi** (S-07) :
```rust
pub struct HirSuperCall {
    pub base_class: TypeId,        // résolu par sema
    pub base_ctor: FunctionId,     // résolu par sema
    pub args: Vec<HirExpr>,
}
```

2. **`HirCallExpr` peut porter une annotation `pure: bool`** (consommée par `lower_llvm_call` pour skip post-call check, équivalent à `may_throw == false`). Aujourd'hui c'est tracké hors-bande via `program.may_throw_set: HashSet<FunctionId>`. Promotion en champ HIR direct pour éviter les lookups.

3. **Test cross-crate des `validate_references`** : ajouter à `axle_hir::HirProgram::validate_references` (déjà existant en debug) la vérification de :
   - `HirSuperCall { base_ctor }` est dans `program.functions`.
   - Tout `HirCallTarget::Method { class, method }` : `method.0 < class.methods.len()`.
   - Tout `HirCallTarget::Constructor(class)` : `class` est `HirTypeDef::Class`.

**Pas de changement** sur :
- `ids.rs` — les newtypes sont parfaits.
- `ops.rs` — `ArithOp` / `CmpOp` / `LogicOp` / `BitOp` / `UnaryOp` / `CastKind` complets.
- `ty.rs` — `HirType` couvre tous les cas.
- `pattern.rs` — `HirPattern::Unsupported(&'static str)` est la bonne approche.
- `visitor.rs` — `HirVisit` / `HirVisitMut` exhaustifs, défauts qui delegent.
- `naming.rs` — la centralisation des séparateurs est exemplaire.

### 2.6 Schéma global de la pipeline avec les fix appliqués

```
                            User .axle source
                                   │
                                   │ axle_parser (hors périmètre)
                                   ▼
                          ┌─────────────────┐
                          │     AST          │  axle_ast::Program
                          └────────┬────────┘
                                   │
                  ┌────────────────┴────────────────┐
                  │  axle_sema::analyze_with_opts   │
                  │                                  │
                  │  ProgramCtx::new                 │
                  │    ├─ idtable (mut, peut grow)   │
                  │    ├─ sigtable                   │
                  │    └─ program (HirProgram::new)  │
                  │                                  │
                  │  Pass 0  synthesize_prelude      │ ← imports auto les free fns stdlib
                  │  Pass 1  synthesize_imports      │ ← walk les `use`, register types
                  │  Pass 2  passes::preregister_ids │ ← stub fns + types par nom
                  │  Pass 3  passes::preregister_sig │ ← signatures (param tys, return ty)
                  │  Pass 4  passes::lower_decls     │ ← bodies HIR, types layouts
                  │                                   │
                  │  ┌──── FREEZE ─────────────┐     │
                  │  │ idtable.frozen = true   │     │
                  │  │ (B-SEMA-05 fix : freeze │     │
                  │  │  retourne Result, pas   │     │
                  │  │  panic en release)      │     │
                  │  └─────────────────────────┘     │
                  │                                   │
                  │  Pass 5  const_fold              │ ← in-place HIR-mut
                  │  Pass 6  escape::promote         │ ← stack promotion
                  │  Pass 7  ownership::check        │ ← E0280/E0281 + flow E0501-E0508
                  │  Pass 8  exception_check         │ ← E0005
                  │  Pass 9  flow::check             │ ← E0001/E0008/E0009/E0013/E0021
                  │                                   │   (B-SEMA-01 fix appliqué dans
                  │                                   │    reachable_return)
                  │  Pass 10 return_type::check      │ ← E0001 sur return expressions
                  │  Pass 11 range_check             │ ← bounds for-of-range
                  │  Pass 12 inline_trivial          │ ← inline les fns triviales (in-place)
                  │  Pass 13 slot_class              │ ← annotate Direct/Alloca per local
                  │  Pass 14 may_throw::compute     │ ← propage pure → callers
                  │                                   │
                  │  errors.sort_by((span, code))   │ ← W-03 fix : ordre déterministe
                  │  if !errors.is_empty()          │
                  │     return Err(errors)          │
                  │                                   │
                  │  return Ok(program)              │
                  └────────┬─────────────────────────┘
                           │ HirProgram (well-formed)
                           ▼
                  ┌─────────────────────────────────┐
                  │  axle_codegen::Compiler::       │
                  │     compile_hir_to_*            │
                  │                                  │
                  │  ProgramCodegen::new             │
                  │    ├─ context (LLVM)            │
                  │    ├─ module                    │
                  │    ├─ mcg (ModuleCodegen)       │
                  │    │   ├─ functions []           │
                  │    │   └─ type_mapper            │
                  │    ├─ state (EmitState — empty) │
                  │    ├─ indices (TypeIndices)     │
                  │    └─ caches (8 caches LLVM)    │
                  │                                  │
                  │  Step 1 decl_types::declare_all │ ← opaque struct + set_body
                  │  Step 2 functions::declare_all  │ ← FunctionValue par HirFunction
                  │  Step 3 mcg.freeze_functions    │ ← lock l'index
                  │  Step 4 TypeIndices::compute    │ ← O(T+F) once
                  │                                  │
                  │  for each f in program.functions:│
                  │    Step 5a EmitFnCtx::new(f)    │
                  │    Step 5b bind_parameters      │
                  │    Step 5c lower_block(f.body)  │
                  │    Step 5d if !is_terminated:   │
                  │              emit_function_exit │
                  │              (Return None)      │
                  │    Step 5e EmitFnCtx::drop      │
                  │             ├─ flush_pending_defers
                  │             │  via cleanup_orchestrator
                  │             │  (B-CG-02/-03 fix)
                  │             └─ assert_per_function_state_clean
                  │                                  │
                  │  return module                   │
                  └────────┬─────────────────────────┘
                           │
                           ▼
                  ┌─────────────────────────────────┐
                  │  Compiler::run_ir_passes        │ ← LLVM passes -O0..O3
                  │  Compiler::module_to_binary     │ ← obj + link
                  └─────────────────────────────────┘
```

Cette architecture est **isofunctionnelle** au pipeline actuel : tous les diagnostics actuels restent émis, tous les invariants `assert_well_formed` restent vérifiés, le binaire produit est bit-pour-bit identique pour tout programme valide. Ce qui change : la robustesse du code (RAII, transactionnalité), la lisibilité (découpage thématique), et la facilité d'ajout de nouvelles passes HIR-mut entre Pass 5 et Pass 14.


---

## 3. Plan algorithmique — arbre d'appel exhaustif

Cette section décrit l'arbre d'appel complet du pipeline cible, avec un nommage précis et un traitement de chaque cas par exhaustion. L'objectif : un mainteneur qui ouvre ce rapport doit pouvoir naviguer du point d'entrée à n'importe quel cas particulier sans se perdre, et inversement, retrouver d'où une erreur peut venir en remontant l'arbre.

Les fonctions sont nommées en `snake_case::path::function`. Les paramètres sont typés en pseudo-Rust. Les `→` indiquent un flux d'appel ; les indentations enfants représentent les sous-appels.

### 3.1 Sema — `analyze_with_opts` jusqu'aux passes terminales

```
axle_sema::analyze_with_opts(program: &Program, opts: AnalyzeOptions) -> SemanticResult<HirProgram>
└── hir_builder::build_hir_with_opts(program, opts)
    │
    ├── ProgramCtx::new(opts) -> ProgramCtx
    │   │
    │   ├── HirProgram::new() -> empty program
    │   ├── IdTable::new()    -> empty (frozen=false)
    │   ├── SignatureTable::new()
    │   ├── stdlib_meta = opts.stdlib_meta.unwrap_or_else(StdlibMetadata::with_defaults)
    │   └── errors = Vec::new()
    │
    ├── synthesize_prelude(&mut ctx, program)
    │   ├── pour chaque InternalRole::* :
    │   │   ├── lookup module + name dans stdlib_meta.internal_functions
    │   │   ├── stdlib_class::free_function::synthesize(&mut ctx, name)
    │   │   │   ├── déjà présent ? return true
    │   │   │   ├── chercher dans stdlib_meta.modules
    │   │   │   ├── construire HirParameter[] depuis HirTypeRef
    │   │   │   ├── push HirFunction { is_native: true } sur program
    │   │   │   └── ctx.naming.ids.insert_function(unmangled, fid)
    │   │   │       insert_function(ffi_symbol, fid)
    │   │   └── continue
    │   └── prelude_done = true
    │
    ├── synthesize_imports(&mut ctx, program)
    │   ├── walk program.declarations pour tous Declaration::Use(u)
    │   │   ├── parse u.path (ex: "std/io::IOException")
    │   │   ├── tenter stdlib_class::synthesize(&mut ctx, class_name) -> Option<TypeId>
    │   │   │   ├── déjà présent ? return Some(id)
    │   │   │   ├── tenter free_function::synthesize -> bool, si true return None
    │   │   │   ├── stdlib_meta.find_class_any_module
    │   │   │   ├── lower_fields → Vec<HirField> + Vec<FieldLayoutEntry>
    │   │   │   ├── push HirTypeDef::Class
    │   │   │   ├── insert dans stdlib_handle_classes (handle-backed)
    │   │   │   ├── pour chaque method export de la class :
    │   │   │   │   └── native_fn::synthesise_native_fn(&mut ctx, class_id, ...)
    │   │   │   ├── synthesize ctor `_new` si pertinent
    │   │   │   └── return Some(type_id)
    │   │   └── continue
    │   └── imports_done = true
    │
    ├── passes::preregister_ids(&mut ctx, program)  [Pass 2]
    │   └── declaration_visitor::walk_declarations(&mut ctx, program, &mut RegisterVisitor)
    │       │
    │       ├── on_function(ctx, decl, f, span)
    │       │   ├── if f.name est dans BUILTIN_NAMES → SemanticError::prelude_name_reserved
    │       │   ├── if naming::is_internal(f.name) && !is_stdlib → SemanticError::reserved_internal_identifier
    │       │   ├── if ctx.naming.ids.lookup_function(f.name).is_some() → SemanticError::duplicate_declaration
    │       │   └── else :
    │       │       ├── push placeholder HirFunction (params=[], return_ty=Unit)
    │       │       └── ctx.naming.ids.insert_function(f.name.clone(), fid)
    │       │
    │       ├── on_struct  → register HirTypeDef::Struct { fields=[], implements=[] }
    │       ├── on_class   → register HirTypeDef::Class { fields=[], methods=[], base=None, ... }
    │       ├── on_interface → register HirTypeDef::Interface
    │       ├── on_enum    → register HirTypeDef::Enum
    │       ├── on_type_alias → register HirTypeDef::Alias { target=Unit }
    │       ├── on_impl_block → no-op (méthodes hors-class lowered en Pass 4)
    │       ├── on_use     → no-op (déjà résolu en synthesize_imports)
    │       └── on_variable → register dans ctx.naming.ids.globals
    │
    ├── passes::preregister_signatures(&mut ctx, program)  [Pass 3]
    │   └── walk_declarations(&mut ctx, program, &mut SignatureVisitor)
    │       │
    │       ├── on_function(ctx, decl, f, span)
    │       │   ├── return_ty = types::resolve_type_silent(ctx, &f.return_type, span)
    │       │   ├── for p in f.params :
    │       │   │   ├── ty = types::resolve_type_silent(ctx, &p.param_type, p.span)
    │       │   │   └── HirParameter { id, name, ty, ownership, span, noalias, slot_class: default }
    │       │   ├── if let Some(slot) = ctx.program.functions.get_mut(fid.0) :
    │       │   │     slot.return_type = return_ty
    │       │   │     slot.params      = lowered_params
    │       │   │     slot.span        = span
    │       │
    │       ├── on_class   → idem mais pour chaque method, register signature
    │       ├── on_struct  → register field types (via resolve_type_silent)
    │       ├── on_interface → register method signatures
    │       └── on_impl_block → register method signatures sur la class associée
    │
    ├── passes::lower_declarations(&mut ctx, program)  [Pass 4]
    │   └── walk_declarations(&mut ctx, program, &mut LowerVisitor)
    │       │
    │       ├── on_function(ctx, decl, f, span)
    │       │   ├── _fn_ctx = FunctionCtx::new(&mut ctx)  ← RAII
    │       │   │   ├── snapshot ctx.scope, ctx.bounds_scope
    │       │   │   ├── ctx.current_function_name = Some(f.name)
    │       │   │   ├── ctx.current_class = None
    │       │   │   ├── ctx.next_local_id = 0
    │       │   │   ├── ctx.next_param_id = 0
    │       │   │   └── ctx.current_locals = Vec::new()
    │       │   ├── function::convert(&mut fn_ctx, f, span)
    │       │   │   │
    │       │   │   ├── declare_params(fn_ctx, &f.params)
    │       │   │   │   └── pour chaque param :
    │       │   │   │       ├── ty = resolve_type(ctx, &p.param_type, p.span)
    │       │   │   │       ├── id = ctx.alloc_param_id()
    │       │   │   │       ├── mutability = ownership_to_mutability(p.ownership)  ← B-SEMA-03 fix
    │       │   │   │       ├── ctx.scope.declare(p.name.clone(), Symbol { Param(id), ty, mutability })
    │       │   │   │       └── push HirParameter
    │       │   │   ├── body_block = stmt::block::convert(fn_ctx, &f.body)
    │       │   │   ├── return_ty = resolve_type(ctx, &f.return_type, span)
    │       │   │   ├── throws = f.throws.iter().map(...).collect()
    │       │   │   └── HirFunction { id: <existing>, name, params, return_type, body, throws, ... }
    │       │   └── _fn_ctx::drop  ← restore ctx automatiquement
    │       │
    │       ├── on_struct → type_def::struct_def(ctx, id, decl, span) → HirTypeDef::Struct
    │       │   └── slot dans program.types
    │       ├── on_class  → type_def::class_def(ctx, id, decl, span)  → HirTypeDef::Class
    │       │   ├── for each method (incl. ctor / dtor) :
    │       │   │   └── function::convert_method(fn_ctx, method, class_id)
    │       │   │       ├── ctx.current_class = Some(class_id)
    │       │   │       ├── declare_self_param (HirType::HeapOwned(User(class_id)))
    │       │   │       └── lower body comme function::convert
    │       │   └── slot dans program.types
    │       ├── on_interface → type_def::interface_def
    │       ├── on_enum     → type_def::enum_def
    │       ├── on_type_alias → type_def::alias_def
    │       ├── on_impl_block → for each method, lower comme on_class method
    │       │                    └── ctx.naming.ids.lookup_function(qualified) ← D-04 fix
    │       │                       (utilise helper, pas accès direct à functions_by_name)
    │       └── on_variable → on_global (push HirGlobal sur program)
    │
    ├── ctx.naming.ids.freeze() -> Result<(), SemanticError>  ← B-SEMA-05 fix
    │   └── if frozen → Err(internal_invariant)
    │      else      → frozen = true; Ok
    │
    ├── const_fold::fold_program(&mut program)  [Pass 5]
    │   └── ConstFolder::default().visit_program(&mut program)
    │       └── walk_hir_program_mut :
    │           ├── visit_function : reset folder.constants
    │           ├── visit_lambda   : reset folder.constants
    │           ├── visit_stmt     : walk first, puis record_const_local_binding
    │           └── visit_expr     : walk first, puis substitute_const_local + try_fold_in_place
    │              ├── try_eval(expr) (récurse Add/Sub/Mul/Div/Mod, Unary::Neg, IntLiteral)
    │              │   └── checked_arith pour overflow
    │              ├── int_eval::limits::fits(value, &ty)
    │              └── if both ok : expr.kind = HirExprKind::IntLiteral(value)
    │
    ├── escape::promote_stack_allocations(&mut program)  [Pass 6]
    │   ├── collector::collect_promotable(program) -> Vec<(HirNodeId, HirNodeId)>
    │   │   └── walk HIR : pour chaque HirExprKind::HeapAlloc dont l'alloc ne escape pas
    │   │       (tous les call sites passent en argument à un callee qui ne keep pas)
    │   │       └── push (alloc_id, scope_id)
    │   ├── promoter::apply_promotions(&mut program, promotions)
    │   │   └── HirVisitMut qui réécrit les `HeapAlloc` en `StackAlloc`
    │
    ├── ownership::check(&mut program, errors, opts)  [Pass 7]
    │   ├── for each function f :
    │   │   ├── consume::check_function(f, errors)         ← E0280
    │   │   ├── mutate::check_function(f, errors)          ← E0281 (B-SEMA-03 corrigé via mutability map)
    │   │   └── if opts.check_flow_ownership :
    │   │         flow::check_function(f, program, errors) ← E0501..E0508
    │   │         ├── seed_params(state)
    │   │         └── walk::walk_block(t, &f.body, &mut state)
    │   │             ├── walk_stmt (exhaustif sur HirStmtKind)
    │   │             └── walk_expr (exhaustif sur HirExprKind)
    │   │             └── tracker.emit_refcount_imbalance(f) à la fin
    │
    ├── exception_check::check(&program, errors)  [Pass 8]
    │   ├── indices = TypeIndices::compute(program)
    │   ├── for each function f (skip is_native) :
    │   │   ├── own = HashSet des throws de f par nom de class
    │   │   └── ExceptionVisitor { program, indices, own, catch_stack: [], errors }
    │   │       └── visit_block(&f.body)
    │   │           ├── visit_stmt (TryCatch : push frame catch_stack, walk, pop)
    │   │           └── visit_expr (Call :
    │   │               ├── callee_fid(target)
    │   │               ├── for thrown in callee.throws :
    │   │               │   if !is_covered(name, &own, &catch_stack) :
    │   │               │      push SemanticError::unhandled_exception_from_call
    │   │               └── walk_hir_expr(self, expr)
    │
    ├── flow::check(&program, errors)  [Pass 9]
    │   ├── for each function f (skip is_native) :
    │   │   ├── if is_non_unit(&f.return_type) :
    │   │   │   ├── bare_return::check_function(f, errors)         ← E0009
    │   │   │   └── reachable_return::check_function(f, &program.types, errors) ← E0001 missing return
    │   │   │       └── block_terminates(&f.body) :
    │   │   │           ├── any stmt = Return | Throw → true
    │   │   │           ├── last stmt termine structurellement (cf. stmt_terminates)
    │   │   │           └── ou block.result.is_some()
    │   │   │           └── stmt_terminates :
    │   │   │               ├── Return | Throw → true
    │   │   │               ├── Block(b) → block_terminates(b)
    │   │   │               ├── If(i)    → both branches terminate
    │   │   │               ├── /* B-SEMA-01 fix : Expression(_) RETIRÉ */
    │   │   │               └── _ → false
    │   │   ├── break_continue::check_function(f, errors)          ← E0008/E0013
    │   │   │   └── BreakContinueChecker { loop_depth, switch_depth, errors }
    │   │   │       └── visit_stmt :
    │   │   │           ├── Break  : if loop_depth==0 && switch_depth==0 → E0008
    │   │   │           ├── Continue : if loop_depth==0 → E0013
    │   │   │           ├── While/DoWhile/For*/ForOf/ForIn : bump loop_depth, walk body, decrement
    │   │   │           └── Switch : bump switch_depth, walk cases + default, decrement
    │   │   └── bool_condition::check_function(f, &program.types, errors) ← E0001 non-bool
    │   │       └── BoolConditionChecker
    │   │           └── visit_stmt :
    │   │               ├── If(i)    → require_bool(&i.condition, "if", types, errors)
    │   │               ├── While(w) → require_bool(&w.condition, "while", ...)
    │   │               ├── DoWhile(dw) → require_bool(&dw.condition, "do-while", ...)
    │   │               └── ForLoop(fl) → if some cond → require_bool
    │
    ├── return_type::check(&program, errors)  [Pass 10]
    │   └── for each function f (skip is_native) :
    │       └── ReturnTypeChecker { expected: &f.return_type, types: &program.types, errors }
    │           └── visit_block(&f.body)
    │               └── visit_stmt :
    │                   if Return(Some(e)) :
    │                     ok = is_assignable_with_class_base(
    │                            &e.ty, expected, AssignContext::Return,
    │                            |sub, sup| walk_class_base(types, sub, sup))
    │                     if !ok : push return_expr_type_mismatch
    │
    ├── range_check::check(&program, errors)  [Pass 11]
    │   └── visit ForOfStmt / ForInStmt :
    │       └── if iterable.ty != HirType::Range(_) → for_of_non_range_iterable
    │
    ├── inline_trivial::run(&mut program)  [Pass 12]
    │   └── HirVisitMut qui inline les fns reconnues comme triviales
    │
    ├── slot_class::run(&mut program)  [Pass 13]
    │   └── for each function f :
    │       ├── analyse les writes / address-takes des locals
    │       ├── pour chaque local jamais muté ni address-taken (et avec init) :
    │       │   └── set local.slot_class = SlotClass::Direct
    │       └── les autres restent SlotClass::Alloca
    │
    ├── may_throw::compute(&mut program)  [Pass 14]
    │   └── propagation worklist :
    │       ├── seed : fonctions qui contiennent un Throw → may_throw
    │       ├── propage : si f appelle g et g.may_throw → f.may_throw
    │       └── stockage : program.may_throw_set: HashSet<FunctionId>
    │                       (proposition : promote en `f.may_throw: bool` du HIR)
    │
    ├── errors.sort_by_key(|e| (e.span, e.code))  ← W-03 fix
    │
    └── if errors.is_empty()
        then Ok(program)
        else Err(errors)
```

### 3.2 Codegen — `compile_hir_to_module_with_meta` jusqu'à `emit_body`

```
axle_codegen::Compiler::compile_hir_to_ir_str(&self, hir: &HirProgram) -> Result<String, Vec<CodegenError>>
└── self.compile_module(hir, &context) -> Result<Module, Vec<CodegenError>>
    └── hir_codegen::compile_hir_to_module_with_meta(hir, context, module_name, meta)
        │
        ├── module = context.create_module(module_name)
        ├── mcg = ModuleCodegen::new(context, module, hir.types.len(), hir.functions.len())
        ├── pcg = ProgramCodegen::new(hir, context, mcg, meta)
        │   ├── state = EmitState::new()  (empty stacks, empty caches)
        │   ├── indices = TypeIndices::compute(hir)
        │   ├── runtime_purity_cache = HashMap::new()
        │   ├── (pour chaque cache LLVM, init empty)
        │   └── self.compile()
        │
        └── pcg.compile()  ← Step 1..5 dans ce qui suit
            │
            ├── Step 1 : decl_types::declare_all(&mut self)
            │   │
            │   ├── Pass 1.1 : declare_opaque_structs
            │   │   └── for each (TypeId, HirTypeDef) :
            │   │       └── match :
            │   │           ├── Class { name, .. } :
            │   │           │   if !stdlib_handle_classes.contains(id) :
            │   │           │     opaque = context.opaque_struct_type(name)
            │   │           │     mcg.type_mapper.register_user_type(id.0, opaque)
            │   │           ├── Struct { name, .. } : idem
            │   │           ├── Interface : ignore (dispatchage via vtable plus tard)
            │   │           ├── Enum : ignore (lower comme i32)
            │   │           └── Alias { name, target } :
            │   │               ── B-CG-07 fix : déplie target en remplaçant chaque
            │   │                  référence à User(alias_id) par target_ty avant set_body
            │   │                  (no wrapper struct créé)
            │   │
            │   └── Pass 1.2 : set_body_for_each
            │       └── for each Class / Struct (skip alias et stdlib_handle_classes) :
            │           ├── lower fields : map(field.ty) -> Vec<BasicTypeEnum>
            │           ├── if Class avec base : insérer base_type au début
            │           ├── add refcount header `[2 x i64]` au début (pour HeapShared)
            │           ├── struct.set_body(&fields, false)
            │
            ├── Step 2 : functions::declare_all(&mut self)
            │   └── for each f in hir.functions :
            │       └── declare::declare_one(self, f)
            │           ├── return_ty = mcg.type_mapper.map(&f.return_type)
            │           ├── param_tys = f.params.iter().map(|p| mcg.type_mapper.map(&p.ty))
            │           ├── fn_ty = construct FunctionType (variadic=false)
            │           ├── linkage = if f.is_native then External else Internal
            │           ├── llvm_fn = module.add_function(&f.name, fn_ty, Some(linkage))
            │           ├── inline_hint::apply_if_trivial(context, llvm_fn, f)
            │           ├── param_attrs::apply(context, llvm_fn, &f.params)
            │           └── mcg.functions.push(llvm_fn)  // index = f.id.0
            │
            ├── Step 3 : mcg.freeze_functions()
            │   └── mcg.functions_frozen = true
            │
            ├── Step 4 : indices = TypeIndices::compute(hir)
            │   (déjà fait dans new — re-lecture pour voir que constructeurs ont les bonnes ids)
            │
            └── Step 5 : for each f in hir.functions :
                if f.is_native : continue
                else :
                    functions::emit_body(&mut self, f)
                    │
                    ├── Step 5a : llvm_fn = self.mcg.functions[f.id.0]
                    │
                    ├── Step 5b : entry_bb = context.append_basic_block(llvm_fn, "entry")
                    │             builder.position_at_end(entry_bb)
                    │
                    ├── Step 5c : EmitFnCtx::new(self, f, llvm_fn)  ← RAII
                    │             ├── state.current_class = f.kind.class_id_if_method()
                    │             ├── state.current_this  = f.kind.self_param_if_method()
                    │             ├── state.defer_stack.push(Vec::new())
                    │             ├── state.cleanup_stack.push(Vec::new())
                    │             ├── state.arena_stack.push(ArenaFrame::new())
                    │             ├── state.local_slot_classes = pour chaque local de f, set
                    │             │     selon f.locals[i].slot_class
                    │             └── (les caches restent empty au départ)
                    │
                    ├── Step 5d : bind_params::run(self, f, llvm_fn)
                    │             └── for each (i, p) in f.params.iter().enumerate() :
                    │                  ├── value = llvm_fn.get_nth_param(i as u32)
                    │                  ├── slot_class = match (p.slot_class, p.ownership) :
                    │                  │     ├── Direct : ParamSlot::Direct(value)
                    │                  │     └── Alloca : 
                    │                  │         alloca = build_entry_alloca(value.get_type(), &p.name)
                    │                  │         builder.build_store(alloca, value)
                    │                  │         ParamSlot::Alloca(alloca)
                    │                  └── state.params.insert(p.id.0, slot_class)
                    │
                    ├── Step 5e : stmt::lower_block(self, &f.body)
                    │             (récursif, voir 3.4)
                    │
                    ├── Step 5f : if !current_block_is_terminated :
                    │             return_policy::emit_default_exit(self, f)
                    │             └── selon f.return_type :
                    │                 ├── HirType::Unit → emit_function_exit(Return None)
                    │                 └── autres :
                    │                     - sema doit avoir prouvé reachable_return — sinon
                    │                       on émet `unreachable` après cleanup chain (defensive)
                    │
                    └── Step 5g : EmitFnCtx::drop
                                  ├── flush_pending_defers via cleanup_orchestrator
                                  │   (B-CG-02/-03 fix appliqué)
                                  └── debug_assert_per_function_state_clean
                                      ├── state.defer_stack.len() == 1 && top empty
                                      ├── state.cleanup_stack.len() == 1 && top empty
                                      ├── state.arena_stack.len() == 1
                                      └── state.loop_stack.is_empty()
```

### 3.3 Cleanup chain unifiée — `emit_function_exit` corrigé

C'est la fonction-pivot qui résout B-CG-01, B-CG-02 et B-CG-03 en une seule responsabilité claire. Voici son arbre d'appel détaillé.

```
emit_function_exit(&mut self, reason: ExitReason) -> Result<(), CodegenError>
│
├── if self.current_block_is_terminated() :
│   return Ok(())  ← le caller a déjà émis un terminator (par ex. break)
│
└── cleanup_orchestrator::emit_canonical_chain(&mut self, reason)
    │
    ├── snapshot = self.state.snapshot()  ← B-CG-03 transactional
    │   └── EmitSnapshot { defer_top_len, cleanup_top_len, arena_top_state, ... }
    │
    ├── result = (|| -> Result<(), CodegenError> {
    │   │
    │   ├── // Étape A : flush pending defers (LIFO sur le top frame)
    │   ├── let mut frame = std::mem::take(self.state.defer_stack.last_mut().unwrap())
    │   ├── while let Some(stmt) = frame.pop() :
    │   │   ├── stmt::lower(self, &stmt)?
    │   │   └── // si le defer lui-même est un block, son lowering peut empiler
    │   │   //   d'autres defers — c'est OK, ils sont dans un nouveau frame interne
    │   ├── self.state.defer_stack.last_mut().unwrap().clear() // garantit empty
    │   │
    │   ├── // Étape B : emit pending cleanups (LIFO sur le top frame)
    │   ├── let mut frame = std::mem::take(self.state.cleanup_stack.last_mut().unwrap())
    │   ├── while let Some(c) = frame.pop() :
    │   │   ├── match c :
    │   │   │   ├── Cleanup::MutexUnlock(lock_ptr) :
    │   │   │   │   call __axle_mutex_unlock(lock_ptr)
    │   │   │   ├── Cleanup::ArenaPop(arena_id) :
    │   │   │   │   call axle_arena_reset(arena_id)
    │   │   │   ├── Cleanup::HeapDealloc(ptr) :
    │   │   │   │   call __axle_free(ptr)
    │   │   │   └── Cleanup::RefcountDec(ptr) :
    │   │   │       call axle_refcount_decrement(ptr)
    │   ├── self.state.cleanup_stack.last_mut().unwrap().clear()
    │   │
    │   ├── // Étape C : arena reset
    │   ├── if self.state.arena_stack.last().unwrap().dirty :
    │   │   call axle_arena_reset(...)
    │   │
    │   ├── // Étape D : terminator
    │   ├── match reason :
    │   │   ├── ExitReason::Return { value: None } :
    │   │   │   self.mcg.builder.build_return(None)?
    │   │   ├── ExitReason::Return { value: Some(v) } :
    │   │   │   self.mcg.builder.build_return(Some(&v))?
    │   │   ├── ExitReason::Throw { exception_value } :
    │   │   │   throw_call = call __axle_throw(exception_value)
    │   │   │   self.mcg.builder.build_unreachable()?
    │   │   ├── ExitReason::Rethrow { current_exception } :
    │   │   │   rethrow_call = call __axle_throw(current_exception)
    │   │   │   self.mcg.builder.build_unreachable()?
    │   │   └── ExitReason::SyncOnly :
    │   │       (no terminator — le caller continue le flow sequentiel après l'unlock)
    │   │
    │   ├── Ok(())
    │   })()
    │
    └── if let Err(e) = result :
        self.state.restore(snapshot)  ← B-CG-03 : restore state à la cohérence
        Err(e)
```

**Sites qui appellent `emit_function_exit`** :

- `stmt::lower_return` → `Return { value }`
- `exceptions::throw::throw_stmt` → `Throw { exception_value }`
- `exceptions::rethrow::rethrow_exception` → `Rethrow { current_exception }`
- `synchronized::synchronized_stmt` → `SyncOnly` (pour le cas du fall-through ; le path d'erreur dans le body est géré par le RAII guard qui pop son frame, pas par l'exit chain globale)
- `functions::emit_body` (default exit) → `Return { value: None }` (pour fonctions Unit qui tombent en bas) ou `Return { value: zero_of(ty) }` (defensive, sema garantit que ce n'est pas atteint pour non-Unit)

### 3.4 Traitement par cas exhaustif

Pour chaque enum HIR exhaustif, voici le mapping vers la lower function. Cet arbre d'appel garantit que chaque variant a un traitement explicite (jamais de `_ => {}` silencieux).

#### 3.4.1 `HirExprKind` — sema → HIR (consume from AST)

```
expr::convert_expression(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr
│
├── ExpressionKind::IntLiteral(v)         → leaves::literals::int_literal_with_target
├── ExpressionKind::FloatLiteral(v)       → leaves::literals::float_literal
├── ExpressionKind::BoolLiteral(b)        → leaves::literals::bool_literal
├── ExpressionKind::CharLiteral(c)        → leaves::literals::char_literal
├── ExpressionKind::StringLiteral(s)      → leaves::literals::string_literal
├── ExpressionKind::NullLiteral           → leaves::literals::null_literal
│
├── ExpressionKind::Identifier(name)      → leaves::identifier::check
│   ├── lookup ctx.scope → Symbol { Local(id) | Param(id), ty, mutability }
│   ├── miss → reserved_internal_identifier ou undefined_variable
│   └── hit → HirExprKind::Local(id) ou Param(id)
│
├── ExpressionKind::This                  → leaves::this_expr::check
│   └── if ctx.current_class : HirExprKind::This avec ty = HeapOwned(User(class))
│      else : E0001 this_outside_class
│
├── ExpressionKind::ScopedPath { ns, name } → leaves::scoped_path::check
│   ├── ns_id = ctx.naming.ids.lookup_type(ns) ou E0017
│   └── HirExprKind::ScopedPath { namespace, name }
│
├── ExpressionKind::Unary { op, operand } → unary::check
│   ├── lower operand récursivement
│   ├── translate_op : AstUnaryOp → HirUnaryOp
│   ├── check_operand_ty : Neg→numeric, LogicalNot→Bool, BitNot→integer
│   └── HirUnaryExpr { op, operand }
│
├── ExpressionKind::Binary { left, op, right } → dispatch_binary
│   ├── lower left, lower right
│   ├── if either is HirType::String && op == Add :
│   │   → string_concat::concat_two
│   ├── match op :
│   │   ├── Add | Sub | Mul | Div | Mod → binary::arith::check
│   │   ├── Eq | NotEq                  → binary::cmp::equality
│   │   ├── Less | LessEq | Greater | GreaterEq → binary::cmp::ordering
│   │   ├── And | Or                    → binary::logic::check
│   │   ├── BitAnd | BitOr | BitXor | Shl | Shr → binary::bit::check
│   │   └── Range | RangeInclusive      → binary::range::check
│
├── ExpressionKind::StringInterpolation(parts) → coerce::string_concat::from_interpolation
│
├── ExpressionKind::ArrayInit(elems)        → mem::collections::array_init
├── ExpressionKind::ArrayRepeat { v, c }    → mem::collections::array_repeat
├── ExpressionKind::TupleInit(elems)        → mem::collections::tuple_init
├── ExpressionKind::IndexAccess { o, i }    → mem::collections::index_access
│   └── range_check via bounds::check_index_access
│
├── ExpressionKind::AddressOf(inner)        → access::pointer_ops::address_of
├── ExpressionKind::Dereference(inner)      → access::pointer_ops::dereference
├── ExpressionKind::Spawn(inner)            → calls::concurrency::spawn
├── ExpressionKind::RefcountIncrement       → access::pointer_ops::refcount_inc
├── ExpressionKind::RefcountDecrement       → access::pointer_ops::refcount_dec
│
├── ExpressionKind::Block(b)                → control::block_expr
├── ExpressionKind::AsyncBlock(b)           → control::async_block
├── ExpressionKind::Ternary { c, t, e }     → control::ternary
│
├── ExpressionKind::Cast { e, t }           → coerce::type_ops::cast
│   └── pick CastKind selon source/target types
├── ExpressionKind::TypeCheck { e, t }      → coerce::type_ops::type_check
│
├── ExpressionKind::Assignment              → assignment::assign
├── ExpressionKind::CompoundAssignment      → assignment::compound
├── ExpressionKind::PostIncrement / Decrement / PreIncrement / PreDecrement
│                                            → assignment::inc_dec (avec IncDecOp variant)
│
├── ExpressionKind::FieldAccess             → access::field::field_access
├── ExpressionKind::SafeFieldAccess         → access::field::safe_field_access
├── ExpressionKind::Await { f, t }          → calls::concurrency::await_expr
│
├── ExpressionKind::FunctionCall { c, args } → calls::function_call::check
│   ├── lower callee
│   ├── lookup callee → HirCallTarget
│   ├── check signature (arity, arg types via AssignContext::CallArgument)
│   └── HirCallExpr { target, args }
│
├── ExpressionKind::MethodCall { recv, m, args } → calls::method_call::check
├── ExpressionKind::ConstructorCall { class, args } → calls::constructor::check
└── ExpressionKind::Match { scrut, arms }   → control::match_expr::check
```

#### 3.4.2 `HirStmtKind` — sema dispatch + codegen lower

**Sema (`stmt::convert_statement`)** :

```
stmt::convert_statement(ctx, stmt: &AstStatement) -> HirStmt
│
├── StatementKind::VariableDecl(d)         → stmt::var_decl::check
│   ├── resolve declared type
│   ├── lower init avec target type pour les littéraux
│   ├── check_assignability (E0001) si declared type
│   ├── check_const_overflow (E0001) si declared type
│   ├── check duplicate dans top frame (E0003)
│   ├── allocate LocalId, declare in scope
│   ├── push HirLocal sur ctx.current_locals
│   └── if Const + foldable init : bind range dans bounds_scope
│
├── StatementKind::Expression(e)           → expr + HirStmtKind::Expression
├── StatementKind::Return(opt)             → stmt::return_stmt::check
├── StatementKind::Break                   → HirStmtKind::Break
├── StatementKind::Continue                → HirStmtKind::Continue
├── StatementKind::Block(b)                → block::convert + HirStmtKind::Block
├── StatementKind::If { c, t, e, ei }      → if_stmt::check
│   └── propagate cond into bounds_scope frame
├── StatementKind::While                   → loops::while_stmt + propagate cond
├── StatementKind::DoWhile                 → loops::do_while
├── StatementKind::ForLoop                 → loops::for_loop
├── StatementKind::ForOf                   → loops::for_of
├── StatementKind::ForIn                   → loops::for_in
├── StatementKind::Switch                  → switch::check
├── StatementKind::Throw(e)                → exceptions::throw
│   └── if !v.ty.is_pointer_like() && !Error : E0001 throw_not_throwable
├── StatementKind::TryCatch                → exceptions::try_catch
├── StatementKind::TryResources            → exceptions::try_resources
├── StatementKind::Synchronized            → misc::synchronized
├── StatementKind::Defer(inner)            → misc::defer
├── StatementKind::Free(e)                 → misc::free
├── StatementKind::SuperCall { args }      → misc::super_call
│   (la version améliorée résout base_class et base_ctor — S-07)
├── StatementKind::Unset(name)             → misc::unset
└── StatementKind::Declaration(decl)       →
    ├── DeclarationKind::Function → lower_nested_function (push fresh top-level fn + NestedItem)
    └── autres → error_placeholder (HirExpr::Error)
```

**Codegen (`hir_codegen::stmt::lower`)** :

```
stmt::lower(cg, stmt: &HirStmt) -> Result<()>
│
├── HirStmtKind::Return(opt)             → lower_return
│   └── eval optional return expr → emit_function_exit(Return { value })
├── HirStmtKind::Expression(e)           → expr::lower (drop result)
├── HirStmtKind::VariableDecl(v)         → lower_variable_decl
│   ├── if v.local.slot_class == Direct : bind LocalSlot::Direct(value)
│   └── else : alloca + store + bind LocalSlot::Alloca
│   └── prime local_load_cache
│
├── HirStmtKind::If(i)                   → lower_if (cf. 3.4.3 schéma)
├── HirStmtKind::While(w)                → loops::while_stmt
├── HirStmtKind::DoWhile(dw)             → loops::do_while
├── HirStmtKind::ForLoop(fl)             → loops::for_loop
├── HirStmtKind::ForOf(fo)               → if iterable.ty == Range : loops::for_of_range
│                                          else : Err(unsupported)
├── HirStmtKind::ForIn(fi)               → idem ForOf
├── HirStmtKind::Switch(sw)              → lower_switch
├── HirStmtKind::Break                   → lower_break (br loop_stack.top.break_block)
├── HirStmtKind::Continue                → lower_continue (br continue_block)
├── HirStmtKind::Block(b)                → lower_block (recurse)
│
├── HirStmtKind::Throw(e)                → exceptions::throw::throw_stmt
│   └── eval e → emit_function_exit(Throw { exception_value })
├── HirStmtKind::TryCatch(tc)            → exceptions::try_catch::try_catch_stmt
├── HirStmtKind::TryResources(_)         → Err(unsupported)
├── HirStmtKind::Synchronized(s)         → synchronized::synchronized_stmt
│   └── push frame avec RAII guard (B-CG-01 fix)
├── HirStmtKind::Defer(inner)            → state.defer_stack.last_mut().push((**inner).clone())
├── HirStmtKind::Free(e)                 → misc::free_stmt
├── HirStmtKind::SuperCall(sc)           → misc::super_call
│   └── utilise sc.base_class et sc.base_ctor (S-07)
├── HirStmtKind::Unset(_)                → Err(unsupported)
├── HirStmtKind::NestedItem(item)        → match item :
│   ├── Function(_) → Ok(()) (function lowered par walk top-level)
│   └── Type(_)     → Err(unsupported)
└── HirStmtKind::Error                   → Err(internal_err HIR_STMT_ERROR_REACHED_CODEGEN)
```

#### 3.4.3 `HirCallTarget` — codegen lower_call

```
calls::lower_call(cg, call: &HirCallExpr, span) -> Result<BasicValueEnum>
│
├── lowered_args = cg.lower_args(&call.args)?
│
└── match call.target :
    ├── HirCallTarget::Function(fid) →
    │   ├── llvm_fn = cg.mcg.functions[fid.0]
    │   ├── callee_purity = cg.runtime_purity(fid)  // may_throw lookup
    │   └── lower_llvm_call(cg, llvm_fn, lowered_args, callee_id: Some(fid))
    │
    ├── HirCallTarget::Method { class, method } →
    │   ├── resolve fid via TypeIndices ou via class.methods[method.0]
    │   ├── llvm_fn = cg.mcg.functions[fid.0]
    │   ├── /* B-CG-04 fix : on passe Some(fid) au lieu de None */
    │   └── lower_llvm_call(cg, llvm_fn, lowered_args, callee_id: Some(fid))
    │
    ├── HirCallTarget::Builtin(id) →
    │   ├── name = axle_hir::builtins::name_for(id) ou Err
    │   └── builtins::dispatch(cg, name, &call.args)
    │       ├── "print" / "println" → builtins::print::emit_print
    │       ├── "exit" → builtins::system::emit_stdlib_system_call("exit", args)
    │       ├── "sleep" → idem "sleep"
    │       └── "now" → idem "now"
    │
    ├── HirCallTarget::Constructor(class) →
    │   ├── fid = cg.indices.constructors[class] ou Err
    │   ├── allocate selon kind (Stack/Heap/Shared/Arena selon site — c'est l'allocation
    │   │   qui dispatche, pas le ctor lui-même)
    │   ├── llvm_fn = cg.mcg.functions[fid.0]
    │   └── lower_llvm_call avec self_ptr en premier arg
    │
    ├── HirCallTarget::Lambda(local_id) → Err(unsupported "lambda lowering pending")
    └── HirCallTarget::Import(_)        → Err(unsupported "import call lowering pending")

lower_llvm_call(cg, llvm_fn, lowered_args, callee_id) :
    ├── call_site = cg.mcg.builder.build_call(llvm_fn, &lowered_args, "tmp")
    ├── result = cg.call_basic_value(call_site, ...)
    │
    ├── // post-call check : peut-on skip parce que callee est pure ?
    ├── pure = match callee_id :
    │           Some(fid) → !cg.may_throw_set.contains(fid)
    │           None      → false
    │
    ├── if !pure :
    │   exceptions::unwind::emit_post_call_unwind_check(cg)
    │
    ├── // alias-leak check : callee a-t-il un param non-pure ?
    ├── if call_might_leak_aliases(cg, callee_id, &lowered_args) :
    │     cg.invalidate_caches_for_call()
    │
    └── return result
```

#### 3.4.4 `HirLValue` — codegen lvalue path

```
assignment::lvalue::lower_lvalue_ptr(cg, lv: &HirLValue) -> Result<PointerValue>
│
├── HirLValue::Local(id) →
│   ├── slot = cg.resolve_local(id, "lvalue")?  // D-01 helper
│   └── slot.as_alloca()  ← Direct → Err(internal_err "Direct local can't be lvalue")
│
├── HirLValue::Param(id) →
│   ├── slot = cg.resolve_param(id, "lvalue")?
│   └── slot.as_alloca()
│
├── HirLValue::Field { receiver, index, origin } →
│   ├── lower receiver (returns ptr ou val)
│   ├── peel pointer wrappers (D-03 helper)
│   ├── struct_ty = cg.mcg.type_mapper.user_type(origin.0) ou Err
│   ├── if !receiver_is_ptr : as_ptr_or_spill(receiver_val)
│   └── build_struct_gep(struct_ty, recv_ptr, index, "field.lv")
│
├── HirLValue::Index { receiver, idx } →
│   ├── lower receiver
│   ├── lower idx (peut être int ou range — sema garantit int)
│   ├── compute_index_gep (D-03 — peel pointer/array)
│   └── retourne ptr to element
│
├── HirLValue::Deref(inner) →
│   ├── lower inner (must be PointerValue)
│   └── return as-is (deref = the pointer is the lvalue)
│
└── HirLValue::Error → Err(internal_err HIR_ERROR_REACHED_CODEGEN)
```

Cet arbre exhaustif documente le contrat sema → codegen : pour chaque variant HIR, il y a exactement une lower fonction, et chaque lower fonction est forcée par la matchfulness Rust de traiter tous les variants.


---

## 4. Bugs latents anticipés et préventions

Cette section anticipe les bugs qui pourraient apparaître après la refactorisation, ainsi que ceux qui couvent dans le code actuel sans encore se manifester. Pour chacun, on documente le mécanisme de prévention — soit un assert, soit une discipline de code, soit un test.

### 4.1 Bugs anticipés par catégorie

**Catégorie A : balance des stacks LLVM scoped**

- **Symptôme générique** : un push de frame (synchronized, try-catch, loop, defer scope) sans pop correspondant → état corrompu pour la fonction suivante → `assert_per_function_state_clean` panic ou silent miscompilation en release.
- **Prévention** :
  - Toute structure scoped est introduite via un RAII guard typé : `SyncFrameGuard`, `LoopFrameGuard`, `TryScopeGuard`, `DeferScopeGuard`. Le guard a une méthode `consume(self)` qui pop le frame et propage les erreurs ; si on `?`-fail à l'intérieur du body, le `Drop` standard fait le pop (sans propager l'erreur, juste pour maintenir l'invariant).
  - Test de non-régression : un test `tests/invariants.rs::synchronized_frame_balance_on_err` qui force un `body` à retourner `Err(...)` et vérifie qu'aucun assert ne panique sur la fonction suivante.

```rust
// Pattern à appliquer partout :
struct SyncFrameGuard<'a, 'ctx, 'hir> {
    cg: &'a mut ProgramCodegen<'ctx, 'hir>,
    frame_pushed: bool,
}

impl<'a, 'ctx, 'hir> SyncFrameGuard<'a, 'ctx, 'hir> {
    fn new(cg: &'a mut ProgramCodegen<'ctx, 'hir>, lock_ptr: PointerValue<'ctx>) -> Self {
        cg.state.cleanup_stack.last_mut().unwrap()
            .push(Cleanup::MutexUnlock(lock_ptr));
        Self { cg, frame_pushed: true }
    }

    fn finish(mut self) -> Result<(), CodegenError> {
        // succès — pop normalement, émet le unlock
        self.frame_pushed = false; // empêche Drop de re-pop
        let cleanup = self.cg.state.cleanup_stack.last_mut().unwrap().pop();
        match cleanup {
            Some(Cleanup::MutexUnlock(p)) => self.cg.emit_unlock(p),
            _ => Err(internal_err("sync frame mismatch")),
        }
    }
}

impl<'a, 'ctx, 'hir> Drop for SyncFrameGuard<'a, 'ctx, 'hir> {
    fn drop(&mut self) {
        if self.frame_pushed {
            // chemin d'erreur : pop pour rétablir l'invariant, mais
            // n'émet pas d'unlock (le builder est probablement dans
            // un état suspect — laisser le caller panique propre)
            let _ = self.cg.state.cleanup_stack.last_mut().unwrap().pop();
        }
    }
}
```

**Catégorie B : caches LLVM stale après changement de BB**

- **Symptôme** : `local_load_cache` contient une `BasicValueEnum` produite dans le BB X. Le builder se déplace au BB Y. Un `lower_local` lit le cache et utilise la valeur — qui est SSA-définie dans X et que LLVM-verify rejettera si Y ne domine pas X.
- **Prévention** :
  - Tout `builder.position_at_end(bb)` passe par un helper `cg.position_at_end(bb)` qui appelle `rotate_caches_for_current_block`.
  - Vérification debug : à l'entrée de `load_local`, `assert_eq!(cg.state.current_block, cg.mcg.builder.get_insert_block())`.
  - Test : un test qui force un `if-else` avec lectures de la même variable dans les deux branches, vérifie que les deux branches ont chacune leur propre `load` IR (pas un load partagé).

**Catégorie C : LocalId réutilisés ou réordonnés**

- **Symptôme** : aujourd'hui les `LocalId` sont monotones par fonction (cf. B-CG-05). Mais une refacto qui introduirait du recyclage (par ex. après un `Unset`) pourrait briser des suppositions implicites (ex: `for_of_range` qui fait `state.locals.remove`).
- **Prévention** :
  - Documenter explicitement dans `axle_hir::ids::LocalId` et `axle_hir::HirFunction::locals` : "LocalIds are monotonic and never recycled within a function".
  - Ajouter dans `assert_well_formed` : `f.locals` est ordonnée par `id.0` croissant strict.
  - Si jamais le recyclage devient nécessaire, introduire une nouvelle struct `LocalScope` qui tracke `(id, scope_depth)` — pas de changement implicite.

**Catégorie D : ordre des erreurs entre passes**

- **Symptôme** : un test fixe `assert_eq!(errors.len(), 3)` puis `errors[0].code == E0001`. La pass `escape` est réordonnée. L'erreur est toujours produite mais à `errors[1]`. Test `is_failed`.
- **Prévention** :
  - Tri stable à la fin : `errors.sort_by_key(|e| (e.span.start(), e.code as u16))` (W-03).
  - Tests qui regardent `errors.len()` et `errors.iter().any(|e| e.code == E0001)` plutôt que des index spécifiques.
  - Helper `assert_has_error(errors, E0001, span_pattern)` dans le test harness.

**Catégorie E : CallTarget mal résolu mais accepté par sema**

- **Symptôme** : sema résout un identifier comme `HirCallTarget::Function(FunctionId(0))` (placeholder). Codegen lower comme un call vers la fonction 0 (qui peut exister). Pas de bug en debug mais l'output est incorrect.
- **Prévention** :
  - Pas de placeholder. Les seuls IDs valides sont ceux insérés via `IdTable::insert_function`. Si la résolution échoue, sema produit `HirExprKind::Error`, pas un faux ID.
  - `validate_references` en debug check que tout `HirCallTarget::Function(fid)` pointe sur une fn existante (déjà fait).
  - `HirCallTarget::Import(ImportId)` ne doit jamais avoir l'id 0 sans que sema l'ait alloué — fixer B-SEMA-04.

**Catégorie F : drift entre HIR et stdlib_metadata**

- **Symptôme** : la stdlib bumpe son `schema_version`. Le compilateur n'a pas été recompilé. Au runtime de la sema, `find_class_any_module` retourne quelque chose qui ne matche pas le HIR layout attendu.
- **Prévention** :
  - `StdlibMetadata::deserialize` check `schema_version == CURRENT_SCHEMA_VERSION` ou panic loud avec un message indiquant la rebuild.
  - Test : un test compile-time qui round-trip une `StdlibMetadata` minimale et vérifie le schema.

**Catégorie G : invariants de type — `HirType::Error` qui leake**

- **Symptôme** : sema produit un `HirType::Error` après un E0014 (undefined type). Une pass ultérieure ne le filtre pas, le code sample passe à codegen, qui crash sur `internal_err HIR_TYPE_ERROR_REACHED_CODEGEN`.
- **Prévention** :
  - Sema ne produit `HirProgram` valide que si `errors.is_empty()`. Sinon retourne `Err(errors)`. Codegen ne tourne **jamais** sur un program avec des errors.
  - `assert_well_formed` (debug) walk le HIR et reject toute occurrence de `HirType::Error` (déjà fait via `contains_error`).
  - Documentation : sur `HirExprKind::Error`, "MUST NOT reach codegen — sema is responsible for stopping compilation".

**Catégorie H : ABI symbol drift**

- **Symptôme** : un nouveau symbol runtime est ajouté dans `axle_runtime` mais pas dans `axle_common::abi::symbol::*`. Le codegen utilise une string littérale au lieu de la constante. Un rename ultérieur casse l'IR.
- **Prévention** :
  - Tout symbol runtime passe par `AbiResolver::resolve_runtime(fn_name::*)`.
  - Audit grep : aucune string littérale matching `r"\"__axle_"` dans le codegen, sauf dans `axle_common`.
  - Test : `abi_resolver_resolves_all_known_symbols` itère sur `axle_common::abi::symbol::ALL` et check que chaque symbole résout sans error.

### 4.2 Préventions structurelles

**P-01 : assertion invariants en debug, errors en release**

Tout `assert!` dans le pipeline qui peut être violé par du code utilisateur doit devenir un `Result<(), CodegenError>` propre. Réservés aux `assert!` :
- Invariants de construction (par ex. `let mut frame = self.state.cleanup_stack.last_mut().unwrap()` quand on sait par construction qu'il y a au moins un frame — préférer `expect("frame must be pushed by EmitFnCtx::new")`).
- Invariants entre passes (par ex. `assert!(self.state.functions_frozen)` après Step 3).

Pour les `assert!` qui restent (debug only), ajouter une suppression cohérente :

```rust
// Au lieu de :
assert!(self.frozen, "must be frozen");

// Préférer :
debug_assert!(self.frozen, "must be frozen — pass 4 should have called freeze()");

// Ou pour les invariants critiques, retourner une Err :
if !self.frozen {
    return Err(internal_err("attempting insert post-freeze"));
}
```

**P-02 : tests d'invariants explicites**

Un fichier `crates/axle_sema/src/tests/invariants.rs` (et son équivalent codegen) qui contient :

```rust
/// Pass 5 (const_fold) doit tourner avant Pass 11 (range_check).
#[test]
fn const_fold_before_range_check() {
    let src = "fn main() { let arr = [1, 2, 3]; arr[2 + 5]; }";
    let errors = analyze(src).unwrap_err();
    // Si const_fold tournait après range_check, range_check verrait
    // l'expression non-foldée et raterait l'OOB
    assert!(errors.iter().any(|e| e.code == ErrorCode::E0293));
}

/// Pass 6 (escape) doit tourner avant Pass 13 (slot_class).
#[test]
fn escape_before_slot_class() {
    // ... test que slot_class voit le slot promu
}

/// Pass 7 (ownership) doit tourner avant Pass 9 (flow).
#[test]
fn ownership_before_flow() {
    // ... cas où ownership reject ce que flow accepterait
}

/// Pass 12 (inline_trivial) doit tourner avant Pass 14 (may_throw).
#[test]
fn inline_trivial_before_may_throw() {
    // ... fn pure qui appelle une fn pure inlined
}

/// `cleanup_stack` et `defer_stack` ont la même profondeur
/// à chaque entrée/sortie de fonction.
#[test]
fn stacks_balance_across_functions() {
    // compile plusieurs fns, force des `Err` sur certaines, vérifier
    // que la prochaine fn ne hérite pas d'un état corrompu
}
```

**P-03 : property-based testing pour les passes HIR-mut**

Les passes HIR-mut (`const_fold`, `escape::promote`, `inline_trivial`) sont des transformations qui doivent préserver la sémantique. Un property-test :

```rust
#[test]
fn const_fold_preserves_semantics() {
    // Prend un programme arbitraire, le fold deux fois, vérifie que
    // le résultat est idempotent : fold(fold(p)) == fold(p).
    
    // Prend un programme arbitraire, vérifie que pour chaque fonction,
    // le HirType de chaque expression est inchangé après fold.
}
```

**P-04 : audit grep périodique**

Un script `tools/audit.sh` qui run :
- `grep -rn "ImportId::new(0)" crates/` → reporter sites de placeholder
- `grep -rn 'format!("{:?}"' crates/axle_sema/src/error/` → diagnostics avec debug-formatting (banned)
- `grep -rn "stdlib_handle" crates/axle_codegen/src/` → cohérence de la handle-class detection
- `grep -rn "todo!\|unimplemented!" crates/axle_sema crates/axle_codegen crates/axle_hir`
- `grep -c "fn .*\\.rs" $(find crates -name "*.rs" -newer .last-audit)` → fonctions ajoutées depuis le dernier audit

### 4.3 Tableaux des invariants documentés

Tableau récapitulatif : pour chaque invariant critique, où il est *établi*, où il est *consommé*, comment il est *vérifié*.

| Invariant | Établi par | Consommé par | Vérification |
|-----------|------------|--------------|--------------|
| HIR ne contient pas d'`Error` | `analyze_with_opts` retourne `Err` si errors non vide | toute pass HIR-mut, codegen | `assert_well_formed` (debug) |
| `IdTable.frozen == true` après pass 4 | `build_with_ctx` après `lower_decls` | toutes les passes 5+ | `debug_assert!(self.frozen)` à chaque insert |
| `HirSuperCall.base_class` est une class | `misc::super_call` (sema) | `codegen::misc::super_call` | `validate_references` (debug) |
| `mcg.functions_frozen == true` après Step 3 | `pcg.compile()` Step 3 | toutes les Steps 4+ | check au début de Step 5 |
| `cleanup_stack.len() == defer_stack.len()` | `EmitFnCtx::new` push 1 frame sur chaque | tout le lowering | `debug_assert_eq!` |
| `state.current_block == builder.get_insert_block()` | tout helper `position_at_end` met à jour | `load_local` / `load_param` (caches) | `debug_assert!` au début |
| Tous les `LocalId` de `f.locals` sont monotones | `LowerCtx::alloc_local_id` | `for_of_range`, slot_class | `assert_well_formed` (debug) |
| Tout `Cleanup::*` poussé est popé | RAII guards (`SyncFrameGuard`, etc.) | `emit_function_exit` consomme | `assert_per_function_state_clean` |
| `program.may_throw_set` est cohérent avec les `Throw` HIR | Pass 14 (`may_throw::compute`) | `lower_llvm_call` (skip post-check) | test cross-pass |
| Le `HirCallTarget::Method.method` < `class.methods.len()` | sema résolution méthode | codegen dispatch | `validate_references` |

---

## 5. Plan de refactorisation par étapes

Cette section ordonne les changements proposés en 8 étapes, dépendantes ou indépendantes. Chaque étape :
- Liste explicitement les changements à appliquer.
- Indique les dépendances (doit être faite après l'étape X).
- Propose les tests à ajouter/modifier.
- Estime le risque (faible / moyen / élevé) et l'impact sur l'API publique (none / interne / externe).
- N'introduit aucune nouvelle feature et préserve tous les tests existants.

### Étape 1 : Ordre déterministe des erreurs et tests d'invariants

**Risque** : faible. **Impact API** : none (les erreurs étaient déjà `Vec<SemanticError>`, juste leur ordre devient stable).

**Changements** :
- Ajouter `errors.sort_by_key(|e| (e.span.start(), e.code as u16))` à la fin de `analyze_with_opts` (W-03).
- Créer `crates/axle_sema/src/tests/invariants.rs` avec les 4–5 tests d'ordre des passes (P-02).
- Audit des tests existants qui regardent des index spécifiques d'errors et les remplacer par des recherches par code.

**Dépendances** : aucune.

**Tests modifiés** : tests `is_failed` qui reposaient sur l'ordre instable.

### Étape 2 : `IdTable::freeze` retourne `Result`, pas panic

**Risque** : faible. **Impact API** : interne au crate `axle_sema` (la signature de `freeze` change).

**Changements** :
- Refactor `IdTable::freeze() -> Result<(), SemanticError>`.
- Refactor `insert_function` / `insert_type` post-freeze : retournent `Result` au lieu de panic.
- Le call site dans `build_with_ctx` propage l'erreur via `errors.push(...)` puis return.
- Test : un test `tests/invariants.rs::insert_post_freeze_is_internal_error`.

**Dépendances** : étape 1 (tests d'invariants en place).

### Étape 3 : Cleanup chain canonique unifiée + RAII guards

**Risque** : moyen. **Impact API** : interne. C'est le fix majeur (B-CG-01, B-CG-02, B-CG-03).

**Changements** :
- Créer `crates/axle_codegen/src/hir_codegen/ctx/cleanup_orchestrator.rs` avec `emit_canonical_chain(cg, ExitReason)`.
- Refactor `emit_function_exit` (`exit.rs`) pour appeler `cleanup_orchestrator`.
- Refactor `throw_stmt` et `rethrow_exception` pour appeler `cleanup_orchestrator` au lieu d'inline leur propre chain.
- Implémenter `EmitState::snapshot()` et `restore(snap)`.
- Implémenter `SyncFrameGuard` (RAII) pour `synchronized_stmt` (B-CG-01).
- Tests : un test `cleanup_chain_consistent_across_exit_reasons` qui pour chaque `ExitReason` vérifie que les cleanups sont émis dans l'ordre A → B → C.

**Dépendances** : étape 2.

### Étape 4 : Découpage de `program_codegen.rs` et `EmitState`

**Risque** : moyen. **Impact API** : interne. Le découpage est purement cosmétique mais touche beaucoup de fichiers.

**Changements** :
- Créer `ctx/llvm_caches.rs`, `ctx/runtime_decls.rs`, `ctx/llvm_helpers.rs`, `ctx/cleanup_orchestrator.rs` (déjà fait à l'étape 3).
- Éclater `EmitState` en `EmitStateLong` + `EmitStateScoped` avec une RAII guard pour le scoped.
- Mettre à jour les imports dans tous les call sites.

**Dépendances** : étape 3 (la cleanup_orchestrator dépend de la structure `EmitState`).

**Tests** : aucun nouveau, les tests existants doivent tous passer.

### Étape 5 : Découpage de `exceptions.rs` et `expr/`

**Risque** : faible (cosmétique). **Impact API** : interne.

**Changements** :
- Codegen : éclater `exceptions.rs` en `exceptions/{try_catch.rs, throw.rs, unwind.rs, dispatch.rs, rethrow.rs, mod.rs}` (S-04).
- Sema : créer la hiérarchie `expr/{leaves, binary, control, calls, access, mem, coerce}/` (S-05).
- Mettre à jour les `pub use` et les imports.

**Dépendances** : aucune (peut être fait en parallèle de l'étape 4).

### Étape 6 : Helpers de factorisation (D-01, D-03, D-05, D-06)

**Risque** : faible. **Impact API** : interne.

**Changements** :
- Ajouter méthodes `cg.resolve_local(id, ctx) -> Result<LocalSlot>` et `cg.resolve_param(id, ctx) -> Result<ParamSlot>` (D-01).
- Ajouter `HirType::peel_to_addressable_root() -> &HirType` dans `axle_hir::ty` (D-03).
- Renommer les variantes de `is_assignable*` selon D-05.
- Réduire `LowerCtx::pretty_type` à un one-liner sur `pretty::pretty_type` (D-06).
- Refactorer tous les call sites pour utiliser les helpers.

**Dépendances** : étape 4 et 5 (l'éclatement permet des helpers plus locaux).

### Étape 7 : Bugs latents — `flow/reachable_return`, `synchronized`, `lower_llvm_call`, etc.

**Risque** : moyen. Chaque fix est local mais peut révéler des programmes utilisateurs qui passaient à tort.

**Changements** :
- Fixer B-SEMA-01 : retirer la branche `Expression(_) => true` dans `flow/reachable_return.rs`. Test : un programme qui se termine sur `42;` doit fire E0001.
- Fixer B-SEMA-03 : `convert_params` mappe `OwnershipKind` → `Mutability` correctement.
- Fixer B-CG-04 : `lower_llvm_call` reçoit `Some(fid)` pour `HirCallTarget::Method`.
- Fixer B-CG-07 : alias depliés inline dans `decl_types`, suppression du wrapper.
- Fixer B-CG-08 : `string_concat` retourne `Err(internal_err)` sur `parts.is_empty()`.

**Dépendances** : étape 6 (helpers en place pour minimiser les changements de signature).

**Tests** : pour chaque fix, un test négatif qui prouve que le bug est corrigé.

### Étape 8 : Enrichissement HIR (`HirSuperCall`, `may_throw` en champ HIR)

**Risque** : moyen. **Impact API** : interne au sens où `axle_hir` est partagé entre sema et codegen, mais la structure publique change.

**Changements** :
- `axle_hir::HirSuperCall { base_class: TypeId, base_ctor: FunctionId, args }` (S-07).
- `axle_hir::HirFunction.may_throw: bool` au lieu de `program.may_throw_set: HashSet<FunctionId>` (proposition section 2.5).
- Mettre à jour le visitor et `validate_references` pour vérifier les nouveaux champs.
- Sema : `misc::super_call` résout `base_class` et `base_ctor`.
- Codegen : `super_call` lit directement, plus de lookup via `cg.indices.class_bases`.

**Dépendances** : toutes les étapes précédentes.

**Tests** : `validate_references_rejects_super_call_with_invalid_base_ctor`.

### Récapitulatif et chronologie

```
                     Étape 1  ──────────────────────────┐
                     (ordre   .                          │
                      errors) .                          │
                              .                          ▼
                     Étape 2  ─────► Étape 3  ─────► Étape 4
                     (freeze  ─────► (cleanup  ─────► (découpage
                      Result) .       chain)            ctx + state)
                              .                          │
                              .                          ▼
                     Étape 5  ─────────────────────► Étape 6
                     (découpage ──────────────────► (helpers
                      modules)                        D-01..D-06)
                                                         │
                                                         ▼
                                                     Étape 7  ────► Étape 8
                                                     (bug fixes)    (HIR
                                                                    enrichi)
```

Chaque étape est indépendamment commitable. Les étapes 1, 2, 5 sont ouvertes à parallélisation (deux personnes peuvent travailler en même temps sur 2 et 5). Les étapes 3 et 4 sont fortement couplées (3 introduit la `cleanup_orchestrator`, 4 réorganise autour d'elle). Les étapes 6, 7, 8 sont successives.

**Estimation grossière** :
- Étape 1 : 0.5 jour
- Étape 2 : 0.5 jour
- Étape 3 : 2–3 jours (le plus gros, fixe les 3 bugs cleanup chain)
- Étape 4 : 1 jour
- Étape 5 : 1 jour
- Étape 6 : 1 jour
- Étape 7 : 1.5 jour (bug par bug, avec leurs tests)
- Étape 8 : 1 jour

Total : ≈ 8–9 jours pour un mainteneur familier de la codebase.

---

## 6. Annexes

### A.1 Catalogue des codes d'erreur sema

```
ErrorCode               | Statut    | Usage actuel                       | Note
────────────────────────┼───────────┼─────────────────────────────────────┼─────────────
E0001                   | Actif     | Type mismatch GENERIC (25+ rules)  | À éclater (cf. 1.7)
E0002                   | Actif     | undefined_variable                  | OK
E0003                   | Actif     | duplicate_declaration               | OK
E0004                   | Actif     | immutable_assignment / field_not_visible | OK (deux usages)
E0005                   | Actif     | unhandled_exception_from_call       | OK
E0006                   | Actif     | wrong_argument_count                | OK
E0007                   | Retiré    | (réservé)                           | Trou
E0008                   | Actif     | break_outside_loop                  | OK
E0009                   | Actif     | missing_return_value                | OK
E0010                   | Retiré    | (réservé)                           | Trou
E0011                   | Retiré    | (réservé)                           | Trou
E0012                   | Retiré    | (réservé)                           | Trou
E0013                   | Actif     | continue_outside_loop               | OK
E0014                   | Actif     | undefined_type                      | OK
E0015                   | Actif     | method_not_found / stdlib_method_missing_metadata | OK
E0016                   | Actif     | field_not_found                     | OK
E0017                   | Actif     | undefined_namespace                 | OK
E0018                   | Actif     | callee_not_callable                 | OK
E0019                   | Actif     | division_by_zero                    | OK
E0020                   | Retiré    | (réservé)                           | Trou
E0021                   | Actif     | unreachable_code                    | OK
E0280                   | Actif     | own_param_multi_use                 | OK
E0281                   | Actif     | mut_param_never_mutated             | OK
E0293                   | Actif     | index_out_of_bounds                 | OK
E0294                   | Actif     | index_negative                      | OK
E0295                   | Actif     | index_unprovable                    | OK
E0501                   | Actif     | use_after_consume                   | OK
E0502                   | Réservé   | (futur : moved-out without consume) | À documenter
E0503                   | Réservé   | (futur : double-borrow)             | À documenter
E0504                   | Actif     | own_from_borrow                     | OK
E0505                   | Actif     | conditional_consume                 | OK
E0506                   | Actif     | use_after_free                      | OK
E0507                   | Réservé   | (futur)                             | À documenter
E0508                   | Actif     | refcount_imbalance                  | OK
E0517                   | Mentionné | dans .claude/04-SEMA.md             | À ajouter à code.rs ou retirer du doc
```

**Recommandation immédiate** : ajouter dans `error/code.rs` un commentaire `/// E0007, E0010-E0012, E0020 — reserved for future use (see CHANGELOG)` et synchro le doc `04-SEMA.md` (soit ajouter E0517 si on veut le rules, soit le retirer du doc). Pas de changement comportemental.

### A.2 Tableau des invariants HIR ↔ codegen

Voir le tableau de la section 4.3.

### A.3 Liste des helpers à factoriser

R�capitulatif du § 1.5 :

```
Helper                                 | Sites actuels (codegen)         | Sites futurs
───────────────────────────────────────┼─────────────────────────────────┼────────────────
cg.resolve_local(id, ctx)              | expr.rs::load_local             | toutes les lectures
                                       | mem/index.rs                    | de LocalId
                                       | assignment/lvalue.rs            |
                                       | aggregates/this_expr.rs         |
                                       | loops/range.rs                  |
                                       | match_expr.rs                   |
cg.resolve_param(id, ctx)              | idem mais Param                 | idem
ty.peel_to_addressable_root()          | access/field.rs                 | tous les receivers
                                       | mem/index.rs                    |
                                       | mem/field.rs                    |
emit_canonical_chain(cg, reason)       | exit.rs                         | exit + throw + rethrow
                                       | exceptions.rs::throw_stmt       |
                                       | exceptions.rs::rethrow          |
SyncFrameGuard / LoopFrameGuard /      | (manuel partout)                | tous les sites scoped
TryScopeGuard / DeferScopeGuard         |                                 |
cg.invalidate_caches_for_call(purity)  | dispersé dans calls.rs          | unifié
HirType helper (centralisé)            | (manuel : peel HeapOwned/etc.)  | utilisé partout
```

```
Helper                                 | Sites actuels (sema)             | Sites futurs
───────────────────────────────────────┼──────────────────────────────────┼────────────────
ctx.naming.ids.lookup_function(name)   | passes/lower_decls.rs (direct)   | passe par helper
                                       | expr/calls.rs                    |
                                       | misc/super_call                  |
ownership_to_mutability(ownership)     | (inexistant, hardcoded)          | function.rs
TypeIndices::compute (axle_hir)        | exception_check.rs               | déjà centralisé,
                                       | may_throw.rs                     | étendre les usages
is_assignable_with_classes(types, …)   | return_type.rs                   | + tous les late checks
is_assignable_in_ctx (méthode)         | expr/* (bcp)                     | renommé pour clarté
```

---

## Conclusion

Le pipeline Axle est sain dans ses fondations : le découpage HIR-first est solide, les invariants entre passes sont la plupart explicitement documentés, l'ABI runtime est centralisée. Les défauts identifiés se répartissent en trois familles :

1. **Six bugs latents documentés** (B-CG-01..B-CG-08, B-SEMA-01..B-SEMA-08), dont la priorité haute est B-CG-01 (`synchronized` leak frame), B-CG-02 (3 ordres de cleanup chain) et B-SEMA-01 (`reachable_return` accepte `42;` comme tail). Tous sont corrigeables en isolé sans casser de fonctionnalité existante.

2. **Dette d'architecture** sur 4 fichiers > 500 lignes et 1 contexte fourre-tout : `program_codegen.rs` (826), `exceptions.rs` (567), `mod.rs` du sema (≈ 600 dans build_with_ctx), `EmitState` (280) et `LowerCtx` (14 champs publics). L'éclatement proposé en sous-modules thématiques + RAII guards résout l'essentiel sans changer le comportement observable.

3. **Doublons et incohérences cosmétiques** : 6 patterns dupliqués (lookup local, peel pointer, cleanup chain, ctor-of, type-pretty, assignability), une numérotation à trous des codes d'erreur (E0007/E0010-E0012/E0020 retirés mais réservés, E0517 documenté mais absent), un manque de tests d'invariants cross-pass. Tous corrigibles indépendamment.

Le plan en 8 étapes ordonnées (§5) propose une refactorisation à isofonctionnalité : aucun comportement utilisateur observable n'est modifié, tous les tests existants doivent continuer à passer (y compris ceux marqués `is_failed`), et le binaire produit pour tout programme valide doit rester bit-pour-bit identique. Les seules erreurs supplémentaires émises sont celles qui correspondent à des bugs corrigés (ex: B-SEMA-01 fait que `42;` en fin de fonction non-Unit fire désormais E0001 — c'est le comportement attendu).

L'amélioration la plus stratégique pour faciliter les **optimisations HIR futures** (qui sont une des contraintes du projet) est l'enrichissement de `HirFunction` avec un champ `may_throw: bool` et `HirSuperCall` avec ses résolutions précomputées (étape 8). Ces deux changements transforment le HIR en une structure **self-contained** que des passes additionnelles (DCE, CSE, hoisting de `len()`, propagation de constantes inter-procédurale) pourront consommer sans avoir à reconstruire des indices à chaque tour.

Le rapport est exhaustif sur le périmètre demandé : tous les fichiers de `axle_sema`, `axle_hir` et `axle_codegen` ont été lus et analysés, et chaque variant de chaque enum HIR exhaustif a été tracé jusqu'à sa lower function dans le codegen et son producer dans le sema.

— Fin du rapport.
