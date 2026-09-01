# Perf HIR — Strength-reduce & peephole

**Lens:** perf
**Périmètre:** `hir_passes/strength_reduce.rs`, `hir_passes/peephole.rs` (+ le
dossier `hir_passes/peephole/`), `hir_passes/transforms_schedule/`

---

## Faits établis

**L'arithmétique signée d'Axle WRAPPE.** `axle_codegen/src/hir_codegen/ops/arith.rs:112-128`
émet `int_add` / `int_sub` / `int_mul` nus, sans `nsw` / `nuw` (le kernel documente
« two's-complement wrapping »). Seuls `Div` et `Mod` trappent. Donc
`x * -(2^k) = -(x << k)` et `x * (2^k ± 1) = (x << k) ± x` sont **exacts**,
`i64::MIN` compris.

**L'ordonnancement vit dans `transforms_schedule/post_check.rs:166-171`**, où la
ligne `strength_reduce` déclare `requires = &["auto_vectorize"]` (rationale
`:159`). `strength_reduce` tourne donc **après** `auto_vectorize` : la queue
scalaire garde son shift, et les nœuds
Vec-typés que le rewrite a émis sont sautés par la garde de type `I8..I64`. Sans
cet ordre, `d[i] = s[i] * 2` réduit en `s[i] << 1` ne serait plus vectorisable
(`build_vec` n'a aucun bras `BitBinary`).

**`UnaryOp = {Neg, LogicalNot, BitNot}`** (`axle_hir/src/ops.rs:69-76`).
`&&` / `||` = `HirExprKind::LogicBinary`.

---

## Reste à faire

**`x * (2^k ± 1)` → shift+add — REFUSÉ (bench-gaté).** Exact sous wrap, mais le
gain est target-dépendant : un `imul` pipeliné bat souvent shift+add sur un cœur
out-of-order. À ne shipper que derrière un bench, jamais à l'aveugle.

Tous les autres findings de la fiche sont livrés : identités exposées par
l'inliner nettoyées en post-check, `x * -(2^k)` (`strength_reduce.rs:170`), cmp
réflexives ordonnées (`peephole.rs:336`, exclues sur float), `-(-x)` / `~~x`
(`peephole.rs:266`), `0 - x → Neg` entier (`peephole.rs:183`), all-ones `x & -1`
(`peephole.rs:237`), bool-const `b == true` (`peephole.rs:286`),
const-propagation des inits const-foldables via `const_fold`
(`transforms_schedule/pre_check.rs:30`), cast identité `Cast{Reinterpret}`
même-type (`strength_reduce.rs:111`).

---

## Folds qui seraient INCORRECTS — gardes présentes

- **`x / x → 1`, `x % x → 0`** — absents. `x` peut être `0` : le fold effacerait
  la trappe. (Seuls `x / 1 → x`, `peephole.rs:192`, et `x % 1 → 0`, `:195`,
  existent.)
- **Float `x + 0.0 → x`** — exclu par la garde entière de `literal_eq`
  (`peephole.rs:362`, qui passe par `as_int_literal()`, donc aucun littéral
  flottant ne matche) : `(-0.0) + 0.0 = +0.0`.
- **Float réflexif `x == x`** — gardé (`!unified_ty.is_float()`,
  `peephole.rs:336`), NaN.
- **`0 - x → -x` sur float** — exclu par la même garde entière (raison énoncée
  `peephole.rs:180-182`) : à `x = +0.0`, `0.0 - x` vaut `+0.0` et `-x` vaut
  `-0.0`.
- **`-(-x)` sur float** — **autorisé** : la négation IEEE ne fait que flipper le
  bit de signe, l'involution restitue le bit pattern (NaN et ±0.0 compris). Seul
  fold flottant du catalogue (`collapse_involution`, `peephole.rs:266-285`,
  verrouillé par `double_negation_collapses_for_floats:545`).
- **Shifts ≥ largeur** — aucune passe n'y touche.

## Division par une puissance de deux — sous preuve de non-négativité

`Div(x, 2^k)` et `Mod(x, 2^k)` **sont** réduits, mais uniquement derrière une
preuve : `try_rewrite_nonneg_pow2` (`strength_reduce.rs:213`) exige un diviseur
littéral positif puissance de deux **et** `dividend_is_nonneg(&ab.lhs)`. Le `Div`
devient un `Ushr` — un décalage **logique**, pas `ashr` (`:241`) — et le `Mod` un
masque `& (2^n − 1)` (`:252`). C'est ce qui rend les deux exacts : sur un
dividende négatif la division signée arrondit vers zéro et `ashr` vers −∞, donc
sans la preuve le fold divergerait. Un diviseur constant non-puissance-de-deux est
laissé à la magic-multiply de `ops::const_div` côté codegen. Verrouillé par
`div_by_pow2_nonneg_local_becomes_ushr:669` et
`mod_by_pow2_nonneg_local_becomes_and_mask:683`.
