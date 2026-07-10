# Perf HIR — Strength-reduce & peephole

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/strength_reduce.rs`, `hir_passes/peephole.rs`,
`hir_passes/transforms_schedule.rs`

---

## Faits établis

**L'arithmétique signée d'Axle WRAPPE.** `build_int_op`
(`axle_codegen/src/hir_codegen/ops/arith.rs:105-107`) émet
`int_add` / `int_sub` / `int_mul` nus, sans `nsw` / `nuw` ; le kernel
documente « two's-complement wrapping »
(`axle_codegen_kernel/src/builder/arith.rs:25-43`). Seuls `Div` et `Mod`
trappent (zéro diviseur, `INT_MIN / -1`). Donc `x * -(2^k) = -(x << k)` et
`x * (2^k ± 1) = (x << k) ± x` sont **exacts**, `i64::MIN` compris.

**L'ordonnancement vit dans `transforms_schedule.rs`**, plus dans
`pipeline.rs` (qui ne garde que `TransformsToggle` + `for_opt_level` /
`for_lsp`). Toute ref `pipeline.rs:NNN` à l'ordre des passes est morte.

**`UnaryOp = {Neg, LogicalNot, BitNot}`** (`axle_hir/src/ops.rs:61-68`).
**`&&` / `||` = `HirExprKind::LogicBinary`**, pas de lowering en flux de
contrôle. **Le cast identité survit** en `Cast{Reinterpret}` — sema ne
l'élide pas.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P1 | Pas de nettoyage identité/const après l'inliner | **FAIT** (`e0c802ea`) — mais pas pour la raison invoquée |
| P2-1 | `x * -(2^k)` non réduit | **FAIT** (`29fcd589`) |
| P2-2 | Cmp réflexives ordonnées non foldées | **FAIT** (`2f8d1009`) |
| P2-3 | Pas de const/copy-prop | **PARTIEL** — `const_fold` en a déjà une, limitée |
| P3-1 | `x * (2^k ± 1)` → shift+add | **REFUSÉ** — gain target-dépendant |
| P3-2 | `-(-x)` / `~~x` | **FAIT** (`2f8d1009`) |
| P3-3 | `0 - x` → `Neg` | **FAIT** (`2f8d1009`) |
| P3-4 | All-ones `x & -1`, `x \| -1` | **FAIT** (`2f8d1009`) |
| P3-5 | Bool-const `b == true` | **FAIT** (`2f8d1009`) |
| P3-6 | Cast identité | **OUVERT**, cosmétique |
| — | *(nouveau)* `strength_reduce` dé-vectorise | **FAIT** (`83e12280`) |

---

## P1 — le trou d'ordonnancement : la moitié de la fiche était fausse

La fiche donnait deux fuites. Une seule existe.

**(a) Identités exposées par l'inliner — RÉELLE.** `inline_trivial`
substitue un argument pour son paramètre verbatim, donc inliner
`addk(x, 0)` dont le corps est `a + k` fabrique `x + 0` après que
`const_fold` et `peephole` ont eu leur tour en pre-check. Vérifié : sans
la row de nettoyage, le HIR de `main` porte `(local#0 + 0)`.

**(b) Résidu `x << 0` de `strength_reduce` — FAUSSE.** La fiche affirmait
que `Mul(x,2) - x` folde en `x * 1` puis, via le bras `mul → shl`, en
`x << 0`. Impossible : le visiteur folde **les enfants d'abord**, donc le
`x*2` intérieur est déjà `x << 1` quand le `Sub` extérieur cherche un
`Mul`. Le bras linéaire ne tire jamais. Test :
`sub_self_times_two_minus_self_stays_a_shift_and_a_sub`.

Deux rows ajoutées en post-check après l'inliner : `const_fold_cleanup`
puis `peephole_cleanup`. Test fonctionnel :
`test_run_post_check_folds_an_identity_the_pre_check_half_never_saw`.

---

## P2-3 — const-prop : la fiche ignore ce qui existe

`const_fold` porte déjà une const-propagation limitée :
`record_const_local_binding` / `substitute_const_local`
(`const_fold.rs:87-119`) substituent tout `let` **`const`-qualifié** dont
l'init est un `IntLiteral` direct. Donc `const k : i32 = 8; x * k` se
réduit déjà en `x << 3`.

Restent non couverts : `let k = 8` non-`const`, et un init const-foldable
mais pas littéral (`const k = 2+3`). Élargir `record_const_local_binding`
au cas const-foldable est un **S opportuniste**, pas une nouvelle passe.

---

## Nouveau : `strength_reduce` dé-vectorisait

`build_vec` n'a **aucun bras `BitBinary`**, et `ops::bit`
(`axle_codegen/src/hir_codegen/ops/mod.rs:58`) fait `cg.lower_int(lhs)` —
pas de chemin vectoriel. Donc `d[i] = s[i] * 2`, une fois réduit en
`s[i] << 1`, ne pouvait plus être vectorisé. Vrai depuis toujours pour les
puissances de deux positives ; le fix P2-1 l'a étendu aux négatives.

La row `strength_reduce` est passée **après** `auto_vectorize`. La queue
scalaire garde son shift, et les nœuds Vec-typés que le rewrite a émis sont
sautés par la garde de type `I8..I64` de `strength_reduce`. Vérifié dans
l'IR : `d[i] = s[i] * 2` et `d[i] = s[i] * -8` produisent maintenant
`<16 x i32>`.

---

## Folds qui seraient INCORRECTS — gardes revérifiées

Toutes présentes.

- **`x / x → 1`, `x % x → 0`** — absents. `x` peut être `0` : le fold
  effacerait la trappe.
- **`Div(x, 2^k) → ashr`, `Mod → and`** — absents
  (`strength_reduce.rs:8-14`). Signé : la division arrondit vers zéro,
  `ashr` vers −∞.
- **Float `x + 0.0 → x`** — exclu par la garde entière (`peephole.rs:76`) :
  `(-0.0) + 0.0 = +0.0`.
- **Float réflexif `x == x`** — gardé (`!unified_ty.is_float()`), NaN.
- **`0 - x → -x` sur float** — exclu par la même garde entière : à
  `x = +0.0`, `0.0 - x` vaut `+0.0` et `-x` vaut `-0.0`. La fiche ne le
  disait pas.
- **`-(-x)` sur float** — au contraire **autorisé** : la négation IEEE ne
  fait que flipper le bit de signe, donc l'involution restitue le bit
  pattern, NaN et ±0.0 compris. C'est le seul fold flottant du catalogue.
- **Shifts ≥ largeur** — aucune passe n'y touche.

---

## Reste à faire

1. **Cast identité** (`Cast{Reinterpret}` même type). Gain quasi nul —
   codegen émet un bitcast no-op. Cosmétique, dernier.
2. **`x * (2^k ± 1)` → shift+add.** Exact sous wrap, mais un `imul`
   pipeliné bat souvent shift+add sur cœur out-of-order. **Gater derrière
   un bench** ; ne pas shipper à l'aveugle.
3. **Élargir `record_const_local_binding`** au cas init const-foldable.
