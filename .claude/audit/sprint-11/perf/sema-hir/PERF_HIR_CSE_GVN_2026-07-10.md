# Perf HIR — CSE / GVN

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/cse.rs`

---

## ⚠️ Un miscompile est sorti de cette fiche

En implémentant F4, `cse` s'est révélé être le déclencheur vivant d'un bug
antérieur : une induction de `for-of` est liée à un phi, donc `hir_builder`
lui attribue un `LocalId` sans pousser de `HirLocal` — `f.locals` a des
trous. `cse` seedait son minter par `max(f.locals) + 1`, qui tombe pile sur
l'induction quand celle-ci porte l'id le plus haut.

```axle
for (i of 0..10) { acc = acc + i*3 + i*3; sum = sum + i; }
```
`let _cse = i*3` prenait l'id de `i` ; toute lecture ultérieure de `i` dans
le corps résolvait vers `i*3`. Le programme rendait **405 au lieu de 315**,
à tous les niveaux d'optimisation, silencieusement.

Corrigé en `dc4969f0` : `HirFunction::next_local_id` transporte le compteur
au lieu de le reconstruire. Verrouillé par
`compile_pass/optimize/cse_temp_does_not_alias_induction.axle`.

**Tout futur minter passe par `LocalMinter::for_function(f)` +
`commit_to(f)`.** Jamais `max(locals) + 1`. F1 et F5 augmenteraient le
nombre de temporaires, donc l'exposition.

---

## État par finding

| # | Finding | État |
|---|---|---|
| F4 | Pas de normalisation commutative | **FAIT** (`40a839c6`) |
| F1 | Arith noyée sous `Index`/`Call`/`Cast`/`Field` | **OUVERT, M** |
| F2 | Invalidation write whole-block | **OUVERT, M** |
| F5 | Conditions jamais scannées | **OUVERT, M** |
| F7 | `build_key` recalculé 3× | **OUVERT, S** — à jumeler avec F1 |
| F8 | `Key::Cmp` neutralisée | **résolu mécaniquement par F5** |
| F3 | Élimination de load redondant | **BLOQUÉ** — prérequis absent |
| F6 | CSE / GVN inter-bloc (PRE) | **BLOQUÉ** — prérequis absent |

---

## F4 — clés commutatives (fait)

`Ord` sur `Key`, sous-clés triées pour les ops commutatives : `Add` / `Mul`
entiers, `And` / `Or` / `Xor`, `Eq` / `NotEq` (qui s'accordent sur toute
entrée, NaN compris — les deux répondent `false`).

**Les flottants `Add` / `Mul` sortent.** Ils commutent en IEEE-754, mais la
charge utile du NaN qu'une unité propage pour `a + b` versus `b + a` est
définie par l'implémentation, et cette passe n'échange jamais un bit pattern
contre une instruction économisée. **L'associativité n'est jamais
normalisée**, pour aucun type — celle-là change réellement les résultats
flottants.

---

## Prédicats confirmés

`trivial_leaf_children` (`predicates.rs:194-265`) rend `Some(vec![])` pour
les feuilles pures, `Some(enfants)` pour `Unary` / `ArithBinary` /
`CmpBinary` / `BitBinary`, et **`None` pour tout le reste** — `Field`,
`SafeField`, `Index`, `Call`, `Cast`, `TupleAccess`, `Deref`, `LogicBinary`.
C'est exactement la barrière de F1.

`is_read_only_expr` (`predicates.rs:106-177`) est le sur-ensemble prêt à
l'emploi : il accepte `Field` / `Index` / `Deref` / `TupleAccess` / `Cast`,
refuse `Call` et les stores. C'est la garde de descente pour F1.

*Nit :* la fiche citait `MethodCall`. Cette variante **n'existe pas** — les
appels de méthode sont abaissés en `Call`.

## Les trois invariants tiennent

1. Candidat pure-arith sans `Div`/`Mod` (`cse.rs:309`) — pas de déplacement
   de trap.
2. Opérandes stables sur le bloc (garde `writes`).
3. Aucun nœud dupliqué n'est un `Call` (contrat `HirNodeId`).

---

## Prérequis manquants

**F3 (load redondant, `Key::Field`).** Exige un fait d'aliasing stampé par
une passe `hir_analyses::*` (CONV-001, jamais dérivé dans la passe).
**Aucun n'existe.** Le plus proche est `array_idioms/alias.rs`, qui répond à
une autre question (idiomes tableau).

**F6 (PRE inter-bloc).** Exige un arbre de dominateurs sur le HIR. **Il n'y
en a pas.** Seule plomberie CFG : `axle_sema_kernel::cfg::CfgGraph` +
`dataflow::forward_dataflow`, utilisée par `drop_insertion` seul. Point de
départ possible, non branché.

---

## Ordre d'attaque restant

1. **F1 + F7 ensemble.** Élargir la *collecte* aux porteurs read-only
   (`Index.idx`, `Call.args`, `Cast.expr`, `Field.receiver`), gardée par
   `is_read_only_expr` ; `build_key` et la garde `writes` restent
   **inchangés**. Mémoïser `Key` par `HirNodeId` dans le même passage, sinon
   la descente élargie triple le coût compile-time.
2. **F2.** Disponibilité sensible à la position : indice du premier write par
   binding, CSE autorisé entre occurrences antérieures. La fenêtre reste
   write-free.
3. **F5.** Scanner les conditions d'`if` / `while`, restreint aux gardes qui
   **dominent** linéairement leurs réutilisations dans le même bloc. F8 tombe
   avec.
4. **F3, F6** — seulement après avoir stampé leur fait habilitant.
