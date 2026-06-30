# Contrat sema↔codegen — Idiomes boucle/vecteur

**Date:** 2026-06-29
**Lens:** Contrat des stamps LOOP UNROLL / VECTORIZE / ARRAY IDIOM. Sema
stampe les facteurs d'unroll, les plans de vectorisation et les idiomes
memset/memcpy reconnus ; codegen lit ces champs pour émettre la metadata
`!llvm.loop`, les ops vectorielles et `@llvm.memset` / `@llvm.memcpy`.
On audite que (1) chaque idiome/plan stampé a un consommateur codegen,
(2) la garde de bornes dont dépend l'idiome est bien émise, et (3) codegen
ne reconnaît jamais l'idiome lui-même (c'est le travail de sema). Focus :
memcpy sur opérandes potentiellement chevauchants, bornes source des
vecteurs, et la borne *inférieure* `lo` des plages réécrites.

---

## Résumé

Le contrat est globalement respecté côté **reconnaissance** : codegen ne
reconnaît aucun idiome (CONV-001/002 OK), il lit `fill_byte`, `lower_mode`,
`range`, `unroll_directive`, `signedness` directement sur le HIR ; le
dispatcher `loops/mod.rs` route `ArrayFill` / `ArrayCopy` vers
`idiom.rs` sans `match &kind` parasite. La passe `auto_vectorize` réécrit
en HIR pur (VectorBuiltin Load/Store + ArithBinary) — codegen n'apprend
rien de neuf, conformément à la doc.

Le contrat est **troué côté garde de bornes**. Deux asymétries dominent :

1. **`array_idioms` ne possède aucun équivalent de
   `dst_bounds_proven_safe`.** La passe réécrit `for i of lo..hi { dst[i]
   = … }` en `ArrayFill`/`ArrayCopy` dès que la *forme* du corps matche
   (+ preuve d'aliasing pour copy), **sans jamais prouver que la plage
   `[lo, hi)` tient dans le buffer `dst`**. L'idiome remplace alors un
   store scalaire (potentiellement gardé par `axle_panic_oob`) par un
   `memset`/`memcpy` **non gardé**. Si le store scalaire d'origine était
   gardé, la garde OOB disparaît silencieusement → écriture hors-bornes
   (S1, à confirmer selon le bounds-policy du receiver).

2. **Aucune des deux passes ne prouve `lo ≥ 0`.** Le clamp codegen
   (`clamp_count_nonneg`, idiom.rs:249) ne protège que la *longueur*
   (`count`), jamais l'*offset de départ* `lo * elem_size`
   (idiom.rs:232-235). Une plage à borne basse négative atteignant
   l'idiome ou `auto_vectorize` produit un GEP / une vector-store avant
   le début du buffer (S2).

Côté metadata : la réduction de `LoopUnrollDirective::Scatter` en
`VectorizeHint::Disable` (loops/mod.rs:277) **sous-émet** — la moitié
`unroll.disable` promise par la sémantique `Scatter` n'est jamais émise
(S3). La largeur `@vectorize(width: N)` n'est pas vérifiée power-of-two
en sema (S3).

Compteurs : **S1 = 1**, **S2 = 1**, **S3 = 3**, **S4 = 3**.

---

## Matrice de couverture

| Stamp sema | Champ HIR | Consommateur codegen | Garde émise ? |
|---|---|---|---|
| Idiome fill | `HirArrayFillStmt { dst, range, elem_ty, value, fill_byte:u8 }` (`stmt/payloads.rs:159-181`) | `loops/idiom.rs::lower_array_fill` → `@llvm.memset` | **borne sup. NON prouvée** (pas de gate buffer-count) ; reversed-range cand via clamp **codegen** ; `lo<0` **non clampé** |
| Idiome copy | `HirArrayCopyStmt { dst, src, range, elem_ty, lower_mode }` (`stmt/payloads.rs:183-202`) | `loops/idiom.rs::lower_array_copy` → memcpy | distinctness prouvée en sema (`AliasMap`) ; backstop SSA `is_same_buffer` (idiom.rs:96) ; **borne sup./inf. NON prouvée** |
| Mode memcpy | `ArrayBulkMode::Inline{bytes:u32}` / `RuntimeIntrinsic` (`stmt/payloads.rs:204-216`) | `Inline` → `optimization/intrinsics/memcpy_inline.rs::emit_memcpy_inline` ; `RuntimeIntrinsic` → `build_memcpy` | `bytes ≤ MEMCPY_INLINE_MAX_BYTES=64` (`limits.rs:42`) décidé en sema (`pick_bulk_mode`) |
| Reversed range | (implicite : `range.lo`/`range.hi`) | `compute_byte_extent` (idiom.rs:172-241) | clamp **codegen** `select count s≥0` ; sema `pick_bulk_mode` rejette reversed *littéral* → `RuntimeIntrinsic` |
| Unroll/vectorize | `LoopUnrollDirective` (Inherit/Source/Disable/Boost/Scatter) (`stmt/loop_unroll.rs:14-40`) | `loops/mod.rs::vectorize_hint_from_directive` (268-279) → `metadata::attach_loop_metadata` | exhaustif, sans `_` ; **Scatter sous-émis** (voir F-04) |
| Hint vectorize | `VectorizeHint` (Enable/Disable/Width/Unroll/UnrollDisable) (`common/vectorize.rs:16-49`) | `metadata.rs::attach_loop_metadata` (42-88) | metadata seule (LLVM décide) ; width **non power-of-two-checked** |
| Plan auto-vectorize | réécriture HIR : `VectorBuiltin{Load,Store}` + `ArithBinary` Vec | `vector_builtins/memory.rs` (Load/Store, `BoundsCheckPolicy::Elided`) ; `vector_builtins/mod.rs` dispatch | `dst_bounds_proven_safe` (borne **sup.** uniquement) en sema ; **borne inf. NON prouvée** |
| Signedness plage | `RangeSignedness::{BothNonNeg,MixedSigned}` (`expr/signedness.rs:37-48`) | `loops/range.rs::emit_range_compare` (252-257) ULT/ULE vs SLT/SLE | OK — `BothNonNeg` ⇒ prédicat non signé sûr |
| SimdCapabilities | `AnalyzeOptions::simd_capabilities` → E0292 (`error::msg::simd`) | width émise telle quelle dans `i32_property` | gate host en sema (annotation `@vectorize(width)`) ; **pas dans `auto_vectorize`** (lane = `SIMD_BASELINE_LANE_BITS/elem.bits()`) |

---

## Findings

### F-01 — [S1] `array_idioms` ne prouve pas la borne supérieure dans le buffer ; le memset/memcpy non gardé peut écraser hors-bornes (à confirmer)

`try_rewrite_for_of` (`hir_passes/array_idioms/mod.rs:192-273`) émet
`ArrayFill` / `ArrayCopy` dès que :
- le corps est un unique `dst[i] = value` (`single_index_assign`, l:212) ;
- `i` est l'induction (l:217) ;
- `receiver.ty.is_pointer_like()` (l:220) ;
- pour fill : `extract_fill_byte` réussit (l:225) ;
- pour copy : types égaux + `receivers_provably_distinct` (l:246-256).

**Aucune de ces conditions ne prouve que `hi ≤ buf_count(dst)`.** La doc du
payload (`stmt/payloads.rs:159-181`) liste les garanties du synthétiseur
(pointer-like, byte-replicable, bornes hoistables) — la borne dans le
buffer n'y figure pas.

Comparer avec `auto_vectorize` qui, lui, **exige** cette preuve avant de
réécrire :

```
hir_passes/auto_vectorize/mod.rs : analyze()
    if !dst_bounds_proven_safe(dst, &range.hi, range.inclusive, self.locals) {
        return None;   // laisse la boucle scalaire
    }
```

et dont `vector_builtins/memory.rs` documente explicitement (l:18-30) que
l'élision de la garde *transcrit une précondition vérifiée par sema*.
`array_idioms` n'a pas ce garde-fou : il transcrit un store scalaire —
qui, pour un receiver à `BoundsCheckPolicy` non élidée, portait un
`axle_panic_oob` — en `@llvm.memset`/`@llvm.memcpy` **inconditionnel**. Si
la garde scalaire était vivante, l'idiome la supprime → écriture OOB
silencieuse au lieu d'un trap.

**À confirmer** : selon le `BoundsCheckPolicy` réellement appliqué aux
stores scalaires `dst[i]=…` pour les types `is_pointer_like()` concernés
(`HeapOwned`, `Array{..}`, `Ptr`, …). Si ces accès sont *toujours* élidés
en amont (modèle sans bounds-check), F-01 se réduit à un partage de
responsabilité documenté ; sinon c'est une régression de soundness.
**Fix attendu (sema)** : doter `array_idioms` d'un prédicat
`dst_bounds_proven_safe` jumeau de celui d'`auto_vectorize` (lire
`static_buf_count` / longueur dynamique, comparer à `hi`) avant de
réécrire ; sinon laisser la boucle scalaire (toujours correcte).

---

### F-02 — [S2] Borne basse négative non clampée : offset de départ avant le buffer

`compute_byte_extent` (`loops/idiom.rs:172-241`) :
- chemin const-fold (l:215-231) : n'agit que si `lo_const >= 0 &&
  count_const > 0` ; un `lo` littéral négatif **échoue ce test** et
  retombe sur le chemin dynamique ;
- chemin dynamique (l:232-239) :
  `start_offset_bytes = lo_i64 * elem_size` — **aucun clamp sur `lo`**.

`clamp_count_nonneg` (l:249-266) ne clampe que `count` (la longueur),
jamais l'offset. `offset_buffer` (l:128-149) fait alors un
`build_in_bounds_gep` avec un offset négatif → pointeur avant le début de
l'allocation, suivi d'un `memset`/`memcpy` de `count` éléments → OOB.

Côté sema, `pick_bulk_mode` (`array_idioms/mod.rs:347-382`) calcule
`raw_diff = hi.checked_sub(lo)` et ne rejette que `raw_diff < 0`
(reversed) ; pour `lo = -5, hi = 10` ⇒ `raw_diff = 15 ≥ 0` ⇒
`Inline { bytes = 15 * elem_bytes }`. Donc sema **choisit le mode Inline
pour une plage à borne basse négative**, et codegen offsette de `-5 *
size` puis copie 15 éléments → écriture 5 éléments avant le buffer.

La même faille touche `auto_vectorize` : `dst_bounds_proven_safe`
(mod.rs:331-368, rapporté) ne lit que `hi`, jamais `lo ≥ 0` ; une plage
littérale `-3..100` se vectorise et la `VectorStore`/`VectorLoad` à
`iv = lo = -3` lit/écrit l'indice −3 (Elided, donc sans trap).

**À confirmer** : qu'une plage à `lo` négatif soit *atteignable* (sema
peut rejeter l'indexation littérale négative en amont). Si oui, F-02 est
théorique ; sinon c'est une UB réelle. **Fix attendu (sema)** : intégrer
`lo ≥ 0` (ou `lo` prouvé ≥ 0 via `RangeSignedness::BothNonNeg`) à la garde
des deux passes — c'est le même fait que celui déjà stampé pour le
prédicat de boucle, donc réutilisable.

---

### F-03 — [S3] Le clamp reversed-range vit en codegen, pas en sema (inversion de contrat)

`compute_byte_extent` émet un `select (count s≥ 0), count, 0`
(`clamp_count_nonneg`, idiom.rs:249-266) pour neutraliser une plage
dynamique inversée (`hi < lo`). Le commentaire (l:206-214) l'assume :
« this guards the runtime-bounds path that sema's `array_idioms` does not
gate. »

C'est une décision de correction (clamp d'une longueur) prise par codegen,
là où le contrat veut que sema stampe le fait. `pick_bulk_mode` gère le
cas *littéral* (reversed → `RuntimeIntrinsic`) mais laisse le cas
*dynamique* non gardé, forçant codegen à compenser. La non-réversibilité
de la plage est un fait que sema connaît (ou peut stamper via
`RangeSignedness` / un nouveau témoin) ; le laisser à codegen rouvre la
porte au drift que CONV-001 ferme. **Fix attendu** : stamper en sema un
témoin « plage à longueur prouvée ≥ 0 » et n'émettre le `select` que comme
transcription, ou rejeter l'idiome si la non-réversibilité n'est pas
prouvable.

---

### F-04 — [S3] `LoopUnrollDirective::Scatter` sous-émis : la moitié `unroll.disable` est perdue

`vectorize_hint_from_directive` (`loops/mod.rs:268-279`) :

```
LoopUnrollDirective::Scatter => Some(VectorizeHint::Disable),
```

Or la sémantique stampée de `Scatter` (`stmt/loop_unroll.rs:36-39`) est
explicitement **double** : « `llvm.loop.vectorize.enable = false` +
`unroll.disable` ». Mais `attach_loop_metadata` (`metadata.rs:54`) rend
`VectorizeHint::Disable` en **une seule** propriété
`!{!"llvm.loop.vectorize.enable", i1 false}`. La propriété
`llvm.loop.unroll.disable` n'est **jamais émise**. La boucle de
scatter-strié reste donc éligible à l'unroll côté LLVM, contredisant le
fait stampé.

Cause structurelle : `attach_loop_metadata` prend **un seul**
`VectorizeHint`, et le mapping directive→hint est 1:1, alors que `Width`
(metadata.rs:55-58) prouve que la fonction *sait* émettre deux propriétés.
**Fix attendu** : ajouter un variant `VectorizeHint` (ou un cas dans
`attach_loop_metadata`) émettant les deux propriétés
`[vectorize.enable=false, unroll.disable]`, et y router `Scatter`.

---

### F-05 — [S3] `@vectorize(width: N)` : power-of-two non vérifié en sema

`VectorizeHint::Width(u32)` (`common/vectorize.rs:30-37`) commente : « LLVM
rejects a non-power-of-two width at the loop pass ; we don't sema-check
here. » Le gate host (E0292 via `SimdCapabilities`,
`auto-vectorize.md` §SimdCapabilities) couvre « le host sait-il faire
cette largeur », mais pas « la largeur est-elle une puissance de 2 ».
`attach_loop_metadata` émet la valeur telle quelle (`i32_property`,
metadata.rs:117-127). Si LLVM rejette *durement* une largeur non-pow2, la
faute apparaît tardivement au loop-pass au lieu d'un E0xxx clair ; si LLVM
l'ignore silencieusement, le hint utilisateur est un no-op muet. Dans les
deux cas la garantie « sema décide » est incomplète. **Fix attendu** :
valider `N.is_power_of_two()` en sema avec un diagnostic dédié, ou
documenter explicitement le silence comme intentionnel.

---

### F-06 — [S4] Double calcul de la taille d'élément (sema vs codegen) — canal de drift latent

Pour le mode `Inline { bytes }`, la longueur copiée vient de sema
(`pick_bulk_mode` → `axle_hir::array_fill::storage_byte_size(elem_ty)`),
tandis que l'**offset de départ** est recalculé par codegen via
`array_elem_storage_type(elem_hir).size_of()` et l'`align` via
`array::scalar_byte_size` (idiom.rs:86-93). Deux calculs indépendants de
la taille du même élément : s'ils divergent (élément non-scalaire,
pointeur, padding), la longueur Inline et le stride d'offset se
contredisent → copie de la mauvaise étendue. Risque faible (les deux sont
pointer-aware) mais c'est un canal de drift au sens CONV-007. **Fix
attendu** : faire passer offset et longueur par la *même* source de taille
(idéalement stamper l'offset/longueur en octets une seule fois en sema, ou
exposer une fonction de taille unique partagée).

---

### F-07 — [S4] `is_same_buffer` ne couvre que l'identité SSA exacte ; le chevauchement partiel repose entièrement sur l'`AliasMap`

`lower_array_copy` rejette le cas `dst == src` au niveau du `PointerValue`
SSA (`is_same_buffer`, idiom.rs:96-101, 151-154). Le chevauchement
**partiel** (deux pointeurs distincts dans la même allocation) n'est pas
détecté ici — il est entièrement délégué à `AliasMap::provably_distinct`
(`array_idioms/alias.rs:77-82`), qui n'émet `ArrayCopy` que si les deux
locals enracinent sur des allocations *fraîches distinctes*
(`Origin::Fresh(id)` différents). C'est sain tant qu'Axle n'a pas de
pointeur d'intérieur aliasant une même allocation fraîche via deux locals
frais. La soundness de l'absence de chevauchement repose donc à 100 % sur
l'exhaustivité conservatrice de `AliasMap` (tout `Unknown` ⇒ alias). À
surveiller si un jour des slices/sous-vues partagent une allocation.
**Fix attendu** : aucun pour l'instant — documenter l'invariant
« pas d'aliasing d'intérieur » comme précondition d'`AliasMap`.

---

### F-08 — [S4] `auto_vectorize` n'interroge pas `SimdCapabilities` (largeur = baseline)

La réécriture sema-driven dérive la largeur de
`SIMD_BASELINE_LANE_BITS / elem.bits()` (auto_vectorize, l:220-223) sans
consulter `SimdCapabilities`. C'est par conception (la baseline SSE2/NEON
est garantie partout, cf. `auto-vectorize.md` §1), mais cela signifie que
l'auto-vectorisation **n'exploite jamais** AVX2/AVX-512 même si le host les
expose — divergence assumée avec le chemin annotation (qui, lui, gate via
E0292). À noter comme dette, pas comme bug : le `remaining.md` liste déjà
« AVX2/512-width selection » comme non couvert. **Fix attendu** : aucun
(roadmap) ; vérifier seulement que la doc reste alignée (CONV-035).

---

## Canaux de drift

1. **Garde de bornes asymétrique entre les deux passes d'idiome.**
   `auto_vectorize` prouve `hi ≤ buf_count` (`dst_bounds_proven_safe`),
   `array_idioms` ne prouve rien. Tout consommateur supposant « l'idiome a
   été prouvé in-bounds comme l'autovec » se trompe. C'est le canal le plus
   dangereux (F-01) : la divergence est *muette* (IR corrompue sans
   diagnostic), exactement le pire cas décrit en CONV-001.

2. **Correction logée dans codegen (`clamp_count_nonneg`,
   `is_same_buffer`).** Deux faits de correction (longueur ≥ 0, pointeurs
   distincts) sont (partiellement) décidés à l'émission. Tant que sema ne
   stampe pas le témoin correspondant, chaque évolution de sema risque de
   désynchroniser ce que codegen croit devoir compenser (F-03, F-07).

3. **Directive → hint non bijective.** `Scatter` (double propriété) écrasé
   en `Disable` (simple propriété) : le fait stampé et la metadata émise
   divergent (F-04). Le risque s'étend à toute future directive nécessitant
   >1 propriété tant qu'`attach_loop_metadata` reste mono-hint.

4. **Tailles d'élément recalculées des deux côtés** pour le même `elem_ty`
   (sema `storage_byte_size` vs codegen `array_elem_storage_type` /
   `scalar_byte_size`) : canal CONV-007 latent (F-06).

5. **Largeur de vectorisation : deux politiques** (baseline figée en
   `auto_vectorize` vs gate `SimdCapabilities`/E0292 sur l'annotation, +
   power-of-two non vérifié). Cohérent mais à documenter pour éviter qu'un
   futur contributeur croie la largeur uniformément validée (F-05, F-08).

---

## Synthèse priorisée

| # | Sev | Titre | Fichier:ligne (preuve) | Fix (côté) |
|---|---|---|---|---|
| F-01 | **S1** | `array_idioms` sans `dst_bounds_proven_safe` → memset/memcpy non gardé peut écraser OOB (à confirmer) | `array_idioms/mod.rs:192-273` vs `auto_vectorize/mod.rs:dst_bounds_proven_safe` | sema : ajouter le gate buffer-count avant réécriture |
| F-02 | **S2** | Borne basse `lo<0` non clampée → GEP/store avant le buffer (idiome + autovec) | `loops/idiom.rs:232-239` (offset non clampé ; clamp count l:249-266) ; `auto_vectorize` gate lit `hi` seul | sema : intégrer `lo ≥ 0` à la garde des deux passes |
| F-03 | S3 | Clamp reversed-range en codegen, pas en sema (inversion CONV-001) | `loops/idiom.rs:206-214,249-266` | sema : stamper témoin longueur ≥ 0 |
| F-04 | S3 | `Scatter` sous-émis — `unroll.disable` perdu | `loops/mod.rs:277` + `metadata.rs:54` | codegen/common : émettre les 2 propriétés |
| F-05 | S3 | `@vectorize(width:N)` power-of-two non vérifié | `common/vectorize.rs:30-37` ; `metadata.rs:117-127` | sema : valider pow2 + diagnostic |
| F-06 | S4 | Double calcul taille élément (sema vs codegen) pour mode Inline | `idiom.rs:86-93` vs `pick_bulk_mode` | SSOT taille élément |
| F-07 | S4 | `is_same_buffer` = identité SSA seule ; overlap partiel délégué à `AliasMap` | `idiom.rs:96-101,151-154` ; `alias.rs:77-82` | documenter invariant no-interior-aliasing |
| F-08 | S4 | `auto_vectorize` ignore `SimdCapabilities` (largeur baseline) | `auto_vectorize` l:220-223 | aucun (roadmap) ; aligner doc |

**Priorité d'action.** F-01 et F-02 d'abord : ce sont les seuls candidats
UB/mémoire et ils partagent le même fix de fond — **stamper en sema, pour
les deux passes d'idiome ET pour `auto_vectorize`, la preuve que la plage
`[lo, hi)` (avec `lo ≥ 0`) tient dans le buffer `dst`** avant toute
réécriture, sinon laisser la boucle scalaire (toujours correcte). Cela
referme aussi F-03 (le clamp redevient une simple transcription, ou
disparaît). F-04 ensuite (régression de perf silencieuse, pas d'UB). F-05
à F-08 sont de la dette/documentation. Aucun de ces fixes ne touche le
contrat de test (`tests/samples/*`) ni les invariants.
