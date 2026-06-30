# Perf HIR — Auto-vectorisation

**Date:** 2026-06-29
**Lens:** perf

> Scope : `crates/axle_sema/src/hir_passes/auto_vectorize/{mod.rs,emit.rs}`.
> Lentille « missed vectorization » : boucles vectorisables laissées
> scalaires, largeur de vecteur sous-optimale vs target features,
> réductions/FMA/interleaving non reconnus. Consolidation pure — aucune
> édition de code. Toute opportunité ci-dessous est marquée légale
> (pas de dépendance portée par la boucle, bornes prouvées) ou bien
> explicitement conditionnée à un opt-in fp (réassociation flottante).
> Chiffres « à confirmer » : aucun `axle bench` n'a été lancé (interdit
> par la consigne — Read/Write seulement).

---

## Résumé

Le pass est correct et prudent : la restriction « même-index, corps
mono-store » garantit l'absence de dépendance portée (mod.rs:11-21), et
le garde `dst_bounds_proven_safe` (mod.rs:331-369) protège la trappe OOB.
Mais il laisse beaucoup de vitesse sur la table — il vectorise toujours en
**128 bits** quel que soit le CPU, ne reconnaît **aucune réduction**
(dot/sum/min/max), ne **fusionne pas** mul+add en FMA, et **n'interleave
pas** la boucle vectorielle émise.

| Prio | Finding | Coût | Effort fix |
|------|---------|------|-----------|
| **P1-hot** | Largeur figée à 128 bits — `SimdCapabilities` n'atteint jamais le pass (AVX2/512 ignorés) | boucles num. à ½–¼ du débit SIMD | moyen (câblage opts) |
| **P1-hot** | Aucune réduction reconnue (`acc += a[i]*b[i]`, sum/min/max) → 100 % scalaire | dot/sum = kernels SIMD canoniques, laissés scalaires | moyen (nouvelle forme) |
| **P2** | AXPY `a*s1[i]+s2[i]` émis en Mul+Add séparés, jamais fusionné en `VectorOp::Fma` | ~1.3–2× sur hôte FMA | faible |
| **P2** | Boucle vectorielle émise sans interleave/unroll (`LoopUnrollDirective::default()`) → pas d'ILP | latence load+FMA non masquée | faible |
| **P2** | `Div` laissé 100 % scalaire même pour diviseur littéral non-nul (pas de trappe possible) | boucles de normalisation | faible |
| **P3** | Maps unaires `-s[i]` laissées scalaires alors que `splat(0)-v` est déjà exprimable | sign-flip / negate | faible |
| **P3** | Accès stridé / champ (`s[2*i]`, `s[i].x`) non vectorisés (gather absent) | stencils, AoS | élevé (forward) |
| **P3** | Maps élargissantes mixtes (`i32[] = i16[] + …`) rejetées (pas de convert vectoriel) | rare | élevé |

---

## Findings

### [P1-hot] — **mod.rs:222** + **pipeline.rs:294** — largeur de vecteur figée à 128 bits

**Optimisation manquée.**
`let lanes = SIMD_BASELINE_LANE_BITS / elem.bits();` (mod.rs:222) avec
`SIMD_BASELINE_LANE_BITS = 128` (`axle_common::limits`, valeur const).
Le pass émet donc **toujours** `f32x4` / `i32x4` / `f64x2` / `i8x16`,
même sur un hôte AVX2 (256 bits, `f32x8`) ou AVX-512 (512 bits, `f32x16`).
La cause racine : `auto_vectorize::run(program)` (pipeline.rs:294) ne reçoit
**que** `program` ; `run_post_check(program, config, prof)` (pipeline.rs,
sig. autour de :230) n'est jamais traversé par
`AnalyzeOptions::simd_capabilities`. Le `SimdCapabilities` (host AVX2/512,
cf. `target-features.md`) existe et sert déjà à gater `@vectorize(width)`
(E0292), mais **n'irrigue pas** l'auto-vec. Le doc le liste explicitement
comme non couvert (`auto-vectorize.md:19` « AVX2/512-width selection »).

**Coût.** Hot. Sur les kernels numériques denses (map, zip-map, AXPY) la
boucle principale exécute 2× (AVX2) à 4× (AVX-512) plus d'itérations que
nécessaire — débit SIMD divisé d'autant. C'est le plus gros gain unitaire
de tout le pass.

**Où corriger (sema).**
1. Câbler `AnalyzeOptions::simd_capabilities` jusqu'à `run_post_check`,
   puis `auto_vectorize::run(program, caps)`.
2. Calculer `lane_bits` = 512 si `caps.has_avx512f`, 256 si `caps.has_avx2`,
   sinon 128, et remplacer la constante figée à mod.rs:222 par cette
   sélection (en gardant 128 comme fallback baseline / `None`).
   Le seuil partagé reste un `axle_common::limits::*` (CONV-007) — ajouter
   `SIMD_AVX2_LANE_BITS` / `SIMD_AVX512_LANE_BITS` plutôt qu'un littéral local.
3. **CONV-001 respecté** : aucune nouvelle connaissance côté codegen —
   le shape `f32x8` traverse déjà le `VectorBuiltin` (`call_target.rs:133`
   construit littéralement `VectorShape::new(VectorElem::F32, 8)`).

**Gain attendu.** ~2× (AVX2) / ~4× (AVX-512) sur le corps de boucle
vectorisé des kernels denses (à confirmer par `axle bench` sur une AXPY /
saxpy). Attention à l'interaction avec `is_profitable_trip` (cf. P2-seuil) :
le test `count >= lanes` (mod.rs:286) doit utiliser les `lanes`
sélectionnés, pas ceux du baseline.

**Réf.** mod.rs:222, mod.rs:286 ; pipeline.rs:294 ; auto-vectorize.md:19,
target-features.md:33 ; call_target.rs:133.

---

### [P1-hot] — **mod.rs:373 (`single_index_assign`)** + **mod.rs:209-215** — aucune réduction reconnue

**Optimisation manquée.**
Le pass n'accepte qu'un corps `d[i] = <expr>` dont la cible est un
`HirLValue::Index` (mod.rs:209-215, `single_index_assign` mod.rs:373).
Une **réduction** — `acc = acc + s[i]`, `acc = acc + a[i]*b[i]` (dot),
`acc = max(acc, s[i])` — a une cible `Local`, pas `Index`, donc elle est
rejetée d'entrée et laissée **entièrement scalaire**. Or dot-product, sum,
min/max sont les kernels SIMD canoniques. Le HIR a **déjà** les ops
horizontales nécessaires : `VectorOp::Sum` (reduce-add), `Max`, `Min`
(`vector_op.rs`, enum `VectorOp`), et `Sum → "fadd"` est documenté côté
dispatch — donc codegen sait déjà réduire.

**Coût.** Très hot. Une somme/dot de N éléments laissée scalaire perd tout
le facteur SIMD *plus* l'absence d'accumulateurs multiples — typiquement
4–8× sur les boucles de réduction flottantes denses.

**Où corriger (sema).** Étendre `analyze` avec une 2ᵉ forme :
corps mono-statement `acc = acc ⊕ <vec-expr[i]>` où `acc` est un `Local`
initialisé hors boucle, `⊕` associatif. Émettre : accumulateur vectoriel
`Vec<elem,lanes>` (splat de l'init), boucle principale
`vacc = vacc ⊕ build_vec(rhs)`, puis **reduce horizontal**
(`VectorOp::Sum`/`Max`/`Min`) + repli scalaire pour la queue.
`build_vec` (emit.rs:34) est réutilisable tel quel pour le membre droit.

**Légalité — attention fp.** L'addition/mult **entière** est exactement
associative → réduction entière **inconditionnellement sûre et
sémantiquement préservante**. La réduction **flottante** change le résultat
(réassociation) → elle n'est **légale que sous opt-in** (`@vectorize`,
`fp_mode` relaxé / fast-math contracté) ; sinon elle viole « une optim qui
change un résultat est un bug ». `Max`/`Min` entiers sont sûrs ; `fmax`/`fmin`
sur NaN demandent vérification de la sémantique de tie-break (à confirmer).
Recommandation : livrer d'abord les réductions **entières** (add/mul/min/max),
gater les flottantes derrière le hint.

**Gain attendu.** 4–8× sur sum/dot entiers, davantage combiné au P1-largeur
(à confirmer).

**Réf.** mod.rs:209-215, mod.rs:373 ; `vector_op.rs` (VectorOp::Sum/Max/Min,
« Sum → fadd ») ; auto-vectorize.md:19 (« reductions » listées non couvertes).

---

### [P2] — **emit.rs:75-92 (`build_vec`)** — AXPY non fusionné en FMA

**Optimisation manquée.**
Un AXPY `d[i] = a*s1[i] + s2[i]` est reconstruit en **deux** ops
vectorielles distinctes : un `ArithBinary{Mul}` puis un `ArithBinary{Add}`
(emit.rs:75-92). Le HIR possède `VectorOp::Fma` (« `a*b+c`, float lanes
only », `vector_op.rs`), et `SimdCapabilities::has_fma` existe. Le pass ne
détecte jamais le motif `Add(Mul(a,b), c)` pour le contracter en un seul
`VectorBuiltin{op: Fma}`. Le doc revendique pourtant AXPY dans le scope
(mod.rs:69-70).

**Coût.** Moyen-hot sur hôte FMA : une FMA remplace mul+add (½ de la
latence/throughput du chemin critique) et améliore la précision. Sans
fusion, le chemin reste deux instructions dépendantes.

**Où corriger (sema).** Dans `build_vec`, après avoir reconnu
`ArithBinary{Add, lhs, rhs}` sur lanes flottantes : si `lhs` (ou `rhs`) est
un `ArithBinary{Mul}` et `caps.has_fma`, émettre
`vector_call(shape, VectorOp::Fma, vec![a, b, c], span)` au lieu du couple
Mul+Add. Réutilise l'infra `vector_call` (emit.rs:293).

**Légalité — fp.** La FMA n'arrondit qu'une fois vs deux pour mul+add → le
résultat flottant diffère. Légal uniquement sous contrat
d'autorisation de contraction (`fp_mode`/fast-math/`@vectorize`). Vérifier
le `fp_mode` par défaut d'Axle (à confirmer) ; si « strict » par défaut,
gater derrière le hint, sinon émettre directement.

**Gain attendu.** ~1.3–2× sur la boucle AXPY principale sur hôte FMA
(à confirmer).

**Réf.** emit.rs:75-92, emit.rs:293 ; mod.rs:69-70 ; `vector_op.rs`
(VectorOp::Fma) ; target-features.md (has_fma).

---

### [P2] — **emit.rs:196-199 (`emit_vector_main`)** — boucle vectorielle sans interleave/unroll (pas d'ILP)

**Optimisation manquée.**
La boucle principale émise avance d'exactement `width` par itération
(`iv = iv + width`, emit.rs:174) avec **une seule** op vectorielle par tour,
et le `HirForLoopStmt` synthétisé porte `vectorize_hint: None` +
`unroll_directive: LoopUnrollDirective::default()` (emit.rs:196-198). Aucune
directive d'unroll/interleave n'est donc stampée. Les cœurs modernes ont
besoin de 2–4 accumulateurs/itérations vectorielles **indépendants** pour
masquer la latence load + FMA ; ici le seul `vacc`/store crée une chaîne de
dépendance série, et LLVM n'interleave en général pas une boucle déjà
vectorisée à la main sans metadata explicite.

**Coût.** Moyen-hot : sur réductions et AXPY, l'absence d'ILP plafonne le
débit à ~1 op vectorielle / latence au lieu de saturer les ports FMA.

**Où corriger (sema).** Stamper un `LoopUnrollDirective` (count 2–4, ou
interleave) sur le `HirForLoopStmt` émis (emit.rs:191-200) au lieu de
`default()`. Codegen le traduit déjà en `!llvm.loop.unroll.count` /
interleave (cf. `loop_unroll` stamp, auto-vectorize.md:56-66). Cheap, aucun
nouveau chemin codegen. Idéalement, pour les réductions (P1-hot #2),
combiner avec des accumulateurs vectoriels multiples (vrai interleave de
réduction) pour casser la chaîne de dépendance.

**Gain attendu.** ~1.5–3× sur boucles latency-bound (réduction/AXPY)
selon micro-archi (à confirmer).

**Réf.** emit.rs:174, emit.rs:196-199 ; auto-vectorize.md:56-66.

---

### [P2] — **emit.rs:68-93 (`build_vec`)** — `Div` laissé scalaire même pour diviseur littéral non-nul

**Optimisation manquée.**
`build_vec` exclut volontairement `Div` (emit.rs:68-74) pour préserver la
trappe diviseur-zéro du chemin scalaire (`arith_float`), puisque le chemin
Vec émet un `fdiv`/`sdiv` nu sans garde par lane. Correct en général — mais
**trop large** : `d[i] = s[i] / 2.0` ou `/ 8` a un diviseur **littéral
non-nul prouvé**, donc aucune trappe possible, et reste pourtant 100 %
scalaire. Toute boucle contenant un `/` (normalisation, moyenne, mise à
l'échelle) est entièrement dé-vectorisée.

**Coût.** Moyen : boucles de normalisation / scaling très fréquentes en
numérique.

**Où corriger (sema).** Dans le bras `Div` de `build_vec`, autoriser la
vectorisation **quand le RHS est un littéral non-nul** (réutiliser
`as_int_literal` mod.rs:310 + un équivalent flottant) : la trappe ne peut
pas se déclencher, le `fdiv`/`sdiv` vectoriel est alors iso-sémantique.
Variante : strength-reduce `/const` flottant en `* (1/const)` sous fp
relaxé (mais ça change le résultat → opt-in seulement).

**Gain attendu.** Vectorise une classe entière de boucles aujourd'hui
scalaires ; gain = facteur SIMD complet sur ces boucles (à confirmer).

**Réf.** emit.rs:68-74 ; mod.rs:310 (`as_int_literal`).

---

### [P3] — **emit.rs:34-94 (`build_vec`)** — maps unaires `-s[i]` rejetées alors que `splat(0)-v` est exprimable

**Optimisation manquée.**
Le doc (mod.rs:71-72) explique que les maps unaires pures (`d[i] = -s[i]`)
sont laissées scalaires car « le HIR n'a pas de nœud d'op unaire
vectorielle ». Mais la **négation** est trivialement exprimable avec les
nœuds existants : `0 - s[i]` = `ArithBinary{Sub, Splat(0), VectorLoad}` —
exactement le chemin déjà supporté (emit.rs:75-92). Seul `abs` a réellement
besoin d'un intrinsèque (et `abs_idiom` existe par ailleurs dans le
pipeline).

**Coût.** Faible-moyen : boucles de sign-flip / négation (DSP, gradients).

**Où corriger (sema).** Dans `build_vec`, ajouter un bras pour la négation
unaire (`HirExprKind::Unary{op: Neg, operand}` ou équivalent) qui émet
`Sub(splat(zéro de elem_ty), build_vec(operand))`. Aucun nouveau nœud HIR,
aucun changement codegen.

**Gain attendu.** Vectorise les maps de négation (facteur SIMD) — gain
ponctuel mais à coût d'implémentation quasi nul (à confirmer la forme
exacte du nœud unaire négation côté HIR).

**Réf.** emit.rs:75-92 ; mod.rs:71-72.

---

### [P3] — **emit.rs:36-43 (`build_vec`)** — accès stridé / champ non vectorisés (gather absent)

**Optimisation manquée.**
`build_vec` n'accepte qu'un load `s[induction]` à **stride unitaire**, index
= induction nue (emit.rs:36-39, `is_local(idx, ctx.induction)`). Un accès
stridé (`s[2*i]`, déjà rejeté car index ≠ induction nue) ou un champ
d'AoS (`s[i].x`) est laissé scalaire. Ce sont des candidats à des
strided/gather loads vectoriels — le doc les liste comme non couverts
(auto-vectorize.md:64 « Strided → vectorize with adapted width » côté hint,
mais pas côté rewrite).

**Coût.** Faible fréquence en hot path dense, plus élevé sur stencils/AoS.

**Où corriger (sema).** Nécessite un `VectorOp` gather/strided-load (nœud
HIR absent aujourd'hui) → effort élevé, à traiter comme évolution
forward-looking. Documenter le motif détectable (`idx = a*i + b` affine) en
amont.

**Gain attendu.** Non chiffré — dépend d'un nouvel intrinsèque (à confirmer).

**Réf.** emit.rs:36-43 ; auto-vectorize.md:64.

---

### [P3] — **emit.rs:40-43 + 56-67 (`build_vec`)** — maps mixtes élargissantes rejetées

**Optimisation manquée.**
`build_vec` exige l'égalité stricte `src_elem == ctx.elem_ty` (emit.rs:41)
et `expr.ty == ctx.elem_ty` sur les leaves (emit.rs:57, 63). Une map
élargissante (`d_i32[i] = s_i16[i] + c`) ou une promotion `i32→f32` est donc
rejetée : il faudrait un convert vectoriel (`sext`/`zext`/`fpext`/`sitofp`)
par lane. Ces boucles restent scalaires.

**Coût.** Faible fréquence ; surtout traitement d'images 8/16-bit → 32-bit.

**Où corriger (sema).** Autoriser un mismatch de largeur quand une
conversion vectorielle lane-wise existe côté HIR/codegen (à vérifier :
y a-t-il un `VectorOp` de conversion ? sinon effort élevé). En attendant,
laisser scalaire est correct (pas un bug, juste une opportunité).

**Gain attendu.** Non chiffré ; dépend du support convert (à confirmer).

**Réf.** emit.rs:40-43, emit.rs:56-67.

---

## Synthèse priorisée

1. **[P1-hot] Largeur dynamique via `SimdCapabilities`** (mod.rs:222,
   pipeline.rs:294). Le pass vectorise toujours en 128 bits ; câbler
   `caps` jusqu'à `auto_vectorize::run` et choisir 256/512 sur AVX2/512.
   ROI maximal (~2–4× sur le corps vectorisé), codegen inchangé
   (`f32x8` déjà supporté). Effort moyen (câblage d'opts + 2 limits).

2. **[P1-hot] Reconnaissance des réductions** (mod.rs:373, 209-215).
   `acc += a[i]*b[i]` / sum / min / max sont 100 % scalaires aujourd'hui.
   Les ops horizontales (`VectorOp::Sum`/`Max`/`Min`) existent déjà →
   extension sema pure. Livrer d'abord les réductions **entières**
   (exactement associatives, légales) ; gater les flottantes derrière
   `@vectorize`/fp relaxé.

3. **[P2] FMA pour AXPY** (emit.rs:75-92) et **interleave/unroll de la
   boucle émise** (emit.rs:196-199) : deux fixes peu coûteux, ops
   (`VectorOp::Fma`, `LoopUnrollDirective`) déjà disponibles côté codegen.
   FMA gatée par `has_fma` + contrat fp ; l'interleave est inconditionnel.

4. **[P2] Diviseur littéral non-nul** (emit.rs:68-74) et **[P3] négation
   `splat(0)-v`** (emit.rs:75-92) : deux élargissements à coût quasi nul
   utilisant uniquement des chemins existants, débloquant des classes de
   boucles aujourd'hui scalaires.

5. **[P3] Stridé/gather** (emit.rs:36-43) et **maps mixtes élargissantes**
   (emit.rs:40-43) : forward-looking, demandent de nouveaux nœuds HIR
   (gather / convert vectoriel) — à planifier hors sprint perf.

**Invariants de légalité à ne jamais violer (rappel).** La restriction
même-index (mod.rs:11-21) et le garde `dst_bounds_proven_safe`
(mod.rs:331-369) sont la raison pour laquelle ce pass est sûr sans analyse
d'alias ni de dépendance. Toute extension ci-dessus doit les préserver :
pas de réassociation flottante sans opt-in, pas d'élision de trappe
(OOB, div-zéro), pas d'accès au-delà des bornes prouvées. Les optimisations
qui changent un résultat (réduction fp, FMA, `/const`→`*recip`) restent
des **bugs** tant qu'elles ne sont pas explicitement autorisées par le
contrat fp / `@vectorize`.
