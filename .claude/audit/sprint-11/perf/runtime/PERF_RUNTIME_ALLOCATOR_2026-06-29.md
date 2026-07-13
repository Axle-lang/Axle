# Perf runtime — Allocateur (arène/heap)

**Date:** 2026-06-29
**Lens:** perf

Audit consolidation, lentille **performance hot-path de l'allocateur runtime** (`crates/axle_runtime/src/`). Aucune feature, aucune édition de code, aucune commande exécutée — lecture seule. Toutes les optimisations proposées sont **semantics-preserving et memory-safe** : aucune ne change un résultat observable, aucune n'introduit d'UB. Les fix qui touchent le codegen (lentille « sema decides, codegen reads ») sont signalés comme tels — ils ne se font pas dans `axle_runtime` mais sont la vraie cause de la lenteur côté runtime.

Fichiers lus : `arena.rs`, `memory.rs` (huge/THP), `refcount.rs` (Shared/Weak), `frame_pool.rs` (recyclage spawn-args/coro-frames), `marshal.rs` (alloc strings), `ffi.rs` (surface FFI). Contexte : `.claude/docs/memory/tiers/{arena,heap,huge-alloc,dynamic-arrays}.md`, `.claude/docs/runtime/README.md`.

---

## Résumé

L'**avantage structurel d'Axle est déjà protégé sur l'arène** : le fast-path de bump est *inliné directement dans l'IR LLVM du caller* par `axle_codegen` (4 instructions + 1 branche, doc `arena.rs:20-34`). C'est exactement la bonne politique. Le déséquilibre que cet audit met en évidence : **le refcount (`Shared<T>`) ne bénéficie pas de la même politique** — chaque inc/dec est un *appel de fonction FFI non-inliné* autour d'une seule instruction atomique. C'est le coût hot-path n°1 de la couche allocateur sur du code Shared-lourd.

| Priorité | Count | Sujet |
|---|---|---|
| **P1 (hot)** | 1 | refcount inc/dec non-inlinés (asymétrie vs arène) |
| **P2** | 2 | legacy `axle_arena_allocate` non-inliné/non-branchless ; null-check refcount non-élidable |
| **P3** | 2 | false-sharing header/payload refcount ; big-allocs arène non poolées |

---

## Findings

### [P1] — **refcount.rs:166,207 (`axle_refcount_increment` / `axle_refcount_decrement`)**

**Hot path.** Tout `clone`/`drop` d'un `Shared<T>` lowering vers un `call @axle_refcount_increment` / `@axle_refcount_decrement`. Ce sont des `#[no_mangle] extern "C"` : codegen émet un **appel inter-procédural** au symbole. Le corps utile est minuscule — un null-check, un `fetch_add`/`fetch_sub` atomique, une branche d'overflow — mais il est enveloppé dans le prologue/épilogue d'un appel C (spill des caller-saved, `call`/`ret`, pas de propagation de constantes ni d'élision du null-check par l'optimiseur du caller).

**Coût.** Sur du code à refcounting dense (graphes `Shared`, conteneurs de `Shared`, boucles qui clonent/droppent), le surcoût d'appel domine l'opération atomique elle-même : un `lock xadd` coûte ~15-25 cycles, mais le `call`+spill+`ret` non-inliné peut doubler ou tripler ce budget, et empêche le pairing inc/dec adjacents d'être éliminés (un `clone` suivi d'un `drop` dans la même région est annulable — `refcount_balance` côté sema le fait déjà sur certains motifs, mais dès qu'un appel opaque persiste l'optimiseur LLVM ne peut plus le voir). C'est l'**asymétrie** exacte avec l'arène : `arena.rs:1-34` documente que le fast-path arène est *inliné dans l'IR* ; le refcount, lui, reste un appel.

**Fix (côté codegen — lentille « sema decides, codegen reads »).** Émettre l'atomique inc/dec **inline dans l'IR** comme le fast-path arène, plutôt qu'un appel runtime : un `atomicrmw add … monotonic` (= `Relaxed`) pour l'increment, un `atomicrmw sub … release` + bloc froid (`branch_weights` cold) pour le dernier-drop sur le decrement. Le symbole runtime reste exposé comme fallback/legacy. Variante moins intrusive : conserver l'appel mais activer **ThinLTO runtime↔binaire** pour que LLVM inline le corps `extern "C"` (les fns sont déjà des candidats triviaux). Marquer aussi `#[inline]` sur les six entrées refcount ne suffit pas seul (cross-crate FFI), mais est un prérequis sous LTO.

**Gain attendu.** Élimination du `call`/spill par inc/dec : sur une micro-boucle clone/drop, gain plausible **2-4×** sur le coût refcount lui-même ; sur un programme Shared-lourd réaliste, **(à confirmer par `axle bench`)** quelques % à dizaines de %. Le gain secondaire (annulation inc/dec adjacents devenue visible à LLVM) est potentiellement plus grand que le gain direct.

**Ref.** `refcount.rs:164-198` (increment, `fetch_add(Relaxed)`), `refcount.rs:205-246` (decrement, `fetch_sub(Release)` + `fence(Acquire)`) ; précédent inliné : `arena.rs:1-34`. Sémantique préservée : l'IR inline reproduit exactement les ordonnancements atomiques documentés (Relaxed inc / Release dec / Acquire fence sur dernier drop).

---

### [P2] — **arena.rs:404 (`axle_arena_allocate`, chemin legacy)**

**Hot path.** Chemin legacy `arena_allocate(size)` : enregistré dans la table runtime (`RUNTIME_FUNCTIONS`), appelé par la **FFI stdlib**, les harnais de test, et le futur builtin `arena_allocate(size)` user-visible (doc `arena.rs:387-402`). À la différence du fast-path inliné, **toute** allocation par cette voie est un appel FFI complet : `with_state` (accès TLS + closure), `chunks.last_mut()`, `legacy_try_alloc` (`align_up` saturant + `checked_add` + branche), puis éventuel `freelist.pop()`/`ArenaChunk::new`.

**Coût.** Aucune des optimisations du fast-path (inlining, bump branchless) ne s'applique : chaque alloc legacy paie l'accès TLS, la closure, et l'arithmétique d'alignement saturante (`align_up` `arena.rs:267-274` utilise `saturating_add` au lieu du masque pur `(cur+ALIGN-1)&~(ALIGN-1)` que le fast-path émet inline). Pour la FFI stdlib qui alloue en arène en boucle, c'est l'écart plein entre « inliné » et « appel runtime ».

**Fix.** Deux leviers, par ordre d'impact : (1) router les sites stdlib qui allouent en arène vers le **même fast-path inliné** que le code user (faire émettre par codegen le bump inline aussi pour les appels stdlib reconnus comme arena-scoped) ; (2) si l'appel runtime doit subsister, alléger `legacy_try_alloc` — le `saturating_add` est une garde anti-corruption sur 32-bit (`arena.rs:149-158`) ; sur 64-bit avec `size ≤ CHUNK_SIZE` déjà vérifié en amont (`arena.rs:408`), le wrap est impossible et un `+` simple suffit (le commentaire qualifie lui-même la garde de « belt-and-braces »). Sémantique préservée : la garde ne se déclenche jamais sur les entrées légitimes.

**Gain attendu.** Pour la FFI stdlib arena-lourde, rapprochement du coût inliné **(à confirmer)** ; pour le builtin user, suppression d'un appel par alloc. Modéré car le chemin chaud principal (code user direct) est déjà inliné.

**Ref.** `arena.rs:403-446` (legacy), `arena.rs:267-274` (`align_up` saturant), `arena.rs:144-164` (`legacy_try_alloc`).

---

### [P2] — **refcount.rs:167,208 (null-check inconditionnel sur inc/dec)**

**Hot path.** `axle_refcount_increment`/`_decrement` testent `if user_ptr.is_null()` à chaque appel (`:167`, `:208`).

**Coût.** Tant que ces fonctions restent des appels FFI non-inlinés (cf. P1 ci-dessus), la branche null **ne peut pas être élidée par l'optimiseur du caller** même quand le pointeur est statiquement non-null (cas fréquent : un `Shared` issu d'un `new` ou d'un champ déjà déréférencé). La branche est bien prédite, mais c'est une instruction + un test par inc/dec que l'inlining ferait disparaître.

**Fix.** Découle de P1 : une fois l'atomique émise inline, sema peut **stamper la non-nullité** du receveur (analyse existante côté `hir_analyses` — même esprit que `idx_signedness`) et codegen omet alors le test pour les `Shared` prouvés non-null, ne le gardant que sur les voies `Weak::upgrade`/optionnelles. Sémantique préservée : le test n'est retiré que là où sema prouve non-null.

**Gain attendu.** Marginal isolément, mais cumulatif avec P1 (l'inlining + l'élision du null-check réduisent l'inc/dec à un seul `atomicrmw`). **(à confirmer)**.

**Ref.** `refcount.rs:166-169,206-210`.

---

### [P3] — **refcount.rs:62-72 (header `Shared` partage la cache-line du payload)**

**Hot path.** Le header 16 octets (`strong`/`weak`/`size`) **précède immédiatement** le payload (doc `refcount.rs:6-23`). Header en `[0,16)`, payload à partir de `16` : ils partagent la **même cache-line de 64 octets** (les 48 premiers octets du payload).

**Coût.** Pour un `Shared<T>` **read-mostly partagé entre threads** (un thread clone/drop des handles pendant que d'autres lisent le payload en lecture seule), chaque `fetch_add`/`fetch_sub` sur `strong` **écrit la cache-line** et l'invalide chez les lecteurs → ping-pong de cohérence (false sharing entre compteur et données). C'est un coût classique des refcounts à control-block adjacent.

**Fix.** Aucun fix « gratuit » : `std::sync::Arc` a exactement la même disposition (`ArcInner { count, data }` en une allocation), donc l'écart vs Arc est nul. Une séparation compteur/payload (double allocation ou padding `#[repr(align(64))]`) supprimerait le false sharing au prix d'une indirection ou de +48 octets par objet — mauvais trade-off pour le cas commun mono-thread/owned. **À ne traiter que si un bench multi-thread read-mostly le démontre.** Marqué (à confirmer) — non actionnable sans mesure.

**Gain attendu.** Nul en mono-thread ; potentiellement significatif sur un workload multi-thread read-mostly spécifique, mais payload-dépendant. **(à confirmer)**.

**Ref.** `refcount.rs:62-72`.

---

### [P3] — **arena.rs:341,408 (big-allocs > 64 KiB non poolées)**

**Hot path.** Une allocation arène `> CHUNK_SIZE` (64 KiB) bypasse le pool : `big_alloc` fait un `alloc`/`Layout::from_size_align` frais (`arena.rs:276-298`), enregistré dans `big_allocs`, et libéré au prochain `reset` (`arena.rs:498-501`).

**Coût.** Dans une boucle `arena { … alloc 100 KiB … } reset` répétée, chaque itération paie un `malloc` + `free` système plein pour le gros bloc — aucun recyclage, contrairement aux chunks ≤ 64 KiB qui transitent par la freelist. La doc `dynamic-arrays.md`/`arena.md:124` confirme que les oversized « bypass the pool ».

**Fix.** Optionnel et conditionné à un usage réel : une petite freelist de big-allocs **par classe de taille arrondie** (puissance de 2 supérieure), capée comme `MAX_FREELIST_CHUNKS`, réutiliserait le bloc au lieu de `free`/`malloc`. Risque : gonfler la mémoire résidente si les tailles varient → garder la freelist big-alloc petite et keyée par taille exacte. Sémantique préservée (mêmes pointeurs uniques, même invalidation au reset).

**Gain attendu.** Nul si les big arena-allocs sont rares (cas attendu) ; sinon suppression d'un `malloc`+`free` par itération. **(à confirmer — n'optimiser qu'avec un bench qui exhibe le motif)**.

**Ref.** `arena.rs:276-298,341-346,408-409,498-501`.

---

## Synthèse priorisée

**À traiter d'abord (P1 — chemin chaud, gain net) :**

1. **F1 — inliner l'atomique refcount inc/dec dans l'IR** (`refcount.rs:166,207`). C'est l'asymétrie centrale : l'arène protège son avantage par l'inlining (`arena.rs:1-34`), le refcount non. Fix côté **codegen** (émettre `atomicrmw` inline + bloc froid pour le dernier-drop) ou via **ThinLTO runtime↔binaire**. Plus gros gain attendu, et débloque F5 (élision du null-check) + l'annulation inc/dec adjacents par LLVM.

**Ensuite (P2 — overhead par-opération évitable) :**

2. **F4 — router la FFI stdlib arena-scoped vers le fast-path inliné** (`arena.rs:404`), ou alléger `legacy_try_alloc` (`saturating_add`→`+` sur 64-bit).
3. **F5 — stamper la non-nullité du receveur `Shared`** pour élider le null-check refcount (`refcount.rs:167,208`) — dépend de F1.

**Opportuniste, seulement si un bench l'exhibe (P3) :**

4. **F7** — freelist de big-allocs arène par classe de taille (`arena.rs:341`).
5. **F6** — false-sharing header/payload refcount (`refcount.rs:62`) : **non actionnable sans mesure multi-thread** ; égalité avec `std::Arc`.

**Garde-fous (méthodo lentille perf).** Aucun de ces fix ne doit être appliqué sans (a) baseline `axle bench` avant, (b) lecture de l'IR/asm confirmant que le `call` refcount disparaît (F1) ou que le `stlr` tombe (F2), (c) re-bench hors std-dev, (d) suite `cargo test -p axle_cli --test integration` verte (les doubles-free se voient en exit None/SIGSEGV). Les ordonnancements atomiques (`Relaxed` inc / `Release` dec / `Acquire` fence dernier-drop) et le contrat `(size, ALIGN)` des freelists sont **load-bearing pour la soundness** — tout fix les reproduit à l'identique, jamais ne les relâche.

**Ce qui est déjà bon (à protéger).** Le fast-path arène inliné (`arena.rs:20-34`) ; `huge_calloc` qui exploite les zero-pages mmap au lieu d'un memset (`memory.rs:82-116`) ; le `UnsafeCell` arène justifié (`arena.rs:191-236`) ; les gardes overflow/underflow refcount qui `abort()` en release au lieu de wrapper silencieusement (`refcount.rs:105-107,194-196,236-238`) ; la freelist arène capée (`MAX_FREELIST_CHUNKS`, `arena.rs:84-90`) et le `BUCKET_CAP` frame_pool. Ne pas régresser ces acquis en optimisant.
