# Perf codegen — Lowering des copies d'agrégat (memcpy / memset)

**Date:** 2026-07-13
**Lens:** perf — copies d'agrégat émises en boucle de champs vs intrinsic
`memcpy`/`memset`, alignement passé, exploitation de la taille connue

Audit lecture seule. Périmètre : `aggregates/array/{fill,init,alloc}.rs`,
`aggregates/tuple.rs`, `alloc/transitions.rs` (Share/Own), `loops/idiom.rs`
(copy-range), et les émetteurs intrinsèques `optimization/intrinsics/{memcpy,
memset}_inline.rs`. Seuil partagé `MEMCPY_INLINE_MAX_BYTES`
(`axle_common::limits`). Sites dont le gain dépend d'un bench : **(à confirmer)**.

---

## Résumé

Le chemin **remplissage de buffer** est exemplaire et à préserver. `fill.rs`
choisit entre `emit_memset_fill` (intrinsic `llvm.memset`) et `emit_loop_fill`
selon le byte `fill_byte` **stampé par sema** sur `ArrayRepeat` (`fill_heap_buffer_with`, `fill.rs:42`, dispatch `:50-53`,
CONV-001 respecté — codegen ne re-classifie pas ; le stamp est
`HirExprKind::ArrayRepeat { fill_byte }`, `axle_hir/src/expr/mod.rs:245`). Il
**const-fold** `count * sizeof(elem)` à l'émission (`fill.rs:87-100`) pour
éviter le constexpr `ptrtoint sizeof` qui pollue l'IR sous `-O1`, bascule sur
`emit_memset_inline` sous `MEMCPY_INLINE_MAX_BYTES` (`:94-95`) et passe
l'alignement d'élément réel (`layout::elem_align_bytes`, `array/layout.rs:68`,
consommé `fill.rs:74`). Les transitions `Share`/`Own` utilisent `memcpy` avec
alignement typé (`transitions.rs:95, 164`). Le copy-range idiom
(`arr[lo..hi] = src[lo..hi]`, reconnu en **sema**) descend en `memcpy` /
`memcpy.inline` selon `ArrayBulkMode` (`loops/idiom.rs:63, 212, 272-275`), et le
même fichier porte le chemin `ArrayMove` → `memmove` (`:29`). L'oracle de taille
unique (`elem_size_bytes`, `array/layout.rs:39`) est verrouillé sema⊆codegen par
`test_element_layout_matches_sema_storage_size_bytes` (`fill.rs:213`).

La faille se situe sur les **constructions littérales** de tuples et de structs,
qui restent en store-par-champ même quand tous les éléments sont des constantes
compile-time — là où clang/rustc émettent une globale constante + `memcpy`.

---

## Findings

### [S2] — Littéral tuple/struct tout-constant : store par champ au lieu d'un agrégat constant
**`aggregates/tuple.rs:11-27` ; `mem/struct_init.rs:12-34`**

Le tableau est traité : `array_init` (`aggregates/array/init.rs:31`) tente
`try_const_array` (`:58`, défini `:94`) et, quand tous les éléments sont des
constantes, **retourne un `ArrayValue` constant unique** — zéro alloca, zéro
store, zéro load. Ce n'est pas une globale `private constant` + `memcpy` mais un
agrégat constant SSA, ce qui est strictement mieux pour les tailles courantes ;
le repli non-const reste alloca (`:62`) + store par élément (`:74`) + `load`
agrégé (`:81`). La couverture est limitée aux éléments **entiers et
flottants** : `try_const_array` rend `None` pour un élément struct ou vecteur
(`:94-105`).

`aggregates/tuple.rs` n'a **aucun** fold : `tuple_init` (`:11`) alloca (`:17`),
`struct_gep` + `store` par champ (`:23-24`), `load` agrégé (`:27`). Idem pour le
littéral de struct : `mem/struct_init.rs:12` alloca (`:18`), `emit_memset_zero`
(`:22`), GEP+store par champ (`:30-31`), `load` agrégé (`:34`).

- **Problème.** Pour un grand littéral constant de struct/tuple (table de
  lookup, masque), l'IR contient N stores. `sroa`/`instcombine` peut re-agréger
  les petits cas, mais un littéral large reste une avalanche de stores que le
  backend ne recombine pas toujours — clang matérialise une `@__const` et un
  `llvm.memcpy` unique. Le cas tableau à éléments agrégés retombe dans le même
  trou, `try_const_array` ne le couvrant pas.
- **Pourquoi.** N stores = N µops + pression I-cache à l'init ; la forme
  agrégat-constant / globale+memcpy est O(1) instruction et vectorisable par le
  backend.
- **Correction.** Étendre le patron `try_const_array` à `tuple_init` et
  `struct_init` (`const_named_struct` sur des champs tous constants), et aux
  éléments agrégés du tableau. Aucun fait sema neuf : la constance est décidable
  sur les valeurs LLVM déjà lowerées, comme `try_const_array` le fait.
- **Réf.** `array/init.rs:58, 94-105` (le patron correct) ;
  `aggregates/tuple.rs:11-27`, `mem/struct_init.rs:12-34` (les sites ouverts).

### [S4] — Copie de struct par valeur : déjà un load/store agrégé, pas une boucle de champs
**`assignment/assign.rs:21-55` ; `mem/struct_init.rs:34`**

Une affectation `a = b` où `b` est un struct par valeur se termine en **un seul**
`cg.typed_store(ptr, stored, target_ty)` (`assign.rs:55`), soit un `store %T`
plat avec TBAA (`ctx/llvm_helpers.rs:187, 194`). Le RHS arrive comme une valeur
SSA agrégée unique — le `load` agrégé de `mem/struct_init.rs:34` pour un
littéral, un `load` de local sinon. La forme émise est donc `load %T` + `store
%T`, pas une boucle de GEP/store.

- **Constat.** Pas de gap sur la *copie* : c'est déjà la forme que le backend
  abaisse en `memcpy` quand elle en vaut la peine. Le store-par-champ ne subsiste
  qu'à la **construction** du littéral (couvert par [S2] ci-dessus), et SROA est
  ce qui doit scalariser le `load`/`store` agrégé quand c'est préférable.
- **Réf.** `assignment/assign.rs:21-55`, `ctx/llvm_helpers.rs:187-194`,
  `mem/struct_init.rs:30-34`.

### [S3] — Alignement de `memcpy` Share/Own plafonné à l'align du type
**`alloc/transitions.rs:94-95, 163-164`**

Les transitions passent `align` = alignement naturel du type `T` pour src **et**
dst. Un slot heap refcompté / une alloca sur-alignée pourrait offrir un align
supérieur (permettant au backend d'élargir en stores vectoriels), non communiqué.

- **Problème.** `memcpy align 4` sur un buffer réellement aligné 16 empêche
  l'élargissement en stores 128 bits. Gain marginal hors gros `T`.
- **Correction.** Propager l'alignement réel de l'allocation (connu au site
  d'alloc) plutôt que l'align ABI du type. **(à confirmer)** l'écart existe pour
  les tiers heap.
- **Réf.** `alloc/transitions.rs:91-95` (le commentaire qui invoque
  « les allocateurs sur-alignent » sans lire l'alignement d'allocation),
  `:163-164`.

### [S4] — `memset.inline` vs `memset` : seuil correct, alignement agrégat à 1
**`aggregates/array/layout.rs:20, 60, 68`**

Pour un `elem_ty` agrégat, `elem_size_bytes` rend `None` (`layout.rs:52-55`),
donc `align_for_size` (`:60`) retombe sur `AGGREGATE_ALLOC_ALIGN = 1` (`:20`) et
`elem_align_bytes` (`:68`) propage ce `1` jusqu'au `memset` (`fill.rs:74`) et au
copy-range (`loops/idiom.rs:253`), privant LLVM de l'info d'alignement. Correct
par prudence (l'agrégat peut être sous-aligné), mais LLVM ne peut alors élargir
que s'il prouve la provenance.

- **Correction.** Observation ; l'alignement de l'alloca `[N x elem]` est en fait
  connu ≥ align(elem). Le passer plutôt que 1. Marginal.
- **Réf.** `aggregates/array/layout.rs:20, 39-55, 60-68`.

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Fait sema |
|---|---|---|---|---|---|
| 1 | S2 (L pour gros littéraux) | `aggregates/tuple.rs:11-27`, `mem/struct_init.rs:12-34` | littéral tuple/struct tout-const en N stores | étendre `try_const_array` à `const_named_struct` | aucun (constance lue sur les valeurs LLVM) |
| 2 | S3 (M) | `alloc/transitions.rs:94-95,163-164` | align memcpy = align type, pas de l'alloca | propager l'align réel | align d'alloc (connu) |
| 3 | S4 (L) | `aggregates/array/layout.rs:20,60` | align agrégat = 1 pour memset | passer l'align de l'alloca | — |
| 4 | S4 (—) | `assignment/assign.rs:55` | copie struct = `load`/`store` agrégé | rien (pas de gap) | — |

**Verdict.** Le sous-système **remplissage** (memset/memcpy pilotés par le byte
sema, const-fold de la taille, seuil inline) est un modèle du contrat « sema
décide, codegen lit » — ne pas y toucher, et le tableau littéral tout-constant a
depuis rejoint le bon côté (`try_const_array` rend un agrégat constant SSA). La
perte résiduelle est [S2] restreint aux **tuples et structs**, plus les tableaux
d'éléments agrégés que `try_const_array` refuse : matérialisés par une avalanche
de stores, coûteux sur les grandes tables, et le patron correct est déjà écrit
juste à côté. Les autres findings sont des raffinages d'alignement à gain
marginal.
