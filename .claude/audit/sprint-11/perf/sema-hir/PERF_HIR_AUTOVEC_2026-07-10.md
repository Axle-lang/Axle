# Perf HIR — Auto-vectorisation

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/auto_vectorize/{mod.rs, emit.rs, legality.rs}`

---

## Faits établis

**`fp_mode` par défaut = `FpMode::Contract`** (`axle_hir/.../function.rs:26-38`),
qui « permits `fma` fusion but nothing else ». Donc **la contraction FMA est
légale sans opt-in**, et la réassociation ne l'est pas. `@fast` / `@strict`
ne sont **pas branchés** côté parse (« will drive in a follow-up ») : aucune
source ne peut aujourd'hui atteindre `FpMode::Fast`. Toute optimisation qui
réassocie est donc gelée, pas seulement gatée.

**`arith_vector` garde déjà la division.** Le commentaire de `build_vec`
qui disait « the Vec path emits a bare fdiv with no per-lane guard » était
périmé : `arith_vector` appelle `emit_vector_div_guard` pour `Div`/`Mod`
(`axle_codegen/src/hir_codegen/ops/arith.rs:138-140`).

---

## État par finding

| # | Finding | État |
|---|---|---|
| P1-a | Largeur figée à 128 bits | **FAIT** (`b578935f`) |
| P1-b | Aucune réduction reconnue | **OUVERT, M** |
| P2-a | AXPY non fusionné en FMA | **FAIT** (`99e89db6`) |
| P2-b | Boucle vectorielle sans interleave | **FAIT** (`518ab1e7`) |
| P2-c | `Div` laissé scalaire | **FAIT** (`326a1ebd`), littéral seulement |
| P3-a | Négation unaire scalaire | **FAIT** (`326a1ebd`), **entier seulement** |
| P3-b | Accès stridé / gather | **OUVERT, L** — nouveau `VectorOp` |
| P3-c | Maps élargissantes | **OUVERT, L** — nouveau `VectorOp` |

---

## P1-a — largeur dynamique (fait), avec une correction

Le câblage manquait : `SimdCapabilities` s'arrêtait aux checks
(`@vectorize(width)` / E0292) et n'atteignait jamais la transform. Il passe
maintenant par `PipelineConfig::simd_capabilities` puis par le sink
`XformInputs` du schedule — le kernel donne à `run` l'unité et le sink, pas
le contexte de gating.

**La recette de la fiche aurait perdu des boucles.** Prendre le registre le
plus large inconditionnellement fait qu'une boucle de 12 itérations remplit
huit lanes `i32` mais pas seize : un hôte AVX-512 aurait **refusé** ce
qu'un hôte baseline vectorisait. `legality::select_lanes` redescend jusqu'à
la largeur que le trip count remplit, et absorbe l'ancien gate de
profitabilité — `None` veut désormais dire « laisser scalaire ».

Constantes ajoutées : `SIMD_AVX2_LANE_BITS`, `SIMD_AVX512_LANE_BITS`
(`axle_common::limits`, CONV-007), sélectionnées par
`SimdCapabilities::max_lane_bits()`.

## P2-b — interleave : pas là où la fiche le disait

La fiche voulait stamper `LoopUnrollDirective` dans `emit.rs`.
`hir_analyses::loop_unroll` tourne **après** `auto_vectorize` et écrase
`meta.unroll_directive` inconditionnellement : le stamp aurait été clobberé.
Le stamper est à la fois le seul endroit où la directive survit et son foyer
légitime (sema décide, codegen lit). `vector_main::is_vector_main_body`
reconnaît la boucle à sa propre sortie : un `for` C-style dont tout le corps
est un unique `VectorOp::Store`.

## P2-c / P3-a — les deux gardes que la fiche a ratées

**`Div`.** Ce qu'un diviseur runtime coûte vraiment n'est pas la trappe (le
guard existe) mais l'**ordre d'abandon** : la garde vectorielle abandonne
sur un chunk entier là où la boucle scalaire abandonne sur l'élément fautif,
donc les stores antérieurs du chunk n'ont pas eu lieu. Un diviseur littéral
hors `{0, -1}` (ou un flottant non nul) ne peut pas trapper et esquive la
question. Tout le reste reste scalaire.

**Négation.** La fiche affirmait « aucune contrainte fp ». Faux :
`0.0 - x` **n'est pas** `-x`, ils diffèrent à `x = +0.0`, que IEEE distingue
de `-0.0`. La négation vectorisée est donc **entière seulement**.

---

## P1-b — réductions : la fiche `array_idioms` se trompe aussi

`analyze` exige une lvalue `HirLValue::Index` (`mod.rs:218`). Une réduction
`acc = acc + a[i]*b[i]` a une lvalue `Local` → rejetée d'entrée. La fiche
`array_idioms` supposait que les réductions étaient « déléguées à
`auto_vectorize` » : **c'est faux, aucune des deux passes ne les couvre.**

Les ops horizontales existent : `VectorOp::Sum` / `Max` / `Min`
(`vector_op.rs:313-317`), `reduce_op_tag` (`:387-404`) — codegen sait
réduire. Il n'y a **pas** de `Product`.

À livrer : une 2ᵉ forme dans `analyze` (cible `Local` accumulateur),
accumulateur vectoriel splatté de l'identité, `vacc = vacc ⊕ build_vec(rhs)`,
reduce horizontal, repli scalaire pour la queue.

**Entier seulement.** L'addition entière est exactement associative. La
réduction flottante réassocie → illégale sous `Contract`, et rien ne peut
atteindre `Fast`.

---

## Périmètre réel

`array_idioms` tourne en pre-check et absorbe fill/copy purs. `auto_vectorize`
ne voit donc que les boucles **arithmétiques** (map, zip-map, AXPY). Depuis
`83e12280`, `strength_reduce` tourne après lui, donc `s[i] * 2` n'est plus
transformé en `s[i] << 1` avant qu'il ne passe.

## Invariants de légalité — inchangés

Restriction même-index (`mod.rs:11-21`), `index_bounds_proven_safe`
(`legality.rs`) sur `{dst} ∪ {sources}`, neutralisation du span dégénéré
`hi < lo` par la troncature signée de `build_n_vec`. Pas de réassociation fp
hors `FpMode::Fast`. Pas d'élision de trappe OOB ni div-zéro.
