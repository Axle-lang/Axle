# Sprint-11 — perf / sema-hir

Huit fiches, une par famille de passes HIR. Réécrites le **2026-07-10** à
l'état du code après le sprint d'implémentation ; l'audit initial du
2026-06-29 est périmé et ne doit plus être cité.

| Fiche | Ce qui reste |
|---|---|
| `PERF_HIR_STRENGTH_PEEPHOLE` | cast identité (cosmétique) ; `x*(2^k±1)` derrière un bench |
| `PERF_HIR_LICM` | `do-while` (S) → `for` C-style (M) → sous-expressions (L) |
| `PERF_HIR_AUTOVEC` | **réductions entières** (M) ; gather / convert (L) |
| `PERF_HIR_CSE_GVN` | **F1+F7** (M) → F2 (M) → F5 (M) ; F3/F6 bloqués |
| `PERF_HIR_INLINE_TRE` | TRE expression-bodied (M) ; le reste est dissous par « shape 4 » |
| `PERF_HIR_MONOTONIC_SLOT` | M2 (M) ; S1 coalescing d'allocas (L) |
| `PERF_HIR_ARRAY_IDIOMS` | **`for` C-style** (M) ; fill à octet runtime (M) |
| `PERF_HIR_ALLOC_ROUTING` | F3 (M) → F4 (M) → F2 fusion des walkers (L) |

## Faits établis pendant le sprint

Ces faits invalident plusieurs raisonnements des fiches d'origine. Les
vérifier avant de rouvrir un finding.

- **L'arithmétique signée wrappe.** `+ - *` émettent des ops LLVM nues, sans
  `nsw` / `nuw`, sans garde. Seuls `Div` / `Mod` trappent (zéro diviseur,
  `INT_MIN / -1`). Les hoists LICM existants sont légaux ;
  `x * -(2^k) → -(x << k)` est exact.
- **`FpMode` par défaut = `Contract`** : la contraction FMA est légale sans
  opt-in, la réassociation ne l'est pas — et `@fast` n'est pas branché, donc
  **rien ne peut atteindre `Fast`**. Toute optimisation qui réassocie est
  gelée.
- **L'ownership d'un paramètre ne se lit pas sur son type.** Un paramètre de
  classe est spelled `HeapOwned(User(..))` qu'il soit emprunté ou possédé.
  Le fait vit dans `HirParameter.ownership`.
- **`f.locals` a des trous.** Une induction de `for-of` porte un `LocalId`
  sans `HirLocal`. Tout minter passe par `LocalMinter::for_function(f)` +
  `commit_to(f)` — `max(locals) + 1` aliase une induction vivante (miscompile
  corrigé en `dc4969f0`).
- **`CallEffect` ne porte pas la purité.** Elle vit dans
  `HirProgram::purity`, délibérément absente du nœud `Call`.
- **L'`AlwaysInliner` LLVM tourne dès -O0**, et « shape 4 » stampe `Always`
  sur tout corps ≤ 16 statements. L'inline HIR n'a plus de valeur runtime.
- **`strength_reduce` dé-vectorisait** : `build_vec` n'a pas de bras
  `BitBinary`. Il tourne désormais après `auto_vectorize`.
- **L'ordonnancement vit dans `transforms_schedule.rs`**, pas dans
  `pipeline.rs`.

## Ce qui a été livré

19 commits sur `perf`, dont trois corrections de bugs antérieurs au sprint :
un miscompile silencieux (`dc4969f0`), un `self` hors méthode qui fuyait en
internal codegen error (`1e22cac7`), et les diagnostics de crates de
dépendance rendus contre le mauvais fichier (`818cd527`).

Les items reportés, avec le prérequis qui bloque chacun, sont dans
[`../../../roadmap/optimisations.md`](../../../roadmap/optimisations.md).
