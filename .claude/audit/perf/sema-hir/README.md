# Sprint-11 — perf / sema-hir

Huit fiches, une par famille de passes HIR. Chacune ne liste plus que les points
**ouverts** (avec leur prérequis bloquant) ou explicitement **refusés/différés**
pour raison de soundness.

| Fiche | Ce qui reste |
|---|---|
| `PERF_HIR_STRENGTH_PEEPHOLE` | `x*(2^k±1)` — REFUSÉ (bench-gaté) |
| `PERF_HIR_LICM` | `ForIn` ; invariance à travers un store de pointeur (bloqué : pas d'alias) |
| `PERF_HIR_AUTOVEC` | gather / convert élargissant (L) — nouveaux `VectorOp` |
| `PERF_HIR_CSE_GVN` | F3 (fait de disjonction d'alias absent) ; F6 PRE (dominateurs présents, la PRE reste à écrire) |
| `PERF_HIR_INLINE_TRE` | P2-c / P3-c (gain sema-amont seul) ; P3-b / P3-e (roadmap) |
| `PERF_HIR_MONOTONIC_SLOT` | S1 coalescing (champ HIR absent) ; S3 lambda (table absente) |
| `PERF_HIR_ARRAY_IDIOMS` | P2-c (2D) ; P3-b (`lower_mode`) ; P1-c (fait `noalias` absent) |
| `PERF_HIR_ALLOC_ROUTING` | F2 (forme bornée ; la fusion littérale est refusée) ; F5/F9 REFUSÉS ; F6/F7/F8 bloqués/différés |

## Faits établis

Ces faits cadrent le raisonnement de toutes les fiches. Les vérifier avant de
rouvrir un finding.

- **L'arithmétique signée wrappe.** `+ - *` émettent des ops LLVM nues, sans
  `nsw` / `nuw`, sans garde. Seuls `Div` / `Mod` trappent (zéro diviseur,
  `INT_MIN / -1`). Les hoists LICM sont légaux ; `x * -(2^k) → -(x << k)` est
  exact.
- **`FpMode` par défaut = `Contract`** : la contraction FMA est légale sans
  opt-in, la réassociation ne l'est pas. `@fast` / `@strict` **sont** branchés
  (`hir_builder/function/fp_mode.rs:18`), donc une source peut atteindre `Fast`
  et une optimisation qui réassocie est **gatée sur le `fp_mode` de la
  fonction**, jamais inconditionnelle.
- **L'ownership d'un paramètre ne se lit pas sur son type.** Un paramètre de
  classe est spelled `HeapOwned(User(..))` qu'il soit emprunté ou possédé.
  Le fait vit dans `HirParameter.ownership`.
- **`f.locals` a des trous.** Une induction de `for-of` porte un `LocalId`
  sans `HirLocal`. Tout minter passe par `LocalMinter::for_function(f)` +
  `commit_to(f)` — `max(locals) + 1` aliase une induction vivante.
- **`CallEffect` ne porte pas la purité.** Elle vit dans `HirProgram::purity`
  (`axle_hir/src/program/mod.rs:267`), délibérément absente du nœud `Call`
  (`axle_hir/src/expr/call_effect.rs:55`). Une passe qui en a besoin fait
  tourner `hir_analyses::purity` et en prend un snapshot, comme `licm`
  (`licm/mod.rs:98-101`).
- **L'`AlwaysInliner` LLVM tourne dès -O0**, et « shape 4 » stampe `Always`
  sur tout corps ≤ 16 statements. L'inline HIR n'a plus de valeur runtime.
- **`strength_reduce` tourne après `auto_vectorize`** (`build_vec` n'a pas de
  bras `BitBinary`) ; l'arête `requires` vit dans
  `transforms_schedule/post_check.rs:166-171`.
- **Un arbre de dominateurs existe** (`axle_sema_kernel/src/graph/dominators.rs`
  + `graph/dominance/`), consommé par `bounds_dom` et `bounds_redundancy` : une
  fiche qui invoque « pas de dominateurs » comme prérequis bloquant a tort.

Les items reportés, avec le prérequis qui bloque chacun, sont dans
[`../../../roadmap/optimisations.md`](../../../roadmap/optimisations.md).
