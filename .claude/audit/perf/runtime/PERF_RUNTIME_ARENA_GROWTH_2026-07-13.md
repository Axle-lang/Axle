# Perf runtime — Arène : croissance & géométrie des chunks

**Date:** 2026-07-13
**Lens:** perf — géométrie de croissance de l'arène (taille de chunk, facteur de croissance, alignement, réutilisation freelist)

Lentille **neuve** vs `sprint-11/PERF_RUNTIME_ALLOCATOR` (qui couvrait l'inlining du fast-path bump, le chemin legacy `axle_arena_allocate`, le poolage des big-allocs et le triple `with_state` de `reset_to_mark`). Ici on ne regarde **que** la *géométrie* : la taille fixe des chunks, l'absence de facteur de croissance, le sur-alignement systématique, la fragmentation au raccord de chunk et le plafond de la freelist. Lecture seule, aucune édition, aucun `bench` exécuté — chiffres `(à confirmer)`. Fichier : `crates/4-runtime/axle_runtime/src/mem/arena.rs`.

---

## Résumé

L'arène a une géométrie **plate et non adaptative** : tout chunk fait exactement `CHUNK_SIZE = 64 KiB` (`arena.rs:91`), toute allocation est arrondie à `ALIGN = 16` (`arena.rs:100`), la freelist retient au plus 8 chunks (`MAX_FREELIST_CHUNKS`, `arena.rs:108`). Ce choix protège la simplicité du fast-path inliné (un masque constant, un cap constant) — c'est délibéré et sain pour le cas dominant. Les coûts n'apparaissent qu'aux **deux extrêmes** : les scopes qui dépassent 64 KiB paient une cascade de `malloc` 64 KiB **sans doublement géométrique** (chaque débordement = un chunk neuf + un tour de slow-path), et les allocations menues (`i8`, `bool`, petits structs) gaspillent jusqu'à 15 octets d'alignement chacune. Aucun de ces coûts n'est un bug ; ce sont des arbitrages de granularité qui deviennent visibles sur des workloads arène-lourds atypiques.

| Sévérité | Sujet |
|---|---|
| S2 | Pas de croissance géométrique des chunks : un scope > 64 KiB fait N `malloc` de 64 KiB en cascade, sans agrandir la taille de chunk |
| S3 | Fragmentation au raccord de chunk : le tail inutilisé du chunk actif (jusqu'à ~64 KiB) est abandonné dès qu'une requête n'y tient plus |
| S3 | `ALIGN = 16` inconditionnel : chaque petite allocation (`i8`/`bool`) arrondie à 16 octets → fragmentation interne pure |
| S3 | Freelist capée à 8 chunks : un scope à > 8 chunks vivants ré-alloué à chaque itération d'une boucle `arena { … } reset` |
| S4 | `align_up` : la garde `saturating_add` a été remplacée par un `+` nu, justifié par une borne `CHUNK_SIZE` tenue à chaque site d'appel |

---

## Findings

### [S2] — arena.rs:91,428-490 — pas de facteur de croissance ; cascade de chunks 64 KiB

**Problème.** `CHUNK_SIZE` est une constante figée (`arena.rs:91`). Quand un scope arène a besoin de plus de 64 KiB de vif simultané, il ne « grandit » jamais la géométrie : chaque fois que le bump cursor déborde le chunk actif, `axle_arena_alloc_slow` (`arena.rs:428`) **pop un chunk de la freelist ou `alloc` un chunk neuf** au `CHUNK_LAYOUT` figé (`arena.rs:135`, sélection `:462-468`) — toujours la même taille. Un scope qui alloue 512 KiB de petits objets fait donc ~8 tours de slow-path, 8 `malloc` de 64 KiB, 8 `Vec::push` dans `chunks`. Les allocateurs à croissance géométrique (le `Vec` de Rust, la plupart des bump-arenas type `bumpalo`) **doublent la taille du bloc** à chaque expansion, ramenant le nombre de `malloc` de O(taille/64 KiB) à O(log taille). Ici la géométrie plate rend le nombre de syscalls d'allocation **linéaire** en la taille du working-set du scope.

**Pourquoi ça coûte.** Chaque tour de slow-path n'est pas gratuit : `with_state` (accès TLS + closure), `freelist.pop()` ou `ArenaChunk::new()` (`alloc` système), `chunks.push` (possible réallocation du `Vec` de chunks). Sur un scope arène qui construit un gros graphe request-scoped (le cas d'usage cible de l'arène, cf. `memory/tiers/arena.md`), c'est un coût O(N) là où O(log N) suffirait. Le fast-path inliné, lui, reste rapide **à l'intérieur** d'un chunk — le coût est purement aux **frontières** de chunk, dont la fréquence est fixée par la taille plate.

**Correction.** Introduire une croissance géométrique de la taille de chunk : le slow-path alloue un chunk de `max(CHUNK_SIZE, prochaine_puissance_2(nb_chunks_actifs) * CHUNK_SIZE)` (capé). Attention — cela touche le contrat du fast-path inliné : `@axle_arena_chunk_end` est un **cap en octets, un offset et non une adresse** (doc `arena.rs:18-21`), et le fast-path compare offset-vs-offset — `new_cur <= end` où `end` vaut aujourd'hui la constante `CHUNK_SIZE` (doc `arena.rs:30-35`), le pointeur n'étant formé qu'ensuite par `base + aligned`. Le global est bien *chargé* et non inliné en constante, donc un `end` variable ne change pas l'IR émis. Le point dur est ailleurs : `axle_arena_mark` (`arena.rs:661`) encode le cursor sur 32 bits (`ARENA_MARK_CURSOR_MASK`, packing `:682-686`) mais **pas** la taille du chunk actif, et le slow-path comme `reset_to_mark` écrivent `CHUNK_SIZE` en dur dans `*out_end` (`arena.rs:488`, `:921`) — ce qui casserait avec des chunks de tailles variables. La géométrie variable exige donc de stocker la taille de chunk survivant (lue depuis `chunks.last()`) plutôt que la constante. C'est un fix **runtime local** (aucune décision sema), mais non trivial — à ne faire que si un `bench` arène-lourd exhibe la cascade. `(à confirmer par bench)`.

**Réf.** `arena.rs:91` (`CHUNK_SIZE`), `:135` (`CHUNK_LAYOUT`), `:428-490` (slow-path, un chunk fixe par débordement), `:661,682-686` (`axle_arena_mark`, sans taille de chunk), `:488` et `:921` (`CHUNK_SIZE` écrit en dur dans `*out_end` — l'obstacle à la géométrie variable ; le doc-comment `:407-408` qui parle d'un « `chunk_base + CHUNK_SIZE` » est lui-même périmé, la valeur écrite est un offset).

---

### [S3] — arena.rs:462-482 — fragmentation au raccord de chunk (tail abandonné)

**Problème.** Quand le chunk actif n'a plus la place pour la requête courante, le slow-path **n'utilise pas** l'espace résiduel : il alloue/recycle un chunk neuf et sert la requête depuis l'offset 0 de ce chunk neuf (`arena.rs:476-482` : `align_up(0, ALIGN)` puis `base.add(aligned)`). Le tail du chunk précédent — de 1 octet jusqu'à presque `CHUNK_SIZE` — est perdu jusqu'au prochain `reset`. Un scope qui alloue des objets de, disons, 40 KiB : le premier tient (0→40 KiB), le second déborde (40 KiB + 40 KiB > 64 KiB) → chunk neuf, **24 KiB perdus** par raccord. Sur une suite d'allocations proches de la demi-taille de chunk, la fragmentation interne au raccord approche 40 %.

**Pourquoi ça coûte.** C'est une caractéristique inhérente des bump-allocators qui ne fragmentent pas une allocation sur deux chunks (correct — un objet doit être contigu). Le coût est une sur-consommation mémoire (RSS) et, indirectement, davantage de `malloc` de chunks (donc renforce le S2). Ce n'est *pas* un bug — juste le prix de la géométrie plate à granularité 64 KiB : plus la taille des objets approche `CHUNK_SIZE/2`, plus le gaspillage au raccord grimpe.

**Correction.** Deux leviers, tous deux optionnels : (1) une taille de chunk plus grande (couvert par le S2) dilue le gaspillage relatif au raccord ; (2) router les objets « moyens » (proches de `CHUNK_SIZE/2`) vers le chemin big-alloc dédié plutôt que de gâcher un demi-chunk. Aucun des deux n'est justifié sans un profil mémoire qui exhibe le motif. `(à confirmer)`.

**Réf.** `arena.rs:462-482` (chunk neuf servi depuis l'offset 0, tail précédent non réutilisé).

---

### [S3] — arena.rs:100,306-315 — `ALIGN = 16` inconditionnel

**Problème.** Toute allocation arène est arrondie à 16 octets (`arena.rs:100`, appliqué par `align_up` `arena.rs:306-315` et par le masque `~(ALIGN-1)` émis inline par codegen). Un objet d'un octet (`i8`, `bool`, un petit enum) consomme donc 16 octets de curseur ; un `i32` en consomme 16. La fragmentation interne est jusqu'à 15/16 pour les scalaires menus.

**Pourquoi ça coûte.** L'alignement 16 est requis pour les types qui en ont besoin (SIMD `i8x16`, `f64` pairs, `i128`) et pour un ABI uniforme — c'est un choix de simplicité qui garde le fast-path à un seul masque constant. Le verrou avec `axle_common::abi::symbol::ARENA_ALIGN` (`crates/0-base/axle_common/src/abi/symbol.rs:209`) n'est **pas** une constante partagée ni un `const_assert` : `ALIGN` est une const locale (`arena.rs:100`, rationale `:96-99` — `axle_common` n'est qu'une build-dep du runtime) épinglée par le test unitaire `tests::abi_align_matches` (`arena.rs:1197`), avec un recoupement côté commun dans `contract_tests.rs:501-503`. Mais pour un scope qui alloue un déluge de petits scalaires (p. ex. un arbre de nœuds `{tag: i8}`), 15 octets sur 16 sont du remplissage — ce qui accélère l'atteinte de la frontière de chunk (renforce S2) et gonfle le RSS.

**Correction.** Un alignement par-allocation piloté par le type (`align_of<T>`) au lieu du 16 constant serait le fix propre — mais c'est une **décision sema** : le fait « cet objet a besoin d'un alignement de A » doit être stampé sur le HIR et lu par codegen pour émettre le masque `~(A-1)` correct, plutôt que le 16 en dur. Cela déplace le masque d'une constante à un champ. Coût/bénéfice défavorable pour le cas commun (la plupart des objets arène sont des structs ≥ 16 octets), et le fast-path inliné perd sa constante. À documenter comme piste sema, **pas** un patch runtime (CONV-001). `(à confirmer)`.

**Réf.** `arena.rs:100` (`ALIGN`), `:306-315` (`align_up`), `:96-99` + `:1197` (le verrou ABI, par test).

---

### [S3] — arena.rs:108,610-616,861-867 — freelist capée à 8 chunks

**Problème.** `MAX_FREELIST_CHUNKS = 8` (`arena.rs:108`). Un `axle_arena_reset` (`:596`) ou `axle_arena_reset_to_mark` (`:818`) recycle jusqu'à 8 chunks dans la freelist et **dealloc le reste** (`arena.rs:610-616`, `:861-867`). Une boucle `while (…) { arena Foo(); … 700 KiB … reset }` où chaque itération vit sur > 8 chunks (> 512 KiB) rend à la freelist 8 chunks et rend au système (`dealloc`) les autres — puis l'itération suivante les ré-`alloc`. Le pool ne couvre donc que les 512 premiers KiB d'un scope ; au-delà, chaque itération paie `malloc`+`free` sur l'excédent.

**Pourquoi ça coûte.** Le cap est une **protection anti-fuite** délibérée et documentée (`arena.rs:102-108`) : sans elle une boucle pathologique épinglerait une mémoire freelist non bornée. Le prix : un scope arène-lourd (> 512 KiB de vif) en boucle serrée ne recycle pas ses chunks au-delà de 8 et retombe sur l'allocateur système pour l'excédent à chaque tour. 512 KiB est « plenty for realistic arena-heavy workloads » selon le commentaire — vrai pour le cas visé, faux pour un scope qui construit un gros graphe de dizaines de MiB par requête.

**Correction.** Rendre le cap adaptatif (high-water mark : retenir jusqu'au nombre de chunks effectivement utilisés au pic récent, avec un plafond absolu plus haut) recyclerait le working-set complet d'un scope stable sans épingler la mémoire d'un pic ponctuel. Alternativement, exposer le cap via `axle_common::limits` (CONV-007) pour l'ajuster par cible. À conditionner à un bench qui montre la ré-allocation en boucle. `(à confirmer)`.

**Réf.** `arena.rs:102-108` (cap + rationale), `:596,610-616` (`axle_arena_reset`), `:818,861-867` (`axle_arena_reset_to_mark`).

---

### [S4] — arena.rs:306-315 — `align_up` : le `saturating_add` est parti

**Constat.** `align_up` émet aujourd'hui le masque pur `(offset + (align - 1)) & !(align - 1)` (`arena.rs:314`), le même que le fast-path inliné (doc `arena.rs:31`). La garde `saturating_add` contre un offset proche de `usize::MAX` a été remplacée par un **argument de borne** documenté `arena.rs:307-313` : chaque site d'appel garde `offset ≤ CHUNK_SIZE` avant d'y arriver — `legacy_try_alloc` ne stocke dans `legacy_cursor` qu'un `end ≤ CHUNK_SIZE` post-vérifié, et `axle_arena_reset_to_mark` rejette toute mark dont le champ cursor dépasse `CHUNK_SIZE` avant de le réécrire.

C'est le fix que le finding sprint-11 [P2] (`legacy_try_alloc`) traçait. Le chemin legacy `axle_arena_allocate` (`arena.rs:516`) existe toujours et reste hors du bump inliné chaud. Aucune action ici.

**Réf.** `arena.rs:306-315` (masque pur + l'argument de borne), `:516` (le chemin legacy).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 1 | Pas de croissance géométrique (cascade de chunks 64 KiB, arena.rs:91,428-490) |
| S3 | 3 | Tail abandonné au raccord (arena.rs:462-482) ; `ALIGN=16` inconditionnel (arena.rs:100) ; freelist capée à 8 (arena.rs:108) |
| S4 | — | `align_up` : masque pur, garde remplacée par une borne documentée (arena.rs:306-315) |

**Verdict.** La géométrie de l'arène est **plate par conception**, et c'est le bon défaut : elle garde le fast-path inliné à un masque et un cap constants — l'avantage structurel d'Axle. Aucun finding n'est un bug ; tous sont des arbitrages de granularité qui ne mordent qu'aux extrêmes (scopes ≫ 64 KiB ou déluge de scalaires ≪ 16 octets). Le seul levier à impact potentiel réel est **S2 (croissance géométrique)**, mais il est bloqué par l'encodage de `axle_arena_mark` qui ne porte pas la taille de chunk, et par les deux écritures en dur de `CHUNK_SIZE` dans `*out_end` — un fix non trivial à ne lancer qu'après un bench arène-lourd le prouvant. Tout le reste (alignement, freelist, raccord) relève de l'orientation, à ne toucher que sur mesure. **Rien à corriger sans profil ; à protéger : la constance du fast-path, la sémantique offset-et-non-adresse de `@axle_arena_chunk_end` (test `test_reset_to_mark_writes_offset_end_not_address`, `arena.rs:1303`), la freelist capée anti-fuite, le verrou `ALIGN`↔`ARENA_ALIGN` (test `abi_align_matches`).**
