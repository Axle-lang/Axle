# Perf HIR — Auto-vectorisation

**Lens:** perf
**Périmètre:** `hir_passes/auto_vectorize/{mod.rs, emit.rs, legality.rs}`

---

## Faits établis

**`fp_mode` par défaut = `FpMode::Contract`** : la contraction FMA est légale
sans opt-in, la réassociation ne l'est pas. `@fast` / `@strict` ne sont **pas
branchés** côté parse — aucune source ne peut aujourd'hui atteindre
`FpMode::Fast`. Toute optimisation qui réassocie est donc gelée, pas seulement
gatée.

**`arith_vector` garde la division.** Il appelle `emit_vector_div_guard` pour
`Div`/`Mod` (`axle_codegen/src/hir_codegen/ops/arith.rs`).

**Périmètre réel.** `array_idioms` tourne en pre-check et absorbe fill/copy purs.
`auto_vectorize` ne voit que les boucles **arithmétiques** (map, zip-map, AXPY,
réduction entière). `strength_reduce` tourne **après** lui, donc `s[i] * 2`
n'est plus réduit en `s[i] << 1` avant qu'il ne passe.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P3-b | Accès stridé / gather | **OUVERT, L** — nouveau `VectorOp` |
| P3-c | Maps élargissantes | **OUVERT, L** — nouveau `VectorOp` |

Les réductions **entières** sont couvertes : une 2ᵉ forme dans `analyze` cible un
accumulateur `Local`, splatte l'identité, accumule `vacc = vacc ⊕ build_vec(rhs)`,
réduit horizontalement (`VectorOp::Sum`), et laisse une queue scalaire.
**Entier seulement** — l'addition entière est exactement associative ; la
réduction flottante réassocie, illégale sous `Contract`, et rien ne peut
atteindre `Fast`. Il n'y a pas de `VectorOp::Product`.

---

## P3-b / P3-c — nouveaux `VectorOp` requis

`build_vec` n'a aucun bras pour un accès stridé/gather ni pour une conversion
lane-wise élargissante : l'enum `VectorOp` n'a ni `Gather` ni convert. Les deux
findings exigent donc d'abord un nouveau variant d'op vectorielle, puis son
lowering codegen. Effort L chacun.

---

## Invariants de légalité

Restriction même-index (`mod.rs`), `index_bounds_proven_safe` (`legality.rs`)
sur `{dst} ∪ {sources}`, neutralisation du span dégénéré `hi < lo` par la
troncature signée de `build_n_vec`. Pas de réassociation fp hors `FpMode::Fast`.
Pas d'élision de trappe OOB ni div-zéro. `legality::select_lanes` redescend
jusqu'à la largeur que le trip count remplit (`None` = laisser scalaire),
sélectionnée par `SimdCapabilities::max_lane_bits()` (`SIMD_AVX2_LANE_BITS` /
`SIMD_AVX512_LANE_BITS`, `axle_common::limits`).
