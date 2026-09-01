# Codegen bugs — Gestion des chunks d'arène (émission)

**Date:** 2026-07-13

**Lens:** Le contrat d'émission de l'arène côté codegen et sa cohérence
avec le runtime : sémantique **offset vs adresse** du curseur / `chunk_end`,
alignement servi par le fast-path inliné, débordement du bump, et le
nesting-UAF (mémoire `arena-owned-graph-promotion`, correctif
`@axle_arena_chunk_end` = offset, pas adresse). Lecture :
`hir_codegen/alloc/{arena_inline,arena_alloc}.rs` + le contrat
`crates/4-runtime/axle_runtime/src/mem/arena.rs`.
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
pointeur `base + aligned` (arena_inline.rs:15-19, arena_alloc.rs:139-146,
188-195). Le runtime écrit `CHUNK_SIZE` (arena.rs:488, 921) et le test
`test_reset_to_mark_writes_offset_end_not_address` (arena.rs:1303)
prévient la régression. Le rewind à mark clamp les compteurs
(arena.rs:851-854) et rejette un curseur > `CHUNK_SIZE`
(arena.rs:833-835) ; `align_up` additionne sans saturer, la borne venant
des sites d'appel (arena.rs:306-315). Le mark porte le **curseur
inliné**, pas le `legacy_cursor` (arena.rs:653-661, test lignes 1436). La
séparation des deux curseurs (fast-path inliné vs `legacy_cursor`
per-chunk) est cohérente et testée.

Il reste **une surface codegen** : le fast-path inliné est émis par
`emit_arena_alloc` sans garde d'overflow sur `aligned + size` et **sans
poll d'exception après le slow-path** (une OOM big-alloc lève
`IllegalStateException` et rend null, mais le site inliné n'est pas un
appel de fonction utilisateur → pas de `post_call_check`). Ces deux points
recoupent sprint-11 S3-003 et S2-001. Le seul reproche **neuf** est
l'invariant single-module-per-binary (arena_inline.rs:80-85) : une future
compilation multi-TU désynchroniserait le pool de chunks du curseur.

Comptes : **1 S1**, **1 S2 (recoupe S2-001, précisé nidification)**,
**1 S3**, **1 note d'invariant**.

---

## Findings

### [S2 — recoupe sprint-11 S2-001, précision] arena_alloc.rs:208-251 — le slow-path n'est jamais suivi d'un poll : une OOM d'arène écrit dans `null`
`emit_slow_path` appelle `axle_arena_alloc_slow` (arena_alloc.rs:225-236)
et `expect_ptr` le résultat (ligne 237-240). Or côté runtime, un big-alloc
en OOM lève `IllegalStateException` **et retourne `null`** (arena.rs:345-
367, `big_alloc`) ; de même un chunk OOM via `ArenaAlloc::Oom` /
`finish()` (arena.rs:328-343, 462-467). Le pointeur null remonte dans le
`phi` (arena_alloc.rs:256-277), et le pipeline poursuit avec le zéro-init +
les stores du constructeur **sur ce null** — segfault au lieu de
l'exception catchable, car le site inliné n'émet **aucun**
`emit_post_call_unwind_check` (celui-ci n'est posé que par `lower_llvm_call`
pour les appels utilisateur, cf. post_call_check.rs:33-35).

Sous **nidification d'allocations** (graphe possédé promu en arène via
`ctor_inline`, cf. mémoire), la première allocation enfant qui OOM
enchaîne les stores de champs sur le null → corruption immédiate. La
sémantique attendue (arena.rs:295-314) est bien « lever
`IllegalStateException` + rendre null », mais codegen ne convertit jamais
ce null armé en unwind.

**FIX** (aligné sprint-11) : après le slow-path, poller `axle_has_exception`
(ou tester `phi != null`) et router vers le chemin d'unwind, pour que
l'OOM arène soit rattrapable comme le contrat runtime le promet.

### [S3 — recoupe S3-003, précision nidification] arena_alloc.rs:129-135 — `aligned + size` du bump non gardé
`emit_bump_check` calcule `cur_plus = cur + (align-1)`, `aligned =
cur_plus & ~(align-1)`, `new_cur = aligned + size_const` en `int_add` nus
(arena_alloc.rs:129-135), sans `nuw` ni garde. `cur` est borné par
`CHUNK_SIZE` (offset), `size_const` est un `sizeof(T)` compile-time — donc
non atteignable pour un T normal. Mais sous nidification d'un graphe
possédé, une chaîne d'allocations dans un même chunk fait croître `cur`
jusqu'à `CHUNK_SIZE` ; la somme reste bornée par `CHUNK_SIZE + sizeof(T)`,
loin de l'overflow i64. Latent, comme relevé. Noté à nouveau car le
correctif offset-vs-adresse a rendu ce chemin plus visité (le fast-path
inliné est désormais le seul émis).

**FIX** : `int_add` marqué `nuw`, ou une garde explicite sur la somme.
Non urgent.

### [S1] arena_alloc.rs:77 — le fast-path sert un alignement ≤ 16 ; un type sur-aligné (SIMD) est sous-aligné
`emit_arena_alloc` borne l'alignement du site à `ARENA_ALIGN = 16`
(`align.clamp(1, symbol::ARENA_ALIGN)`, arena_alloc.rs:77) et `base` est
le début de chunk, aligné 16 (`CHUNK_LAYOUT`, arena.rs:135-138,
`ALIGN = 16`). L'alignement maximal **garanti** d'un objet d'arène est
donc 16. Une classe portant un champ `f64x4` est promue en arène sans
filtre de layout (`escape::arena`, aucun gate sur la taille ni sur
l'alignement) : `heap.rs:227-238` lit `abi_alignment` = 32, le clamp le
ramène à 16, et le store `<4 x double>` conserve `align 32`. Le back-end
sélectionne `vmovaps %ymm0, (%rax)` derrière un `andq $-16, %rax` →
faute d'alignement.

Reproduction : une classe `{ v : f64x4, value : i64 }` allouée dans une
boucle `while` avec alias inter-itération (`prev = cur`) — la forme de
`tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle`.
`-O0` / `-O1` passent, `-O2` / `-O3` segfaultent.

**FIX** : router les types dont `align > ARENA_ALIGN` hors du fast-path 16
(sur-aligner le chunk, ou rejeter l'arène pour eux en sema — CONV-001).

### [Note d'invariant] arena_inline.rs:80-85 — single-module-per-binary : les globals `internal` désynchroniseraient un binaire multi-TU
Le doc de `arena_globals` (arena_inline.rs:80-85) documente que le kernel
donne aux cinq globals (`@axle_arena_cursor` / `_chunk_base` / `_chunk_end`
/ `_chunks_len` / `_bigs_len`) un linkage `internal thread_local`, donc
chaque module Axle posséderait **ses propres**
globals dans un futur mode de compilation multi-TU — désynchronisant le
pool de chunks (partagé côté runtime TLS) du curseur (par-module côté LLVM).
Résultat : un module bumperait un curseur que l'autre ignore → deux
allocations distinctes croiraient posséder le même offset dans le chunk
actif → aliasing / corruption. Pas de bug aujourd'hui (un seul module par
binaire), mais c'est une **falaise de correction** silencieuse à
l'introduction du multi-TU. À ouvrir en suivi comme le doc le demande.

---

## Canaux de drift

- **`ARENA_ALIGN` (codegen) ⟷ `ALIGN` (runtime)** : le fast-path lit
  `symbol::ARENA_ALIGN` (arena_alloc.rs:77) tandis que le runtime enforce
  un `ALIGN = 16` local (arena.rs:100). Le seul pont est le test
  `abi_align_matches` (arena.rs:1196), pas un const-assert (le runtime ne
  prend `axle_common` qu'en build-dep). Une
  divergence corromprait **toute** allocation — le pont test-only est la
  seule sentinelle.
- **`CHUNK_SIZE`** : vit **uniquement** dans le runtime (arena.rs:91).
  Codegen ne l'émet jamais (il lit `end` depuis le global), donc pas de
  duplication — chemin propre. Le jour où codegen coderait une taille de
  chunk en dur, la sémantique offset du `fits` casserait. Actuellement OK.
- **Sémantique offset de `chunk_end`** : contrat partagé entre
  `axle_arena_alloc_slow` (arena.rs:488) et `axle_arena_reset_to_mark`
  (arena.rs:909-922) — les deux doivent écrire `CHUNK_SIZE`, jamais une
  adresse. Verrouillé par test ; à ne jamais réintroduire comme adresse.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S1-001 | 🔴 | arena_alloc.rs:77 | alignement servi ≤ 16 ; une classe à champ `f64x4` en arène segfault à -O2 | router `align>16` hors fast-path |
| S2-001 | 🟠 (recoupe) | arena_alloc.rs:225-240 | OOM arène (null armé) non polée → store sur null | poll après slow-path, router vers unwind |
| S3-001 | 🟡 (recoupe) | arena_alloc.rs:129-135 | bump `aligned+size` non gardé (latent) | `int_add` marqué `nuw` |
| Note | — | arena_inline.rs:80-85 | globals `internal` → désync multi-TU | suivi avant multi-TU |

**Verdict de la passe : REJECTED.** La gestion des chunks
proprement dite — offset vs adresse, nidification, rewind clampé,
séparation curseur inliné / legacy — est **saine et testée**, le
nesting-UAF est fermé. Le bloquant est ailleurs : le plafond
d'alignement 16 est atteignable par un type SIMD arena-résident et
produit un binaire qui faute. L'OOM non polée (S2-001) recoupe
sprint-11 ; l'invariant single-module est latent mais tranchant à
l'arrivée du multi-TU.
