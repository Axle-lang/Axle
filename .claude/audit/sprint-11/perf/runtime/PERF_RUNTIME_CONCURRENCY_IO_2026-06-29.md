# Perf runtime — Concurrence/IO

**Date:** 2026-06-29
**Lens:** perf

Lentille : surcoût concurrence/IO du runtime C-ABI (`crates/axle_runtime/src/`).
Audit en lecture seule, sémantique préservée + aucune course introduite. Tout
chiffre marqué `(à confirmer)` n'a pas été mesuré (consigne : pas de `bench`,
pas d'édition). Les renvois pointent du code réel `fichier:ligne`.

---

## Résumé

**P1 (hot)**
- **[P1-a]** `advance_io_round` ré-attaque **toutes** les IO en attente à chaque
  round et **ignore les `revents` de `poll(2)`** → amplification syscall O(N)
  par réveil (N = sockets en attente). `coro_scheduler.rs:18`, `:176`.
- **[P1-b]** `register_offload` spawn **un thread OS neuf par opération**
  bloquante (DNS, fichier, HTTP) — pas de pool, malgré la doc « libuv-style ».
  `coro/offload.rs:42`.
- **[P1-c]** `axle_mutex_lock`/`unlock` sérialisent **tous** les `synchronized`
  du process derrière **un** verrou de registre global (même sur clés
  distinctes) + `Arc::clone` + 2 atomiques inconditionnelles par entrée.
  `mutex.rs:127`, `:171`, `:48`.

**P2**
- **[P2-a]** `run_one_round` reprend le verrou de table **par coroutine** dans la
  phase de settle au lieu de batcher. `coro_scheduler.rs:321/339/343`.
- **[P2-b]** Offload/Thread sondés en *passive poll* à 200 µs : attendre une
  offload = réveil toutes les 200 µs (pas de notification de complétion).
  `coro/types.rs:15`, `coro_scheduler.rs:141`.
- **[P2-c]** Compteurs `LOCKS`/`UNLOCKS` atomiques **inconditionnels** sur chaque
  lock/unlock (cache-line partagée). `mutex.rs:48`, `:129`, `:173`.
- **[P2-d]** `synchronized` paie le coût plein même en mono-thread ; pas de
  court-circuit `threads_spawned()` (les collections, elles, l'ont). `mutex.rs:127`.
- **[P2-e]** Park reconstruit le `Vec<PollInterest>` + le `Vec<pollfd>` à chaque
  park (2 allocations + lock + O(N)). `coro_scheduler.rs:162`, `:177`.

**P3**
- **[P3-a]** `MAX_PARK = 50 ms` → réveils périodiques refaisant le sweep IO complet.
  `coro_scheduler.rs:139`.
- **[P3-b]** `axle_future_is_done` verrouille la table globale à **chaque** garde
  de ré-entrée (un lock par point de suspension). `coro/mod.rs:134`.
- **[P3-c]** `take_runnable_tasks` : churn lock/unlock par passe interne. `coro_scheduler.rs:282`.
- **Déjà optimisé (à préserver)** : `FxI64Hasher` sur la table de handles ;
  `frame_pool` (recyclage mono-thread des frames) ; double round-trip de lock
  borné à 2 dans `advance_io_round`.

---

## Findings

### [P1-a] — **coro_scheduler.rs:18** (`advance_io_round`) + **:176** (`poll_fds`)

**Coût.** Chaque round, `advance_io_round` fait `drain_io()` (toutes les IO
pendantes), puis appelle `try_complete()` (une tentative syscall non-bloquante :
`accept`/`recv`/`send`…) sur **chacune**, puis ré-insère. Le `poll(2)` du park
(`poll_fds`, `:176`) calcule pourtant les `revents` mais **ignore le résultat**
(commentaire `:174` : « The result is deliberately ignored — the next round's
non-blocking attempts are the source of truth »). Conséquence : sur un serveur
avec N connexions en attente dont 1 devient prête, le round réveillé exécute
**N tentatives syscall** (N-1 renvoient `EWOULDBLOCK`). C'est un modèle de
réacteur où la *readiness* `poll` n'est jamais exploitée pour cibler les
tentatives — amplification syscall linéaire en connexions inactives.

`(à confirmer)` : ordre de grandeur N syscalls/réveil pour N sockets parkées ;
sur 1000 connexions idle, ~1000 `recv` jetés par événement.

**Fix.** Faire de `poll_fds` un producteur d'ensemble-prêt : il connaît déjà
`interests` (donc les fds) et écrit `revents`. Renvoyer les fds marqués prêts et
ne ré-attaquer `try_complete` que sur ceux-là (plus le chemin *eager* inline de
`register_io_eager`, déjà ponctuel). Cela exige de corréler `PollInterest` →
`handle` (aujourd'hui `pending_io_interests` jette la correspondance,
`coro_scheduler.rs:162`) : construire un `Vec<(fd, handle)>` ou indexer `io_ids`
par fd. Les IO sans fd exploitable (aucune dans `Io` — ce sont les `Offload`)
restent inchangées. Niveau-déclenché préservé : un fd encore prêt re-signalé au
prochain `poll`. `(à confirmer)` la sémantique exacte vs sockets à lectures
partielles (un `recv` partiel laissant des données : `poll` le re-signalera, donc OK).

**Gain attendu.** Passage de O(N_total) à O(N_prêts) syscalls par réveil. Sur un
serveur à connexions majoritairement idle, réduction d'un à deux ordres de
grandeur du trafic syscall du réacteur `(à confirmer)`.

**Ref.** `coro_scheduler.rs:18-46`, `:154-191`, `:162-170` ; doc
`.claude/docs/concurrency/io-reactor.md` §« Scheduler round » / §« Park ».

---

### [P1-b] — **coro/offload.rs:42** (`register_offload`)

**Coût.** `register_offload` fait `std::thread::spawn(work)` **par appel**. Tout
`await` sur une opération sans fd de readiness — résolution DNS (`net/dns.rs`),
`HttpClient` get/post async, `connectAsync` par hostname, fallback d'écriture
socket bloquante — crée et détruit un thread OS complet. Un spawn = `clone(2)` +
réserve de pile (souvent 2 Mio en VM) + init TLS + join. La doc parle pourtant de
« the libuv-style pool side » (`offload.rs:6`) : il n'y a **pas** de pool.

`(à confirmer)` : ~10–50 µs par spawn+join + pression mémoire/TLB ; sur un client
HTTP en rafale (centaines de requêtes), domine la latence par-requête.

**Fix.** Un pool de workers borné : une file de travail (`crossbeam` ou
`Mutex<VecDeque<Box<dyn FnOnce>>>` + `Condvar`) servie par K threads persistants.
`register_offload` pousse le job et enregistre une `TaskEntry::Offload` réveillée
par notification (cf. [P2-b]) plutôt qu'un `JoinHandle` jetable. Sémantique
identique (travail bloquant hors event-loop, erreur levée sur le thread
consommateur via `OffloadOutcome`). Préserve l'isolation TLS (le worker capte son
raise dans `OffloadOutcome`, déjà le cas). Aucune course nouvelle : la file est le
seul point de partage.

**Gain attendu.** Élimination du coût spawn/join par opération ; latence
DNS/HTTP/fichier dominée par l'IO réelle, non par la création de thread `(à confirmer)`.

**Ref.** `coro/offload.rs:38-47` ; `task_table.rs:65-74` ; doc
`io-reactor.md` §« Offload workers ».

---

### [P1-c] — **mutex.rs:127** (`axle_mutex_lock`) / **:171** (`axle_mutex_unlock`)

**Coût.** Le « fast path » non contendu reste cher. Chaque `synchronized(lock)` :
1. `axle_mutex_lock` : `keys().lock()` (verrou **global** `Mutex<HashMap>`) +
   `entry(key)` (hash + probe) + `Arc::clone` (inc atomique) + `refs += 1`, puis
   relâche le verrou, **ensuite** teste `owner_tid` (`mutex.rs:131-156`).
2. `axle_mutex_unlock` : `keys().lock()` pour le lookup + `Arc::clone`
   (`:175-191`), puis une **seconde** prise `keys().lock()` pour l'éviction
   (`:226-237`).

Soit **3 acquisitions du verrou de registre global** + 2 `Arc::clone`/drop
(4 incs/decs atomiques) par section critique. Surtout, le registre étant unique,
**deux threads verrouillant des clés différentes contendent sur `keys().lock()`** :
le mécanisme censé donner du parallélisme le sérialise.

`(à confirmer)` : 50–100 ns/entrée non contendue ; sous multithread, le verrou de
registre devient le point chaud, pas le `RawMutex` par clé.

**Fix.**
- *Court terme runtime* : **sharder** le registre en S stripes
  (`[Mutex<HashMap>; S]` indexé par `hash(key) & (S-1)`) → contention inter-clés
  divisée par S sans changer la sémantique.
- *Court-circuit mono-thread* : si `!threads_spawned()`, un `synchronized` est
  sémantiquement un no-op — sauter lock **et** unlock (comme les collections,
  cf. [P2-d]).
- *Fix propre (sema/codegen, hors runtime)* : loger l'état du verrou **dans
  l'objet** (mot de verrou embarqué pointé par `lock_ptr`) plutôt qu'un registre
  global indexé par adresse → zéro lookup, zéro `Arc`, zéro verrou global. C'est
  le fait à stamper côté front-end ; le runtime ne ferait que lire le mot.

**Gain attendu.** Suppression du goulot de sérialisation cross-clé ; entrée
non-contendue ramenée à 1 atomique (ou 0 en mono-thread) `(à confirmer)`.

**Ref.** `mutex.rs:127-161`, `:171-238` ; doc `thread-world.md` §« THREADS_SPAWNED ».

---

### [P2-a] — **coro_scheduler.rs:321 / :339 / :343** (`run_one_round`, phase settle)

**Coût.** Dans la boucle interne sur les `runnable`, chaque coroutine terminée /
parquée reprend **son propre** `tasks().lock()` : `insert_done` (`:321`, `:339`)
ou `park`/`mark_runnable` (`:343-355`). Pour N coroutines runnable, N
acquisitions de verrou dans la phase de settle — alors que `advance_io_round`
(`:40-44`) montre le bon pattern : collecter les `(id, entry)` puis réinsérer
sous **une** prise.

`(à confirmer)` : N CAS atomiques (parking_lot non contendu ~quelques ns) par
round ; négligeable à N petit, visible sur un fan-out de coroutines.

**Fix.** Accumuler les transitions `(id, Outcome)` dans un `Vec` local pendant la
boucle de resume (les teardown de frame restant hors lock), puis appliquer tout
sous une acquisition unique, comme `advance_io_round`.

**Gain attendu.** N→1 acquisition par passe ; gain croissant avec la densité de
coroutines `(à confirmer)`.

**Ref.** `coro_scheduler.rs:279-371` ; `task_table.rs:191-233`.

---

### [P2-b] — **coro/types.rs:15** (`THREAD_POLL_TICK`) + **coro_scheduler.rs:141** (`park_with_cap`)

**Coût.** `Thread`/`Offload` n'ont pas de fd : `axle_future_is_done` les sonde par
`jh.is_finished()` (`coro/mod.rs:137-138`) et, quand seules des deps passives
restent, `park_with_cap` fait `thread::sleep(THREAD_POLL_TICK=200 µs)` puis
re-sonde (`coro_scheduler.rs:155-157`, `:141-160`). Attendre une offload de 5 ms =
~25 réveils + relock + re-sonde ; sous charge, ~5000 réveils/s tant qu'une
offload est pendante. Busy-wait à granularité 200 µs.

**Fix.** Notifier la complétion : le worker (offload ou spawn), en finissant,
signale une `Condvar`/`std::thread::Thread::unpark` sur le thread d'event-loop
parqué, qui park alors *sans* tick (ou jusqu'au prochain timer). Couplé à [P1-b],
le pool de workers porte naturellement ce signal. Sémantique préservée (consommé
par `await`, erreur levée côté consommateur).

**Gain attendu.** Latence de réveil offload ramenée du tick 200 µs à immédiat ;
suppression du busy-wakeup CPU `(à confirmer)`.

**Ref.** `coro/types.rs:11-15` ; `coro_scheduler.rs:141-160` ; `coro/consume.rs:65-89`.

---

### [P2-c] — **mutex.rs:48-51 / :129 / :173** (`LOCKS` / `UNLOCKS`)

**Coût.** Deux `AtomicU64::fetch_add` **inconditionnels** sur chaque lock et
chaque unlock (`:129`, `:173`), décrits comme « Debug counters » mais **non**
gardés par `cfg`. Sous multithread, ces deux compteurs sont une cache-line
partagée touchée par tous les threads à chaque section critique → faux-partage et
contention pure, hors de tout bénéfice en release. Le commentaire (`:25-27`) dit
qu'ils existent pour « the existing balance test in axle_codegen ».

**Fix.** Gater derrière `#[cfg(debug_assertions)]` (ou une feature `mutex-counters`)
et exposer les accesseurs `locks_count`/`unlocks_count` sous le même gate. Le test
de balance reste vert en debug ; release ne paie rien.

**Gain attendu.** Suppression de 2 atomiques contendues par section critique en
release ; pertinent dès que plusieurs threads entrent des `synchronized` `(à confirmer)`.

**Ref.** `mutex.rs:46-51`, `:126-161`, `:170-238`, `:286-296`.

---

### [P2-d] — **mutex.rs:127** (court-circuit mono-thread absent)

**Coût.** Un programme mono-thread utilisant `synchronized` paie le coût plein
([P1-c]) alors qu'aucune course n'est possible. Le runtime expose déjà
`threads_spawned()` (`thread.rs:61`) et les *handles* de collections s'en servent
pour sauter le verrouillage (`thread-world.md` §« THREADS_SPAWNED »), mais
`mutex.rs` ne le consulte pas.

**Fix.** En tête de `axle_mutex_lock`/`unlock`, si `!threads_spawned()`, retourner
immédiatement (no-op symétrique). `(à confirmer)` : risque de bord si un `spawn`
intervient entre un lock et son unlock dans le même programme — à cadrer (p.ex.
ne court-circuiter que si l'on peut garantir lock+unlock dans la même fenêtre
mono-thread, ou accepter le même contrat que les collections qui basculent au
premier spawn). À valider vs invariants avant d'implémenter.

**Gain attendu.** `synchronized` ramené à ~0 coût pour tout le corpus
mono-thread (le cas dominant des programmes Axle) `(à confirmer)`.

**Ref.** `mutex.rs:127-161` ; `thread.rs:56-67` ; `frame_pool.rs:116-136` (même pattern de gate).

---

### [P2-e] — **coro_scheduler.rs:162** (`pending_io_interests`) + **:177** (`poll_fds`)

**Coût.** Chaque park : `pending_io_interests` prend le verrou de table, itère
`io_ids` et alloue un `Vec<PollInterest>` (`:162-170`) ; puis `poll_fds` alloue un
second `Vec<libc::pollfd>` (`:177-184`). Deux allocations + 1 lock + O(N) par
park, sur un chemin pris à chaque idle.

**Fix.** Réutiliser un scratch buffer thread-local (`RefCell<Vec<pollfd>>`)
remis à zéro à chaque park ; ou construire directement le `Vec<pollfd>` en
itérant `io_ids` une fois (fusionner les deux passes). Couplé à [P1-a] qui de
toute façon refond ce chemin pour renvoyer l'ensemble-prêt.

**Gain attendu.** 0 allocation par park sur le chemin chaud du réacteur `(à confirmer)`.

**Ref.** `coro_scheduler.rs:141-191` ; `task_table.rs:300-307` (`for_each_io`).

---

### [P3-a] — **coro_scheduler.rs:139** (`MAX_PARK = 50 ms`)

**Coût.** Plafond de park à 50 ms : même sans timer proche, le loop se réveille
≤20×/s et, s'il reste des IO pendantes, refait le sweep complet ([P1-a]) à chaque
réveil. Compromis latence/réactivité documenté (`:135-139`) ; le coût n'apparaît
qu'avec [P1-a] non corrigé.

**Fix.** Avec [P1-a] corrigé (attaques ciblées par readiness), un réveil
périodique devient quasi-gratuit ; sinon, augmenter le cap quand aucune IO neuve
n'a été enregistrée depuis le dernier park (compteur de génération `io_ids`).

**Gain attendu.** Marginal seul ; surtout : ne plus amplifier [P1-a] sur loop idle.

**Ref.** `coro_scheduler.rs:135-160`.

---

### [P3-b] — **coro/mod.rs:134** (`axle_future_is_done`)

**Coût.** `axle_future_is_done` prend `tasks().lock()` pour chaque peek. C'est la
garde de ré-entrée plantée par codegen à **chaque** point de suspension d'une
machine async ; N coroutines interleavées → un lock global par check de
suspension par round.

**Fix.** Difficile à éliminer sans changer le protocole (le peek doit lire l'état
partagé). Atténuation : lorsque `RESUMING != 0` (dans un resume), la machine va de
toute façon être parquée par le scheduler via `PARK_DEP` — on pourrait court-
circuiter le re-lock en laissant le scheduler trancher la readiness sur l'état
déjà drainé. À cadrer avec le protocole `PARK_DEP` (`mod.rs:147-150`).

**Gain attendu.** Réduction du nombre de prises de verrou global par round à forte
densité de coroutines `(à confirmer)`.

**Ref.** `coro/mod.rs:132-151` ; `coro/types.rs:67-76`.

---

### [P3-c] — **coro_scheduler.rs:282** (`take_runnable_tasks`)

**Coût.** Chaque passe interne du `loop` de `run_one_round` reprend le verrou pour
drainer `runnable` (`task_table.rs:246-264`), puis le relâche pour resume, puis
[P2-a] le reprend par coroutine. Churn lock/unlock par passe.

**Fix.** Fusionner avec le batch de [P2-a] : drainer + ré-appliquer les outcomes
sous des sections de verrou minimisées et regroupées.

**Gain attendu.** Couvert par [P2-a].

**Ref.** `coro_scheduler.rs:279-371` ; `task_table.rs:246-264`.

---

## Synthèse priorisée

| # | Lieu | Coût | Fix | Gain attendu | Course ? |
|---|---|---|---|---|---|
| **P1-a** | `coro_scheduler.rs:18`,`:176` | O(N) syscalls/réveil (readiness `poll` ignorée) | `poll_fds` renvoie l'ensemble-prêt ; n'attaquer que les fds prêts | O(N_total)→O(N_prêts) syscalls | non |
| **P1-b** | `coro/offload.rs:42` | 1 thread OS spawn+join / op bloquante | pool de workers borné + file | latence DNS/HTTP/fichier ≪ | non (file = seul partage) |
| **P1-c** | `mutex.rs:127`,`:171` | registre global sérialise tous les `synchronized` + `Arc` + 2 atomiques | sharder le registre / no-op mono-thread / mot de verrou dans l'objet (sema) | contention cross-clé supprimée | non |
| **P2-a** | `coro_scheduler.rs:321/339/343` | N locks/round en settle | batcher les outcomes (comme `advance_io_round`) | N→1 lock/passe | non |
| **P2-b** | `coro/types.rs:15` | busy-wakeup offload @200 µs | notification de complétion (condvar/unpark) | réveil immédiat, 0 spin | non |
| **P2-c** | `mutex.rs:48`,`:129`,`:173` | 2 atomiques inconditionnelles/section | `#[cfg(debug_assertions)]` | 0 atomique en release | non |
| **P2-d** | `mutex.rs:127` | coût plein en mono-thread | court-circuit `threads_spawned()` | `synchronized` ≈ gratuit mono-thread | à cadrer |
| **P2-e** | `coro_scheduler.rs:162`,`:177` | 2 allocs + lock/park | scratch thread-local / passe unique | 0 alloc/park | non |
| **P3-a** | `coro_scheduler.rs:139` | réveils 20×/s amplifiant P1-a | dépend de P1-a | marginal | non |
| **P3-b** | `coro/mod.rs:134` | 1 lock global/garde de suspension | court-circuit via `PARK_DEP` (à cadrer) | moins de locks/round | non |
| **P3-c** | `coro_scheduler.rs:282` | churn lock/passe | fusionner avec P2-a | couvert par P2-a | non |

**Trois leviers structurants** : (1) le réacteur exploite enfin la readiness
`poll` au lieu de balayer toutes les IO (**P1-a**) ; (2) un pool de workers
remplace le spawn-par-op des offloads (**P1-b**) ; (3) le verrou de registre
mutex cesse de sérialiser des clés indépendantes — idéalement en logeant l'état
du verrou dans l'objet (fait à stamper côté front-end), sinon en shardant et en
court-circuitant le mono-thread (**P1-c**, **P2-d**).

**Déjà bon, à préserver** : `FxI64Hasher` (table de handles, `task_table.rs:82`),
`frame_pool` recyclant les frames coroutine/spawn en mono-thread
(`frame_pool.rs`), et le plafond à 2 round-trips de verrou dans
`advance_io_round`. Aucune optimisation listée n'altère la sémantique observable
ni n'introduit de course (toutes préservent le canal d'exception unique et
l'ownership des frames/strings cross-thread).
