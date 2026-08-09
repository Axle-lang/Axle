# Bugs — Vector builtins (sema) — reliquat

F-01…F-14 + F-15 fixés. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert

### Shuffle-via-variable 🟡 (latent) — masque non-`ArrayInit` non validé
`vector_builtins/shape.rs` (`check_shuffle_indices_arg`) : la validation d'éléments (bornes
`[0, 2*lanes)` + const-ness) n'est exécutée que lorsque l'argument est un littéral `ArrayInit`
(`if let HirExprKind::ArrayInit(elems)`). Un masque **variable** `i32[lanes]` passe le contrôle de
type mais **saute** la validation d'éléments. LLVM's `shufflevector` exige un masque **constant**,
donc une variable non-const atteindrait codegen et échouerait à la vérification IR au lieu d'un
E0716 sema.

Un rejet global de tout non-`ArrayInit` **sur-rejette** (un `let idx : i32[4] = [0,1,4,7]; v.shuffle(idx)`
avec init const est accepté aujourd'hui et géré — test `simd_shuffle_in_range_indices_accepted`).
**Fix propre** : const-évaluer la valeur connue de la variable (bornes + const-ness) plutôt qu'un
rejet binaire ; rejeter seulement un masque réellement non-const-foldable.
