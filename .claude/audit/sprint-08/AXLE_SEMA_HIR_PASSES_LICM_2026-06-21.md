# Audit — `axle_sema::hir_passes::licm` (loop-invariant code motion)

**Thématique.** Hoisting scalaire hors boucle : légalité (effets de bord,
exceptions, trap), conservatisme (uniquement `let` top-level d'un corps de
boucle), sûreté de la réécriture HIR, et qualité du contrat sema (un fait —
« cet init est invariant et non-trapant » — décidé en sema, jamais re-dérivé
par codegen).

**Périmètre lu intégralement.**
- `crates/axle_sema/src/hir_passes/licm/mod.rs` (236 l.)
- `crates/axle_sema/src/hir_passes/licm/invariance.rs` (200 l.)

**Lecture croisée (usages / contrats dont dépend la légalité).**
- `axle_hir::expr::predicates` : `is_pure_arith_leaf`, `trivial_leaf_children`,
  `lvalue_write_target` (`crates/axle_hir/src/expr/predicates.rs`).
- `axle_hir::ty::classify::is_by_value_scalar`
  (`crates/axle_hir/src/ty/classify.rs:133`).
- `axle_sema::hir_passes::record_binding_write`
  (`crates/axle_sema/src/hir_passes/mod.rs:39`).
- `axle_hir::visitor::rewrite::{walk_stmt_rewrite, walk_block_rewrite}`
  (`crates/axle_hir/src/visitor/rewrite.rs`).
- Ordonnancement : `crates/axle_sema/src/hir_passes/pipeline.rs` (LICM en
  `run_post_check`, après `strength_reduce`, avant `cse`/`dce` ; désactivé
  en preset `for_lsp`).
- Samples e2e : `tests/samples/compile_pass/optimize/licm_while_invariant.axle`,
  `licm_forof_invariant.axle`.

**Sévérité dominante.** S4 (le cœur de légalité est sain). Aucun finding S1
(sûreté mémoire) ni S2 (bug logique observable) confirmé. Findings concentrés
sur des lacunes de test unitaire (S3) et de la dette de doc/cohérence (S4).

**Risque de régression des corrections proposées.** Très faible : toutes les
propositions sont des *ajouts* de tests ou des reformulations de commentaires
intemporelles, zéro changement de comportement.

---

## Ce qui est SAIN (calibrage anti-« correction » destructrice)

Avant les findings, l'essentiel : **la légalité du hoist est correcte et
défendue par construction**. Ne pas « durcir » ces points, ils sont déjà
corrects et un changement les casserait.

1. **Aucun effet de bord ni trap ne peut être hoisté.** Le gate
   `is_hoistable_init` (`invariance.rs:76`) exige simultanément :
   - un opérateur à la racine (`trivial_leaf_children().is_some_and(|c| !c.is_empty())`),
   - une pureté arithmétique récursive (`is_pure_arith_leaf`), dont la
     whitelist (`predicates.rs:185`) n'admet QUE
     `IntLiteral/FloatLiteral/BoolLiteral/CharLiteral/Local/Param/This` en
     feuilles et `Unary/ArithBinary/CmpBinary/BitBinary` en nœuds. Tout
     `Call`, `Index`, `Field`, `Deref`, `Cast`, allocation, `Assign`,
     `Await`, `Spawn`… renvoie `None` → rejeté.
   - l'absence de `Div`/`Mod` (`contains_div_mod`, `invariance.rs:82`), seul
     vecteur de trap arithmétique. **Conséquence : un init hoistable ne lit
     aucune mémoire, n'appelle rien, ne lève rien, ne diverge pas.** Le
     déplacer avant une boucle 0-trip est observationnellement neutre.

2. **Pas d'aliasing.** Comme `Field`/`Index`/`Deref` ne sont pas des feuilles
   triviales, un init hoistable ne déréférence jamais un pointeur dont le
   pointee pourrait muter ; et `is_by_value_scalar` (`mod.rs:112`) restreint
   le local lié aux scalaires « sans potentiel d'aliasing » (doc de
   `classify.rs:129`). Aucune fenêtre use-after-free / double-free : un
   scalaire n'a ni drop ni refcount, et `drop_insertion` a déjà tourné.

3. **Détection complète des mutations d'opérandes.** `collect`
   (`invariance.rs:30`) descend dans TOUS les sous-blocs (via `HirVisit`),
   donc une écriture enfouie dans un `if`/boucle imbriqué est vue.
   `record_binding_write` (`mod.rs:39`) couvre `Assign`/`Compound`/`IncDec`
   ET `AddrOf(Local)` — donc une mutation via passage par adresse à une
   fonction (qui exige un `AddrOf` dans le corps) invalide bien le hoist.
   L'induction `for-of` est repliée dans `mutated_locals` via
   `add_induction` (`mod.rs:88`).

4. **Conservatisme « top-level uniquement » réellement appliqué.**
   `pull_invariants` (`mod.rs:85`) n'itère que `body.stmts` (le niveau
   supérieur du corps), jamais les `let` nichés dans un `if`/sous-bloc — ces
   derniers gardent leur contexte conditionnel. La descente est gérée par le
   walker, le `match` de `hoist` ne traite que `While`/`ForOf`.

5. **Réécriture HIR correcte.** `rewrite_stmt` (`mod.rs:46`) réécrit d'abord
   les structures imbriquées (walker exhaustif, descente bottom-up) puis
   hoiste — un invariant remonté d'une boucle interne peut être re-hoisté par
   la boucle externe dans la même passe. Les `let` hoistés atterrissent dans
   `out` (bloc parent) immédiatement avant la boucle ; un local désormais
   déclaré dans le scope englobant reste lisible par le corps. Pas de
   collision d'`id` (on déplace, on ne mint pas).

6. **Exhaustivité / conventions.** Aucun `unwrap`/`panic`/`expect` en prod
   (le `panic!` de `mod.rs:206` est sous `#[cfg(test)]`). Pas de `match _`
   masquant un futur variant dans la logique de décision ; le `other =>` de
   `hoist` (`mod.rs:78`) est sûr car la descente est faite par le walker (le
   commentaire `mod.rs:60-63` le justifie correctement). Fichiers < 450 l.
   Doc `//!` présente et fidèle. IDs en newtypes.

---

## Findings

### 1. `for-of`/induction et gate scalaire non couverts par un test unitaire (chemins de légalité non verrouillés en isolation) — S3

**Le fait.** Les tests unitaires de `mod.rs` (`mod.rs:197-234`) n'exercent
QUE le chemin `while` via le helper `while_loop` (`mod.rs:177`). Trois
chemins de *légalité* n'ont aucun test unitaire :

- le repli d'induction `for-of` (`add_induction`, `invariance.rs:62`) — seul
  l'e2e `licm_forof_invariant.axle` le couvre ;
- la branche `HirForPattern::Destructure` de `add_induction`
  (`invariance.rs:67`) — couverte par aucun test, ni unitaire ni e2e ;
- le gate `is_by_value_scalar` (`mod.rs:112`) qui empêche le hoist d'un `let`
  non-scalaire (objet à drop / refcount) — c'est une garde de **sûreté de
  timing de destruction**, et rien ne vérifie qu'un `let p : Point = …` à
  init invariant n'est PAS hoisté.

**Pourquoi c'est un risque.** Ce sont précisément les gardes qui rendent le
hoist sûr. Un refactor de `add_induction` (p. ex. oubli de la branche
`Destructure`) ou un assouplissement accidentel de `is_candidate` ne ferait
rougir aucun test unitaire — seuls deux samples e2e (qui ne testent QUE des
scalaires en `while`/`for-of` simple) garderaient le fort, et un
`Destructure` régressé passerait totalement inaperçu. CONV-033 exige le cas
nominal **et** un cas d'erreur par unité.

**Correction / durcissement proposé (iso-sémantique).** Ajouter dans
`mod.rs#[cfg(test)]` :
- `test_forof_invariant_hoisted_induction_blocks_variant` : un `for-of` avec
  un `let base = n*n` (hoisté) et un `let step = i*2` lisant l'induction `i`
  (non hoisté) — réplique unitaire du sample.
- `test_forof_destructure_induction_blocks_hoist` : motif
  `HirForPattern::Destructure(vec![a,b])` et un init lisant `a` → non hoisté
  (verrouille la branche `Destructure`).
- `test_non_scalar_let_not_hoisted` : un `HirVariableDecl` de type
  non-scalaire (p. ex. `HirType::Array`/un type classe) à init pourtant
  invariant → reste dans le corps (verrouille `is_by_value_scalar`).
Et dans `invariance.rs#[cfg(test)]` : `test_add_induction_identifier`
+ `test_add_induction_destructure` testant directement le remplissage du set.

**Sévérité.** S3 (dette de test sur des invariants de sûreté).

---

### 2. La sûreté du hoist « après `break`/`continue`/`throw` en tête de corps » n'est pas verrouillée par un test — S3

**Le fait.** Un `let x = a*b` peut être un statement top-level du corps tout
en n'étant atteint qu'après un `break`/`continue`/`return`/`throw`
conditionnel placé avant lui :

```
while (c) {
    if (early) { break; }
    let x = a * b;      // top-level, mais conditionnellement atteint
    use(x);
}
```

`is_candidate` (`mod.rs:105`) le hoiste (opérandes externes, scalaire, non
réassigné). C'est **correct** : l'init étant pur et non-trapant, le calculer
une fois inconditionnellement avant la boucle est neutre (au pire un calcul
mort que `dce` retire — l'argument même du doc `mod.rs:22-26`). Mais aucun
test ne fige ce raisonnement : un futur mainteneur pourrait croire à un bug
(« on évalue `a*b` même si on `break` tout de suite ») et ajouter une garde
inutile qui dégraderait l'optimisation, ou pire, un futur élargissement du
gate de pureté (admettre un `Call`/`Index`) rendrait CE motif soudain
incorrect sans aucun garde-fou de test.

**Pourquoi c'est un risque.** C'est l'argument de légalité le plus subtil de
toute la passe ; il repose entièrement sur la non-trappabilité de l'init.
Tant qu'il n'est pas matérialisé en test, il est fragile aux évolutions du
gate de pureté.

**Correction / durcissement proposé (iso-sémantique).** Ajouter
`test_pure_invariant_hoisted_past_leading_break` : un corps `while`
`[ if(...){break}, let x = a*b, use(x) ]`, asserter que `let x` est hoisté
ET que le corps conserve `break` + `use`. Documenter en une ligne intemporelle
dans le doc `//!` que la légalité de ce motif est *conditionnée* à la
non-trappabilité (déjà mentionnée mais pas reliée explicitement au cas
break-avant-let).

**Sévérité.** S3.

---

### 3. `add_induction` prend `&mut HashSet<LocalId>` au lieu du `&mut LoopDeps` — couplage qui contredit la cohésion de l'état — S4

**Le fait.** `pull_invariants` appelle
`invariance::add_induction(p, &mut deps.mutated_locals)` (`mod.rs:88`), et la
signature est `add_induction(pattern, into: &mut HashSet<LocalId>)`
(`invariance.rs:62`). L'API expose un champ interne de `LoopDeps` au lieu de
recevoir le porteur d'état (`LoopDeps`) et de décider elle-même *dans quel
set* l'induction tombe.

**Pourquoi c'est un risque (dette).** `LoopDeps` est la struct qui porte
l'état d'analyse (CONV : l'état dispersé se regroupe dans un porteur avec des
appels qui agissent sur `self`/le porteur). Faire écrire l'appelant
directement dans `deps.mutated_locals` (a) duplique la connaissance « une
induction = un local variant » entre `invariance.rs` et `mod.rs`, (b) fragilise
si la modélisation des inductions évolue (p. ex. une induction qui devrait
aussi alimenter `body_decls`) : il faudrait corriger tous les sites
appelants. C'est exactement l'anti-pattern « état dispersé ».

**Correction / durcissement proposé (iso-sémantique).** Changer la signature
en `pub(super) fn add_induction(pattern: &HirForPattern, deps: &mut LoopDeps)`
et y faire `deps.mutated_locals.insert(...)`. Site appelant :
`invariance::add_induction(p, &mut deps)`. Aucun changement de comportement.

**Sévérité.** S4 (lisibilité / anti-drift léger).

---

### 4. Doc « settles over repeated passes » imprécise au regard du code (chaînage bottom-up en une passe) — S4

**Le fait.** Le doc `//!` (`mod.rs:24-26`) affirme : « so a chain settles over
repeated passes ». Or la structure `rewrite_stmt` (walker d'abord, hoist
ensuite, `mod.rs:50-54`) fait que, pour des boucles **imbriquées**, un
invariant remonté de la boucle interne devient top-level du corps externe
*avant* que `pull_invariants` de la boucle externe ne tourne — donc il est
re-hoisté **dans la même passe** (chaînage bottom-up immédiat). LICM est
invoqué une seule fois dans le pipeline (`pipeline.rs:260`), il n'y a pas de
« repeated passes ».

**Pourquoi c'est un risque.** CONV-029/031/035 : le commentaire doit décrire
l'état courant *définitif*. Ici il sous-entend une convergence itérative
inexistante, ce qui peut induire un mainteneur à ajouter une boucle de
point-fixe superflue, ou à mal raisonner sur la complexité.

**Correction / durcissement proposé (iso-sémantique).** Reformuler en :
« Les boucles imbriquées hoistent d'abord dans leur propre pré-en-tête (la
réécriture descend bottom-up via le walker central), si bien qu'un invariant
remonté d'une boucle interne devient candidat pour la boucle englobante dans
la même passe. » (description intemporelle, sans « repeated passes »).

**Sévérité.** S4 (doc).

---

### 5. `DoWhile` / `ForLoop` (for C-style) non couverts — optimisation manquée, à documenter comme choix de sûreté, pas comme oubli — S4

**Le fait.** `hoist` (`mod.rs:66`) ne cible que `While` et `ForOf` ; le walker
descend bien dans `DoWhile` et `ForLoop` (`rewrite.rs:106-107`) mais le
`other =>` les laisse intacts. Or les deux sont des constructions
utilisateur réelles, produites par `hir_builder/stmt/loops.rs:104` (`DoWhile`)
et `:155` (`ForLoop`).

**Pourquoi ce n'est PAS un bug, et pourquoi le noter quand même.** Pour
`ForLoop` (for C-style), l'incrément et l'init vivent dans les slots
`update`/`init` de `HirForLoopStmt`, **hors** de `fl.body.stmts`. `collect`
ne voit que `fl.body`, donc une variable de boucle mutée dans `update` ne
serait PAS captée dans `mutated_locals` — étendre LICM au `ForLoop` sans
replier `init`/`update` dans le dep set serait **incorrect**. Le saut est
donc une garde de sûreté justifiée. Pour `DoWhile`, le corps s'exécute au
moins une fois → le hoist serait *encore plus* sûr, mais reste une
opportunité non prise.

**Pourquoi c'est un risque (dette/perf).** Le doc `//!` énonce « Only `while`
and `for-of` » sans expliquer *pourquoi* `ForLoop` est exclu, ce qui invite
un futur contributeur à « compléter » la passe sur `ForLoop` et à introduire
le bug d'opérande-d'update-non-vu décrit ci-dessus.

**Correction / durcissement proposé (iso-sémantique, doc seulement).**
Ajouter au doc `//!` une phrase intemporelle : « Le `for` C-style
(`HirStmtKind::ForLoop`) est volontairement exclu : ses opérandes d'`init` /
d'incrément vivent hors de `body.stmts` et ne sont pas vus par `collect`, donc
un hoist y serait non sûr sans replier ces slots dans le dep set. Le
`do-while` est laissé pour une extension ultérieure. » Aucune modification de
code. (Une extension `do-while`, si un jour souhaitée, sortirait du périmètre
ISO-sémantique de consolidation.)

**Sévérité.** S4 (perf manquée + clarté de l'intention).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité | Action |
|---|---------|---------------|-----|----------|--------|
| 1 | `for-of`/`Destructure`/gate scalaire sans test unitaire | `mod.rs:112,177` ; `invariance.rs:62-67` | Lacune de test sur gardes de sûreté | **S3** | Ajouter 5 tests unitaires |
| 2 | Hoist « après break/continue » non verrouillé par test | `mod.rs:105`, `mod.rs:22-26` | Légalité subtile non figée | **S3** | 1 test + 1 ligne de doc |
| 3 | `add_induction` reçoit un champ au lieu du porteur `LoopDeps` | `invariance.rs:62` ; `mod.rs:88` | État dispersé / anti-drift | **S4** | Changer signature → `&mut LoopDeps` |
| 4 | Doc « repeated passes » imprécise (chaînage en 1 passe) | `mod.rs:24-26` | Commentaire non intemporel/exact | **S4** | Reformuler le `//!` |
| 5 | `DoWhile`/`ForLoop` exclus sans justification documentée | `mod.rs:66,78` ; `loops.rs:104,155` | Perf manquée + intention floue | **S4** | Documenter la garde de sûreté |

**Conclusion.** Le cœur de la passe — la décision de légalité (pureté,
non-trappabilité, externalité des opérandes, top-level only, scalaire sans
aliasing) — est **sain et correctement conservateur** ; aucun hoist illégal
d'effet de bord, de trap ou de valeur variante n'a été trouvé, et la
réécriture HIR ne crée ni double-free ni leak ni use-after-free (les locaux
hoistés sont des scalaires sans drop). Les findings sont entièrement de la
dette de test (S3) et de doc/cohérence (S4) ; toutes les corrections sont
strictement ISO-sémantiques.
