# Perf HIR — CSE / GVN

**Lens:** perf
**Périmètre:** `hir_passes/cse/{mod.rs, key.rs, writes.rs}`

---

## Invariant de minting — load-bearing

Une induction de `for-of` est liée à un phi, donc `hir_builder` lui attribue un
`LocalId` **sans** pousser de `HirLocal` : `f.locals` a des trous. Tout minter
de temporaire passe donc par `LocalMinter::for_function(f)` +
`commit_to(f)` (`cse/mod.rs:78,82`) — **jamais** `max(f.locals) + 1`, qui
aliaserait une induction vivante (l'id le plus haut peut être celui d'une
induction sans `HirLocal`), un miscompile silencieux à tous les niveaux d'opt.
`HirFunction::next_local_id` (`axle_hir/src/program/function.rs:293`) transporte
le compteur. Verrouillé par
`compile_pass/optimize/cse_temp_does_not_alias_induction.axle` (et
`cse_reassign_safe.axle`).

---

## État par finding

| # | Finding | État |
|---|---|---|
| F3 | Élimination de load redondant (`Key::Field`) | **BLOQUÉ** — prérequis absent |
| F6 | CSE / GVN inter-bloc (PRE) | **OUVERT** — le prérequis dominateurs existe désormais |

---

## Prédicats de descente

`trivial_leaf_children` (`axle_hir/src/expr/predicates.rs:219`) rend
`Some(vec![])` pour les feuilles pures — littéraux entier / flottant / bool /
char, `LayoutQuery`, `Local` / `Param` / `SelfExpr` —, `Some(enfants)` pour
`Unary` / `ArithBinary` / `CmpBinary` / `BitBinary`, `None` pour `Field` /
`SafeField` / `Index` / `Call` / `Cast` / `TupleAccess` / `Deref` /
`LogicBinary`. Deux nœuds ne sont **pas** des feuilles malgré l'intuition :
`StringLiteral` (`:242`) et `Prefetch` (`:223`) tombent dans le bras `None`.
`is_read_only_expr` (`:120`) accepte `Field` / `SafeField` / `Index` / `Deref` /
`TupleAccess` / `Cast` (plus `ArrayLen`, `EnvCapture`, `LogicBinary`), refuse
`Call` et les stores. Les appels de méthode sont abaissés en `Call` (il n'existe
pas de variante `MethodCall`).

Les trois invariants de correction : candidat pure-arith sans `Div`/`Mod`
(pas de déplacement de trap) ; opérandes stables sur le bloc (garde `writes`) ;
aucun nœud dupliqué n'est un `Call` (contrat `HirNodeId`).

---

## Prérequis manquants

**F3 (load redondant, `Key::Field`).** Exige un fait de **disjonction**
d'aliasing stampé par une passe `hir_analyses::*` (CONV-001, jamais dérivé dans
la passe). **Aucun n'existe.** Attention au faux ami :
`axle_hir_facts/src/place/alias.rs` porte bien le mot « alias » mais n'est que
`peel_transparent` — la réduction d'une place à sa forme canonique en pelant
Cast / AddrOf / Deref / bloc-valeur, au service du cluster drop / escape /
reclaim (consommateurs `drop_insertion/collectors.rs:24`,
`ownership/param/store_away.rs:35`). Elle répond « même place écrite
autrement », pas « ces deux places sont distinctes ». Le seul fait de
disjonction réel reste `hir_passes/array_idioms/alias.rs` (`OriginMap`,
`provably_distinct`, `is_fresh_array_alloc`), local aux tableaux et non stampé
comme fait de programme.

**F6 (PRE inter-bloc).** Le prérequis de dominance est présent : un arbre de
dominateurs vit dans `axle_sema_kernel/src/graph/dominators.rs` (plus
`graph/dominance/{mod,frontier,loops,post}.rs`), déjà consommé par
`hir_analyses/bounds_dom.rs` et `hir_analyses/bounds_redundancy/mod.rs`. Le CFG
et le dataflow sont eux aussi largement branchés :
`hir_passes/async_lowering/segments.rs:30`,
`hir_analyses/assume_utility/tested.rs:21`,
`hir_analyses/relational/flow.rs:17,292` (`forward_dataflow_widened`),
`axle_hir_facts/src/call/{from_hir.rs:51, param_index.rs:19}`, et
`drop_insertion`. Ce qui manque à F6 est le travail propre de la PRE — la
liveness des expressions à travers les frontières de bloc et le placement des
temporaires — pas l'infrastructure de dominance.
