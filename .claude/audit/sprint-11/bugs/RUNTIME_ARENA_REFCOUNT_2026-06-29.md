# Bugs — Runtime arène/refcount/mutex

**Date:** 2026-06-29
**Lens:** BUG HUNT mémoire dans le runtime C-ABI (`crates/axle_runtime`) — focalisé sur l'allocateur bump thread-local (`arena.rs`), le refcount atomique `Shared<T>`/`Weak<T>` (`refcount.rs`) et le mutex ré-entrant per-key (`mutex.rs`). Cibles : overflow du bump / arrondi d'alignement, reset libérant de la mémoire vive, overflow de refcount (saturation), ordering atomique inc/dec (data race / free prématuré), poisoning / ré-entrance mutex, overflow d'arithmétique de taille, `panic!`/`unwrap` traversant la frontière C-ABI (UB), null-checks manquants. CONSOLIDATION — lecture seule, aucune édition de code, contrat de test intact.

---

## Statut 2026-07-04

Passe de fix atterrie (HEAD `aa6419df`). Relecture finding par finding :

- **[F1] RÉSOLU** — commit `6361add5`. `axle_weak_upgrade` garde désormais l'overflow : `let Some(next) = cur.checked_add(1) else { std::process::abort() };` (`crates/axle_runtime/src/refcount.rs:338`), alignant la politique saturate-or-abort sur ses deux frères (`axle_refcount_increment`, `axle_shared_downgrade`). Verrouillé par le test re-exec `test_weak_upgrade_overflow_aborts_in_every_build` (`refcount.rs:485`). Corps analytique retiré ci-dessous — la seule incohérence réelle du contrat refcount est fermée.
- **[F2] RÉSIDUEL-latent** — OOM de `ArenaChunk::new` levant `marshal::raise` *depuis l'intérieur* de la closure `with_state`. Non atteignable en pratique (OOM réel uniquement, et sound tant que marshal alloue via `libc::malloc`, pas l'arène) ; conservé comme défense-en-profondeur — l'invariante « leaf-only » du module reste factuellement fausse et se casserait si le marshalling string était un jour routé vers l'arène. Corps conservé.
- **[F3] RÉSIDUEL-latent** — packing `axle_arena_mark` wrappe en release si `chunks.len() > u16::MAX`, borné en aval par le clamp de `reset_to_mark`. Précondition pathologique (>4 GiB de chunks jamais reset). Conservé.
- **[F4] RÉSIDUEL-latent** — `UNLOCKS++` avant les gardes d'erreur : biais de compteur debug uniquement, aucun impact mémoire. Conservé.
- **Note `arena.rs:667`** (`ptr as i64 + size as i64`) — RÉSIDUEL inatteignable (espace user 48 bits), sur-conservateur sans corruption. Conservé.

Aucun finding DIFFÉRÉ. Rapport maintenu ouvert pour les durcissements résiduels F2–F4.

---

## Résumé

Verdict global de la couche : **solide**. Les trois fichiers implémentent fidèlement les modèles de référence :

- `refcount.rs` reproduit exactement la discipline `std::sync::Arc`/`Weak` : `Relaxed` sur l'inc, `Release` sur le dec, `fence(Acquire)` sur le dernier drop, modèle weak avec « strong détient un weak implicite ». Les garde-fous double-free / underflow (`release_weak` → `abort` si `prev == 0`, `axle_refcount_decrement` → `abort` si `prev == 0`) sont présents **et** testés en re-exec (`test_weak_underflow_aborts_in_every_build`).
- `arena.rs` protège l'arithmétique de taille (`layout_for` → `checked_add`, `legacy_try_alloc` → `checked_add`, `align_up` → `saturating_add`), rejette les marks hors-borne (`reset_to_mark` clamp + garde `cursor > CHUNK_SIZE`), borne le freelist (`MAX_FREELIST_CHUNKS`), et garde l'OOM catchable (`IllegalStateException` + null, jamais `abort`/`panic`).
- `mutex.rs` a une ré-entrance correcte (tid monotone jamais recyclé → pas d'alias d'owner), une éviction auto-bornée par les locks **concurrents**, et un ordre de verrous documenté (map puis raw, `raw.unlock` hors du lock map) qui évite l'inversion.

Aucun **S1/S2 atteignable** trouvé : pas de double-free, pas de data-race, pas d'UAF sur les chemins nominaux. Les findings ci-dessous sont des **écarts latents / defense-in-depth** (S3) : une incohérence de saturation entre frères de refcount, une invariante de module inexacte sur le chemin OOM de l'arène, et deux notes informatives (overflow de packing borné en aval, compteur debug biaisé). Tous sont marqués avec leur **atteignabilité réelle** — la plupart exigent des préconditions pathologiques (2³² refs vives, >4 GiB de chunks non-reset).

---

## Findings

### [F1] RÉSOLU (commit `6361add5`) — voir le bloc « Statut 2026-07-04 » en tête.

Le garde `checked_add`-or-`abort` est en place (`refcount.rs:338`) et verrouillé par `test_weak_upgrade_overflow_aborts_in_every_build` (`refcount.rs:485`). Corps analytique retiré.

---

### [F2] (S3 — invariante de module inexacte, latent) L'OOM de `ArenaChunk::new` lève une exception complète *depuis l'intérieur* de la closure `with_state`
**Fichiers :** `crates/axle_runtime/src/arena.rs:131-135` (le `raise`), appelé depuis les closures `with_state` à `arena.rs:357` (`axle_arena_alloc_slow`) et `arena.rs:429` (`axle_arena_allocate`).

`ArenaChunk::new()` sur OOM fait :
```rust
crate::marshal::raise(axle_common::lang::exception_name::ILLEGAL_STATE,
                      "arena: out of memory allocating chunk");
```
Or `new()` est invoqué **à l'intérieur** de `with_state(|state| { … ArenaChunk::new() … })`, c.-à-d. pendant que le `&mut ArenaState` est emprunté de façon exclusive.

La doc du module (`arena.rs:219-225`) affirme l'invariante de soundness :
> « Every closure body in this file is strictly leaf-only: it only reads / writes the state fields and **calls helpers (`ArenaChunk::new`, …) that cannot re-enter the FFI surface**. »

Cette affirmation est **factuellement fausse** : `ArenaChunk::new` → `marshal::raise` (`marshal/exception.rs:107`) → `axle_native_throw` (`exception/native_throw.rs:42`), qui est un point d'entrée `#[no_mangle] extern "C"` du runtime. Il **alloue une chaîne** (`alloc_string_raw`, `native_throw.rs:123`), mute des thread-locals (`MESSAGE_BUF`, `PLACEHOLDER`) et appelle `__axle_throw`. C'est très exactement une ré-entrée de la surface FFI, en contradiction directe avec le texte de l'invariante.

**Pourquoi c'est sound aujourd'hui (et seulement aujourd'hui) :** `alloc_string_raw` alloue via `libc::malloc` (`marshal.rs:126`), **pas** via l'arène. Donc aucun `with_state` imbriqué n'est déclenché → pas d'alias de `&mut ArenaState`. La soundness repose entièrement sur un détail d'implémentation **d'un autre module** (marshal) que rien ne verrouille mécaniquement.

**Risque latent :** si un jour le marshalling de chaînes (ou un chemin de `__axle_throw`) est routé vers l'arène — migration plausible vu la pression « stdlib native→Axle » et l'usage arène pour les allocations request-scoped — on obtient un `&mut ArenaState` aliasé = **UB immédiat en release**. En debug, `ArenaBorrowGuard` (`arena.rs:242-258`) attraperait la ré-entrée par un `assert_eq!` (qui lui-même paniquerait à travers la FFI, mais en debug seulement). La protection mécanique existe donc uniquement en debug.

**Atteignabilité (à confirmer) :** le `raise` n'est atteint que sur OOM réel (`std::alloc::alloc` de 64 KiB renvoie null). Sous OOM, le `malloc` interne de `alloc_string_raw` échoue probablement aussi → message null → chaîne vide, pas de crash. Le chemin est donc rarement exécuté, mais il **existe** et viole l'invariante documentée.

**FIX :** rendre `ArenaChunk::new` purement leaf — retourner `None` sans lever — et hisser le `raise` au point d'entrée FFI, **après** le retour de `with_state` (le pattern que `big_alloc` suit déjà : `arena.rs:278-282`/`287-291` lèvent *avant* le `with_state` de push). Les deux sites appelants (`alloc_slow`, `allocate`) propagent déjà le `null` du `None` ; il suffit qu'ils lèvent l'`IllegalStateException` une fois sortis de la closure. Bonus : corriger le texte de l'invariante (`arena.rs:222`) pour ne plus prétendre que `ArenaChunk::new` est leaf vis-à-vis de la FFI.

---

### [F3] (S3-mineur / info — borné en aval) Packing de `axle_arena_mark` peut wrapper en release
**Fichier :** `crates/axle_runtime/src/arena.rs:551-558`

```rust
let chunks_len = state.chunks.len() as u64;   // gardé par debug_assert <= u16::MAX (l.541)
…
(chunks_len << 48) | (bigs_len << 32) | (cursor & 0xFFFF_FFFF)
```
Les `debug_assert!` (`arena.rs:541-550`) qui bornent `chunks.len()` et `big_allocs.len()` à `u16::MAX` sont **compilés out en release**. Si `chunks.len() >= 0x1_0000`, `chunks_len << 48` déborde le u64 (les bits ≥ 64 sont silencieusement perdus) → mark corrompu.

**Pourquoi ce n'est PAS un vecteur de corruption :** `axle_arena_reset_to_mark` (`arena.rs:608-610`) clamp `target_chunks`/`target_bigs` aux longueurs vivantes (`.min(state.chunks.len())`) et rejette tout `cursor > CHUNK_SIZE` (`arena.rs:595-597`). Un mark wrappé rembobine donc au pire jusqu'au sommet courant (no-op partiel), jamais vers un état fabriqué hors-table. La défense en aval neutralise l'overflow amont.

**Atteignabilité (à confirmer) :** nulle en pratique — `>65535` chunks vifs simultanés = `>4 GiB` d'arène jamais reset, pathologique. C'est un compromis explicitement documenté (`arena.rs:531`). À garder en note ; un correctif possible serait de saturer le packing (`min(0xFFFF)`) en release plutôt que de compter sur le seul `debug_assert`.

---

### [F4] (info — compteur debug, pas un bug mémoire) `axle_mutex_unlock` incrémente `UNLOCKS` avant les sorties d'erreur
**Fichier :** `crates/axle_runtime/src/mutex.rs:173`

`UNLOCKS.fetch_add(1, Relaxed)` est fait en tête de fonction, **avant** les deux sorties qui lèvent une `IllegalStateException` sans relâcher de lock réel :
- clé inconnue / double-unlock (`mutex.rs:177-190`),
- unlock par un non-owner (`mutex.rs:194-200`).

Sur ces chemins, `UNLOCKS` est incrémenté sans `LOCKS` correspondant → l'invariante de balance debug `LOCKS == UNLOCKS` au program-exit est faussée après un double-unlock attesté. Purement debug/diagnostique (`__reset_counters_for_tests`, `locks_count`/`unlocks_count` sont `#[doc(hidden)]`) — **aucun impact mémoire** : le `raw` n'est pas touché sur ces chemins, l'`Arc<PerKey>` cloné garde le bloc vivant. À déplacer le `fetch_add` après les gardes si la balance debug doit rester exacte sous erreur. Note, pas un finding bloquant.

---

### Note complémentaire (info) — `reset_to_mark` : `ptr as i64 + size as i64`
**Fichier :** `crates/axle_runtime/src/arena.rs:667`
```rust
.map(|chunk| chunk.ptr as i64 + chunk.layout.size() as i64)
```
Addition `i64` d'une adresse + taille. Pour une adresse au-delà de `i63::MAX` (≈ `0x7FFF_FFFF_FFFF_FFFF`) l'addition déborde en release (wrapping). En pratique inatteignable sur x86-64 (espace user 48 bits) ; et même si `end` devenait négatif, la comparaison fast-path `new_cur <= end` routerait simplement tout vers le slow-path (sur-conservateur), sans corruption. Info uniquement.

---

## Doublons

- **`refcount_balance` côté sema / aliasing `Shared<T>`** — la mémoire projet `refcount-shared-aliasing-sound` documente que l'absence d'`inc` sur `q = p`/field-store est **sound** (le borrow checker garde le seul chemin non-sound). Hors périmètre ici (sema, pas le runtime `.rs`) et **non re-signalé** : confirmé faux-positif récurrent. Aucun finding refcount côté runtime ne recoupe ce point.
- **Tiers d'allocation / routing arène côté codegen & sema** — couverts par les audits voisins `CODEGEN_ALLOC_TIERS_MEMORY_2026-06-29.md`, `SEMA_MEM_ALLOCATION_ROUTING_2026-06-29.md`, `SEMA_ESCAPE_ARENA_ANALYSIS_2026-06-29.md`, `SEMA_DROP_INSERTION_REFCOUNT_2026-06-29.md`. Cet audit regarde l'**intérieur** des symboles runtime (`arena.rs`/`refcount.rs`/`mutex.rs`), pas la décision sema/codegen de les appeler — **lens disjointe**, pas de chevauchement de findings.
- **F2 vs invariante `with_state`** — la doc du module mentionne déjà le risque de ré-entrance et fournit `ArenaBorrowGuard` en debug ; le finding n'invente pas le risque mais corrige une **affirmation inexacte** (le `raise` OOM viole déjà la lettre de l'invariante) et propose le déplacement du `raise` hors closure. Pas un doublon d'un finding existant.

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Bug | Atteignabilité | Fix |
|---|------|---------------|-----|----------------|-----|
| F1 | ✅ RÉSOLU `6361add5` | `refcount.rs:338` | `axle_weak_upgrade` garde l'overflow (`checked_add` + `abort`), politique saturate-or-abort uniforme ; testé `refcount.rs:485` | — | fait |
| F2 | S3 (latent) | `arena.rs:131-135` (via `:357`/`:429`) | OOM lève `marshal::raise`→`axle_native_throw` (surface FFI, alloc+TLS) *dans* la closure `with_state` ; invariante « leaf-only » du module fausse | OOM réel uniquement ; sound seulement parce que marshal utilise `malloc` (`marshal.rs:126`), pas l'arène | hisser le `raise` hors closure (pattern `big_alloc`), corriger le texte `arena.rs:222` |
| F3 | S3-mineur / info | `arena.rs:551-558` | packing `mark` wrappe en release si `chunks.len() > u16::MAX` ; `debug_assert` compilé out | nulle (>4 GiB chunks non-reset) ; **borné en aval** par le clamp de `reset_to_mark` | saturer le packing en release (`min(0xFFFF)`) plutôt que `debug_assert` seul |
| F4 | info | `mutex.rs:173` | `UNLOCKS++` avant les gardes d'erreur → balance debug `LOCKS==UNLOCKS` faussée sur double-unlock attesté | chemin d'erreur ; aucun impact mémoire | déplacer le `fetch_add` après les gardes |
| — | info | `arena.rs:667` | `ptr as i64 + size as i64` peut wrapper pour adresse > i63::MAX | inatteignable (user 48 bits) ; sur-conservateur, pas de corruption | calcul en `usize`/`isize` ou cast explicite |

**Ordre d'action recommandé :** F1 fait (`6361add5`). Reste F2 (refactor léger : `ArenaChunk::new` redevient leaf, l'invariante du module redevient vraie au lieu d'être garantie par accident côté marshal), puis F3/F4 et les notes — durcissements opportunistes sans urgence.

**Garanties mémoire vérifiées OK (rappel pour le pipeline) :** refcount inc saturate-or-abort ✓ (F1 inclus depuis `6361add5`), last-drop `fence(Acquire)` ✓, `axle_shared_alloc` `checked_add(HEADER, size)` ✓, `axle_shared_free(ptr)` relit la taille du header ✓, OOM arène/shared → `IllegalStateException` + null (pas de `panic`/`abort`) ✓, `axle_arena_allocate(0)`/`axle_shared_alloc(0)` → null ✓, double-free/underflow weak+strong → `abort` déterministe en tout build ✓ (testé), mutex tid monotone non-recyclé ✓, ordre verrous map→raw sans inversion ✓.
