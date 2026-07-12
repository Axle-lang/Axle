# Perf codegen — Intrinsics LLVM

**Date:** 2026-06-29
**Lens:** perf

> Audit de consolidation, lentille **perf** : intrinsèques LLVM
> sous-exploitées dans
> `crates/axle_codegen/src/hir_codegen/optimization/intrinsics/`
> (`memcpy_inline`, `lifetime`, `assume`, `fast_math`). Aucune
> modification de code, aucune feature : on identifie l'intrinsèque
> manquante, le fait sema qui la débloquerait, le gain attendu, et on
> marque toute optimisation **non sûre**. Chaque finding cite un
> `fichier:ligne` réel.
>
> Règle d'or rappelée : un IR sous-optimal = un fait sema non stampé.
> Quand le fix vit en sema, c'est noté ; quand c'est une politique
> d'émission codegen « gratuite » (alignement, flag déjà disponible),
> c'est noté aussi.

---

## Résumé

Les quatre intrinsèques sont **présentes et correctement plombées**
là où elles sont câblées. Le sujet de cet audit n'est pas leur
correction mais leur **couverture** : plusieurs sites chauds émettent
encore l'IR « nu » alors qu'un fait connu (mode FP, layout du type,
guard franchi) autoriserait l'intrinsèque.

Constat de cadrage important (anti-faux-positif) :

- **`@llvm.assume` est, lui, bien exploité.** Il est émis sur le
  fast-path arène (`alloc/arena_inline.rs:295`) **et** dans le ok-block
  de *tous* les runtime guards (OOB, div-by-zero, float-div,
  vector-div, array-size) via `runtime/call_builder.rs:281`
  (`assume(!bad)`). Pas de gisement P1 ici — voir §F-7 pour le seul
  reliquat marginal.

| Prio | Finding | Intrinsèque | Nature du fix |
|---|---|---|---|
| **P2** | F-4 — lifetime function-scope only → pas de stack-coloring des bindings disjoints | lifetime | sema (scope tracker) |
| **P3** | F-7 — `IntRange` (bounds::infer) non publié sur HIR → pas de `!range`/`assume` sur les entiers généraux | assume/range | sema (publier le champ) |
| note | F-10 — lifetime size operand `-1` (immarg) au lieu de la taille réelle | lifetime | bloqué LLVM (documenter) |

> **Résolus (retirés de ce fichier).** Le cluster **FpMode** est câblé de
> bout en bout : **F-1** — l'annotation source `@fast` / `@strict` est
> lue en sema (`hir_builder/function::extract_fp_mode` + le setter builder
> `.fp_mode()`) et pose `HirFunction.fp_mode` (défaut `Contract` inchangé,
> conflit `@fast`+`@strict` → E0001) ; **F-2** (`vector.reduce.fadd`),
> **F-5** (`llvm.fma` + l'asymétrie `cmp.rs` vectoriel), **F-9** (libm
> `sqrt`/…) lisent désormais `current_fp_mode` via
> `fast_math::apply_to_value`. Sûr par opt-in (rien ne change hors `@fast`,
> vérifié en IR : `fadd fast` sous `@fast`, `fadd contract` sinon).
> Limitation connue : un `@fast` **inliné** dans un appelant non-`@fast`
> retombe (sans risque) sur `Contract`. **F-6** — émetteur
> `@llvm.memset.inline` ajouté (fill const ≤ 64 o).

---

## Findings



### [P2] — **crates/axle_codegen/src/hir_codegen/optimization/intrinsics/lifetime.rs:29-34 (doc), mem/memory.md:166-173**
**Intrinsic manquant** : granularité **lexicale** des marqueurs
`@llvm.lifetime.start/end`. Aujourd'hui ils sont **function-scope** :
`emit_start` après l'alloca du bloc d'entrée, `emit_end` avant chaque
terminateur de sortie (doc `lifetime.rs:14-18` + `:29-34`).

**Fait sema** : un *scope tracker* HIR (lexical) — quel binding vit dans
quel bloc. Sans lui, un `for { let tmp = … }` alloue `tmp` dans le bloc
d'entrée et son `lifetime.end` atterrit en fin de fonction, donc LLVM ne
peut **pas** réutiliser (stack-color) ce slot pour un binding frère
disjoint dans le temps.

**Gain attendu** : la doc `lifetime-fn.md:22-23` chiffre **5-15 % de
réduction de la frame stack** à `-O2+` sur des fonctions à nombreux
bindings courts. Effet cache/registres sur les fonctions chaudes à gros
corps.

**Soundness** : déjà sûre côté invariant — `lifetime.rs:19-27`
garantit qu'on ne marque que des allocas **non-échappantes** (escape
analysis sema). Resserrer à la portée lexicale reste sûr **tant que** le
tracker ne ferme pas un slot dont l'adresse a fui ; la condition
d'escape doit donc être réévaluée par bloc, pas par fonction. Un
`lifetime.end` prématuré sur un slot encore vivant = UB sur tout accès
ultérieur.

**Réf** : `lifetime.rs:14-18, 29-34` ; doc `codegen/lowering/memory.md:166-173` ;
`codegen/optimization/lifetime-fn.md:16-23`.

**Statut** : investigué puis différé. Les allocas qui bénéficieraient d'un
marquage lexical sont exactement celles que `mem2reg`/`SROA` suppriment (le
pipeline les fait tourner à chaque niveau) : il n'existe pas de sous-ensemble
à la fois sûr et bénéfique. Ouvert, non appliqué.

---



### [P3] — **crates/axle_sema/src/hir_builder/bounds/mod.rs:110-142, infer.rs:20**
**Intrinsic manquant** : `@llvm.assume(idx < N)` / `!range` sur les
**loads d'entiers généraux**. `bounds::infer` calcule un `IntRange
[lo, hi)` riche (littéraux, induction `0..N`, `&`-masks, arith
propagée) — mais ce range est **vivant uniquement pendant le lowering**,
jamais publié comme champ HIR persistant (confirmé : il n'alimente que
`check_index_access`, pas un champ lu par codegen).

**Fait sema** : il manque un champ HIR « range prouvé » sur les
expressions/locals entières (analogue à `idx_signedness`). La doc
`range_md.rs:14-16` l'annonce d'ailleurs au futur : *« Bounds-driven
integer ranges ride on the same `attach_int_range` builder **once
bounds::infer data reaches load sites** »* — donc le builder côté
codegen existe (`attach_int_range`, `range_md.rs:39`), il attend juste le
fait sema.

**Gain attendu** : marginal et conditionnel (gate S2.5 de la roadmap) —
permet d'éliminer des extensions/comparaisons redondantes et conditionne
S1.1. Pas un levier chaud en soi.

**Soundness** : `!range`/`assume` sur un range **faux** = UB
(LLVM replie en `unreachable`). Le builder `attach_int_range`
(`range_md.rs:39-74`) garde déjà contre les endpoints non représentables
— le fait publié devra être tout aussi conservateur (intervalle prouvé,
jamais élargi). Note positive : `idx_signedness::KnownNonNeg` est, lui,
déjà exploité — mais via `zext` (`mem/index/gep.rs:86-90`), qui porte la
non-négativité **mieux** qu'un `assume` redondant ; donc pas de gisement
`assume` côté index.

**Réf** : `bounds/mod.rs:110-142` (IntRange, lowering-only) ;
`bounds/infer.rs:20-58` ; `range_md.rs:14-16, 39-74`.

**Statut** : investigué puis différé. Une expérience `opt -O3` montre que
`mem2reg` retire le `!range` des seuls loads que l'analyse sait borner : la
métadonnée est inerte une fois le pipeline passé. Ouvert, non appliqué.

---


### [note] — **crates/axle_codegen/src/hir_codegen/optimization/intrinsics/lifetime.rs:80-95**
**Observation (pas un gisement actionnable)** : `emit_start`/`emit_end`
passent `i64 -1` (sentinelle « whole allocation ») au lieu de la taille
réelle. C'est une **contrainte LLVM**, pas un oubli : `BasicTypeEnum::
size_of()` renvoie une `ptrtoint(GEP)` const-expr que l'opérande
`immarg i64` de l'intrinsèque **rejette** (`lifetime.rs:82-86`). Le
stack-coloring fonctionne quand même avec `-1` (les marqueurs bornent le
*quand*, pas le *combien*). Une taille précise affinerait le coloring
mais nécessiterait un const-fold de `size_of` en littéral. À documenter
comme limitation connue, pas à « corriger » naïvement.

---

## Synthèse priorisée

| Ordre | Finding | Fichier:ligne | Fix vit en | Sûr ? |
|---|---|---|---|---|
| 4 | **F-4** lifetime function-scope (pas de stack-coloring lexical) | `lifetime.rs:29-34` | sema (scope tracker) | oui si escape revérifié/bloc |
| 7 | **F-7** `IntRange` non publié → pas de `!range`/`assume` entiers | `bounds/mod.rs:110-142` | sema (champ HIR) | oui si range jamais élargi |
| — | **F-10** lifetime size `-1` (immarg) | `lifetime.rs:80-95` | bloqué LLVM | documenter |

> **Résolus (retirés).** Le cluster **FpMode** (F-1 `@fast`/`@strict`
> câblé, F-2 reduce, F-5 fma+cmp, F-9 sqrt) et **F-6** `memset.inline` —
> voir le bloc en tête. Antérieurement : F-3 (memcpy align), F-8 (invalidé).

**Lecture transversale** : le levier *hot* dominant (la réduction FP,
chiffrée dominante du bench par `optimisations.md`) est désormais
**débloqué** : `@fast` rend `FpMode::Fast` stampable et les sites
reduce/fma/sqrt lisent le mode. Restent **F-4** (stack-coloring lexical,
sema scope tracker), **F-7** (`!range` sur entiers généraux, champ HIR à
publier — marginal, `@llvm.assume` déjà bien câblé ailleurs) et **F-10**
(bloqué LLVM). Suite naturelle du cluster FP : rendre l'inlining HIR
*fp-mode-aware* pour qu'un `@fast` inliné ne retombe pas sur `Contract`.

**Méthodo de validation** (rappel `optimisations.md`) : tout fix se
benche `--min-seconds 15 --warmup 15`, on compare le delta à la std-dev,
et tout sample qui rougit (changement de résultat) fait revert — une
optimisation FP qui change un résultat hors `@fast` est un bug, pas une
optimisation.
