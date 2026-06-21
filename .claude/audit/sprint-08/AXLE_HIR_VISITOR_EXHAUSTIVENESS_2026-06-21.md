# Audit — `axle_hir::visitor` : exhaustivité des walkers & descente des blocs-valeur

**Thématique** : `HirVisit` / `HirVisitMut` / `walk_hir_*` / `HirStmtRewrite` / `rewrite_value_blocks*` — exhaustivité du `match` (ajouter un variant casse le build), exhaustivité de la *descente* (descendre dans tous les champs porteurs d'expression), et couverture des blocs en position-valeur.

**Périmètre lu** : `crates/axle_hir/src/visitor/{mod.rs, rewrite.rs, visit.rs, visit_mut.rs}` (les deux derniers hors périmètre nominal mais indispensables au thème), plus les définitions `HirExprKind` / `HirStmtKind` / `HirLValue` / `HirPattern` (`expr/{mod,payloads,call_target}.rs`, `stmt/{mod,payloads}.rs`, `pattern.rs`) et les consommateurs critiques (`hir_passes/drop_insertion/*`, `hir_passes/refcount_balance.rs`).

**Sévérité dominante** : S3 (dette de couverture / documentation). Une faille de couverture latente (F1, descente `ForLoop.init`) est classée S2 car elle produit une fuite de ressource silencieuse sur du code source légal, mais aucune faille de sûreté mémoire (double-free / UAF) n'a été trouvée : la dissymétrie inc/dec est neutre (la même cécité frappe les deux passes).

**Risque de régression des corrections proposées** : très faible. Toutes sont iso-sémantiques (ajout d'une descente manquante = couverture supplémentaire ; reformulation de doc ; ajout de tests). Aucune ne modifie une émission existante.

---

## Constat global de santé (pour calibrer)

Le cœur du périmètre est **sain et bien conçu**. Points vérifiés et corrects :

- **Exhaustivité du `match` sur le variant** : les quatre `walk_hir_*` de bas niveau
  (`walk_hir_stmt`, `walk_hir_expr`, `walk_hir_lvalue`, `walk_hir_pattern`, et leurs miroirs `_mut`),
  ainsi que `walk_stmt_rewrite` et `rewrite_value_blocks_in_stmt`, n'ont **aucun bras `_`**. Tout
  nouveau variant `HirExprKind` / `HirStmtKind` / `HirLValue` / `HirPattern` casse la compilation
  jusqu'à routage explicite (CONV-003 / CONV-028 respectés). C'est le contrat annoncé par le `//!`
  de `mod.rs` et il est tenu.
- **Descente dans tous les champs-expression** de chaque variant `HirExprKind` : j'ai croisé
  variant par variant la définition (`expr/mod.rs` + `payloads.rs`) contre `walk_hir_expr`. Tous les
  `Box<HirExpr>` / `Vec<HirExpr>` porteurs sont descendus, y compris les plus faciles à oublier :
  `AwaitTimeout` (`future` **et** `millis`), `ArrayRepeat` (`value` **et** `count`),
  `NullCoalesce` (`lhs`/`rhs`), `RefcountInc`/`RefcountDec` (`inner`), la famille mono-opérande
  `Deref | AddrOf | ShareOwned | TryUnwrapShared | Downgrade | UpgradeWeak | WeakDec | Spawn`.
  Les feuilles déclarées (`ScopedPath`, `Lambda`, `Global`, …) n'ont effectivement aucun
  sous-`HirExpr`.
- **Champs scalaires correctement traités comme feuilles** : `EnumCtor.{variant_index,discriminant}`,
  `TupleAccess.index`, `EnumVariant.bindings` (`Vec<(u32, LocalId)>`), `HirForPattern` (que des
  `LocalId`). Les commentaires « no sub-expression to descend into » de `walk_hir_pattern` sont
  exacts.
- **Parité strict immuable / mutable** : `visit.rs` et `visit_mut.rs` sont rigoureusement
  parallèles, bras pour bras. Aucune divergence (un champ descendu d'un côté et pas de l'autre)
  n'a été trouvée — c'est le piège classique des walkers jumeaux, ici évité.
- **`BlockReacher` (rewrite.rs:170-187)** réutilise `walk_hir_expr_mut` pour la descente
  non-bloc et ne ré-implémente PAS un second squelette de walk : un seul endroit (le walk
  canonique) « apprend » un nouveau `HirExprKind`. Architecture correcte (CONV-001 esprit).
- **`HirVisit` n'est ni importé ni implémenté dans `axle_codegen`** : la séparation est tenue
  (vérifiée par grep — tous les `impl HirVisit*` sont dans `axle_sema`, plus les tests de `axle_hir`).
- **Le `debug_assert!` de la branche `else_if` (rewrite.rs:95)** est légitime : message =
  invariant (« le slot en tient exactement un »), pas un `unwrap` masquant. Conforme CONV-022/023.

Le reste du rapport porte donc sur des **failles de couverture de descente** (le `match` est
exhaustif sur le variant, mais certains champs-expression ou sous-statements légaux ne sont pas
visités) et sur de la documentation.

---

## F1 — `walk_stmt_rewrite` ne descend pas dans `ForLoop.init` : binding for-init jamais nettoyé (fuite)

### Le fait

`walk_stmt_rewrite` (rewrite.rs:107) descend uniquement dans le **corps** de la boucle :

```rust
HirStmtKind::ForLoop(fl) => v.rewrite_block(&mut fl.body),
```

Or `HirForLoopStmt.init` est `Option<Box<HirStmt>>` (stmt/payloads.rs:81) et peut être une
`VariableDecl` : le lowering accepte `for (let s = …; …; …)` et lui **partage le scope du corps**
(`hir_builder/stmt/loops.rs:125-128`, commentaire « The C-style `for` body shares scope with its
init »). Côté drop-insertion, `handle_stmt` traite `ForLoop` à part et ne touche, lui non plus,
que le corps :

```rust
// drop_insertion/handle_stmt.rs:358-361
HirStmtKind::ForLoop(mut s) => {
    self.walk_loop_body(&mut s.body);
    out.push(HirStmt::new(HirStmtKind::ForLoop(s), span));
}
```

Le statement `init` n'est jamais passé à `rewrite_stmt` / `handle_stmt`. Donc une boucle

```axle
for (let s : Shared<Foo> = Shared::new(...); cond; upd) { ... }
```

déclare un binding propriétaire `s` qui **n'est jamais enregistré** pour un `RefcountDec` de
sortie de scope.

### Pourquoi c'est un risque

Fuite de ressource silencieuse (refcount jamais décrémenté → la `Shared<Foo>` n'est jamais
libérée) sur du code source parfaitement légal. C'est **memory-safe** (jamais de double-free ni
d'UAF : ni inc ni dec n'est émis pour ce binding, et `refcount_balance` est aveugle au même
endroit, donc l'équilibre est conservé), mais c'est une fuite réelle. Le `//!` de rewrite.rs
annonce pourtant `ForLoop` dans le « Descent set » sans préciser « corps seulement » — la doc
laisse croire à une couverture complète.

À noter : `rewrite_value_blocks_in_stmt` (rewrite.rs:212-213) range explicitement `ForLoop(_)` et
`ForOf(_)` dans la liste « host no value-position block in their own (non-body) expressions », ce
qui est exact pour `condition`/`update`/`iterable` (le bloc-valeur y serait nettoyé en place s'il
existait), mais **ignore le cas `init = VariableDecl` de la boucle C**, qui n'est pas un
bloc-valeur mais un vrai statement déclarant un binding.

### Correction / durcissement proposé (iso-sémantique)

Faire descendre `walk_stmt_rewrite` dans `fl.init` comme dans n'importe quel statement, via un
scratch (le slot tient exactement un statement, même invariant que `else_if`) :

```rust
HirStmtKind::ForLoop(fl) => {
    if let Some(init) = fl.init.as_mut() {
        let inner = std::mem::replace(init.as_mut(), HirStmt::new(HirStmtKind::Error, span));
        let mut scratch = Vec::new();
        v.rewrite_stmt(inner, &mut scratch);
        debug_assert!(scratch.len() <= 1, "for-init rewrite produced {} statements", scratch.len());
        if let Some(first) = scratch.into_iter().next() {
            *init.as_mut() = first;
        }
    }
    v.rewrite_block(&mut fl.body);
}
```

Attention : la sémantique de scope du `for` C (init partage le scope du corps, cleanup en
sortie de boucle, pas après l'init) impose que le `drop_insertion::Walker` traite ce binding dans
le **frame de la boucle**, pas dans un frame propre. La voie la plus sûre et la plus iso-sémantique
est de gérer `ForLoop.init` directement dans `handle_stmt` (le pousser dans le frame de boucle
avant `walk_loop_body`), plutôt que dans le walker générique qui ne connaît pas la sémantique de
scope. **Recommandation** : corriger dans `drop_insertion::handle_stmt` (router `s.init` via
`handle_stmt` dans le frame de boucle), et **mettre à jour le `//!` de rewrite.rs** pour dire
explicitement « `ForLoop` : corps seulement ; `init`/`condition`/`update` re-émis verbatim » afin
que la doc cesse de promettre une couverture qu'elle n'offre pas.

**Sévérité** : S2 (fuite déterministe sur source légal ; pas de faille mémoire).

---

## F2 — `//!` de rewrite.rs : « Descent set » imprécis (sur-promet la couverture)

### Le fait

Le module-doc de rewrite.rs (lignes 18-24) écrit :

> Descent set: the walker recurses into `If` (then / else / else-if), `While`, `DoWhile`,
> `ForLoop`, `ForOf`, `Block`, `TryCatch` (try + catches), and `Synchronized`. `TryResources`
> and `Defer` are re-emitted without descent…

Trois imprécisions par rapport au code réel :

1. `ForLoop` / `ForOf` : seul le **corps** est descendu (cf. F1), pas `init`/`condition`/`update`/`iterable`.
2. `TryCatch` : le code descend aussi dans `finally_block` (rewrite.rs:115-117), non mentionné
   dans la doc (« try + catches » seulement).
3. `Synchronized` : descente dans `s.body`, mais `s.lock` (un `Option<HirExpr>`) n'est pas
   atteint par `walk_stmt_rewrite` ni par `rewrite_value_blocks_in_stmt` (où `Synchronized(_)`
   est dans la liste « no value-position block »).

### Pourquoi c'est un risque

Une doc qui sur-promet est pire qu'absente (CONV-035/036) : un futur auteur d'une passe
`HirStmtRewrite` lira « ForLoop est dans le descent set » et supposera que ses bindings for-init
seront nettoyés — exactement le bug F1. C'est de la dette de documentation qui masque une faille
de couverture.

### Correction / durcissement proposé (iso-sémantique)

Réécrire le « Descent set » au présent intemporel et exact :

> Descent set : `If` (then / else / else-if), `While`/`DoWhile` (corps + condition via
> `rewrite_value_blocks_in_stmt` côté appelant), `ForLoop`/`ForOf` (**corps uniquement** ;
> `init`/`condition`/`update`/`iterable` re-émis verbatim), `Block`, `TryCatch`
> (try + catches + finally), `Synchronized` (corps ; `lock` re-émis verbatim). `TryResources`,
> `Defer` re-émis sans descente.

**Sévérité** : S3 (doc obsolète/imprécise, CONV-035).

---

## F3 — Couverture des blocs-valeur dans `Synchronized.lock` / `ForOf.iterable` non documentée comme intentionnelle

### Le fait

`rewrite_value_blocks_in_stmt` (rewrite.rs:194-235) atteint les blocs-valeur des expressions
« propres » d'un statement : `VariableDecl.init`, `Expression`, `Return(Some)`, `Throw.value`,
`Free`, `If.condition`, `While.condition`, `DoWhile.condition`. Il range explicitement (sans
descente) : `ForLoop`, `ForOf`, `Synchronized`, `SuperCall`, `ArrayFill`, `ArrayCopy`, etc.

Pour `Synchronized` la verrou `lock: Option<HirExpr>` et pour `ForOf` l'`iterable: HirExpr`
peuvent grammaticalement héberger un bloc-valeur (`for (x of match k { ... })`,
`synchronized (some_block_expr) { ... }`) déclarant un binding propriétaire dans une arm-body.
Ces bindings ne seront ni nettoyés (drop_insertion) ni équilibrés (refcount_balance).

### Pourquoi c'est un risque

Même profil que F1 : **fuite, jamais double-free/UAF**, parce que la cécité est symétrique entre
les deux passes consommatrices (un alias non `inc`-é n'est pas non plus `dec`-é, l'objet est juste
jamais libéré). Le risque est donc une fuite sur un idiome rare. Le danger réel est qu'aucun
commentaire ne **justifie** que ces positions sont volontairement non couvertes (contrairement
au cas `match`-arm body, lui, longuement justifié). Un lecteur ne peut pas distinguer un oubli
d'un choix.

### Correction / durcissement proposé (iso-sémantique)

Deux options, par ordre de préférence :

1. **Étendre la couverture** (élimine la fuite) : ajouter à `rewrite_value_blocks_in_stmt` la
   descente dans `Synchronized.lock` (quand `Some`) et `ForOf.iterable`. C'est strictement additif
   (nouveaux blocs nettoyés en place sur le chemin où ils sont évalués), donc iso-sémantique pour
   tout programme qui n'avait pas de bloc-valeur à cet endroit, et corrige la fuite pour ceux qui
   en ont. `ForLoop.condition`/`update` peuvent suivre la même logique.
2. **Sinon, documenter le choix** : remplacer le commentaire générique
   « Remaining kinds host no value-position block in their own (non-body) expressions » par un
   énoncé exact reconnaissant que `Synchronized.lock` / `ForOf.iterable` *peuvent* en héberger mais
   que la passe les laisse (fuite acceptée, jamais faille mémoire), comme c'est déjà fait pour
   l'alias-collapse ailleurs dans drop_insertion.

**Sévérité** : S3 (couverture/justification manquante ; impact = fuite rare).

---

## F4 — `walk_hir_program` ne visite ni les types ni les globals (limite de portée non documentée)

### Le fait

`walk_hir_program` (visit.rs:80-87) ne parcourt que `program.functions` et `program.lambdas`. Le
`HirProgram` porte aussi d'autres porteurs potentiels d'expression (globals avec initialiseur,
définitions de types avec valeurs par défaut de champ, métadonnées). Une passe qui ferait
`visit_program` en supposant « tout le programme est visité » manquerait ces sites.

### Pourquoi c'est un risque

Risque faible et probablement **par conception** (les passes qui touchent globals/types les
itèrent explicitement, et le trait est centré fonction/lambda). Mais ni le `//!` de visit.rs ni la
doc du trait `HirVisit::visit_program` ne disent « functions + lambdas seulement » : c'est une
limite de portée implicite. Je le signale honnêtement comme info, pas comme bug : je n'ai trouvé
aucun consommateur qui suppose à tort une couverture des globals via `visit_program`.

### Correction / durcissement proposé (iso-sémantique)

Ajouter une phrase au rustdoc de `HirVisit::visit_program` / `HirVisitMut::visit_program` :
« Parcourt `functions` et `lambdas`. Les globals, types et métadonnées du `HirProgram` ne sont pas
visités par ce walker — une passe qui en a besoin les itère explicitement. » Pas de changement de
code.

**Sévérité** : S4 (info / clarification de contrat).

---

## F5 — Lacune de tests : la descente exhaustive n'est testée que sur un sous-ensemble étroit

### Le fait

Les tests de `mod.rs` (IntCounter / IntZeroer / PostOrderRecorder) n'exercent que `ArithBinary` +
`IntLiteral`. Ceux de rewrite.rs couvrent l'insertion de sibling, la descente boucle, la non-descente
`Defer`, la chaîne `else-if`, et `rewrite_value_blocks` sur une arm-body de `match`. Aucun test ne
verrouille :

- la **parité** descente immuable/mutable (un test qui compte les `HirExpr` visités via `HirVisit`
  et via `HirVisitMut` sur le même arbre et exige l'égalité) ;
- la descente dans les variants à champs multiples faciles à régresser : `AwaitTimeout`
  (future+millis), `ArrayRepeat` (value+count), `NullCoalesce`, `Match` (scrutinee + chaque
  guard + chaque body), `Index` lvalue (receiver+idx) ;
- le fait que `walk_stmt_rewrite` **ne** descend **pas** dans `ForLoop.init` / `Synchronized.lock`
  (test de caractérisation de la limite actuelle — qui deviendrait le test de régression si F1/F3
  sont corrigés).

### Pourquoi c'est un risque

CONV-032/033 : tout doit être testé, happy-path + cas limite. La descente est précisément le genre
de code qui régresse silencieusement quand un nouveau champ-expression est ajouté à un variant
existant (l'exhaustivité du `match` casse le build sur un *nouveau variant*, mais **pas** sur un
*nouveau champ* d'un variant déjà géré — c'est l'angle mort exact de F1/F3). Un test de parité et
un test « tous-champs-visités » sont la seule barrière contre ce mode de régression.

### Correction / durcissement proposé (iso-sémantique)

Ajouter, dans `visitor::mod::tests` :

1. Un visiteur compteur générique qui pousse `expr.id.0` dans un `Vec`, exécuté une fois via
   `HirVisit` et une fois via `HirVisitMut` sur un arbre couvrant tous les variants multi-champs ;
   `assert_eq!` des deux listes (verrouille la parité).
2. Un test par variant multi-champs vérifiant que chaque sous-expression est atteinte (réutiliser
   le `IntCounter` avec des littéraux distincts par position).

Pur ajout de tests, zéro impact runtime.

**Sévérité** : S3 (dette de tests sur un invariant critique).

---

## Tableau de synthèse priorisé

| # | Constat | Fichier:ligne | Sévérité | Impact | Correction |
|---|---|---|---|---|---|
| F1 | `walk_stmt_rewrite`/`handle_stmt` ne descendent pas dans `ForLoop.init` → binding for-init `Shared`/`own` jamais nettoyé | rewrite.rs:107 ; drop_insertion/handle_stmt.rs:358 | **S2** | Fuite déterministe sur source légal (`for (let s = …; …)`) ; **pas** de faille mémoire | Router `s.init` dans le frame de boucle (handle_stmt) + corriger le `//!` |
| F2 | `//!` rewrite.rs « Descent set » imprécis (ForLoop corps-seul, finally non listé, Synchronized.lock non couvert) | rewrite.rs:18-24 | S3 | Doc sur-promet → induit F1 | Réécrire le descent set au présent exact |
| F3 | Blocs-valeur dans `Synchronized.lock` / `ForOf.iterable` non couverts ni justifiés | rewrite.rs:209-233 | S3 | Fuite rare ; symétrique entre passes (memory-safe) | Étendre la couverture OU documenter le choix |
| F5 | Tests de descente trop étroits : pas de test de parité imm/mut, pas de test tous-champs | mod.rs:35-162 ; rewrite.rs:237-446 | S3 | Régression silencieuse à l'ajout d'un champ-expression | Ajouter test de parité + test par variant multi-champs |
| F4 | `walk_hir_program` = functions+lambdas seulement, limite non documentée | visit.rs:80-87 | S4 | Aucun consommateur fautif trouvé ; clarification de contrat | Une phrase de rustdoc |

**Conclusion** : aucun double-free / use-after-free / cast pointeur dangereux dans le périmètre.
Le seul impact mémoire est une **fuite** (F1, déterministe ; F3, rare), jamais une corruption. Le
contrat d'exhaustivité-sur-variant (CONV-003/028) est tenu sans faille ; le talon d'Achille est
l'exhaustivité-sur-**champ** (un nouveau champ-expression d'un variant existant n'est pas
mécaniquement détecté), que F5 propose de couvrir par des tests. Les corrections F1/F3 éliminent
les fuites de façon strictement additive ; F2/F4 sont des mises à niveau de documentation.
