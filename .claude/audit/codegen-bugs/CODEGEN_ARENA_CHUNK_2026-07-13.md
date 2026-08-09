# Codegen bugs — Gestion des chunks d'arène (émission)

**Date:** 2026-07-13

**Lens:** Le contrat d'émission de l'arène côté codegen et sa cohérence
avec le runtime : sémantique **offset vs adresse** du curseur / `chunk_end`,
alignement servi par le fast-path inliné, débordement du bump, et le
nesting-UAF (mémoire `arena-owned-graph-promotion`, correctif
`@axle_arena_chunk_end` = offset, pas adresse). Lecture :
`hir_codegen/alloc/arena_inline.rs` + le contrat `axle_runtime/src/arena.rs`.
Consolidation seule. `file:line` réels ; hypothèses **(à confirmer)**.

Sprint-11 (`CODEGEN_ALLOC_HEAP_STACK_ARENA`) a couvert l'OOM arène non
polée (S2-001), le plafond d'alignement 16 (S2-002), et l'addition
`aligned+size` non checkée dans `emit_bump_check` (S3-003). On ne les
ré-instruit pas — on précise la **surface de nidification** et les canaux
de drift codegen↔runtime restants.

---

## Résumé

Le nesting-UAF historique est **corrigé et verrouillé par test** :
`@axle_arena_chunk_end` est bien un **cap d'offset** (`CHUNK_SIZE`), pas
une adresse — le fast-path compare l'offset `new_cur` à `end` et forme le
pointeur `base + aligned` (arena_inline.rs:22-42, 262-265, 310-317). Le
runtime écrit `CHUNK_SIZE` (arena.rs:424, 736) et le test
`test_reset_to_mark_writes_offset_end_not_address` (arena.rs:1035-1053)
prévient la régression. Le rewind à mark clamp les compteurs
(arena.rs:671-672), sature `align_up` (arena.rs:281-287), et rejette un
curseur > `CHUNK_SIZE` (arena.rs:658-660). Le mark porte le **curseur
inliné**, pas le `legacy_cursor` (arena.rs:594, test lignes 966-986). La
séparation des deux curseurs (fast-path inliné vs `legacy_cursor`
per-chunk) est cohérente et testée.

Il reste **une surface codegen** : le fast-path inliné est émis par
`emit_arena_alloc` sans garde d'overflow sur `aligned + size` et **sans
poll d'exception après le slow-path** (une OOM big-alloc lève
`IllegalStateException` et rend null, mais le site inliné n'est pas un
appel de fonction utilisateur → pas de `post_call_check`). Ces deux points
recoupent sprint-11 S3-003 et S2-001. Le seul reproche **neuf** est
l'invariant single-module-per-binary (arena_inline.rs:79-87) : une future
compilation multi-TU désynchroniserait le pool de chunks du curseur.

Comptes : **0 S1**, **1 S2 (recoupe S2-001, précisé nidification)**,
**2 S3**, **1 note d'invariant**.

---

## Findings

### [S2 — recoupe sprint-11 S2-001, précision] arena_inline.rs:330-354 — le slow-path n'est jamais suivi d'un poll : une OOM d'arène écrit dans `null`
`emit_slow_path` appelle `axle_arena_alloc_slow` (arena_inline.rs:338-347)
et `expect_ptr` le résultat (ligne 348-351). Or côté runtime, un big-alloc
en OOM lève `IllegalStateException` **et retourne `null`** (arena.rs:317-
339, `big_alloc`) ; de même un chunk OOM via `ArenaAlloc::Oom` /
`finish()` (arena.rs:300-315). Le pointeur null remonte dans le `phi`
(arena_inline.rs:359-374), et le pipeline poursuit avec le zéro-init +
les stores du constructeur **sur ce null** — segfault au lieu de
l'exception catchable, car le site inliné n'émet **aucun**
`emit_post_call_unwind_check` (celui-ci n'est posé que par `lower_llvm_call`
pour les appels utilisateur, cf. post_call_check.rs:14-19).

Sous **nidification d'allocations** (graphe possédé promu en arène via
`ctor_inline`, cf. mémoire), la première allocation enfant qui OOM
enchaîne les stores de champs sur le null → corruption immédiate. La
sémantique attendue (arena.rs:295-314) est bien « lever
`IllegalStateException` + rendre null », mais codegen ne convertit jamais
ce null armé en unwind.

**FIX** (aligné sprint-11) : après le slow-path, poller `axle_has_exception`
(ou tester `phi != null`) et router vers le chemin d'unwind, pour que
l'OOM arène soit rattrapable comme le contrat runtime le promet.

### [S3 — recoupe S3-003, précision nidification] arena_inline.rs:247-253 — `aligned + size` du bump non gardé
`emit_bump_check` calcule `cur_plus = cur + (ALIGN-1)`, `aligned =
cur_plus & ~(ALIGN-1)`, `new_cur = aligned + size_const` en `int_add` nus
(arena_inline.rs:247-253), sans `nuw` ni garde. `cur` est borné par
`CHUNK_SIZE` (offset), `size_const` est un `sizeof(T)` compile-time — donc
non atteignable pour un T normal. Mais sous nidification d'un graphe
possédé, une chaîne d'allocations dans un même chunk fait croître `cur`
jusqu'à `CHUNK_SIZE` ; la somme reste bornée par `CHUNK_SIZE + sizeof(T)`,
loin de l'overflow i64. Latent, comme relevé. Noté à nouveau car le
correctif offset-vs-adresse a rendu ce chemin plus visité (le fast-path
inliné est désormais le seul émis).

**FIX** : `int_add` avec la même discipline que le runtime `align_up`
saturant (arena.rs:281-287), ou une garde `new_cur >= new_cur` implicite.
Non urgent.

### [S3] arena_inline.rs:283-317 — le fast-path sert un alignement ≤ 16 ; un type sur-aligné (SIMD) serait sous-aligné
Le pointeur rendu est `base + aligned` où `aligned` est masqué à
`ARENA_ALIGN = 16` (arena_inline.rs:245-246) et `base` est le début de
chunk, aligné 16 (`CHUNK_LAYOUT`, arena.rs:126-129, `ALIGN = 16`).
L'alignement maximal **garanti** d'un objet d'arène est donc 16. Un
`Vec<f64, 8>` (SIMD 64 octets) ou un struct sur-aligné promu en arène
recevrait un pointeur seulement 16-aligné → `load/store` vectoriel aligné
→ UB/crash. Sprint-11 S2-002 a relevé le plafond 16 pour `heap.rs` /
`arena_inline.rs` « à confirmer reachability » ; l'angle **neuf** est la
reachabilité concrète via un type SIMD arena-résident.

**FIX** : router les types dont `align > ARENA_ALIGN` hors du fast-path 16
(sur-aligner le chunk, ou rejeter l'arène pour eux en sema — CONV-001).
Confirmer **(à confirmer)** qu'aucun `Vec<_,N>` / struct sur-aligné n'atteint
`ArenaAlloc` aujourd'hui.

### [Note d'invariant] arena_inline.rs:79-87 — single-module-per-binary : les globals `internal` désynchroniseraient un binaire multi-TU
Le doc de `arena_globals` (arena_inline.rs:79-87) documente que le kernel
donne aux trois globals (`@axle_arena_cursor` / `_chunk_base` / `_chunk_end`)
un linkage `internal`, donc chaque module Axle posséderait **ses propres**
globals dans un futur mode de compilation multi-TU — désynchronisant le
pool de chunks (partagé côté runtime TLS) du curseur (par-module côté LLVM).
Résultat : un module bumperait un curseur que l'autre ignore → deux
allocations distinctes croiraient posséder le même offset dans le chunk
actif → aliasing / corruption. Pas de bug aujourd'hui (un seul module par
binaire), mais c'est une **falaise de correction** silencieuse à
l'introduction du multi-TU. À ouvrir en suivi comme le doc le demande.

---

## Canaux de drift

- **`ARENA_ALIGN` (codegen) ⟷ `ALIGN` (runtime)** : le masque
  `~(ARENA_ALIGN-1)` est émis en dur dans le fast-path (arena_inline.rs:
  245-246) tandis que le runtime enforce `ALIGN = 16` local (arena.rs:91).
  Le seul pont est le test `abi_align_matches` (arena.rs:937-940), pas un
  const-assert (le runtime ne prend `axle_common` qu'en build-dep). Une
  divergence corromprait **toute** allocation — le pont test-only est la
  seule sentinelle.
- **`CHUNK_SIZE`** : vit **uniquement** dans le runtime (arena.rs:82).
  Codegen ne l'émet jamais (il lit `end` depuis le global), donc pas de
  duplication — chemin propre. Le jour où codegen coderait une taille de
  chunk en dur, la sémantique offset du `fits` casserait. Actuellement OK.
- **Sémantique offset de `chunk_end`** : contrat partagé entre
  `axle_arena_alloc_slow` (arena.rs:424) et `axle_arena_reset_to_mark`
  (arena.rs:725-737) — les deux doivent écrire `CHUNK_SIZE`, jamais une
  adresse. Verrouillé par test ; à ne jamais réintroduire comme adresse.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S2-001 | 🟠 (recoupe) | arena_inline.rs:338-351 | OOM arène (null armé) non polée → store sur null | poll après slow-path, router vers unwind |
| S3-001 | 🟡 (recoupe) | arena_inline.rs:247-253 | bump `aligned+size` non gardé (latent) | `int_add` saturant/gardé |
| S3-002 | 🟡 (à confirmer) | arena_inline.rs:245-317 | alignement servi ≤ 16 ; SIMD/sur-aligné sous-aligné | router `align>16` hors fast-path |
| Note | — | arena_inline.rs:79-87 | globals `internal` → désync multi-TU | suivi avant multi-TU |

**Verdict de la passe : APPROVED (avec réserves).** La gestion des chunks
proprement dite — offset vs adresse, nidification, rewind clampé,
séparation curseur inliné / legacy — est **saine et testée**, le
nesting-UAF est fermé. Les deux réserves mémoire (OOM non polée S2-001,
alignement SIMD) recoupent sprint-11 ; le seul point neuf est l'invariant
single-module, latent mais tranchant à l'arrivée du multi-TU.
