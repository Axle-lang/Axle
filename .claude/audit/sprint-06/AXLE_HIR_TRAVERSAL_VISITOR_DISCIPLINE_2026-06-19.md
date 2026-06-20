# Discipline de traversée HIR & usage du visitor — `sema`

> **Date** : 19 juin 2026
> **Thématique** : cohérence des parcours du HIR (`HirVisit`/`HirVisitMut`/`walk_*` vs `match …kind` à la main), exhaustivité.
> **Sévérité** : prévention de bugs (un walk à la main qui oublie une variante = analyse partielle silencieuse) — moyenne.
> **Risque de régression** : faible.

---

## 1. Volumétrie

**Mesures** (sema, hors tests) :
- `289` occurrences de `match …\.kind`.
- `132` `matches!(…\.kind, …)`.
- `60` `impl HirVisit` / `impl HirVisitMut` / `HirStmtRewrite`.

La majorité des 289 `match kind` sont des **dépaquetages locaux légitimes** (une passe regarde *un* statement précis). Le risque n'est pas leur nombre, mais les **walks complets re-roulés à la main** — un `match` qui couvre ≥3-4 variantes de boucle/branche en parcourant l'arbre, au lieu de déléguer à `walk_hir_*`.

---

## 2. Le projet a déjà les bons garde-fous (à préserver)

Les watchdogs CI existants couvrent précisément ce risque :

| Watchdog | Ce qu'il interdit |
|----------|-------------------|
| `check_no_hir_stmt_walk_wildcard.sh` | un walk de stmt à la main (≥3 variantes de boucle) **sans** bras `_` — chaque `HirStmtKind` énuméré → nouvelle variante casse le build |
| `check_no_manual_full_hir_walk.sh` | un `match` stmt-kind sur ≥4 variantes de boucle (signature d'un walk complet) **rejeté** sauf à l'intérieur d'un `impl HirVisit*`/`HirStmtRewrite` ou s'il délègue à `walk_hir_stmt*` |
| `check_no_kind_match_outside_dispatcher.sh` | `match &expr.kind` / `matches!(&_.kind, …)` **seulement** dans les dispatchers déclarés et variant-unpackers |

C'est **exactement** la bonne approche : interdire de **dupliquer le squelette de descente** de `axle_hir::visitor`. Ce rapport ne propose pas de remplacer ces watchdogs — il identifie où la **règle pourrait être contournée** et comment durcir.

---

## 3. Risques résiduels

### 3.1 — Les walks à exactement 3 variantes (sous le seuil de `check_no_manual_full_hir_walk`)

Le watchdog `check_no_manual_full_hir_walk` ne rejette qu'à partir de **≥4** variantes de boucle ; `check_no_hir_stmt_walk_wildcard` exige l'énumération exhaustive à partir de **≥3**. Donc un walk couvrant **3** variantes, **sans** bras `_`, est autorisé. C'est cohérent, mais signifie qu'un parcours partiel (qui ne s'intéresse qu'à `If`/`While`/`For` et **oublie volontairement** `ForOf`/`DoWhile`/`Block`) est permis tant qu'il n'a pas de `_`. Le risque : un tel walk **n'oublie pas par `_`** mais **n'énumère pas** la variante non gérée → si une analyse veut « visiter toutes les boucles » mais n'en liste que 3, elle rate `ForOf`/`DoWhile` **silencieusement** (le compilateur ne se plaint pas car le `match` partiel sur un sous-ensemble est juste « je ne traite que ça »).

**Exemple de classe de bug** : une analyse de boucles (`loop_shape`, `loop_unroll`, `loop_arena_scope`) qui énumère `While`/`DoWhile`/`ForLoop` mais oublie `ForOf` ⇒ les boucles `for x of range` échappent à l'analyse, et codegen lit un fact par défaut (potentiellement faux).

**Recommandation** : pour les analyses qui prétendent « traiter toutes les boucles / toutes les conditionnelles », introduire un **helper centralisé** dans `axle_hir` :

```rust
// axle_hir/src/visitor/loops.rs
/// Itère le corps de TOUTE forme de boucle. Exhaustif sur les variantes
/// de boucle de HirStmtKind — une nouvelle forme de boucle casse ce match.
pub fn for_each_loop_body(stmt: &HirStmt, f: impl FnMut(&HirBlock)) { … }
```

Les analyses appellent ce helper au lieu d'énumérer 3-4 variantes chacune. Ajouter une forme de boucle ⇒ on met à jour **un** helper, et toutes les analyses en bénéficient. C'est le même principe que le rapport 03 (centraliser le `match` au lieu de le disperser).

### 3.2 — `for_each_conditional_branch` : existe, généraliser

Le code utilise déjà `HirExpr::for_each_conditional_branch` (cité dans `escape/mod.rs` : « routed through `HirExpr::for_each_conditional_branch` » pour Ternary/If/Match/NullCoalesce). **Excellent** modèle. Vérifier qu'il est utilisé **partout** où une analyse veut « toutes les branches valeur-position », et qu'aucune passe ne re-roule ce parcours à la main. Étendre l'idée aux boucles (§3.1).

### 3.3 — `matches!(…kind, …)` (132) hors gardés

Les `matches!` sont des tests booléens ponctuels (« est-ce un `Local` ? »), généralement bénins. Risque : un `matches!` qui sert de **filtre exhaustif implicite** (« si c'est l'une de ces formes, traite ; sinon ignore ») peut oublier une variante. Le watchdog `check_no_kind_match_outside_dispatcher` couvre les `matches!(&_.kind, …)`. Vérifier qu'aucun `matches!` ne porte une **décision de sûreté** (ex. « cette forme échappe-t-elle ? ») sous forme de liste blanche incomplète.

---

## 4. Cohérence `visit` / `visit_mut` / `rewrite`

**Fichiers** : `axle_hir/src/visitor/{visit.rs, visit_mut.rs, rewrite.rs}`.

Trois traits de parcours co-existent. Risque de **dérive entre eux** : si `walk_hir_stmt` (immuable) descend dans un champ que `walk_hir_stmt_mut` (muable) oublie (ou inversement), une passe muable peut rater un sous-arbre qu'une passe immuable voit. Pour un HIR à ~30 variantes de stmt et autant d'expr, garder les trois walks **synchronisés** à la main est fragile.

**Recommandation** :
1. **Test de parité de descente** : un test qui, sur un programme témoin couvrant toutes les variantes, vérifie que `walk_hir_*` (immut) et `walk_hir_*_mut` visitent **le même ensemble de nœuds** (mêmes `HirNodeId`). Une divergence (un champ descendu d'un côté, pas de l'autre) pète le test.
2. Si faisable sans macro lourde, **générer** les trois walks depuis une description unique des champs de chaque variante (mais c'est un chantier ; le test de parité est le minimum).

---

## 5. Synthèse

| # | Constat | Risque | Action | Priorité |
|---|---------|--------|--------|----------|
| 3.1 | walks de boucles à 3 variantes (sous seuil watchdog) | une forme de boucle ratée silencieusement | helper `for_each_loop_body` centralisé | **haute** |
| 3.2 | `for_each_conditional_branch` sous-utilisé ? | parcours branche re-roulé | généraliser l'usage | moyenne |
| 3.3 | `matches!` comme filtre exhaustif | variante oubliée dans une décision de sûreté | audit des `matches!` porteurs de décision | moyenne |
| 4 | dérive visit/visit_mut/rewrite | sous-arbre raté par une passe muable | test de parité de descente | **haute** |

**Cœur** : les points 3.1 et 4. Centraliser les parcours « toutes les boucles » et tester la parité immut/mut élimine deux classes de bug d'analyse partielle silencieuse — invisibles au compilateur, donc précisément le genre que le mandat veut prévenir.
