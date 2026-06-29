# Perf HIR — CSE / GVN

**Date:** 2026-06-29
**Lens:** perf

> Audit de consolidation, lentille **optimisations manquées** dans
> `crates/axle_sema/src/hir_passes/cse.rs` (élimination de
> sous-expressions communes intra-bloc). Aucune modification de code :
> chaque finding cite un emplacement réel et propose un correctif côté
> sema préservant la sémantique (contrat CONV-034 intact). Les points
> marqués *(à confirmer)* dépendent d'une API HIR (`trivial_leaf_children`)
> non lue ici.

---

## Résumé

La passe `cse` est délibérément **sound-by-restriction** et **intra-bloc**.
Elle ne reconnaît un candidat que lorsque (a) c'est un arbre
*pure-arithmétique* (`Unary`/`Arith`/`Bit`/`Cmp`), (b) sans `Div`/`Mod`,
(c) dont aucun opérande n'est écrit *nulle part* dans le bloc. Le scan
ne descend que depuis la **valeur top-level** d'un statement et seulement
à travers les nœuds arithmétiques. Ce périmètre laisse passer plusieurs
classes de redondances coûteuses sur chemin chaud.

| Impact | Findings |
|---|---|
| **P1 (hot path)** | F1 — arithmétique noyée dans `Index`/`Call`/`Cast`/`Field` jamais atteinte ; F2 — invalidation par écriture **whole-block** trop conservatrice ; F3 — aucune élimination de **load/field-read** redondant |
| **P2** | F4 — pas de normalisation commutative/associative des clés ; F5 — conditions (`if`/ternaire/boucle) jamais scannées ; F6 — aucun CSE/GVN **inter-bloc** (PRE) |
| **P3** | F7 — `build_key` recalculé 3× (coût *compile-time*) ; F8 — clé `Cmp` répétée jamais réutilisée hors valeur top-level |

---

## Findings

### [P1] — **cse.rs:290-295 (`count_keys`) + 322-324 (`build_key` `_ => None`)**

- **Optimisation manquée.** Le scan ne descend que via
  `e.trivial_leaf_children()` (count_keys l.290-294, emit_decls l.155-159,
  replace_keys l.196-200). Dès qu'un nœud n'est pas un opérateur
  arithmétique ni une feuille triviale — `Index`, `Call`, `Cast`,
  `FieldAccess`, `MethodCall` — la descente s'arrête *(à confirmer :
  comportement de `trivial_leaf_children` qui retourne vraisemblablement
  `None` pour ces variantes)*. Une sous-expression arithmétique
  **pure** noyée à l'intérieur n'est donc jamais comptée. Exemples non
  optimisés :
  - `a[i*4] = a[i*4 + 1]` → `i*4` calculé deux fois (index = `Index`,
    barrière de descente).
  - `foo(r*3, r*3 + 1)` → `r*3` recalculé (argument de `Call`).
  - `(x*y) as f64 + (x*y) as f64` → `x*y` sous deux `Cast`.
- **Coût (chemin chaud ?).** Oui, très chaud : l'indexation de tableau
  avec offset affine (`a[i*stride + k]`) est le motif dominant des
  boucles numériques — exactement la cible que `auto_vectorize` et le
  backend doivent voir propre. Un `i*stride` recalculé à chaque accès
  multiplie les `mul` sur la boucle interne.
- **Où corriger.** `cse.rs` — étendre le scan pour **traverser** (sans
  les CSE-er eux-mêmes) les nœuds non-arithmétiques porteurs
  d'opérandes-valeur afin d'atteindre les sous-arbres arithmétiques
  internes : ajouter une descente dédiée pour `Index{receiver, idx}`
  (compter `idx`), `Call`/`MethodCall`(args), `Cast`(operand). Le `Key`
  et la garde `build_key` restent inchangés — on n'élargit que la
  *collecte*, pas la définition de candidat. Soundness préservée :
  l'opérande reste pure-arith et la garde `writes` continue de filtrer.
- **Gain attendu.** Élevé sur boucles indexées : suppression d'un `mul`
  (ou `shl` post-strength-reduce) par accès redondant ; débloque aussi
  l'invariance LICM sur l'offset hissé. *(à confirmer par bench)*
- **Réf.** `cse.rs:155-159,196-200,290-294` ; `cse.md:59-63` (« Not
  wired : memory reads, calls »).

---

### [P1] — **cse.rs:107 + 334-340 (`collect_writes`) + 301-302 (`build_key`)**

- **Optimisation manquée.** L'invalidation est **whole-block et
  insensible à la position** : `collect_writes` (l.334-340) descend tout
  le bloc *et ses sous-blocs* et marque tout local/param jamais
  réassigné/`++`/`&`. `build_key` (l.301-302) rejette ensuite *toute*
  occurrence dont un opérande appartient à cet ensemble. Conséquence : un
  sous-arbre stable **entre ses deux usages** est tué par une écriture
  qui survient *après* :
  ```axle
  let a = r*3;      // r non encore écrit
  let b = r*3;      // toujours stable — CSE légitime
  r = compute();    // écriture postérieure → tue a ET b
  ```
  Idem si l'écriture est dans un sous-bloc qui ne s'exécute pas entre les
  deux usages.
- **Coût (chemin chaud ?).** Oui dans le code à mutation (accumulateurs,
  compteurs de boucle, ré-affectations) : c'est précisément le code où
  les opérandes bougent, donc là où l'invalidation grossière coupe le
  plus de candidats. Chaque candidat raté = un sous-arbre recalculé.
- **Où corriger.** `cse.rs` — passer d'un `BlockWrites` ensembliste à une
  analyse **sensible à la position** : enregistrer l'indice de statement
  du premier write de chaque local/param, puis n'autoriser le CSE qu'entre
  occurrences situées *avant* ce premier write (fenêtre stable). C'est une
  disponibilité (availability) linéaire sur la liste de statements, sans
  changer le `Key`. Soundness : la fenêtre garantit que la valeur est
  inchangée, comme aujourd'hui mais plus large.
- **Gain attendu.** Moyen-élevé : récupère les CSE dans tout corps
  mutatif, sans relâcher aucune garantie (chaque fenêtre reste
  write-free pour ses opérandes).
- **Réf.** `cse.rs:107,301-302,334-340` ; `cse.md:26-32` (« never
  written anywhere in the block »).

---

### [P1] — **cse.rs:299-326 (`build_key`) — `FieldAccess`/charge mémoire absente**

- **Optimisation manquée.** Aucune charge mémoire n'est jamais coalescée.
  `build_key` retourne `None` (l.322-324) pour `FieldAccess`, déréférence,
  `Index`-comme-valeur. Donc :
  ```axle
  let s = this.x + this.x;     // this.x lu 2×
  return p.a * p.b + p.a;      // p.a lu 2×
  ```
  ne partagent pas la charge — chaque `this.x` reste un GEP + load.
- **Coût (chemin chaud ?).** Oui sur code OOP/struct-lourd : un champ
  relu dans une boucle interne est un load par itération que GVN
  classique élimine. C'est la *redundant load elimination*, totalement
  absente du pipeline HIR — le backend `-O0` ne la fait pas non plus,
  donc le coût survit jusqu'au binaire (l'avantage « IR pré-optimisé »
  d'Axle est perdu ici).
- **Où corriger.** `cse.rs` + un **fait stampé** côté sema. Élargir `Key`
  d'une variante `Field(receiver_key, field_id)` (et éventuellement
  `Index(base_key, idx_key)`), candidate **uniquement** si : (1) le
  receiver est lui-même key-able et non écrit (déjà géré par `writes`),
  (2) le champ n'est écrit par **aucun** store dans le bloc, et (3) aucun
  appel pouvant aliaser/muter n'intervient entre les usages. Le (2)/(3)
  réclame un fait d'aliasing que `cse` n'a pas : à stamper par une analyse
  `hir_analyses::*` (« ce champ/cette charge est invariant sur ce bloc »)
  — c'est CONV-001 : le fait vient de sema, `cse` le lit. Sans ce fait,
  rester conservateur (ne coalescer que si **aucun** store ni appel
  n'existe dans le bloc).
- **Gain attendu.** Élevé sur hot loops OOP : −1 load par champ redondant
  et par itération. Nécessite l'analyse d'aliasing → effort > F1/F2.
- **Réf.** `cse.rs:299-326` ; `cse.md:21-23,61` ; CONV-001 (fait stampé,
  pas dérivé dans la passe).

---

### [P2] — **cse.rs:54-67 (`Key`) + 309-321 (`build_key`)**

- **Optimisation manquée.** Le `Key` est **purement structurel** : aucun
  ordre canonique pour les opérateurs commutatifs. `a + b` et `b + a`
  produisent des clés distinctes ; de même `r*3` vs `3*r`, `x & y` vs
  `y & x`, `x == y` vs `y == x`. Deux occurrences sémantiquement
  identiques mais écrites dans un ordre différent ne fusionnent pas.
  L'associativité (`(a+b)+c` vs `a+(b+c)`) n'est pas normalisée non plus.
- **Coût (chemin chaud ?).** Modéré : le motif apparaît quand des
  expressions sont générées/dérivées (post-strength-reduce, post-licm,
  macros de code) avec des ordres d'opérandes variables. Chaque paire
  ratée = un calcul dupliqué.
- **Où corriger.** `cse.rs` — dans `build_key`, pour les ops commutatives
  (`Add`, `Mul`, `BitAnd`, `BitOr`, `BitXor`, `Eq`, `Ne`), trier les deux
  sous-clés par un ordre total dérivable du `Key` (déjà `Eq`/`Hash`,
  ajouter `Ord`). Soundness : la commutativité entière/bit est exacte ;
  pour les flottants, `Add`/`Mul` commutatifs préservent le bit-pattern
  (la réassociation, elle, ne le serait pas — **ne pas** normaliser
  l'associativité des flottants). Garder l'associativité hors scope (gain
  marginal, risque flottant).
- **Gain attendu.** Faible-moyen, mais **coût d'implémentation très bas**
  (un tri de deux `Box<Key>`). Bon ratio.
- **Réf.** `cse.rs:54-67,309-321`.

---

### [P2] — **cse.rs:238-245 (`stmt_values`) — conditions jamais scannées**

- **Optimisation manquée.** `stmt_values` ne retourne que la valeur de
  `VariableDecl.init`, `Return(e)` et `Expression`. Les **conditions** et
  opérandes de contrôle ne sont jamais une source de candidats :
  condition d'`if`/ternaire, condition de boucle, sélecteur de `match`,
  opérandes de court-circuit. Donc :
  ```axle
  if r*k > lim { … }
  let y = r*k;          // r*k recalculé, jamais partagé avec la garde
  ```
  La doc le confirme (cse.md:43-49). Combiné à F1 (descente arrêtée), une
  comparaison répétée en garde + corps ne fusionne jamais.
- **Coût (chemin chaud ?).** Oui : une garde de boucle évaluée à chaque
  itération qui recompute un sous-arbre déjà présent dans le corps est un
  surcoût par itération.
- **Où corriger.** `cse.rs` — ajouter les expressions de condition au
  recensement `stmt_values`/`stmt_top_exprs_mut` **pour la collecte et le
  remplacement** (pas la descente dans les corps de branches, qui restent
  CSE-és indépendamment bottom-up). Subtilité de soundness : un candidat
  hissé depuis une condition ne doit être matérialisé que s'il **domine**
  inconditionnellement ses réutilisations (la condition s'évalue toujours
  avant le corps qui suit — vrai pour `if`/`while` ; faux pour le bras
  *else* d'un ternaire). Restreindre d'abord à la condition d'`if`/`while`
  qui précède linéairement les usages dans le même bloc.
- **Gain attendu.** Moyen sur boucles à garde calculée.
- **Réf.** `cse.rs:238-245,251-258` ; `cse.md:43-49`.

---

### [P2] — **cse.rs:95-102 (`visit_block`) — aucun CSE/GVN inter-bloc (PRE)**

- **Optimisation manquée.** La passe est strictement **intra-bloc** : le
  walker recurse bottom-up (l.99) puis CSE le run du bloc courant (l.101),
  chaque bloc isolément. Une valeur calculée dans un bloc et recalculée
  dans un autre (after-join, branche + suite, en-tête + corps de boucle)
  n'est jamais partagée. C'est l'absence de **GVN dominateur / PRE**
  (partial redundancy elimination) — le gros morceau que la doc liste
  comme non câblé (cse.md:62-63).
  ```axle
  let base = off + 8;
  if cond { use(off + 8); }   // re-calcul dans le bloc enfant
  use(off + 8);               // re-calcul après le join
  ```
- **Coût (chemin chaud ?).** Potentiellement élevé (le motif boucle :
  invariant recalculé dans le corps que LICM n'a pas hissé parce qu'il
  dépend d'un local de boucle stable sur une fenêtre). Mais c'est aussi le
  correctif le plus lourd et le plus risqué.
- **Où corriger.** `cse.rs` — introduire une disponibilité dominée :
  recenser les clés disponibles à l'entrée d'un bloc (intersection des
  sorties des prédécesseurs dominants) et réutiliser le temporaire du
  dominateur. Cela suppose un graphe de flot / arbre de dominateurs sur le
  HIR — donnée à stamper côté sema (CONV-001), pas à dériver dans la
  passe. **Forte prérequis** : ne pas tenter sans la structure de flot ;
  jusque-là, F1/F2 capturent la majeure partie du gain intra-bloc à
  moindre risque.
- **Gain attendu.** Élevé en théorie, mais effort/risque élevés →
  prioriser après F1/F2/F4.
- **Réf.** `cse.rs:95-102` ; `cse.md:59-63`.

---

### [P3] — **cse.rs:108-132 — `build_key` recalculé 3 fois (coût compile-time)**

- **Optimisation manquée.** Hors-lentille runtime, mais pertinent pour le
  débit du compilateur : le `Key` d'un même nœud est reconstruit par
  `count_keys` (l.111), puis `emit_decls` (l.147), puis `replace_keys`
  (l.188) — trois descentes allouant des `Box<Key>` à chaque passe sur le
  même bloc. Sur un gros bloc arithmétique, c'est cubique en pratique
  (chaque appel `build_key` est lui-même récursif).
- **Coût (chemin chaud ?).** Compile-time uniquement ; n'affecte pas le
  binaire. Inclus pour complétude car la passe tourne sur chaque fonction
  user (l.80).
- **Où corriger.** `cse.rs` — mémoïser le `Key` par `HirNodeId` lors du
  premier `count_keys` et le réutiliser en phase d'émission/remplacement
  (table `HashMap<HirNodeId, Key>`), ou fusionner les trois descentes.
  N'altère pas la sémantique générée.
- **Gain attendu.** Nul sur le binaire ; réduction du temps de compilation
  sur fonctions arithmétiques denses.
- **Réf.** `cse.rs:108-132,147,188`.

---

### [P3] — **cse.rs:317-321 — clés `Cmp` candidates mais non réutilisables hors valeur top-level**

- **Optimisation manquée.** `build_key` produit des `Key::Cmp` (l.317-321)
  donc une comparaison répétée `x < y` … `x < y` *est* éligible — mais
  seulement si les deux occurrences apparaissent en position valeur
  top-level (à cause de F1/F5). En pratique les comparaisons vivent
  surtout dans les conditions, jamais scannées : la variante `Cmp` du
  `Key` est donc quasi morte tant que F5 n'est pas fait. Ce n'est pas un
  bug, mais une capacité existante neutralisée par le périmètre de
  collecte.
- **Coût (chemin chaud ?).** Faible ; signalé pour cohérence avec F5
  (résolu mécaniquement par F5).
- **Où corriger.** Résolu par F5 (scanner les conditions) — aucune action
  propre.
- **Gain attendu.** Faible ; dépendant de F5.
- **Réf.** `cse.rs:317-321` ; couplé à F5.

---

## Synthèse priorisée

| # | Finding | Impact | Effort | Soundness | Action |
|---|---|---|---|---|---|
| F1 | Arith noyée dans `Index`/`Call`/`Cast` non atteinte | **P1 hot** | Moyen | Sûre (collecte élargie, garde inchangée) | Étendre la descente de collecte aux opérandes-valeur des nœuds non-arith |
| F2 | Invalidation write **whole-block** trop large | **P1 hot** | Moyen | Sûre (fenêtre write-free) | Disponibilité sensible à la position des écritures |
| F3 | Aucune élimination de load/field-read redondant | **P1 hot** | Élevé | Requiert fait d'aliasing stampé (CONV-001) | Nouvelle variante `Key::Field` + analyse « champ invariant sur bloc » |
| F4 | Pas de normalisation commutative | P2 | **Faible** | Sûre (commut. entière/bit exacte ; pas d'assoc. flottante) | Trier sous-clés des ops commutatives (`Ord` sur `Key`) |
| F5 | Conditions (`if`/`while`/ternaire) non scannées | P2 | Moyen | Sûre si dominance vérifiée (restreindre à garde précédente) | Ajouter conditions à `stmt_values`/rewrite |
| F6 | Aucun CSE/GVN inter-bloc (PRE) | P2 | **Élevé** | Requiert arbre de dominateurs stampé | À faire **après** F1/F2 ; prérequis flot de contrôle |
| F7 | `build_key` recalculé 3× | P3 | Faible | N/A (compile-time) | Mémoïser le `Key` par `HirNodeId` |
| F8 | `Key::Cmp` neutralisée hors valeur top-level | P3 | — | — | Résolu par F5 |

**Ordre recommandé.** F4 (quick win, ratio gain/effort imbattable) →
F1 (débloque les motifs d'indexation, le plus gros gain hot path à effort
moyen) → F2 (récupère le code mutatif) → F5 → F3 (nécessite l'analyse
d'aliasing, donc à séquencer avec un stamp `hir_analyses`) → F6 (gros
chantier flot de contrôle, dernier). F7 indépendant, opportuniste.

**Garde-fous transverses.** Tout élargissement (F1, F2, F5) doit conserver
les trois invariants de la passe : (1) candidat pure-arith sans
`Div`/`Mod` (pas de déplacement de trap), (2) opérandes stables sur la
fenêtre d'usage, (3) clones de nœuds jamais des `Call` (contrat
`HirNodeId`, cse.rs:32-37). Le corpus CONV-034
(`tests/samples/{compile_pass,compile_fail}` + `invariants.rs`) doit
rester vert : aucun de ces changements ne modifie un résultat observable,
seulement le nombre de recalculs. Pour F3 et F6, le fait habilitant
(invariance de champ, dominance) **doit être stampé par une passe
`hir_analyses::*` et lu par `cse`** — jamais dérivé dans la passe
(CONV-001).
