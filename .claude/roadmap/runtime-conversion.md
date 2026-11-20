# Conversion du runtime vers Axle 🔁

> Un chantier à part, comme [`cleanup.md`](cleanup.md) et [`wasm.md`](wasm.md). Les numéros
> `§N.M` sont des **identifiants stables** ; la table qui dit dans quel fichier vit chaque id est
> dans [`README.md`](README.md).

*Tout ce qui, dans le runtime Rust, pourrait s'écrire en Axle : ce que ça demande, ce que ça
rapporte, ce qui doit rester en Rust. État lu dans le code au 12 novembre 2026 ; rien de ce qui
suit n'est câblé.*

**Ce que cette page est.** Un inventaire fichier par fichier du runtime (212 fichiers de
production, hors tests), classé par ce que chaque morceau exige. Il ne dit pas « il faut tout
convertir » : il dit ce qui est *possible*, dans quel ordre, et à quelle condition.

---

## Ce qui a été lu, et comment

- **Mesuré, pour les 212 fichiers de production** : taille (lignes avant le premier
  `#[cfg(test)]`), et par fichier le nombre de références à libc, à l'assembleur, aux
  thread-locals, aux atomiques, à `mmap`/`VirtualAlloc`, aux signaux, aux threads, aux `cfg` de
  plateforme et aux symboles exportés.
- **Lu**, pour chaque fichier : la première ligne de son `//!`, qui dit son rôle.
- **Pas lu en détail** : le corps de la plupart des fichiers. Un classement « convertible » est
  donc une hypothèse tirée du rôle et des dépendances, à confirmer par le test de chaque lot.

**Rectification de la taille.** `wasm.md` annonçait environ 52 000 lignes dont 29 000 de
concurrence : ce total comptait les tests. En production, `axle_runtime` fait **environ 29 500
lignes** (concurrence : 15 100, soit la moitié), plus 1 250 pour `axle_reactor`. Il exporte
**136 symboles** `#[no_mangle]` que le code généré et les autres archives appellent par leur nom.

---

## Index

| id | titre | lignes | ce qui bloque |
|---|---|---|---|
| `§592` | Axle n'a pas d'état global modifiable | — | une décision de langage |
| `§593` | Axle n'a pas de variable thread-local | — | une décision de langage |
| `§594` | Les atomiques d'Axle ne couvrent que les cellules de la stdlib | — | §592 |
| `§595` | Pas de mode « sans allocation » pour du code d'Axle qui fonde l'allocateur | — | §592 |
| `§596` | Pas d'import d'une fonction hôte hors libc (`memory.grow`, `fd_write`) | — | wasm §586 |
| `§597` | Une mise en page partagée entre Axle et le runtime n'a pas de source unique pour ses structs | — | aucun |
| `§598` | Le harnais de preuve d'une conversion n'est pas écrit | — | aucun |
| `§599` | Les feuilles de chaînes et de division : six fichiers, remplacer le contournement `rustc → .ll` | ≈ 530 | §593 pour `string_free` |
| `§600` | Fonctions pures : `hash`, `stackfmt`, formatage de diagnostic | ≈ 570 | aucun |
| `§601` | Le système de fichiers (`fs_shims`) en FFI Axle, un port par OS | 2 355 | aucun |
| `§602` | Arguments, environnement, temps, sommeil, sortie console en FFI Axle | ≈ 2 050 | §594 pour le verrou d'env |
| `§603` | Les noyaux SIMD (`fma`, `reduce`, `vmath`) sur les `vec<T,N>` d'Axle | 737 | aucun |
| `§604` | Les exceptions : registre, libération, stash | 1 417 | §593, §594 |
| `§605` | L'allocation à niveaux : arena, recycleurs, refcount `Shared` | ≈ 2 400 | §592 à §595 |
| `§606` | Le tas : niveau « énorme » et allocateur global | 706 | un port par OS |
| `§607` | L'ordonnanceur de tâches (attente, canaux, table, porteurs) | ≈ 12 100 | tout ce qui précède |
| `§608` | Ce qui doit rester en Rust : assembleur, signaux, `futex`, threads | ≈ 3 000 | aucun, par construction |
| `§609` | Ce qui se coupe plutôt que de se convertir | ≈ 2 850 | aucun |
| `§610` | Le réacteur d'E/S en Axle : un port par OS, symboles inchangés | 1 246 | §593 (ou un contournement) |
| `§757` | Les archives livrées sans `std` : `no_std` sur la toolchain stable, parité Windows | ≈ 30 000 | §593 (ou l'option A) |

Un `§592`–`§598` est **un prérequis du langage ou de l'outillage**, pas une conversion. Les lots
`§599`–`§607` s'ordonnent par ce qu'ils exigent, du moins exigeant au plus.

---

## Ce qu'Axle sait déjà faire (vérifié)

| Capacité | État | Source |
|---|---|---|
| Pointeurs bruts `ptr<T>` et `ptr`, déréférence dans `unsafe { }`, casts `i64 ↔ ptr<T>` | présent | `docs/src/interop/ffi.md` |
| Accès non vérifiés (`getUnchecked`, `setUnchecked`, mots `getU32LE`…) | présent | idem |
| `extern "C" fn` importé (`@link(symbol = …)`) et **exporté** (avec corps), sous un nom choisi | présent | `docs/src/interop/exporting.md` |
| `extern "C" struct` / `class` : une mise en page imposée | présent | `docs/src/interop/ffi.md` |
| Atomiques `atomicrmw`/`cmpxchg` | **seulement** les méthodes des cellules `AtomicI32`, `AtomicI64`, `AtomicBoolean` de la stdlib, via `hir_analyses::atomic_lowering` | `crates/3-codegen/axle_codegen/src/hir_codegen/ops/atomic.rs` |
| Un module du runtime écrit en Axle, livré en bitcode et fusionné au programme | présent pour `lang.axle` et `console.axle` (215 lignes) ; `build.rs` les compile en `runtime.bc`, `axle_cli` les lie avec le bitcode de la stdlib | `crates/4-runtime/axle_runtime/src/embedded.rs`, `build/pipeline.rs` |
| Un module portable par cible : un chemin, une implémentation | présent | `.claude/docs/overview/ports.md` |
| Types vectoriels `vec<T,N>` et leurs builtins | présent | `.claude/docs/simd/` |

**Ce qu'Axle ne sait pas faire (ou n'a pas été vérifié)** : voir §592 à §597.

---

## Prérequis du langage et de l'outillage

### §592 — Axle n'a pas d'état global modifiable 🟠

L'allocateur, les recycleurs, les registres et les compteurs vivent dans des `static` Rust
modifiables. Côté Axle, un champ `static` est une **constante de classe** :
`.claude/docs/language/declarations.md` note que l'écriture dans un `static` n'a « **Unverified** »
aucune forme. Sans état global modifiable, aucun morceau avec un état de processus ne se convertit.

**Ce qui bloque** : une décision de langage (un `static` modifiable, atomique par défaut ?).

**Garde** : un échantillon qui incrémente un compteur global depuis deux threads.

### §593 — Axle n'a pas de variable thread-local 🟠

Le runtime utilise `thread_local!` à une quarantaine d'endroits : l'arène du contexte courant, les
recycleurs de blocs, le slot d'exception, la table de tâches du thread, la boîte aux lettres du
porteur, les cellules de reprise des coroutines. Je n'ai trouvé **aucune** forme d'Axle pour en
déclarer une ; c'est à vérifier dans la grammaire avant d'en conclure l'absence.

Sans elle, tout ce qui est « par thread » reste en Rust : arène, recycleurs, exceptions, ordonnanceur.

Le passage en `no_std` (§757) rend la question urgente : `thread_local!` disparaît avec `std`. Une
issue ne demande rien au langage : codegen émet les globales `thread_local` et le runtime y
accède par adresse (option A de §757).

**Ce qui bloque** : une décision de langage. En wasm monothread, une globale suffit (`wasm.md` §587).

### §594 — Les atomiques d'Axle ne couvrent que les cellules de la stdlib 🟡

Le refcount de `Shared`, les verrous, la boîte aux lettres (`inbox`, 14 sites atomiques), le
registre des porteurs (`carrier/registry.rs`) et le verrou `publish_once` ont besoin d'atomiques
sur une **adresse quelconque**, avec ordre (`acquire`, `release`, `seq_cst`), comparaison-échange
et barrière. Le codegen sait déjà émettre le refcount atomique
(`hir_codegen/alloc/refcount/count.rs`) ; ce qui manque est la **surface** : un moyen de les
écrire depuis Axle sur un `ptr<T>`.
`.claude/docs/stdlib/concurrent.md` note aussi que les variantes ordonnées « stay native ».

**Garde** : un échantillon à plusieurs threads qui incrémente par compare-and-swap.

### §595 — Pas de mode « sans allocation » pour du code d'Axle qui fonde l'allocateur 🟡

Un allocateur écrit en Axle qui alloue est circulaire : les passes d'ownership et de `drop`
(`drop_insertion`) s'appliquent au code qui les fonde. Il faut un mode vérifié où un module du
runtime **ne peut ni allouer ni libérer**, refusé par un diagnostic nommé, et où la sémantique
d'ownership ne s'applique qu'aux pointeurs bruts.

**Garde** : un `compile_fail` qui alloue dans un module marqué sans allocation.

### §596 — Pas d'import d'une fonction hôte hors libc 🟡

Pour wasm, la couture est `memory.grow`, `fd_write`, `clock_time_get`, `proc_exit` : des imports
d'un module nommé (`wasi_snapshot_preview1`), pas des symboles libc. `@link(symbol = …)` nomme un
symbole ; je n'ai pas vérifié qu'il peut nommer un module d'import wasm. Dépend de
[`wasm.md`](wasm.md) §586.

### §597 — Une mise en page partagée entre Axle et le runtime n'a pas de source unique pour ses structs 🟡

Les en-têtes (tableau, `Shared`, objet d'exception, contexte de tâche) sont verrouillés des deux
côtés par des `offset_of!` (une vingtaine) et des constantes d'`axle_common`. Une struct déclarée
en Axle (`extern "C" struct`) puis lue par du Rust double la source de vérité. Le garde
nécessaire : **un test qui compare la mise en page Axle à celle de Rust**, comme le « TRIPWIRE »
déjà écrit à la main dans `lang.axle`, mais mécanique.

### §598 — Le harnais de preuve d'une conversion n'est pas écrit 🟡

Une conversion ne se commite pas sur « ça compile ». Le harnais à poser **avant** le premier lot :

1. **Un baseline par fonction convertie** : `axle bench` sur `arena_micro` et le bench le plus
   proche, avant et après.
2. **Un verrou d'IR** (la recette `ir-lock` : `emit_ir_raw`, un corpus, un plancher de
   non-vacuité) sur ce que le programme généré appelle.
3. **Le balayage `alloc_balanced`** (`-- --ignored`) : une conversion qui change qui libère
   rougit là.
4. **La stabilité des 136 symboles exportés** : un test qui compare l'ensemble des symboles de
   `libaxle_runtime.a` avant et après, pour qu'un symbole disparu casse à la compilation et pas
   au lien.
5. **Les tests de contrat existants comme cahier des charges** : avant de traduire un fichier, on
   porte ses tests du Rust en échantillons `.axle` compile-et-exécute, et ils doivent rester
   verts après (par exemple `coro/io_poller_contract_tests.rs` pour §610).
6. **`check_staticlib_set_is_complete.sh`** et `axle_stdlib_drift` : les deux gardes qui disent
   qu'un ensemble d'archives reste cohérent.

---

## Lots de conversion

### §599 — Les feuilles de chaînes et de division : remplacer le contournement `rustc → .ll` 🟡

**Où** : `ffi/marshal/{byte_at,char_count,string_clone,string_concat,string_free,string_len}.rs`
(387 lignes), `strength_reduce.rs` (138), `simd_dispatch/vmath.rs` (251, voir §603),
`mem/shared/shared_obj.rs` (348, voir §605).

Six fichiers sont déjà **compilés à part en IR textuel** par `build.rs` (`NATIVE_IR_LEAVES`) pour
être inlinés dans le programme. C'est le contournement de l'opacité de l'archive. Écrites en
Axle, ces feuilles vivraient directement dans le bitcode du runtime, sans l'étape `rustc`.

**Ce que ça rapporte** : la suppression d'un mécanisme (le registre, l'étape de `build.rs`, le
`panic=abort` forcé) et de la restriction « hôte seulement ». C'est le lot où le gain de
simplicité est le plus net.

**Risques** : `string_free` touche le recycleur de chaînes, qui est thread-local (§593) ;
`strength_reduce` est la fonction dont le « magic divisor » a coûté quatre correctifs pour qu'elle
soit hissable par LICM : il faut conserver l'attribut de mémoire que `build.rs` lui pose.

**Garde** : verrou d'IR sur `len`, `byte_at`, `string_concat` ; baseline sur un bench de chaînes.

### §600 — Fonctions pures : `hash`, `stackfmt`, formatage de diagnostic 🟢

**Où** : `hash.rs` (91 lignes, un hasher de `HashMap` avec un repliement final documenté),
`stackfmt.rs` (115), le formatage de `diag.rs` (184) et de `exception/panic.rs` (184).

De l'arithmétique et des tampons, sans état de processus. La difficulté est le hasher : sa
qualité de dispersion (les clés alignées du registre `synchronized`) est une propriété que seul
un test de distribution garde. **Lot sans prérequis**, le bon premier pas pour éprouver §598.

### §601 — Le système de fichiers (`fs_shims`) en FFI Axle, un port par OS 🟡

**Où** : `ffi/fs_shims/` (2 355 lignes) : `sys_unix/` (553, 46 appels libc), `sys_windows/`
(1 149, dont 258 de conversion UTF-8 ↔ UTF-16), `abi.rs`, `path.rs`, `tree.rs`.

C'est de la **colle autour d'appels système** : ouvrir, lister, créer, supprimer, `stat`. La
stdlib a déjà le précédent : `axle_rt_file_open` et les liaisons libc `fread` / `fwrite`
**sans natif associé** (`.claude/docs/stdlib/README.md`). Avec `[port.*]`, le même module
d'import choisirait `posix/`, `win32/` ou `wasi/`.

**Ce que ça rapporte** : la **portabilité** (le port WASI est une troisième implémentation, pas
une réécriture de Rust) et la disparition de la moitié Windows du runtime Rust (1 149 lignes).
Pas de gain de vitesse attendu : ces appels sont dominés par le noyau.

**Risques** : la forme de `struct stat` et de `dirent` par plateforme (`extern "C" struct`),
l'accès à `errno`, et la sémantique de chemin sur Windows (page de code, `\\?\`).

### §602 — Arguments, environnement, temps, sommeil, sortie console en FFI Axle 🟡

**Où** : `ffi/process_args/` (508), `ffi/process_env/` (485),
`ffi/os_env.rs`, `ffi/os_time.rs` (298), `ffi/os_sleep.rs` (224), `ffi/printf.rs` (367),
`ffi/stdio_streams.rs` (83).

Même nature que §601. La sortie console est déjà à moitié en Axle (`console.axle` lie `puts` et
`fputs`). **Point dur** : `setEnv`/`unsetEnv` refusent une fois qu'un second thread existe ; ce
verrou est `concurrency/thread/spawn_latch.rs`, un atomique (§594), et le natif ne fait que le
rapporter (`.claude/docs/stdlib/sys.md`).

### §603 — Les noyaux SIMD sur les `vec<T,N>` d'Axle 🟡

**Où** : `simd_dispatch/{fma,reduce,vmath}.rs` (737 lignes) ; la sélection par CPU
(`cpu_features.rs`, 149) et `mod.rs` (85) restent à part.

Des boucles sur des lanes fixes, que les `vec<T,N>` et leurs builtins d'Axle savent exprimer.
Écrits en Axle, les noyaux sont visibles à LLVM, qui peut les plier dans l'appelant (c'est déjà
ce qu'obtient `vmath`, par `NATIVE_IR_LEAVES`).

**Ce que ça rapporte** : pour wasm, la sélection se fait à la compilation (`simd128` activé ou
non), sans détection CPU à l'exécution.

**Risque** : l'**exactitude numérique**. `sin` et `cos` à quatre lanes sont des polynômes dont
chaque bit de sortie compte ; le verrou d'IR doit comparer les résultats sur un corpus, pas
seulement la forme du code.

### §604 — Les exceptions : registre, libération, stash 🟡

**Où** : `exception/` (1 417 lignes) : `registry.rs` (143), `free.rs`, `stash.rs`, `context.rs`,
`payload.rs` (342), `native_throw.rs` (299), `slot.rs` (135), `panic.rs`, `verbose.rs`.

Le modèle est un **sondage après chaque appel** : un slot `(ptr, class_id)` et trois fonctions
(`__axle_throw`, `axle_has_exception`, `axle_take_exception`). Il n'y a ni `setjmp`, ni
`invoke`, ni dépilement, ce qui en fait le morceau le plus simple du runtime à convertir *dans
son principe*.

**Ce qui bloque** : le slot est thread-local (§593) et le registre de classes tient un
`RwLock` (§594). Une fois ces deux prérequis levés, `slot` et `registry` sont des candidats
directs. `payload.rs` porte le `compile_error!` de §585 de `wasm.md` : le convertir en Axle
ferait de sa mise en page une déclaration `extern "C" struct` vérifiée par §597.

### §605 — L'allocation à niveaux : arène, recycleurs, refcount `Shared` 🟠

**Où** : `mem/arena/` (1 423 lignes : `bump.rs`, `chunk.rs`, `finalizers.rs`, `slot.rs`,
`state.rs`), `mem/recycle/` (434), `mem/shared/` (539 : `refcount.rs`, `shared_obj.rs`).

C'est **le lot qui rapporte le plus en vitesse** : ce sont les chemins les plus chauds du
programme, et aujourd'hui ils sont des appels de fonction dans une archive. La régression
`arena_micro` à 70 ms venait d'appels `axle_arena_mark` / `reset` non inlinés. Écrits en Axle, le
bump et les en-têtes se plient dans le code appelant, avec les faits que sema établit (tailles
connues, non-nul).

**Ce qui bloque, par ordre** : §592 (l'état de l'arène), §593 (une arène par contexte
d'exécution, parquée au changement de tâche), §594 (le refcount atomique), §595 (le recycleur
alloue). C'est donc le lot le plus lourd en prérequis.

**Ce qui est déjà fait côté compilateur** : le refcount atomique est émis par le codegen
(`alloc/refcount/count.rs`), et les offsets d'en-tête sont des constantes `axle_common` avec
accesseurs de noyau. L'écrire en Axle **ne recréerait pas** ce que le codegen sait faire : il
faut décider qui possède la vérité, sous peine d'avoir deux écrivains du même fait (règle du
dépôt).

**Risque dominant** : des mesures. Le Rust a `noalias` sur ses références et omet les
vérifications de bornes ; un bump écrit en Axle qui garde ses `panic_oob` perdrait. Il faut les
accès `unsafe` non vérifiés partout et une comparaison d'IR avant/après.

**Garde** : `arena_micro` et l'`alloc_balanced`. **Hors lot** : `mem/arena/legacy.rs` (160) est
documenté comme jamais appelé par un programme compilé : à supprimer, pas à convertir.

### §606 — Le tas : niveau « énorme » et allocateur global 🟡

**Où** : `mem/heap/` (706 lignes) : `global_alloc.rs` (185), `memory.rs` (306), `huge_pages.rs`,
`mapping_move.rs`, `mmap_registry.rs`.

- `global_alloc.rs` n'est que l'allocateur **de Rust** (`GlobalAlloc` sur libc) : il disparaît
  avec le Rust qu'il sert.
- `memory.rs` (le niveau « énorme » : `mmap`, `mremap`, `madvise`) est l'endroit où un **port**
  fait sens : `mmap` sur unix, `VirtualAlloc` sur Windows, `memory.grow` en wasm. En Axle, ce
  sont trois fichiers de port derrière un même chemin de module.

### §607 — L'ordonnanceur de tâches 🟡

**Où** : `concurrency/` hors seams, environ 12 100 lignes de logique : `wait/` (1 030 : listes,
verrou réentrant, rwlock, sémaphore, latch), `channel/` (322), `task/` (1 688 : table, bloc de
contrôle), `carrier/` (1 560), `coro/` (3 073 avec `offload/` et `scheduler/`), `inbox/` (636),
`distribute/` (853), `synchronized/` (230), et une dizaine de fichiers de tête
(`frame_pool`, `refusal`, `blocker/`, …).

Ce sont des structures de données et des politiques, pas de l'appel système. **Convertibles en
principe**, mais seulement tous ensemble, parce qu'ils partagent la table de tâches et se
traitent par types Rust internes. Il faudrait §592, §593, §594 **et** une solution pour le
changement de pile (§608).

**Je ne le recommande pas maintenant** : le gain de vitesse est faible (le coût d'un
ordonnancement n'est pas l'appel de fonction), le risque est maximal (c'est le code qui a
produit les bugs de double-libération documentés dans la mémoire du dépôt), et en wasm ce lot se
coupe (`wasm.md` §588).

### §608 — Ce qui doit rester en Rust 🟢

Par construction, Axle n'a pas d'`asm`, ni d'accès aux signaux, ni aux primitives de thread :

| Morceau | Lignes | Pourquoi |
|---|---|---|
| `stack/switch/` (`x86_64_unix`, `x86_64_win64`, `aarch64_aapcs64`, `aarch64_win64`, `context`, `teb`, `activation_*`) | 824 | assembleur par architecture |
| `stack/grow*`, `stack/block*` | 1 240 | `SIGSEGV`/`SIGBUS`, `sigaltstack`, `mprotect`, vectored handler Windows |
| `sync/platform/` (`unix_futex`, `unix`, `windows`, `thread_id`) | 742 | `futex`, verrous noyau |
| `thread/os_sys_*`, `os_thread.rs` | 210 | `pthread_create`, `CreateThread` |

Ces fichiers sont la **couture OS minimale** du runtime après conversion. Le réacteur d'E/S n'y figure plus : voir §610. La réduire encore
supposerait une surface d'`asm` en ligne dans le langage, qui n'est pas proposée ici.

### §609 — Ce qui se coupe plutôt que de se convertir 🟢

| Morceau | Lignes | Décision |
|---|---|---|
| `profile/` (profilage de contexte d'appel, signaux d'arrêt) | 970 | reste Rust, absent d'un build limité |
| `host/` (nombre de CPU, tailles de cache, LLC) | 865 | reste Rust ; sans objet en wasm |
| `mem/stats/` (compteurs `--alloc-stats`) | 701 | reste Rust : c'est un instrument de test, pas un chemin chaud |
| `mem/arena/legacy.rs` | 160 | à supprimer (jamais appelé) |
| `simd_dispatch/cpu_features.rs` | 149 | reste Rust, remplacé par un choix à la compilation en wasm |

---

### §610 — Le réacteur d'E/S en Axle : un port par OS, symboles inchangés 🟡

**Où** : `crates/4-runtime/axle_reactor/src/` (1 246 lignes : `lib.rs` 270, `queue.rs` 396,
`waiters.rs` 309, `platform.rs` 96, `slot.rs` 79, `poller.rs` 63, `ids.rs` 33), et son appelant
`concurrency/coro/io_poller.rs` (252) avec ses tests de contrat
`io_poller_contract_tests.rs`.

**Ce que c'est aujourd'hui.** Une crate à part qui enveloppe `polling::Poller`, appelée **par
symbole C** (les noms de `axle_common::abi::reactor_symbol`). Elle n'est pas une crate séparée
par commodité : un `polling` dans le graphe de dépendances du runtime ramènerait dans chaque
programme la partie de `std` qui porte le hook de panique et le lecteur de backtrace. La doc de
`lib.rs` dit aussi que remplacer `polling` par un `epoll` / `kqueue` / IOCP écrit à la main ne
change **que cette crate**.

**La conversion.** Un module par OS, comme smalt (`tests/programs/smalt`, dont `axle.toml`
déclare `[port.win32]`, `[port.x11]`, `[port.wayland]`, et dont les backends appellent le système
par `extern "C" from "…"` et `extern "C" struct`) :

| Port | Appels | Remarque |
|---|---|---|
| Linux | `epoll_create1`, `epoll_ctl`, `epoll_wait` | le plus simple |
| macOS | `kqueue`, `kevent` | de même ordre |
| Windows | `CreateIoCompletionPort`, `GetQueuedCompletionStatusEx` | **le plus dur** : IOCP répond par *complétion*, le réacteur par *disponibilité* ; `polling` fait cette adaptation, à refaire |
| WASI | `poll_oneoff` | horloges et descripteurs de fichiers seulement, pas de sockets : c'est la cible la plus réduite |

Le réacteur est exporté sous les **mêmes symboles C** par des `extern "C" fn` avec corps
(`docs/src/interop/exporting.md`) : le runtime Rust et `io_poller` ne changent pas. Le motif
d'exclusion de `std` disparaît, puisque du code Axle n'en a pas.

**Ce qui est à traduire, et d'où.**

- `queue.rs` et `waiters.rs` (environ 700 lignes) : la logique du réacteur. Elle est dans le
  dépôt.
- **La partie qui parle à l'OS n'y est pas** : elle est dans la crate `polling`. Il faut la
  traduire depuis ses sources (publiques) ou l'écrire d'après les pages de manuel. Donner
  seulement les 1 246 lignes de `axle_reactor` ne traduit que la colle.

**Ce qui bloque.**

- **Une file d'événements par thread.** Le réacteur en garde une dans des thread-locals (4 sites :
  `poller.rs`, `queue.rs`, `slot.rs`). Soit §593, soit un contournement : la file vit dans une
  structure que l'appelant fournit à chaque appel. **À vérifier contre `io_poller`** : le
  contournement change la conception, ce n'est plus une traduction.
- L'état partagé entre threads (la fermeture d'un socket doit être postée à chaque thread de
  boucle d'événements) demande §594.
- La forme de `struct epoll_event` (empaquetée sur x86-64) et de `struct kevent` : un
  `extern "C" struct` par plateforme, avec le test de §597.

**Ce que ça rapporte.** La portabilité wasm (un port de plus, pas une réécriture), la
disparition de la dépendance `polling`, et la suppression d'une archive du lot des quatre
(`check_staticlib_set_is_complete.sh` et `tools/build-libs.sh` à tenir). **Pas de gain de vitesse
attendu** : le temps est dans l'attente du noyau.

**Non vérifié** : le contenu de `queue.rs` et de `waiters.rs`, le comportement exact de `polling`
sur IOCP, et que l'archive du réacteur peut être retirée sans casser un lien existant.

**Garde** : les tests de contrat de `io_poller` portés en échantillons `.axle`, rouges avant la
conversion ; un balayage `alloc_balanced` ; la comparaison des symboles `axle_reactor_*` avant et
après (13 noms dans `axle_common`).

---

## Le runtime sans `std`

### §757 — Les archives livrées sans `std` : `no_std` sur la toolchain stable, parité Windows 🔴

**L'invariant.** Le runtime, la stdlib native, TLS et le réacteur n'émettent **jamais** de panique
Rust : aucun binaire produit par Axle ne contient le rapporteur de panique de `std`, sa backtrace
(`gimli`, `addr2line`) ni le démangleur (`rustc_demangle`). Un cas impossible sort par la porte
d'Axle, `axle_panic_msg` / `axle_panic_oob` (`exception/panic.rs`) : `diag::report`, puis
`libc::exit(1)`.

**L'état mesuré (20 novembre 2026).** L'invariant ne tient que pour les archives de
`tools/build-libs.sh` (`std` recompilé, `-Cpanic=immediate-abort`, nightly). Celles qu'un
`cargo build` produit, et que lie `./target/release/axle`, le violent pour **tout** programme :

| Programme (`-O 2`, archives de `target/release`) | Taille | `rustc-demangle` |
|---|---|---|
| `fn main() : i32 { return 0; }` | 303 880 o | présent |
| `println(42)` | 309 448 o | présent |
| concaténation de chaînes | 309 448 o | présent |
| `ArrayList<i64>` + `add` + `size` | 315 320 o | présent |

**La racine, prouvée par bissection.** Ce n'est pas notre code : `return 0` n'exécute que `main` →
`__axle_exit` → `halt::exit` → `libc::exit`. C'est `.eh_frame` :

1. Le lien extrait un objet de `std`, `core` ou `alloc` dès qu'**un** objet chargé référence un de
   leurs symboles, même depuis du code mort : l'extraction d'archive précède le ramasse-miettes.
2. Ces objets sont précompilés avec déroulement : leurs CIE nomment `rust_eh_personality`.
3. `lld`, `bfd` et `gold` gardent la personnalité d'une CIE même quand aucune FDE n'est vivante.
   La personnalité atteint `core::panicking::panic_fmt`, puis `rust_begin_unwind`, le hook par
   défaut, la backtrace et le démangleur.

| Lien de `return 0` sur l'ensemble minimal (13 objets sur 363) | Taille | Démangleur |
|---|---|---|
| tel quel | 304 000 o | oui |
| `.eh_frame` retiré de tous les objets | 4 064 o | non |
| la table d'un seul objet `std` / `core` / `alloc` / `gimli` / `object` / `addr2line` remise | 270 216 à 293 752 o | oui |
| la table de notre runtime remise seule | 4 096 o | non |
| `.init_array` de `std` retiré | inchangé | oui |
| `p0.o` + le seul objet `axle_runtime` (sans `std`) | 4 096 o, exit 0 | non |

**Repro.** `ar x` de `target/release/libaxle_runtime.a` dans un dossier, puis
`clang-21 -fuse-ld=lld -no-pie -Wl,--gc-sections -Wl,-s p0.o -Wl,--start-lib <objets> -Wl,--end-lib -lpthread -ldl -lm -lrt -lutil`,
et `objcopy --remove-section=.eh_frame --remove-section=.rela.eh_frame` sur les objets. Le
`--why-live` de `lld` 21 plante sur ces archives (crash dans `markLive`, quel que soit le
symbole) : la bissection par objet, puis par section, est la méthode qui tranche.

**Conséquence.** Retirer nos propres appels de panique est nécessaire et **ne suffit pas** :
dès qu'un objet de `core` ou de `std` est tiré, sa table ramène tout. Deux sources, à fermer
toutes les deux.

**Source 1 — nos appels de panique.** Symboles non définis des objets `axle_*` de
`target/release` (relevé `nm -u`) :

| Archive | Objets `axle_*` avec au moins une arête de panique |
|---|---|
| `libaxle_runtime.a` | 16 |
| `libaxle_stdlib.a` (embarque le runtime) | 27 |
| `libaxle_tls.a` | 12 |
| `libaxle_reactor.a` | 10 |

| Forme Rust | Symbole tiré | Remplacement |
|---|---|---|
| `v[i]`, `&s[a..b]` | `panic_bounds_check`, `slice_index_fail` | index prouvé, ou `get` puis la porte d'Axle |
| `Vec::push` / `reserve`, `String` | `RawVec::grow_one`, `raw_vec::handle_error`, `handle_alloc_error` | croissance faillible (`try_reserve`) qui sort par la porte d'Axle |
| `unwrap()`, `expect()` | `option::unwrap_failed`, `expect_failed`, `result::unwrap_failed` | `match` explicite, refus en valeur |
| `format!` | `alloc::fmt::format::format_inner` | écriture dans un tampon fixe (`diag`) |
| `RefCell` | `panic_already_borrowed` | `Cell` / `UnsafeCell` sous invariant documenté |
| `thread_local!` avec niche | `thread::local::panic_access_error` | accesseur à `Option<R>` (voir `perf.md` §6.9) |
| `HashMap` | `hashbrown::raw::Fallibility::capacity_overflow` | table faillible |
| `assert!`, `%` sur diviseur variable | `assert_failed`, `panic_const_rem_by_zero` | test explicite vers la porte d'Axle |

**Source 2 — `std` lui-même.** Elle ne se ferme qu'en ne liant plus `std` : les crates livrées
passent en `#![no_std]` + `alloc` + `libc` (et Win32), avec :

- notre `#[panic_handler]`, qui appelle `axle_panic_msg` ;
- notre `rust_eh_personality` vide : les CIE de `core` / `alloc` la nomment, et la nôtre ne tire
  rien ;
- les crates livrées compilées en `panic = "abort"` (déjà dans `[profile.release]`).

**Le point bloquant : les variables par thread.** `thread_local!` n'existe que dans `std`, et
`#[thread_local]` est réservé au nightly. 57 sites dans 43 fichiers (arène, recycleurs, slot
d'exception, table de tâches, boîte aux lettres du porteur, file du réacteur), dont des chemins
chauds (le poll d'exception après chaque appel). Trois issues, à trancher avant le lot 3 :

| Option | Mécanisme | Coût | Rapport à la conversion |
|---|---|---|---|
| A | codegen émet les globales LLVM `thread_local` ; le runtime y accède par adresse | chantier compilateur ; aucun coût à l'exécution | « sema décide, codegen transcrit » : le compilateur connaît déjà l'ABI du runtime |
| B | les modules qui portent l'état par thread passent en Axle | dépend de §593 | avance la conversion |
| C | `pthread_getspecific` / `TlsGetValue` | un appel par accès, inacceptable sur le poll d'exception | aucun |

**Parité Windows dès le premier commit.** 27 fichiers ont une variante Windows. Chaque module
est réécrit sur libc **et** sur Win32 dans le même commit ; aucun régime mixte, la couture
multiplateforme reste vraie à chaque étape (`check_windows_cross.sh`).

**Ce qui passe en Axle au lieu d'être réécrit en Rust `no_std`.** Tout ce que ce fichier classe
déjà convertible : fonctions pures (§600), fichiers (§601), arguments / environnement / temps /
console (§602), noyaux SIMD (§603), puis réacteur (§610) une fois §593 tranché. Ce qui reste en
Rust est la couture OS de §608, réécrite en `no_std`.

**Les lots, dans l'ordre, un commit testé par lot :**

1. **Le garde-fou, rouge d'abord.** Un test d'intégration qui lie des programmes Axle (vide,
   console, chaînes, collections, exceptions, async) avec les archives ordinaires et refuse tout
   symbole ou chaîne de `rustc_demangle`, `gimli`, `std::panicking`. Il se resserre lot par lot ;
   un programme qui passe ne repasse jamais rouge.
2. **`axle_common`** : la partie que lit le runtime devient `core` + `alloc` ; le compilateur garde
   `std` (`cfg_attr(not(feature = "std"), no_std)`).
3. **`axle_runtime`** : `no_std`, panic handler, personnalité, libc / Win32, la solution retenue
   pour les variables par thread. À sa fin, un programme sans réseau ne lie plus `std` du tout.
4. **La stdlib native** : ce qui peut s'écrire en `.axle` y passe (§600 à §603), le reste en
   `no_std` sur libc / Win32.
5. **`axle_reactor` et `axle_tls`** en dernier : ils ne sont liés que par les programmes qui font
   du réseau. `polling` n'a pas de mode sans `std` (remplacé, §610) ; `rustls` en a un, à
   vérifier avec `ring`.
6. **Une passe `axle_internal_lint`** qui interdit, dans les crates livrées, `std::`,
   `unwrap`, `expect`, `format!`, l'index non prouvé et `RefCell` (règle Rust, pas un `check_*.sh`).

**Ce que ça rapporte.** Le plancher d'un binaire passe de ~300 Ko à quelques Ko **sans nightly** ;
`tools/build-libs.sh` et son nightly deviennent inutiles (et `llvm21-rust-pin` se simplifie).

**Non vérifié.** Que `rustls` + `ring` lient sans `std` dans notre configuration ; le coût réel de
l'option A sur le poll d'exception ; que `-Cpanic=abort` suffit à retirer les CIE de nos propres
objets.

**Garde** : le test du lot 1 ; la passe du lot 6 ; `perf.md` §6.9 (le plancher) se ferme avec
celle-ci.

---

## Ce qui resterait en Rust à la fin

Si §599 à §606 aboutissent : la **couture OS** de §608 (environ 3 000 lignes), l'ordonnanceur de
§607 (environ 12 100 lignes, tant qu'il n'est pas converti), le profilage, les compteurs et la
détection d'hôte (environ 2 700). Soit un peu **moins des deux tiers** du runtime actuel. Ce qui
part en Axle est la logique pure, l'allocation, les shims d'OS et le réacteur (§599 à §606 et
§610, environ 11 000 lignes), pas l'ordonnanceur : c'est lui qui pèse le plus, et c'est celui qu'on
convertit en dernier, ou jamais.

## Ordre proposé

1. **§598** (le harnais) et **§600** (fonctions pures) : on éprouve la méthode sans prérequis.
2. **§599** (les feuilles `rustc → .ll`) : le gain de simplicité le plus net.
3. **§601** et **§602** (shims d'OS en FFI avec ports) : le gain de portabilité, utile à
   `wasm.md`.
4. **§592**, **§593**, **§594** (décisions de langage) : à trancher ensemble, ils débloquent la suite.
5. **§603** (SIMD), puis **§604** (exceptions).
6. **§605** (allocation) : le gain de vitesse, une fois les prérequis posés et mesurés sur
   `arena_micro`.
7. **§606** (tas) avec les ports de `wasm.md`, et **§610** (réacteur) : `epoll` et `kqueue`
   d'abord, IOCP en dernier.
8. **§607** : seulement si une raison apparaît.

**§757** (le runtime sans `std`) se mène en parallèle : son lot 1 (le garde-fou) et le retrait de
nos appels de panique ne dépendent de rien ; son lot 3 attend la décision sur les variables par
thread (§593 ou l'option A).

## Ce qui n'est pas vérifié

- Qu'Axle ne sait pas déclarer un thread-local ni un état global modifiable (§592, §593) : à
  confirmer dans la grammaire.
- Que du code Axle écrit en pointeurs bruts atteint les performances du Rust sur un bump
  d'arène (§605) : aucune mesure.
- La forme de la liaison `build.rs` → `runtime.bc` pour du code qui a un état (aujourd'hui, 215
  lignes sans état).
- Que `@link(symbol = …)` peut nommer un module d'import wasm (§596).
- Le contenu de la plupart des fichiers : le classement vient des dépendances et du rôle.
