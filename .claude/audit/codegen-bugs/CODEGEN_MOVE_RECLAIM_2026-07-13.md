# Codegen bugs — Reclaim de slot possédé & passage move

**Date:** 2026-07-13

**Lens:** L'émission du reclaim d'un slot possédé à la réassignation
(`HirStmtKind::ReclaimSlot`, le rewrite `local_reclaim` / `field_reclaim`
de sema), l'interaction avec `assign` / `compound`, et le passage **move**
(`container_move`, cf. mémoires `reclaim-on-reassignment`,
`owned-child-tier-follows-container`). Lecture : `mem/reclaim_slot.rs`,
`assignment/assign.rs`, `alloc/{free,array_free}.rs`, `stmt/{cleanup,
drop_enum}.rs`, et le stamp sema
`hir_builder/stdlib_class/instantiate/element_ownership.rs`. Consolidation
seule. `file:line` réels ; hypothèses **(à confirmer)**.

---

## Résumé

La discipline « sema décide, codegen transcrit » est **respectée** :
codegen ne re-dérive jamais l'état de move. `container_move` est un champ
de `HirLocal`/`HirParameter` (binding.rs:72) posé par sema
(`element_ownership.rs:275-278`) et lu **uniquement** par le site de
consommation E0501 en sema ; codegen ne le lit pas (il ne le construit
qu'en `Default` dans ses fixtures de test), donc aucune décision de move
n'est prise en codegen (CONV-001 tenu). Le reclaim d'un slot déplacé est
un `ReclaimSlot` stampé **avant** le store ; `reclaim_slot::lower` charge
l'ancienne valeur, saute si null, applique la disposition sema-stampée en
réutilisant verbatim les émetteurs per-slot du walk `FreeArray`
(reclaim_slot.rs:60-67) — un seul émetteur, pas de drift.

`assign` **n'émet aucun free** (assign.rs:21-47) : il fait confiance à sema
pour stamper un `ReclaimSlot`/`Drop*` séparé avant le store, et invalide le
heap-ptr cache de l'ancien buffer (assign.rs:268). Bien : un stamp manquant
= fuite, un stamp dupliqué = double-free, mais codegen ne peut ni créer ni
détecter ni l'un ni l'autre — la frontière est nette.

Le point sensible est l'**ordre reclaim-avant-store** : la valeur relâchée
est libérée avant que le RHS ne soit évalué. C'est sûr **aujourd'hui** car
la disposition n'est stampée que pour un RHS `Param(_)` (element_ownership.rs:
307), qui ne peut lire le slot. Relâcher cette restriction ouvrirait un UAF.

Comptes : **0 S1**, **0 S2**, **3 S3**, **1 note de frontière**.

---

## Findings

### [S3 — latent, gardé par la restriction `Param`] reclaim_slot.rs:39-67 — reclaim-avant-store : UAF si le RHS lit le slot relâché
`ReclaimSlot` est émis **avant** le store (`element_ownership.rs:245-251`).
`reclaim_slot::lower` charge l'ancien élément (`cg.lower_expr(place)`,
reclaim_slot.rs:42), et pour `FreeString` / `DtorThenFree` le **libère
réellement** (reclaim_slot.rs:64, 66 → `axle_string_free` / `dtor+free`).
Si le RHS du store à venir lisait ce même slot — `self.arr[i] =
transform(self.arr[i])` — la lecture porterait sur de la mémoire déjà
libérée : **use-after-free**.

Ce n'est **pas** atteignable aujourd'hui : `store_disposition`
(element_ownership.rs:299-320) exige `matches!(value.kind,
HirExprKind::Param(_))` (ligne 307) — le RHS est toujours un paramètre du
mutateur porté, calculé avant l'appel, jamais une expression lisant le
slot. La sûreté du reclaim-avant-store **repose entièrement** sur cette
restriction, non documentée côté codegen.

**FIX** : documenter dans `reclaim_slot.rs` l'invariant « le RHS du store
apparié ne référence jamais le slot relâché » (garanti par la restriction
`Param`), pour qu'un futur élargissement du rewrite à des RHS-expressions
déclenche une revue de l'ordre reclaim/store plutôt qu'un UAF silencieux.
Alternative robuste : évaluer le RHS avant le reclaim (spill), rendant
l'ordre indépendant de la forme du RHS.

### [S3 — canal de drift] reclaim_slot.rs:52-58 — le null-skip du reclaim dépend du zéro-init du backing (`malloc_array` `zero_data`)
Le null-skip (reclaim_slot.rs:54-58) suppose qu'une cellule jamais écrite
lit `null`. Cet invariant est produit ailleurs : `malloc_array_core` ne
zéro-initialise le buffer que si sema stampe `zero_data`
(malloc_array.rs:107-110), stampé pour les tableaux à élément possédant.
Si un backing dont les slots sont un jour reclaim-ables n'était **pas**
stampé `zero_data`, le reclaim chargerait de la mémoire **non initialisée**,
la jugerait non-null, et libérerait un pointeur garbage → corruption /
double-free. La sûreté du reclaim est donc couplée au stamp `zero_data` de
l'allocation, à deux endroits distincts.

**FIX** : documenter le couplage `ReclaimSlot` ⟷ `malloc_array.zero_data`
(le backing d'un slot reclaim-able **doit** être zéro-initialisé), ou faire
porter à sema un invariant unique liant les deux stamps. **(à confirmer)**
qu'aucun backing reclaim-able n'échappe au `zero_data`.

### [S3] assign.rs:270-276 — réassignation d'un **param** heap-pointeur : heap-ptr cache invalidé, mais aucun reclaim au site
`refresh_local_cache_after_store` invalide le heap-ptr cache pour un
`Param` réassigné (assign.rs:275). Comme pour un `Local`, le reclaim de
l'ancien buffer d'un param possédé réassigné est un `Drop*`/`ReclaimSlot`
sema distinct, jamais émis par `assign`. Correct **si** sema stampe le
reclaim pour les réassignations de param possédé comme pour les locaux
(mémoire `reclaim-on-reassignment` : corrigé via `field_reclaim` +
`local_reclaim`). Noté car les params possédés-mutables sont un chemin
moins fréquent que les locaux — vérifier que le rewrite les couvre.

**FIX** : **(à confirmer)** que `local_reclaim`/`field_reclaim` couvrent la
réassignation d'un **param** possédé, pas seulement d'un local/champ.

### [Note de frontière] container_move — codegen ne lit jamais l'état de move (CONV-001 tenu)
`container_move: ContainerMove` (binding.rs:72) est consommé par le site
E0501 en sema (`element_ownership.rs:275-278` le pose `Consumes`) ; toutes
les occurrences codegen (`functions/mod.rs:305,390`,
`optimization/metadata/branch_weights.rs:157,167`, `stmt/if_stmt.rs:129`,
et les `tests.rs`) le mettent à `Default::default()` dans des constructions
synthétiques. Codegen **ne décide pas** du move : il lowerise les `Drop*`
que `drop_insertion` a (ou n'a pas) émis en fonction de `container_move`.
Conséquence — la sûreté anti-double-free d'un move repose intégralement sur
sema : si sema pose `container_move = Consumes` **et** émet quand même le
`Drop` de la source, c'est un double-free que codegen ne peut pas voir.
Frontière saine (CONV-001), mais toute la charge de correction est en
amont.

---

## Canaux de drift

- **`ReclaimSlot` ⟷ `malloc_array.zero_data`** : le null-skip du reclaim
  (reclaim_slot.rs:54) suppose le zéro-init du backing (malloc_array.rs:
  107). Deux stamps sema séparés dont la cohérence n'est vérifiée nulle
  part (S3-002).
- **Reclaim (émetteurs) ⟷ `FreeArray`/`RefcountDec`** : `reclaim_slot::lower`
  réutilise verbatim `emit_free_string_slot` / `emit_refcount_dec_with_drop`
  / `emit_dtor_then_free` (reclaim_slot.rs:64-66) — bien, un seul émetteur
  per-disposition, pas de duplication. `ArrayElementCleanup` exhaustif
  (reclaim_slot.rs:61-67, arm `None` explicite) : un nouveau variant casse
  la compilation, pas de skip silencieux.
- **`assign` ⟷ reclaim sema** : `assign` n'émet aucun free ; le reclaim est
  toujours un statement sema séparé. Stamp manquant = fuite, dupliqué =
  double-free — indétectable en codegen (Note de frontière).

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S3-001 | 🟡 (latent, gardé) | reclaim_slot.rs:39-67 | reclaim-avant-store = UAF si le RHS lit le slot (bloqué par restriction `Param`) | documenter l'invariant, ou spill le RHS avant reclaim |
| S3-002 | 🟡 (à confirmer) | reclaim_slot.rs:54 / malloc_array.rs:107 | null-skip couplé au `zero_data` du backing | documenter/unifier le couplage sema |
| S3-003 | 🟡 (à confirmer) | assign.rs:275 | reclaim d'un **param** possédé réassigné couvert ? | confirmer la couverture du rewrite |
| Note | — | binding.rs:72 | codegen ne lit pas `container_move` (CONV-001 tenu) | — (charge en sema) |

**Verdict de la passe : APPROVED (avec réserves).** Le reclaim et le move
respectent la frontière « sema décide, codegen transcrit » : codegen ne
re-dérive aucun état de move, l'émetteur per-disposition est unique et
exhaustif, et `assign` ne libère rien de son propre chef. Les réserves sont
des **couplages inter-stamps** (reclaim/zero_init, ordre reclaim/store)
sûrs aujourd'hui grâce à des restrictions sema non documentées côté
codegen — à matérialiser avant tout élargissement du rewrite.
