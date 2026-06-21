# Audit — Modèle `HirExpr` / `HirExprKind` et projections de famille

**Périmètre.** `crates/axle_hir/src/expr/mod.rs`, `crates/axle_hir/src/expr/project.rs`
(lus intégralement), avec lecture de contexte sur les voisins `family.rs`,
`predicates.rs`, `call_target.rs`, et grep des consommateurs croisés
(`as_control_flow` / `for_each_branch` / `as_place` / `as_operator` /
`as_mutation` / `as_literal`) dans `axle_sema` et `axle_codegen`.

**Thématique.** Modèle de données des expressions HIR ; le classifieur
load-bearing `as_control_flow` + `for_each_branch` (frontière escape/arène) ;
états illégaux représentables ; variants vestigiaux.

**Sévérité dominante.** S3 (dette / convention / lisibilité d'invariant).
Aucun bug de sûreté mémoire dans ce périmètre : le modèle est purement
déclaratif (aucun `unsafe`, aucun pointeur brut, aucune allocation). La
seule incohérence à impact comportemental potentiel (F-1) vit hors
périmètre strict mais découle directement du contrat de `for_each_branch`.

**Risque de régression des corrections proposées.** Très faible. Toutes
iso-sémantiques : ajout de tests, documentation d'invariant, ou
durcissement d'un classifieur déjà conservateur.

---

## Ce qui est SAIN (à ne pas « corriger »)

Pour éviter une correction destructrice, je calibre d'abord ce qui est
solide et délibéré :

- **`HirExpr` lui-même** (`mod.rs:60-84`) : `ty: HirType` non-optionnel,
  documenté comme garanti complet par sema avant la descente. Constructeurs
  `new` / `error` minimaux et corrects. Aucun champ optionnel illégitime.
- **Le contrat de stamping est respecté** : `ArrayRepeat.strategy`,
  `ArrayRepeat.uninit_ok`, `RefcountInc/Dec.class_id`, `HirLValue::Index.{idx_signedness,check}`
  sont des faits stampés par sema et lus tels quels — exactement CONV-001.
  La doc de chaque variant cite la passe sema qui le mint. Excellent.
- **L'exhaustivité anti-dérive est réellement en place** : `family.rs`,
  `predicates.rs::is_read_only_expr`, `trivial_leaf_children[_mut]` énumèrent
  TOUS les variants sans `_`, avec commentaire expliquant que le
  `wildcard_enum_match_arm = deny` casse le build à l'ajout d'un variant.
  C'est la bonne discipline et elle est appliquée uniformément.
- **Les projections `as_place` / `as_operator` / `as_mutation` / `as_literal`**
  sont load-bearing et correctement consommées (≈20 sites en sema). Le
  `_ => None` y est le « cas hors-famille » légitime, documenté, qui se
  paire avec des bras positifs exhaustifs vérifiés par le compilateur.
- **`for_each_branch`** (`project.rs:164-182`) exclut correctement la
  `cond` d'un `If`/`Ternary` (évaluée inconditionnellement, donc pas un
  point d'échappement) et le tail d'un `Block` (traité au niveau bloc par
  les walkers). La sémantique escape/arène est juste : seuls les bras
  choisis par branchement runtime sont marqués.
- **`HirLValue::Error` / `HirExprKind::Error`** : sentinelles de
  recouvrement d'erreur propres, ne devant pas atteindre codegen — modèle
  correct, pas un état illégal.

---

## Findings

### F-1 — `for_each_branch` traite `NullCoalesce` comme branche, mais `expr_can_break` (le walk frère, hand-rolled) l'ignore — divergence de classifieur

**Le fait.** `as_control_flow` (`project.rs:90-99`) classe **cinq** formes
comme control-flow-en-valeur : `Block`, `If`, `Ternary`, `Match`,
`NullCoalesce`. `for_each_branch` (`project.rs:164-181`) marque comme
points d'échappement les bras de `Match`, les branches de `If`/`Ternary`,
**et les deux opérandes de `NullCoalesce`** :

```rust
ControlFlowRef::NullCoalesce(nc) => {
    f(&nc.lhs);
    f(&nc.rhs);
}
```

Mais le walk de break, écrit à la main dans `crates/axle_hir/src/control_flow.rs:178-194`
(`expr_can_break`), n'énumère que **quatre** formes — `Block`, `If`,
`Ternary`, `Match` — derrière un `#[allow(clippy::wildcard_enum_match_arm)]`
et un `_ => false`. `NullCoalesce` y tombe silencieusement dans le `_`.

**Pourquoi c'est un risque.** Deux walks de la même taxonomie
« control-flow par valeur » divergent. `for_each_branch` est centralisé et
exhaustif-par-construction ; `expr_can_break` est une réplique manuelle
avec wildcard. Le commentaire de `for_each_branch` insiste justement que
le point d'un classifieur unique est que « a new such variant cannot
silently reintroduce the blind spot ». Or il existe déjà un second walk de
cette même famille qui n'est PAS routé par le classifieur et qui a déjà un
trou : si un `a ?? b` dont une opérande est un block-expr portant un
`break` au bon niveau de boucle existait, `expr_can_break` répondrait
`false` à tort. Aujourd'hui le risque est probablement latent (les
opérandes `??` sont pointeur-like et un block-expr-avec-break y est rare/
impossible selon le lowering), mais le danger structurel est réel : c'est
exactement le pattern « ajout d'un futur variant control-flow → un walk se
met à jour, l'autre non ». Note : ce fichier est hors du périmètre strict
`expr/`, mais le défaut est une conséquence directe du contrat de
`for_each_branch`, d'où son signalement ici.

**Correction / durcissement proposé (iso-sémantique).** Router
`expr_can_break` à travers `as_control_flow` plutôt que de re-matcher à la
main. Concrètement, remplacer le `match` wildcard de `control_flow.rs` par
une descente fondée sur `as_control_flow()` + un parcours des bras
(réutiliser `for_each_branch` ne convient pas tel quel car il prend
`FnMut(&HirExpr)` et `expr_can_break` doit court-circuiter en `bool`, mais
on peut ajouter à `ControlFlowRef` une méthode sœur
`any_branch(self, impl Fn(&HirExpr)->bool) -> bool` et l'utiliser des deux
côtés). Cela force tout nouveau variant control-flow à être traité par les
deux consommateurs. Le comportement observable est inchangé pour le
corpus actuel (le `_ => false` ne couvrait que `NullCoalesce`, dont les
opérandes ne portent pas de break atteignable aujourd'hui). À défaut de
refactor, au strict minimum documenter dans `for_each_branch` qu'il existe
un second walk de la même famille à garder synchrone.

**Sévérité.** S2 (bug logique latent / dérive de classifieur ; la garantie
« un seul classifieur » annoncée par le commentaire est fausse en l'état).

---

### F-2 — `HirExprKind::If` est un variant vestigial : jamais minté par sema, produit uniquement dans un test unitaire de codegen

**Le fait.** Le grep des sites de construction (`HirExprKind::If( … )`)
ne renvoie qu'**un seul** site qui construit réellement la valeur :
`crates/axle_codegen/src/hir_codegen/expr/control.rs:222`, dans le test
`if_as_expression_returns_phi`. Côté sema, le lowering de conditionnelle
(`hir_builder/expr/ctrl/mod.rs:78`) et le peephole (`peephole.rs:435`)
mintent exclusivement `Ternary`. Aucune passe de production ne crée jamais
`HirExprKind::If`. Tous les autres sites (`family.rs`, `predicates.rs`,
`visitor/*`, `control_flow.rs`, `index_signedness/nonneg.rs`,
`loop_unroll/random_access.rs`, `double_await.rs`, `ownership/flow/walk/expr.rs`,
`hir_dump/expr.rs`, `body_subst.rs`) ne font que le **classer** ou le
traiter par alternance `If(c) | Ternary(c)`, jamais le produire.

Le commentaire du module (`mod.rs:211`) liste `If(HirConditional)` et
`Ternary(HirConditional)` comme deux variants distincts portant la
**même** charge utile `HirConditional` (`payloads.rs:162-165` : `cond`,
`then_expr`, `else_expr` — strictement identiques).

**Pourquoi c'est un risque.** C'est un état représentable mais jamais
atteint en production : `If` et `Ternary` portent une charge identique,
sont traités identiquement partout (`If(c) | Ternary(c)`) sauf dans le
dispatcher codegen où ils ont deux bras séparés faisant la même chose
(`dispatcher.rs:55` et `:58`). Le coût : chaque nouvel auteur d'un walk
HIR doit raisonner sur deux variants au lieu d'un, et l'invariant « sema
ne produit que `Ternary` » n'est écrit nulle part — un mainteneur peut
croire que `If` est un chemin vivant et écrire du code spécifique qui ne
s'exécutera jamais (dette de compréhension), ou inversement oublier `If`
dans un nouveau walk en pensant qu'il n'existe pas. La doc de variant ne
dit pas lequel des deux sema émet.

**Correction / durcissement proposé (iso-sémantique).** Deux options, par
ordre de préférence :
1. **Documenter l'invariant sans toucher au code** (le moins risqué) :
   ajouter sur le variant `If` (`mod.rs`) une ligne du type « Produced
   only by … ; the source-level `if` used as a value is lowered to
   `Ternary` by `hir_builder::expr::ctrl`. Kept distinct so a future
   block-bodied `if`-expression can carry statements `Ternary` cannot. »
   — c'est-à-dire énoncer pourquoi le variant existe alors qu'il a la même
   charge que `Ternary`. Si aucune raison forward-looking n'existe, passer
   à l'option 2.
2. **Fusionner si vraiment redondant** : si `If` n'a aucun rôle distinct
   prévu (même charge, même traitement), il devient candidat à la
   suppression — mais cela touche le dispatcher codegen et son test, donc
   hors contrainte « zéro changement de comportement » seulement si on
   garde le test en le repointant sur `Ternary`. À ne faire qu'avec
   validation explicite (CONV-034 : ne pas rougir un sample/invariant).
   Par prudence, je recommande l'option 1 pour ce sprint de consolidation.

**Sévérité.** S3 (dette : état représentable mais inatteignable, invariant
de production non documenté).

---

### F-3 — `same_pure_leaf` couvre `Int`/`Bool` mais pas `Float`/`Char`/`String`/`Null` — asymétrie silencieuse avec `as_literal`

**Le fait.** `predicates.rs:53-62` :

```rust
pub fn same_pure_leaf(&self, other: &HirExpr) -> bool {
    match (&self.kind, &other.kind) {
        (HirExprKind::Local(a), HirExprKind::Local(b)) => a == b,
        (HirExprKind::Param(a), HirExprKind::Param(b)) => a == b,
        (HirExprKind::This, HirExprKind::This) => true,
        (HirExprKind::IntLiteral(a), HirExprKind::IntLiteral(b)) => a == b,
        (HirExprKind::BoolLiteral(a), HirExprKind::BoolLiteral(b)) => a == b,
        _ => false,
    }
}
```

`as_literal` (`project.rs:107-117`) reconnaît **six** littéraux (Int,
Float, Bool, Char, Str, Null) comme `Copy` et `PartialEq`. `same_pure_leaf`
n'égalise que `Int` et `Bool`, et tombe en `_ => false` pour
`Char`/`String`/`Null` (et `Float`, ce qui est en réalité *correct* —
`f64` n'est pas `Eq`, NaN ≠ NaN).

**Pourquoi c'est un risque.** C'est conservateur donc *sûr* (au pire une
optimisation ratée, jamais un faux positif d'égalité), donc pas un bug.
Mais l'asymétrie n'est pas documentée : `'a' ?? 'a'`-like ou la
détection `x op x` avec `x` un `CharLiteral`/`StringLiteral` constant ne
sera pas reconnue, alors que `as_literal` les expose comme égalisables. Un
mainteneur lisant `as_literal` peut supposer à tort que `same_pure_leaf`
les couvre. Le commentaire de `same_pure_leaf` justifie l'exclusion des
sous-arbres arith (territoire GVN) mais reste muet sur pourquoi
seulement `Int`/`Bool` parmi les littéraux.

**Correction / durcissement proposé (iso-sémantique pour Int/Bool ;
extension sûre pour Char/Str).** Soit (a) documenter explicitement que
seuls `Int`/`Bool` sont égalisés volontairement et que `Float` est exclu
pour cause de NaN — purement doc, zéro changement de comportement ; soit
(b) ajouter les bras `CharLiteral` et `StringLiteral` (tous deux `Eq` :
`char` et `StringId`), ce qui élargit la reconnaissance sans risque
(toujours conservateur, jamais de faux positif), en gardant `Float`/`Null`
hors-jeu. L'option (b) est une amélioration d'optimisation iso-sémantique
sur le résultat (jamais une égalité fausse). Conserver `Float` exclu et le
commenter (« f64 n'est pas Eq : NaN ≠ NaN ») est le point load-bearing à
ne pas casser.

**Sévérité.** S4 (info / dette de doc ; optimisation manquée bénigne).

---

### F-4 — Duplication mineure : `as_int_literal` est un sous-ensemble de `as_literal`

**Le fait.** `predicates.rs:13-19` expose `as_int_literal(&self) -> Option<i64>`
qui re-matche `HirExprKind::IntLiteral`. `project.rs:107` expose
`as_literal(&self) -> Option<LiteralRef>` dont `LiteralRef::Int(i64)` porte
la même information. Le consommateur `array_idioms/mod.rs:323-324` passe
d'ailleurs déjà par `as_literal().and_then(const_int)` pour extraire un
entier, tandis que d'autres passes utilisent `as_int_literal` directement.

**Pourquoi c'est un risque.** Faible : deux accesseurs valides pour le
même fait, ce qui fragmente les conventions d'appel (certaines passes via
`as_int_literal`, d'autres via `as_literal` + projection). Pas de bug, mais
une SSOT diffuse pour « extraire un littéral entier ».

**Correction / durcissement proposé (iso-sémantique).** Optionnel et à
faible priorité : soit garder `as_int_literal` comme alias pratique
documenté en termes de `as_literal` (« raccourci pour
`as_literal().and_then(LiteralRef::as_int)` »), soit ajouter
`LiteralRef::as_int(self) -> Option<i64>` et faire pointer `as_int_literal`
dessus pour qu'il n'y ait qu'un seul match `IntLiteral` dans tout le crate.
Aucune urgence ; ne rien casser des appelants existants.

**Sévérité.** S4 (info / micro-dette SSOT).

---

### F-5 — Lacunes de tests unitaires sur les projections load-bearing

**Le fait.** Les tests de `project.rs` sont **absents** : le fichier n'a
aucun `#[cfg(test)] mod tests`. Or il porte le classifieur le plus
load-bearing du modèle (`as_control_flow` + `for_each_branch`, frontière
escape/arène — F-1) et quatre autres projections (`as_place`,
`as_operator`, `as_mutation`, `as_literal`). `family.rs`, `predicates.rs`
et `call_target.rs` ont des tests ; `project.rs` n'en a aucun.

**Pourquoi c'est un risque.** CONV-032/033 : chaque unité doit couvrir le
happy path **et** au moins un cas négatif. Ici, rien ne verrouille que :
- `for_each_branch` visite bien **les deux** branches d'un `If`/`Ternary`,
  **tous** les bras d'un `Match`, **les deux** opérandes d'un
  `NullCoalesce`, et **rien** pour un `Block` (l'invariant exact qui sépare
  ce code de F-1) ;
- `for_each_branch` ne visite **pas** la `cond` (invariant de correction
  escape : la cond n'est pas un point d'échappement) ;
- `as_control_flow` rend `None` sur un non-control-flow (le cas négatif) ;
- `as_place` rend `None` sur un opérateur, etc.

Un futur refactor pourrait inverser la couverture (ex. visiter la `cond`,
ou oublier `nc.rhs`) sans qu'aucun test rougisse — et c'est précisément un
chemin de sûreté (un alloc échappant via un bras non visité = blind spot
de promotion stack/arène).

**Correction / durcissement proposé.** Ajouter un `mod tests` à
`project.rs` couvrant au minimum :
1. `for_each_branch` sur `Ternary` collecte exactement `[then, else]`
   (compter les visites, vérifier l'exclusion de `cond`).
2. `for_each_branch` sur `Match` collecte un body par arm.
3. `for_each_branch` sur `NullCoalesce` collecte `[lhs, rhs]`.
4. `for_each_branch` sur `Block` ne collecte rien (invariant tail).
5. `as_control_flow`/`as_place`/`as_operator`/`as_mutation`/`as_literal`
   rendent `None` sur un variant hors-famille (cas négatif).
Ces tests sont du pur ajout (zéro changement de comportement) et
verrouillent l'invariant de sûreté que F-1 met en lumière.

**Sévérité.** S3 (lacune de tests sur du code load-bearing de sûreté).

---

## Tableau de synthèse priorisé

| # | Sévérité | Fichier:ligne | Fait | Correction |
|---|----------|---------------|------|------------|
| F-1 | **S2** | `control_flow.rs:178-194` vs `project.rs:164-181` | `expr_can_break` (walk manuel) ignore `NullCoalesce` que `for_each_branch` traite comme branche → deux classifieurs control-flow divergents, le second avec un trou | Router `expr_can_break` via `as_control_flow` (+ méthode sœur `any_branch`) ; a minima documenter le second walk à garder synchrone |
| F-2 | S3 | `mod.rs:211` / construit seulement `control.rs:222` (test) | `HirExprKind::If` jamais minté par sema (seul `Ternary` l'est) ; charge identique à `Ternary`, état représentable inatteignable | Documenter l'invariant « sema ne produit que `Ternary` » sur le variant `If`, ou fusionner si aucun rôle forward-looking (avec garde CONV-034) |
| F-3 | S4 | `predicates.rs:53-62` | `same_pure_leaf` couvre `Int`/`Bool` mais pas `Char`/`String` (et `Float` correctement exclu pour NaN) ; asymétrie non documentée vs `as_literal` | Documenter l'exclusion volontaire (Float/NaN) ou étendre aux `Char`/`Str` (`Eq`), toujours conservateur |
| F-4 | S4 | `predicates.rs:13-19` vs `project.rs:107` | `as_int_literal` recoupe `as_literal`/`LiteralRef::Int` → SSOT diffuse pour « littéral entier » | Réexprimer `as_int_literal` en termes de `as_literal` / ajouter `LiteralRef::as_int` |
| F-5 | S3 | `project.rs` (aucun `mod tests`) | Aucun test sur le classifieur le plus load-bearing (`for_each_branch`/`as_control_flow`) ni les autres projections | Ajouter tests : couverture exacte des branches, exclusion `cond`/`Block` tail, cas négatifs `None` |

**Synthèse.** Le modèle `HirExpr`/`HirExprKind` est sain sur la sûreté
mémoire (déclaratif, sans `unsafe`/pointeur), et la discipline
anti-dérive par exhaustivité est réellement appliquée. Le finding
prioritaire (F-1) est la divergence entre le classifieur centralisé
`for_each_branch` et le walk manuel `expr_can_break` — exactement le genre
de blind spot que le classifieur prétend supprimer. Les autres findings
sont de la dette de documentation d'invariant (F-2, F-3, F-4) et une
lacune de tests sur du code de sûreté (F-5).
