# Perf HIR — Idiomes tableau

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/array_idioms/{mod.rs, alias.rs, calloc_elision.rs}`

---

## Faits établis

`array_fill.rs` a déménagé : `crates/axle_hir/src/query/array_fill.rs`.

L'ordre des passes vit dans `transforms_schedule.rs`. **`const_fold` précède
`array_idioms`** dans la moitié pre-check, donc un `const N = 256;
for i in 0..N` est déjà vu comme un `IntLiteral` (P3-c largement mitigé).

`array_idioms` tourne en pre-check, `uninit_alloc` et `auto_vectorize` en
post-check.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P3-d | Double-write calloc + fill non-zéro | **FAIT** (`abe82add`) |
| P1-a | `ForLoop` C-style jamais reconnu | **OUVERT, M** — le plus gros reste |
| P1-b | Fill par valeur runtime octet-large | **OUVERT, M** |
| P1-c | Copie param→param jamais memcpy | **BLOQUÉ** — fait `noalias` absent |
| P2-a | Fill non octet-réplicable | **LARGEMENT MITIGÉ** |
| P2-b | Copie affine + memmove | **OUVERT, M** — nouveau variant HIR |
| P2-c | Fill/copie 2D non coalescée | **OUVERT, M** |
| P2-d | Corps multi-statements rejeté | **OUVERT, M** |
| P3-a | Réduction absente du catalogue | **HORS PÉRIMÈTRE** — et la fiche se trompe |
| P3-b | `ArrayFill` sans `lower_mode` | **OUVERT, S** — exige un chemin codegen |
| P3-c | Compte const non littéral | **LARGEMENT MITIGÉ** par l'ordre |

---

## P3-d — double-write (fait), avec le trou correctement cerné

Le pessimum que le module documentait lui-même. `let a = T[N]` lowerise en
`calloc`, qui écrit zéro partout ; le fill qui suit récrit chaque octet.

**Le trou n'était pas là où la fiche le plaçait.** `uninit_alloc` rattrape
déjà le cas *non* byte-réplicable (la boucle reste un `ForOf`, vue en
post-check). Le trou réel était le fill **byte-réplicable non-zéro**
(`i8 buf = 5`, `i32 buf = -1`) : `array_idioms` l'a déjà transformé en
`ArrayFill` en pre-check, et il n'y a plus de `ForOf` à matcher.

`calloc_elision::reconcile` traite les deux cas, mutuellement exclusifs par
leur octet de fill :
- fill **zéro** au-dessus d'un calloc → l'`ArrayFill` est supprimé ;
- fill **non-zéro exhaustif** → `uninit_ok` est flippé, codegen malloc.

Trois gardes, chacune protégeant autre chose : le cover doit être exhaustif
(`0..count` ou `0..=count-1`) — un fill partiel exposerait des octets de tas
bruts ; l'octet doit être non nul ; le buffer doit rester sur un tier que
`drop_insertion` libère (`array_repeat_freed_when_uninit`) — un buffer de
pile n'enregistre aucun free, et le flipper ferait malloc quelque chose que
personne ne libère.

Vérifié : `@calloc` disparaît de l'IR, un seul `llvm.memset` reste.

---

## P3-a — la fiche se trompe sur qui couvre les réductions

Elle suppose que `for i { sum = sum + a[i] }` est « la cible naturelle de
`auto_vectorize` ». **Faux.** `auto_vectorize::analyze` exige une lvalue
`HirLValue::Index` ; une réduction a une lvalue `Local`. **Aucune des deux
passes ne couvre les réductions.** Voir la fiche `AUTOVEC`, finding P1-b :
c'est là qu'il faut les livrer, en entier seulement.

## P2-a — largement mitigé

Quand `extract_fill_byte` rend `None` (`i32[N]` rempli de `42`), la boucle
reste un `ForOf` — et `auto_vectorize` la splat-vectorise, `build_vec`
acceptant `IntLiteral` en `Splat`. Le gap résiduel : bornes non prouvables
statiquement, type d'élément non-SIMD, ou trip count sous le seuil.

## P1-c — la garde est correcte, il manque le fait

`is_fresh_array_alloc` (`alias.rs:130-135`) ne marque `Fresh` que
`ArrayRepeat` / `MallocArray` / `ArrayInit` ; un `Param` retombe en
`Origin::Unknown` et `provably_distinct` rend `None`. Deux `T[]` params
**peuvent** aliaser à l'appel : émettre `memcpy` serait UB.

Le fix correct **enrichit l'analyse**, jamais ne relâche la garde : stamper
un fait `own` / `noalias` sur les params (via l'analyse d'échappement) et le
lire dans l'`AliasMap`. C'est l'endroit où l'alias-gap coûte le plus.

---

## Invariant transverse

`ArrayCopy` → `memcpy` **uniquement** sur non-overlap prouvé. Un overlap
volontaire (décalage de buffer) veut un `ArrayMove` → `memmove`, qui le
tolère — jamais étendre `memcpy` à un cas potentiellement aliasé.
`ArrayFill` → `memset` est inconditionnel : un seul buffer, aucune
contrainte d'alias. Les ratés de fill (P1-b, P2-a) n'ont donc aucune
question de soundness ; les ratés de copie en ont toutes.

---

## Ordre d'attaque restant

1. **P1-a** (M) — la plus grande surface de code à coût modéré.
   `try_rewrite_for_loop` normalise `init: i=lo` / `cond: i<hi` /
   `update: i=i+1` vers le même `HirRangeBinary` + induction, puis réutilise
   `single_index_assign` / `extract_fill_byte` / la garde d'alias tels quels.
   **Ne matcher que le pas unitaire ascendant et la borne hoistable.**
2. **P1-b** (M) — élément 1 octet **et** valeur prouvée loop-invariante.
   `HirArrayFillStmt.fill_byte: u8` devient un `enum { Const(u8),
   Runtime(HirExpr) }`.
3. **P2-b** (M, `ArrayMove` → memmove), **P2-d** (M, fission),
   **P2-c** (M, 2D contigu prouvé).
4. **P1-c** — après avoir stampé le fait `noalias`.
5. **P3-b** — exige d'abord un chemin `memset.inline` côté codegen.
