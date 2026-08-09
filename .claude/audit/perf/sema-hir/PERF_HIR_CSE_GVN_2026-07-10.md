# Perf HIR — CSE / GVN

**Lens:** perf
**Périmètre:** `hir_passes/cse.rs`

---

## Invariant de minting — load-bearing

Une induction de `for-of` est liée à un phi, donc `hir_builder` lui attribue un
`LocalId` **sans** pousser de `HirLocal` : `f.locals` a des trous. Tout minter
de temporaire passe donc par `LocalMinter::for_function(f)` +
`commit_to(f)` — **jamais** `max(f.locals) + 1`, qui aliaserait une induction
vivante (l'id le plus haut peut être celui d'une induction sans `HirLocal`), un
miscompile silencieux à tous les niveaux d'opt. `HirFunction::next_local_id`
transporte le compteur. Verrouillé par
`compile_pass/optimize/cse_temp_does_not_alias_induction.axle`.

---

## État par finding

| # | Finding | État |
|---|---|---|
| F3 | Élimination de load redondant (`Key::Field`) | **BLOQUÉ** — prérequis absent |
| F6 | CSE / GVN inter-bloc (PRE) | **BLOQUÉ** — prérequis absent |

---

## Prédicats de descente

`trivial_leaf_children` (`predicates.rs`) rend `Some(vec![])` pour les feuilles
pures, `Some(enfants)` pour `Unary` / `ArithBinary` / `CmpBinary` / `BitBinary`,
`None` pour `Field` / `SafeField` / `Index` / `Call` / `Cast` / `TupleAccess` /
`Deref` / `LogicBinary`. `is_read_only_expr` accepte `Field` / `Index` /
`Deref` / `TupleAccess` / `Cast`, refuse `Call` et les stores. Les appels de
méthode sont abaissés en `Call` (il n'existe pas de variante `MethodCall`).

Les trois invariants de correction : candidat pure-arith sans `Div`/`Mod`
(pas de déplacement de trap) ; opérandes stables sur le bloc (garde `writes`) ;
aucun nœud dupliqué n'est un `Call` (contrat `HirNodeId`).

---

## Prérequis manquants

**F3 (load redondant, `Key::Field`).** Exige un fait d'aliasing stampé par une
passe `hir_analyses::*` (CONV-001, jamais dérivé dans la passe). **Aucun
n'existe.** Le plus proche est `array_idioms/alias.rs`, qui répond à une autre
question (idiomes tableau).

**F6 (PRE inter-bloc).** Exige un arbre de dominateurs sur le HIR. **Il n'y en a
pas.** Seule plomberie CFG : `axle_sema_kernel::cfg::CfgGraph` +
`dataflow::forward_dataflow`, utilisée par `drop_insertion` seul. Point de départ
possible, non branché.
