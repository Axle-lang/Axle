# Perf HIR — Auto-vectorisation

**Lens:** perf
**Périmètre:** `hir_passes/auto_vectorize/{mod.rs, emit.rs, legality.rs}`

---

## Faits établis

**`fp_mode` par défaut = `FpMode::Contract`**
(`axle_hir/src/program/function.rs:30-43`, `#[default] Contract`) : la
contraction FMA est légale sans opt-in, la réassociation ne l'est pas. `@fast` /
`@strict` **sont branchés** : `resolve_fp_mode`
(`hir_builder/function/fp_mode.rs:18`) reconnaît les deux noms d'annotation et
rend `FpMode::Fast` (`:35`) / `Strict`, les deux ensemble étant rejetés par
`SemanticError::conflicting_fp_mode` ; le résultat est porté par
`hir_builder/function/declared.rs:38` → `builder.rs:443`. Une optimisation qui
réassocie est donc **gatée sur le `fp_mode` de la fonction**, pas gelée.

**`arith_vector` garde la division.** Il appelle `emit_vector_div_guard` pour
`Div`/`Mod` (`axle_codegen/src/hir_codegen/ops/arith.rs:139,154`, corps
`ops/vector_div_guard.rs:22`).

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

Les réductions sont couvertes par `analyze_reduction`
(`auto_vectorize/reduce.rs:87`) : elle cible un accumulateur `Local`, splatte
l'identité, accumule `vacc = vacc ⊕ build_vec(rhs)`, réduit horizontalement
(`VectorOp::Sum`, émis `reduce.rs:317`), et laisse une queue scalaire. Elle est
**gatée sur l'opérateur et sur le `fp_mode` de la fonction** : seul `ArithOp::Add`
passe, et un élément flottant est refusé sauf `fp_mode == FpMode::Fast`
(`reduce.rs:127` sur le type unifié, `:145` sur l'élément vectoriel) —
l'addition entière est exactement associative, la réduction flottante réassocie,
ce qui n'est légal que sous `Fast`. Il n'y a pas de `VectorOp::Product` : les
opérateurs autres que `+` laissent la boucle scalaire quel que soit le type.

---

## P3-b / P3-c — nouveaux `VectorOp` requis

`build_vec` n'a aucun bras pour un accès stridé/gather ni pour une conversion
lane-wise élargissante. `VectorOp` (`axle_hir/src/expr/vector_op.rs:292`) est
exactement `Splat, Load, Store, Fma, Sum, Max, Min, Select, Shuffle,
LiteralConstruct, Eq, Movemask, EqMovemask, Extract, Insert` — ni `Gather`, ni
convert élargissant. Les deux findings exigent donc d'abord un nouveau variant
d'op vectorielle, puis son lowering codegen. Effort L chacun.

---

## Invariants de légalité

Restriction même-index (`mod.rs`), `index_bounds_proven_safe`
(`auto_vectorize/legality.rs:109`) sur `{dst} ∪ {sources}`, neutralisation du
span dégénéré `hi < lo` par la troncature signée de `build_n_vec`
(`auto_vectorize/emit.rs:374`, la propriété étant documentée `:371-373` comme
load-bearing). Pas de réassociation fp hors `FpMode::Fast`. Pas d'élision de
trappe OOB ni div-zéro. `legality::select_lanes` (`legality.rs:21`) redescend
jusqu'à la largeur que le trip count remplit (`None` = laisser scalaire),
sélectionnée par `SimdCapabilities::max_lane_bits()`
(`axle_common/src/target_features.rs:129`) contre `SIMD_AVX2_LANE_BITS` /
`SIMD_AVX512_LANE_BITS` (`axle_common/src/limits.rs:391,394`).
