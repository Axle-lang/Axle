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
de `HirLocal`/`HirParameter` (binding.rs:114) posé par sema
(`element_reclaim.rs:87`) et lu côté sema seulement — le site de
consommation E0501 (`ownership/flow/diagnostics.rs:70`) et
`OwnershipFacts::moves_into_container` (`retention.rs:216`, consommé par
`escape/collector/walk.rs:147`, `escape/arena/escape.rs:389` et
`container_acquire.rs:269`) ; codegen ne le lit pas (il ne le construit
qu'en `Default` dans ses fixtures de test), donc aucune décision de move
n'est prise en codegen (CONV-001 tenu). Le reclaim d'un slot déplacé est
un `ReclaimSlot` stampé **avant** le store ; `reclaim_slot::lower` charge
l'ancienne valeur, saute si null, applique la disposition sema-stampée en
réutilisant verbatim les émetteurs per-slot du walk `FreeArray`
(reclaim_slot.rs:58-79) — un seul émetteur, pas de drift.

`assign` **n'émet aucun free** (assign.rs:21-59) : il fait confiance à sema
pour stamper un `ReclaimSlot`/`Drop*` séparé avant le store, et invalide le
heap-ptr cache de l'ancien buffer (assign.rs:298). Bien : un stamp manquant
= fuite, un stamp dupliqué = double-free, mais codegen ne peut ni créer ni
détecter ni l'un ni l'autre — la frontière est nette.

Le point sensible est l'**ordre reclaim-avant-store** : la valeur relâchée
est libérée avant que le RHS ne soit évalué. C'est sûr **aujourd'hui** car
la disposition n'est stampée que pour un RHS `Param(_)` (element_reclaim.rs:
338), qui ne peut lire le slot. Relâcher cette restriction ouvrirait un UAF.

Comptes : **0 S1**, **1 S2**, **2 S3**, **1 note de frontière**.

---

## Findings

### [S3 — latent, gardé par la restriction `Param`] reclaim_slot.rs:29-79 — reclaim-avant-store : UAF si le RHS lit le slot relâché
`ReclaimSlot` est émis **avant** le store (`element_reclaim.rs:410-425`).
`reclaim_slot::lower` charge l'ancien élément (`cg.lower_expr(place)`,
reclaim_slot.rs:43), et pour `FreeString` / `DtorThenFree` le **libère
réellement** (reclaim_slot.rs:62, 74 → `axle_string_free` / `dtor+free`).
Si le RHS du store à venir lisait ce même slot — `self.arr[i] =
transform(self.arr[i])` — la lecture porterait sur de la mémoire déjà
libérée : **use-after-free**.

Ce n'est **pas** atteignable aujourd'hui : `store_disposition`
(element_reclaim.rs:330-357) exige `matches!(value.kind,
HirExprKind::Param(_))` (ligne 338) — le RHS est toujours un paramètre du
mutateur porté, calculé avant l'appel, jamais une expression lisant le
slot. La sûreté du reclaim-avant-store **repose entièrement** sur cette
restriction, non documentée côté codegen.

**FIX** : documenter dans `reclaim_slot.rs` l'invariant « le RHS du store
apparié ne référence jamais le slot relâché » (garanti par la restriction
`Param`), pour qu'un futur élargissement du rewrite à des RHS-expressions
déclenche une revue de l'ordre reclaim/store plutôt qu'un UAF silencieux.
Alternative robuste : évaluer le RHS avant le reclaim (spill), rendant
l'ordre indépendant de la forme du RHS.

### [S3 — canal de drift] reclaim_slot.rs:41-56 — le null-skip du reclaim dépend du zéro-init du backing (`malloc_array` `zero_data`)
Le null-skip (reclaim_slot.rs:53-56) suppose qu'une cellule jamais écrite
lit `null`. Cet invariant est produit ailleurs : `malloc_array_core_with` ne
zéro-initialise le buffer que si sema stampe `zero_data`
(malloc_array.rs:197-215), stampé par `AllocRouter::zero_data_for`
(alloc_routing/mod.rs:64-84) pour les tableaux à élément possédant.
Si un backing dont les slots sont un jour reclaim-ables n'était **pas**
stampé `zero_data`, le reclaim chargerait de la mémoire **non initialisée**,
la jugerait non-null, et libérerait un pointeur garbage → corruption /
double-free. La sûreté du reclaim est donc couplée au stamp `zero_data` de
l'allocation, à deux endroits distincts.

Le couplage tient aujourd'hui : `zero_data_for` renvoie `true` pour `String`
sans condition et sinon pour tout `ArrayElementCleanup::classify` ≠ `None`,
un sur-ensemble des quatre formes possédantes que `slot_ownership`
(element_reclaim.rs:223-278) reconnaît. Mais ce sont **deux tables
distinctes** : `slot_ownership` est un `match` exhaustif qui casse à la
compilation sur un nouveau `HirType`, `classify` (stmt/mod.rs:122-152) est
une chaîne de `if` qui retombe silencieusement sur `None` — un nouveau type
d'élément possédant sortirait donc du `zero_data` sans rien rougir.

**FIX** : documenter le couplage `ReclaimSlot` ⟷ `malloc_array.zero_data`
(le backing d'un slot reclaim-able **doit** être zéro-initialisé), ou faire
dériver `zero_data_for` et `slot_ownership` de la même table exhaustive.

### [S2] drop_insertion/local_reclaim.rs:64-72 — la réassignation d'un **param** possédé fuit
`local_reclaim::run_scan` ne balaie que `f.locals` : un paramètre `own`
réassigné dans le corps n'a aucun reclaim. `drop_insertion` capture la
valeur *entrante* dans un `const __owned_<nom>` synthétique et la relâche
en sortie de portée ; chaque valeur que le corps écrit ensuite dans le slot
du paramètre reste sans propriétaire.

`fn consume(own buf : i32[]) { buf = malloc<i32>(262144); … }` produit un
corps HIR dont le seul `free_array` porte sur `__owned_buf` — le `malloc`
du corps n'est jamais libéré. Mesure : 200 appels de 1 Mio → 207 Mio de
RSS, contre 2,5 Mio pour le même programme écrit avec un local (que
`local_reclaim` couvre).

Côté codegen la frontière reste nette : `refresh_local_cache_after_store`
invalide bien le heap-ptr cache d'un `Param` réassigné (assign.rs:300-306)
et `assign` n'émet aucun free ; le trou est entièrement en sema.

**FIX** : étendre le scan de `local_reclaim` aux paramètres possédés
(mêmes trois conditions d'éligibilité que pour un local), ou refuser la
réassignation d'un paramètre `own` à la déclaration.

### [Note de frontière] container_move — codegen ne lit jamais l'état de move (CONV-001 tenu)
`container_move: ContainerMove` (binding.rs:114) est consommé côté sema par
le site E0501 et par `OwnershipFacts::moves_into_container`
(`element_reclaim.rs:87` le pose `Consumes`) ; toutes
les occurrences codegen (`functions/mod.rs:323,457`,
`optimization/metadata/branch_weights.rs:285,296`, `stmt/if_stmt.rs:129`,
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
  (reclaim_slot.rs:55) suppose le zéro-init du backing (malloc_array.rs:
  212). Deux stamps sema séparés dont la cohérence n'est vérifiée nulle
  part (S3-002).
- **Reclaim (émetteurs) ⟷ `FreeArray`/`RefcountDec`** : `reclaim_slot::lower`
  réutilise verbatim `emit_free_string_slot` / `emit_refcount_dec_with_drop`
  / `emit_dtor_then_free` / `emit_weak_dec_slot` (reclaim_slot.rs:62-78) —
  bien, un seul émetteur per-disposition, pas de duplication.
  `ArrayElementCleanup` exhaustif (reclaim_slot.rs:59-79, arm `None`
  explicite) : un nouveau variant casse la compilation, pas de skip
  silencieux.
- **`assign` ⟷ reclaim sema** : `assign` n'émet aucun free ; le reclaim est
  toujours un statement sema séparé. Stamp manquant = fuite, dupliqué =
  double-free — indétectable en codegen (Note de frontière).

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S2-001 | 🟠 | drop_insertion/local_reclaim.rs:64-72 | la réassignation d'un **param** possédé n'a aucun reclaim → fuite (207 Mio contre 2,5 Mio pour le même code en local) | étendre le scan aux paramètres possédés |
| S3-001 | 🟡 (latent, gardé) | reclaim_slot.rs:29-79 | reclaim-avant-store = UAF si le RHS lit le slot (bloqué par restriction `Param`) | documenter l'invariant, ou spill le RHS avant reclaim |
| S3-002 | 🟡 | reclaim_slot.rs:55 / malloc_array.rs:212 | null-skip couplé au `zero_data` du backing, deux tables séparées | unifier `zero_data_for` et `slot_ownership` |
| Note | — | binding.rs:114 | codegen ne lit pas `container_move` (CONV-001 tenu) | — (charge en sema) |

**Verdict de la passe : NEEDS WORK.** Le reclaim et le move
respectent la frontière « sema décide, codegen transcrit » : codegen ne
re-dérive aucun état de move, l'émetteur per-disposition est unique et
exhaustif, et `assign` ne libère rien de son propre chef. Les réserves sont
des **couplages inter-stamps** (reclaim/zero_init, ordre reclaim/store)
sûrs aujourd'hui grâce à des restrictions sema non documentées côté
codegen — à matérialiser avant tout élargissement du rewrite.
