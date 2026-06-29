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
| **P1 (hot)** | 2 | refcount inc/dec non-inlinés (asymétrie vs arène) ; stores d'init `shared_alloc` en `Release` superflu |
| **P2** | 3 | `frame_pool` : `RefCell` + `HashMap` sur le hot-path par-requête ; legacy `axle_arena_allocate` non-inliné/non-branchless ; null-check refcount non-élidable |
| **P3** | 4 | false-sharing header/payload refcount ; big-allocs arène non poolées ; `reset_to_mark` ouvre 3× le TLS ; prefault huge-alloc redondant après `MADV_POPULATE_WRITE` |

---

## Findings

### [P1] — **refcount.rs:166,207 (`axle_refcount_increment` / `axle_refcount_decrement`)**

**Hot path.** Tout `clone`/`drop` d'un `Shared<T>` lowering vers un `call @axle_refcount_increment` / `@axle_refcount_decrement`. Ce sont des `#[no_mangle] extern "C"` : codegen émet un **appel inter-procédural** au symbole. Le corps utile est minuscule — un null-check, un `fetch_add`/`fetch_sub` atomique, une branche d'overflow — mais il est enveloppé dans le prologue/épilogue d'un appel C (spill des caller-saved, `call`/`ret`, pas de propagation de constantes ni d'élision du null-check par l'optimiseur du caller).

**Coût.** Sur du code à refcounting dense (graphes `Shared`, conteneurs de `Shared`, boucles qui clonent/droppent), le surcoût d'appel domine l'opération atomique elle-même : un `lock xadd` coûte ~15-25 cycles, mais le `call`+spill+`ret` non-inliné peut doubler ou tripler ce budget, et empêche le pairing inc/dec adjacents d'être éliminés (un `clone` suivi d'un `drop` dans la même région est annulable — `refcount_balance` côté sema le fait déjà sur certains motifs, mais dès qu'un appel opaque persiste l'optimiseur LLVM ne peut plus le voir). C'est l'**asymétrie** exacte avec l'arène : `arena.rs:1-34` documente que le fast-path arène est *inliné dans l'IR* ; le refcount, lui, reste un appel.

**Fix (côté codegen — lentille « sema decides, codegen reads »).** Émettre l'atomique inc/dec **inline dans l'IR** comme le fast-path arène, plutôt qu'un appel runtime : un `atomicrmw add … monotonic` (= `Relaxed`) pour l'increment, un `atomicrmw sub … release` + bloc froid (`branch_weights` cold) pour le dernier-drop sur le decrement. Le symbole runtime reste exposé comme fallback/legacy. Variante moins intrusive : conserver l'appel mais activer **ThinLTO runtime↔binaire** pour que LLVM inline le corps `extern "C"` (les fns sont déjà des candidats triviaux). Marquer aussi `#[inline]` sur les six entrées refcount ne suffit pas seul (cross-crate FFI), mais est un prérequis sous LTO.

**Gain attendu.** Élimination du `call`/spill par inc/dec : sur une micro-boucle clone/drop, gain plausible **2-4×** sur le coût refcount lui-même ; sur un programme Shared-lourd réaliste, **(à confirmer par `axle bench`)** quelques % à dizaines de %. Le gain secondaire (annulation inc/dec adjacents devenue visible à LLVM) est potentiellement plus grand que le gain direct.

**Ref.** `refcount.rs:164-198` (increment, `fetch_add(Relaxed)`), `refcount.rs:205-246` (decrement, `fetch_sub(Release)` + `fence(Acquire)`) ; précédent inliné : `arena.rs:1-34`. Sémantique préservée : l'IR inline reproduit exactement les ordonnancements atomiques documentés (Relaxed inc / Release dec / Acquire fence sur dernier drop).

---

### [P1] — **refcount.rs:148-150 (`axle_shared_alloc`, init du header)**

**Hot path.** Chaque `new Shared<T>(...)` / allocation partagée passe par `axle_shared_alloc`, qui initialise le header fraîchement alloué :

```
(*header).strong.store(1, Ordering::Release);   // ligne 148
(*header).weak.store(1, Ordering::Release);     // ligne 149
(*header).size = size as u64;                    // ligne 150 (non-atomique)
```

**Coût.** Les deux stores en `Ordering::Release` sur un bloc **qui n'est pas encore publié** (aucun autre thread ne peut détenir ce pointeur — il vient d'être alloué et n'a pas encore été retourné au caller). Sur x86 un store `Release` est gratuit (les stores y sont déjà release), mais sur **AArch64 / ARM** chaque `store(Release)` émet un `stlr` (store-release) au lieu d'un `str` ordinaire — une barrière par compteur, ici deux, sur le chemin d'allocation. La publication réelle (transfert du pointeur vers un autre thread) porte sa propre synchronisation ; l'init n'a besoin d'aucune barrière.

**Fix.** Passer les deux init en `Ordering::Relaxed` (c'est exactement ce que fait `std::sync::Arc::new`, qui initialise ses compteurs sans atomique du tout / en non-synchronisé). Sémantique préservée : aucun happens-before n'est perdu — l'objet n'est observable qu'après que le caller a publié le pointeur, ce qui établit l'ordre via le mécanisme de publication.

**Gain attendu.** Suppression de 2 `stlr` par allocation partagée sur ARM ; nul sur x86 mais sans régression. Petit mais gratuit et sur le chemin d'alloc. **(à confirmer sur cible ARM)**.

**Ref.** `refcount.rs:123-155` ; modèle `std::sync::Arc::new` (init non-synchronisé). Voir aussi `axle_shared_downgrade` `refcount.rs:287` (déjà `Relaxed`, cohérent avec ce fix).

---

### [P2] — **frame_pool.rs:50,55,85,126 (`FramePool` : `RefCell` + `HashMap`)**

**Hot path.** `axle_spawn_args_alloc`/`_free` recyclent le struct d'arguments d'un `spawn` **et la frame de state-machine de chaque `async fn`** — « once per request » dans une boucle serveur (doc `frame_pool.rs:1-12`). C'est un chemin par-requête, donc chaud sur les workloads concurrents/async.

**Coût.** Deux surcoûts évitables par alloc/free :
1. **`RefCell<FramePool>`** (`frame_pool.rs:50`) : chaque `borrow_mut()` (`:85`, `:126`) exécute le *runtime borrow check* (incrément/décrément + branche sur le flag d'emprunt). L'arène (`arena.rs:191-200`) **a explicitement rejeté `RefCell` au profit de `UnsafeCell`** précisément parce que « TLS is single-mutator, so the runtime borrow check is dead weight on every alloc ». Le même argument tient ici : le pool est thread-local et single-mutator.
2. **`HashMap<usize, Vec<*mut u8>>`** (`frame_pool.rs:55`) : chaque alloc et chaque free **hashe la taille** (`buckets.get_mut(&size)` / `buckets.entry(size)`) puis sonde la table. Un hash SipHash (défaut `std`) + probe par allocation, pour ce qui est en pratique un très petit nombre de tailles distinctes (les frames async ont des tailles fixes par fonction).

**Fix.**
- Remplacer `RefCell` par `UnsafeCell` avec le même argument single-mutator-TLS que l'arène (et, en debug, le même garde de réentrance `ArenaBorrowGuard` que `arena.rs:241-265`).
- Remplacer la `HashMap` par une structure adaptée au petit nombre de classes : soit un `BuildHasherDefault` trivial (identity hasher sur `usize`), soit un petit vecteur de couples `(size, Vec)` balayé linéairement (≤ poignée d'entrées en pratique), soit des classes de tailles arrondies. Sémantique préservée : c'est un pur changement de structure de données, le contrat alloc/free `(size, FRAME_ALIGN)` est inchangé (le `Drop` `frame_pool.rs:58-74` reste valide).

**Gain attendu.** Suppression du borrow-check + du hash par alloc/free de frame. Sur une boucle serveur async où chaque requête mint/libère ≥ 1 frame, gain par-opération net **(à confirmer)** ; l'effet est multiplié par le débit de requêtes.

**Ref.** `frame_pool.rs:49-56,81-95,116-154` ; précédent `UnsafeCell` justifié : `arena.rs:54-58,191-236`.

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

### [P3] — **arena.rs:653,663 (`axle_arena_reset_to_mark` ouvre le TLS 3×)**

**Hot path.** `axle_arena_reset_to_mark` est l'opération O(chunks-since-mark) de rewind. Sa queue ouvre `with_state` **trois fois séparément** : une fois pour le rewind principal (`:600`), puis encore pour lire `base` (`:653`) et `end` (`:663`).

**Coût.** Trois accès TLS + trois closures là où un seul suffirait : le rewind principal connaît déjà l'`active chunk` et peut retourner `(base, end)` dans la foulée. Chaque `with_state` est un `ARENA.with(...)` (lookup TLS) + (en debug) un `ArenaBorrowGuard`. `reset_to_mark` n'est pas le chemin le plus chaud mais il est appelé à chaque sortie de scope arène marqué.

**Fix.** Fusionner : faire retourner au `with_state` principal un tuple `(base, end)` calculé sur le `chunks.last()` survivant, et écrire `*out_base`/`*out_end` après la closure. Sémantique strictement identique (mêmes valeurs, mêmes pointeurs distincts). Même remarque applicable, à moindre degré, à `axle_arena_reset` (un seul `with_state`, déjà bon).

**Gain attendu.** 2 accès TLS + 2 closures en moins par `reset_to_mark`. Marginal. **(à confirmer)**.

**Ref.** `arena.rs:599-672`.

---

### [P3] — **memory.rs:247,255-263 (prefault manuel redondant après `MADV_POPULATE_WRITE`)**

**Hot path.** `apply_huge_hints` (huge-alloc THP, ≥ 2 MiB) applique trois étapes : `MADV_HUGEPAGE`, puis `MADV_POPULATE_WRITE` (`:247`, dont le retour est **ignoré** via `let _ =`), puis une **boucle de prefault manuelle** (`:255-263`) qui touche un octet par tranche de 2 MiB.

**Coût.** Quand `MADV_POPULATE_WRITE` réussit (Linux ≥ 5.14), il a **déjà** peuplé toute la région ; la boucle manuelle re-touche alors chaque page déjà résidente — du travail redondant (~1 écriture par 2 MiB, soit ~20 pour 40 MiB). C'est faible, mais c'est sur le chemin d'allocation d'un gros tableau, et la boucle est purement belt-and-braces pour les noyaux pré-5.14 (doc `memory.rs:249-254`).

**Fix.** Capturer le retour de `madvise(…, MADV_POPULATE_WRITE)` ; **sauter la boucle manuelle quand il vaut 0** (succès), ne la conserver que sur `EINVAL`/échec (pré-5.14, configs exotiques). Sémantique préservée : sur succès la région est déjà peuplée, la boucle n'apporte rien ; sur échec elle reste exécutée à l'identique.

**Gain attendu.** Suppression de la boucle de touch sur les noyaux modernes — petit (la huge-alloc est dominée par le coût kernel de population des pages), mais propre. **(à confirmer)**.

**Ref.** `memory.rs:239-264`.

---

## Synthèse priorisée

**À traiter d'abord (P1 — chemin chaud, gain net) :**

1. **F1 — inliner l'atomique refcount inc/dec dans l'IR** (`refcount.rs:166,207`). C'est l'asymétrie centrale : l'arène protège son avantage par l'inlining (`arena.rs:1-34`), le refcount non. Fix côté **codegen** (émettre `atomicrmw` inline + bloc froid pour le dernier-drop) ou via **ThinLTO runtime↔binaire**. Plus gros gain attendu, et débloque F5 (élision du null-check) + l'annulation inc/dec adjacents par LLVM.
2. **F2 — `Release` → `Relaxed` sur l'init de `shared_alloc`** (`refcount.rs:148-149`). Gratuit, supprime 2 `stlr`/alloc sur ARM, modèle `Arc::new`.

**Ensuite (P2 — overhead par-opération évitable) :**

3. **F3 — `frame_pool` : `RefCell`→`UnsafeCell` + `HashMap`→classes de tailles** (`frame_pool.rs:50,55`). Le précédent arène prouve la sûreté du `UnsafeCell` single-mutator-TLS ; le hash par alloc/free est inutile pour une poignée de tailles. Hot sur boucle serveur async.
4. **F4 — router la FFI stdlib arena-scoped vers le fast-path inliné** (`arena.rs:404`), ou alléger `legacy_try_alloc` (`saturating_add`→`+` sur 64-bit).
5. **F5 — stamper la non-nullité du receveur `Shared`** pour élider le null-check refcount (`refcount.rs:167,208`) — dépend de F1.

**Opportuniste, seulement si un bench l'exhibe (P3) :**

6. **F9** — court-circuiter le prefault manuel huge-alloc sur succès `MADV_POPULATE_WRITE` (`memory.rs:247`).
7. **F8** — fusionner les 3 `with_state` de `reset_to_mark` (`arena.rs:653,663`).
8. **F7** — freelist de big-allocs arène par classe de taille (`arena.rs:341`).
9. **F6** — false-sharing header/payload refcount (`refcount.rs:62`) : **non actionnable sans mesure multi-thread** ; égalité avec `std::Arc`.

**Garde-fous (méthodo lentille perf).** Aucun de ces fix ne doit être appliqué sans (a) baseline `axle bench` avant, (b) lecture de l'IR/asm confirmant que le `call` refcount disparaît (F1) ou que le `stlr` tombe (F2), (c) re-bench hors std-dev, (d) suite `cargo test -p axle_cli --test integration` verte (les doubles-free se voient en exit None/SIGSEGV). Les ordonnancements atomiques (`Relaxed` inc / `Release` dec / `Acquire` fence dernier-drop) et le contrat `(size, ALIGN)` des freelists sont **load-bearing pour la soundness** — tout fix les reproduit à l'identique, jamais ne les relâche.

**Ce qui est déjà bon (à protéger).** Le fast-path arène inliné (`arena.rs:20-34`) ; `huge_calloc` qui exploite les zero-pages mmap au lieu d'un memset (`memory.rs:82-116`) ; le `UnsafeCell` arène justifié (`arena.rs:191-236`) ; les gardes overflow/underflow refcount qui `abort()` en release au lieu de wrapper silencieusement (`refcount.rs:105-107,194-196,236-238`) ; la freelist arène capée (`MAX_FREELIST_CHUNKS`, `arena.rs:84-90`) et le `BUCKET_CAP` frame_pool. Ne pas régresser ces acquis en optimisant.
