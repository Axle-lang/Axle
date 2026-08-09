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
selon le byte `fill_byte` **stampé par sema** sur `ArrayRepeat` (`fill.rs:47`,
CONV-001 respecté — codegen ne re-classifie pas). Il **const-fold**
`count * sizeof(elem)` à l'émission (`fill.rs:90-108`) pour éviter le constexpr
`ptrtoint sizeof` qui pollue l'IR `-O0`, bascule sur `memset.inline` sous
`MEMCPY_INLINE_MAX_BYTES` (`:100`) et passe l'alignement scalaire réel
(`scalar_align_bytes`, `:88`). Les transitions `Share`/`Own` utilisent
`memcpy` avec alignement typé (`transitions.rs:108,164`). Le copy-range idiom
(`arr[lo..hi] = src[lo..hi]`, reconnu en **sema**) descend en `memcpy` /
`memcpy.inline` (`idiom.rs:111-118`). Une table de tailles unique
(`static_size_bytes`) est verrouillée sema⊆codegen par test (`fill.rs:203`).

La faille se situe sur les **constructions littérales** (`[a,b,c]`, tuples,
structs), qui restent en store-par-champ même quand tous les éléments sont des
constantes compile-time — là où clang/rustc émettent une globale constante +
`memcpy`.

---

## Findings

### [S2] — Littéral tableau/tuple tout-constant : store par champ au lieu de constante globale + memcpy
**`aggregates/array/init.rs:34-55` ; `aggregates/tuple.rs`**

`array_init` fait `alloca [N x T]` puis un `store` par élément (`:54`) puis un
`load` de l'agrégat (`:57`). Un `[1, 2, 3, …]` de N constantes émet **N stores**
scalaires — aucun chemin « globale `.rodata` + `memcpy` ».

- **Problème.** Pour un grand littéral constant (`i32[256] = [...]`, table de
  lookup, masque), l'IR contient 256 stores. `sroa`/`instcombine` du spec `-O0`
  peut re-agréger les petits cas, mais un littéral large reste une avalanche de
  stores que le backend ne recombine pas toujours en `memcpy` — clang matérialise
  une `@__const` et un `llvm.memcpy` unique.
- **Pourquoi.** N stores = N µops + pression I-cache à l'init ; la forme
  globale+memcpy est O(1) instruction et vectorisable par le backend.
- **Correction (côté sema).** Sema sait déjà si tous les éléments d'un
  `ArrayInit`/`TupleInit` sont des littéraux const (l'info existe pour
  `const_fold`). Stamper un bit « littéral entièrement constant » (ou synthétiser
  un `ConstAggregate`) ; codegen émet alors une globale `private constant`
  `[N x T]` + `memcpy(alloca, @const, N*sizeof)` (ou renvoie directement le
  pointeur const en lecture seule). Réutilise l'infra `memcpy_inline` existante.
- **Réf.** `init.rs:14-59`, `tuple.rs` ; comparer à `fill.rs:90-108` (déjà
  const-fold côté remplissage).

### [S3] — Copie de struct par valeur : à confirmer boucle de champs vs load/store agrégé
**`assignment/assign.rs:35` (commentaire) ; construction struct**

Une affectation `a = b` où `b` est un struct par valeur, et la construction d'un
struct-littéral, passent par des GEP/store de champ. Un `load`/`store` d'un type
agrégat LLVM entier serait abaissé en `memcpy` par le backend ; le store-par-champ
force la scalarisation.

- **Problème.** Pour un struct large (plusieurs champs), la copie champ-par-champ
  est plus verbeuse que `store %agg` / `memcpy` et dépend de SROA pour recombiner.
- **Pourquoi.** Le backend a un lowering `memcpy` dédié pour les copies d'agrégat
  de taille connue.
- **Correction.** Vérifier le site exact (**à confirmer**) ; si champ-par-champ,
  émettre un `memcpy` typé pour les structs au-delà d'un seuil de champs, sinon
  garder la forme scalaire (meilleure pour 1-2 champs). Le seuil vit dans
  `axle_common::limits` (CONV-007).
- **Réf.** `assignment/assign.rs:30-40`, `aggregates/mod.rs`.

### [S3] — Alignement de `memcpy` Share/Own plafonné à l'align du type
**`alloc/transitions.rs:108, 164`**

Les transitions passent `align` = alignement naturel du type `T` pour src **et**
dst. Un slot heap refcompté / une alloca sur-alignée pourrait offrir un align
supérieur (permettant au backend d'élargir en stores vectoriels), non communiqué.

- **Problème.** `memcpy align 4` sur un buffer réellement aligné 16 empêche
  l'élargissement en stores 128 bits. Gain marginal hors gros `T`.
- **Correction.** Propager l'alignement réel de l'allocation (connu au site
  d'alloc) plutôt que l'align ABI du type. **(à confirmer)** l'écart existe pour
  les tiers heap.
- **Réf.** `transitions.rs:100-165`.

### [S4] — `memset.inline` vs `memset` : seuil correct, alignement agrégat à 1
**`aggregates/array/fill.rs:88, 100`**

Pour un `elem_ty` agrégat, `scalar_align_bytes` retombe à `align 1`
(`fill.rs:86-88`), privant le `memset` de l'info d'alignement. Correct par
prudence (l'agrégat peut être sous-aligné), mais LLVM ne peut alors élargir que
s'il prouve la provenance.

- **Correction.** Observation ; l'alignement de l'alloca `[N x elem]` est en fait
  connu ≥ align(elem). Le passer plutôt que 1. Marginal.
- **Réf.** `fill.rs:82-88`.

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Fait sema |
|---|---|---|---|---|---|
| 1 | S2 (L pour gros littéraux) | `array/init.rs:34-57`, `tuple.rs` | littéral tout-const en N stores, pas de globale+memcpy | émettre `private constant` + `memcpy` | bit « littéral const » (existe pour `const_fold`) |
| 2 | S3 (M) | `assignment/assign.rs`, struct ctor | copie struct par champ (à confirmer) | `memcpy` typé au-delà d'un seuil de champs | seuil `limits` |
| 3 | S3 (M) | `transitions.rs:108,164` | align memcpy = align type, pas de l'alloca | propager l'align réel | align d'alloc (connu) |
| 4 | S4 (L) | `fill.rs:86-88` | align agrégat = 1 pour memset | passer l'align de l'alloca | — |

**Verdict.** Le sous-système **remplissage** (memset/memcpy pilotés par le byte
sema, const-fold de la taille, seuil inline) est un modèle du contrat « sema
décide, codegen lit » — ne pas y toucher. La seule perte structurelle est
[S2] : les littéraux d'agrégat tout-constants sont matérialisés par une
avalanche de stores au lieu d'une globale constante + `memcpy`, coûteux sur les
grandes tables ; le fait « entièrement constant » existe déjà côté `const_fold`,
il ne manque que le canal vers l'émission. Les autres findings sont des raffinages
d'alignement à gain marginal.
