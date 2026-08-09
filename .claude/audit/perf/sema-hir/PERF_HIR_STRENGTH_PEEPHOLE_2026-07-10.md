# Perf HIR — Strength-reduce & peephole

**Lens:** perf
**Périmètre:** `hir_passes/strength_reduce.rs`, `hir_passes/peephole.rs`,
`hir_passes/transforms_schedule.rs`

---

## Faits établis

**L'arithmétique signée d'Axle WRAPPE.** `build_int_op` émet
`int_add` / `int_sub` / `int_mul` nus, sans `nsw` / `nuw` (le kernel documente
« two's-complement wrapping »). Seuls `Div` et `Mod` trappent. Donc
`x * -(2^k) = -(x << k)` et `x * (2^k ± 1) = (x << k) ± x` sont **exacts**,
`i64::MIN` compris.

**L'ordonnancement vit dans `transforms_schedule.rs`.** `strength_reduce` tourne
**après** `auto_vectorize` : la queue scalaire garde son shift, et les nœuds
Vec-typés que le rewrite a émis sont sautés par la garde de type `I8..I64`. Sans
cet ordre, `d[i] = s[i] * 2` réduit en `s[i] << 1` ne serait plus vectorisable
(`build_vec` n'a aucun bras `BitBinary`).

**`UnaryOp = {Neg, LogicalNot, BitNot}`.** `&&` / `||` = `HirExprKind::LogicBinary`.

---

## Reste à faire

**`x * (2^k ± 1)` → shift+add — REFUSÉ (bench-gaté).** Exact sous wrap, mais le
gain est target-dépendant : un `imul` pipeliné bat souvent shift+add sur un cœur
out-of-order. À ne shipper que derrière un bench, jamais à l'aveugle.

Tous les autres findings de la fiche (identités exposées par l'inliner nettoyées
en post-check, `x * -(2^k)`, cmp réflexives ordonnées, `-(-x)` / `~~x`,
`0 - x → Neg` entier, all-ones `x & -1`, bool-const `b == true`, const-propagation
des inits const-foldables via `const_fold`, cast identité `Cast{Reinterpret}`
même-type) sont livrés.

---

## Folds qui seraient INCORRECTS — gardes présentes

- **`x / x → 1`, `x % x → 0`** — absents. `x` peut être `0` : le fold effacerait
  la trappe.
- **`Div(x, 2^k) → ashr`, `Mod → and`** — absents. Signé : la division arrondit
  vers zéro, `ashr` vers −∞.
- **Float `x + 0.0 → x`** — exclu par la garde entière : `(-0.0) + 0.0 = +0.0`.
- **Float réflexif `x == x`** — gardé (`!unified_ty.is_float()`), NaN.
- **`0 - x → -x` sur float** — exclu par la garde entière : à `x = +0.0`,
  `0.0 - x` vaut `+0.0` et `-x` vaut `-0.0`.
- **`-(-x)` sur float** — **autorisé** : la négation IEEE ne fait que flipper le
  bit de signe, l'involution restitue le bit pattern (NaN et ±0.0 compris). Seul
  fold flottant du catalogue.
- **Shifts ≥ largeur** — aucune passe n'y touche.
