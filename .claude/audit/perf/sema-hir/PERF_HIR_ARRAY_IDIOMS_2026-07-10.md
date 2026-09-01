# Perf HIR — Idiomes tableau

**Lens:** perf
**Périmètre:** `hir_passes/array_idioms/` (`mod.rs`, `alias.rs`,
`calloc_elision.rs`, `array_move.rs`, `fission.rs`, `for_loop.rs`,
`recognise.rs`), `axle_hir/src/query/array_fill.rs`

---

## Faits établis

L'ordre des passes vit dans `transforms_schedule/`. **`const_fold` précède
`array_idioms`** dans la moitié pre-check (`pre_check.rs:25` → `:35` peephole →
`:49` array_idioms), donc un `const N = 256; for i in 0..N` est déjà vu comme un
`IntLiteral`. `array_idioms` tourne en pre-check, `uninit_alloc`
(`post_check.rs:112`) et `auto_vectorize` (`:130`) en post-check.

Le `for` C-style est reconnu (`try_rewrite_for_loop`, `array_idioms/for_loop.rs:41`,
appelé `mod.rs:176` : normalise `init: i=lo` / `cond: i<hi` / `update: i=i+1`
vers le même `HirRangeBinary` + induction, pas unitaire ascendant, borne
hoistable). Le fill par valeur runtime octet-large est couvert :
`HirArrayFillStmt.fill_byte` (`axle_hir/src/stmt/payloads.rs:349`) est un
`enum FillByte { Const(u8), Runtime(HirExpr) }` (`:365`), le bras `Runtime`
gardé byte-size == 1, valeur loop-invariante **et** sans effet de bord
(`:357-362`).

---

## État par finding

| # | Finding | État |
|---|---|---|
| P1-c | Copie param→param jamais memcpy | **BLOQUÉ** — fait `noalias` absent |
| P2-a | Fill non octet-réplicable | **LARGEMENT MITIGÉ** |
| P2-b | Copie affine + memmove | **LIVRÉ** — `HirArrayMoveStmt` |
| P2-c | Fill/copie 2D non coalescée | **OUVERT, M** |
| P2-d | Corps multi-statements rejeté | **RÉSOLU** — `fission.rs::try_peel` |
| P3-a | Réduction absente du catalogue | **HORS PÉRIMÈTRE** |
| P3-b | `ArrayFill` sans `lower_mode` | **OUVERT, S** — exige un chemin codegen |

`ArrayMove` → `memmove` est livré : `HirArrayMoveStmt`
(`axle_hir/src/stmt/payloads.rs:427`, sémantique documentée `:411-422`), passe
`array_idioms/array_move.rs`, bras de visiteur dans
`visitor/{visit,visit_mut,rewrite}.rs`, lowering `hir_codegen/loops/idiom.rs:29`.
`lower_mode` reste **absent** de `HirArrayFillStmt` (`:341-350`) — le champ
`ArrayBulkMode lower_mode` n'existe que sur `HirArrayCopyStmt` (`:391`).

---

## P1-c — la garde est correcte, il manque le fait

`is_fresh_array_alloc` (`array_idioms/alias.rs:130`) ne marque `Fresh` que
`ArrayRepeat` / `MallocArray` / `ArrayInit` ; un `Param` retombe en
`Origin::Unknown` (`:57`, `:103`, `:105`) et `provably_distinct` (`:77`) rend
`false`. Deux `T[]` params **peuvent** aliaser à l'appel :
émettre `memcpy` serait UB. Le fix **enrichit l'analyse**, jamais ne relâche la
garde : stamper un fait `own` / `noalias` sur les params (via l'analyse
d'échappement) et le lire dans l'`AliasMap`.

## P2-a — largement mitigé

Quand `extract_fill_byte` (`axle_hir/src/query/array_fill.rs:58`) rend `None` —
il tuile l'octet de poids faible et compare au brut masqué, donc un `i32` rempli
de `42` donne `0x2A2A2A2A != 42`, doc `:56-57` — la boucle reste un `ForOf` et
`auto_vectorize` la splat-vectorise (`build_vec`, `auto_vectorize/emit.rs:60`,
accepte `IntLiteral` en `Splat` au bras `:96`). Gap résiduel : bornes non prouvables statiquement,
type d'élément non-SIMD, ou trip count sous le seuil.

## P2-d — résolu par fission

Un corps de plusieurs statements — `for i of 0..n { a[i] = 0; count = count + 1;
}` — atteint désormais le memset : `fission.rs::try_peel` (`array_idioms/fission.rs:60`)
isole le statement qui matche l'idiome, vérifie que chaque AUTRE statement est
bâti sur `HirExpr::is_pure_arith_leaf` (`:138`, `:158-159`, doc `:22` — aucune
lecture mémoire, aucun appel, aucune
allocation, aucun `if` / boucle imbriquée / `break` / `continue` / `return` /
`throw`) et ne réécrit ni la variable d'induction ni le(s) local(aux)-racine du
buffer, puis extrait l'idiome en `ArrayFill` / `ArrayCopy` + une boucle
résiduelle sur le même intervalle portant les autres statements. La liste
blanche élimine la question de soundness par construction : aucun autre
statement ne peut sortir de la boucle plus tôt (ni `call`, ni branche), donc la
boucle résiduelle exécute toujours les mêmes `N` itérations que l'idiome bulk
— l'ordre relatif des deux devient sans effet observable. Zéro ou plus d'un
candidat dans le même corps reste ambigu et ne fissionne pas (règle documentée
`:57`, verrouillée par `test_try_peel_two_idiom_candidates_is_ambiguous:305` et
`test_try_peel_single_statement_body_returns_none:286`).

## P3-a — hors périmètre

`for i { sum = sum + a[i] }` n'est **pas** une cible d'`array_idioms` :
`auto_vectorize::analyze` exigeait une lvalue `HirLValue::Index` ; une réduction
a une lvalue `Local`. Les réductions **entières** sont livrées côté `AUTOVEC`
(2ᵉ forme de `analyze`, entier seulement).

---

## Invariant transverse — soundness des copies

`ArrayCopy` → `memcpy` **uniquement** sur non-overlap prouvé. Un overlap
volontaire (décalage de buffer) passe par `ArrayMove` → `memmove`, qui le
tolère — jamais étendre `memcpy` à un cas potentiellement aliasé. `ArrayFill` → `memset` est inconditionnel (un seul buffer, aucune
contrainte d'alias) : les ratés de fill n'ont aucune question de soundness ; les
ratés de copie en ont toutes.

---

## Ordre d'attaque restant

1. **P2-c** (M, 2D contigu prouvé) — rien n'existe encore côté nid de boucles.
2. **P1-c** — après avoir stampé le fait `noalias`.
3. **P3-b** — exige d'abord un chemin `memset.inline` côté codegen.
