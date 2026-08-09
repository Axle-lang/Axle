# Perf runtime — Ordonnanceur de coroutines (réveil, parallélisme)

**Date:** 2026-07-13
**Lens:** perf — ordonnanceur de coroutines : modèle d'exécution (work-stealing ?), mécanique de réveil, churn par passe

Angle **ordonnancement/parallélisme**, distinct de `sprint-11/PERF_RUNTIME_CONCURRENCY_IO` qui visait le *contenu des rounds* (P2-a : `run_one_round` reprend le lock par coroutine ; P3-c : `take_runnable_tasks` churn ; P2-b : busy-tick 200 µs sur deps passives ; P1-b : offload spawn-par-op). Ces findings restent valides et sont **référencés, pas répétés**. La lentille neuve : la **structure d'exécution** de l'ordonnanceur — l'absence de work-stealing (une boucle mono-thread par thread OS, coroutines épinglées), la façon dont un thread d'event-loop est réveillé, et le coût par-passe de la boucle drain-until-stable. Lecture seule ; chiffres `(à confirmer)`. Fichiers : `crates/axle_runtime/src/coro_scheduler.rs`, `coro/{types,offload}.rs`.

---

## Résumé

L'ordonnanceur est un **event-loop coopératif mono-thread par thread OS** : `run_one_round` (`coro_scheduler.rs:283`) draine les coroutines runnable du `task_table` **local au thread**, les resume en séquence, et park via `poll(2)`. Il n'y a **aucun work-stealing** ni pool d'exécution partagé — une coroutine est épinglée à la boucle du thread qui l'a créée, et le seul moyen d'obtenir du parallélisme CPU est de `spawn` un thread OS (monde threads) ou d'offloader (un thread neuf par op, sprint-11 P1-b). Le modèle est cohérent et documenté (`concurrency/` : « deux mondes »), mais il plafonne le débit d'un fan-out de coroutines CPU-bound à **un seul cœur**, et le réveil des deps sans fd reste un busy-tick. Les coûts par-passe (Vec de runnable réalloué, TLS `RESUMING`/`PARK_DEP` battu 4× par resume, deux deref du mot d'état) sont mineurs.

| Sévérité | Sujet |
|---|---|
| S3 | Pas de work-stealing : coroutines épinglées à leur thread créateur → un fan-out de N coroutines CPU-bound sature 1 cœur, pas M |
| S3 | `take_runnable_tasks` réalloue un `Vec<RunnableCoro>` à chaque passe interne de la boucle drain-until-stable |
| S4 | 4 accès TLS (`RESUMING`/`PARK_DEP` set/get) + 2 deref du mot d'état par resume de coroutine |
| — | Renvois sprint-11 : batch settle (P2-a), busy-tick deps passives (P2-b), offload spawn-par-op (P1-b) |

---

## Findings

### [S3] — coro_scheduler.rs:283-377 — pas de work-stealing : coroutines épinglées, parallélisme plafonné à 1 cœur

**Problème.** `run_one_round` opère exclusivement sur `tasks()` — le `task_table` **thread-local** (`thread.rs`, accédé via `tasks().lock()`). Une coroutine créée sur le thread T est insérée dans la table de T et ne peut être resumée que par la boucle de T (`coro_scheduler.rs:286` draine `take_runnable_tasks` de la table locale). Il n'existe pas de file globale de tâches runnable ni de mécanisme par lequel un thread d'event-loop **inactif** volerait du travail à un thread **saturé**. Un programme qui `spawn`-async un millier de coroutines depuis `main` les exécute toutes sur la boucle de `main`, **en séquence**, sur un seul cœur — les autres cœurs restent oisifs quoi qu'il arrive.

**Pourquoi ça coûte.** C'est le trade-off assumé du modèle « deux mondes » : le monde async est coopératif mono-thread (pas de synchronisation sur l'état des machines, frames non-`Send` entre boucles), le parallélisme CPU passe par le monde threads (`spawn` → `Task<T>` sur un thread OS). Le coût apparaît quand un workload est **naturellement exprimé en coroutines mais CPU-bound** : sur une machine 16 cœurs, un fan-out de coroutines de calcul plafonne à 1/16 du débit crête, sans signal pour l'utilisateur. Les runtimes async à work-stealing (tokio multi-thread, Go) répartiraient ces machines sur tous les cœurs. Ici, seul l'offload (un thread neuf par op — sprint-11 P1-b) ou un `spawn` explicite déborde du cœur courant.

**Pourquoi c'est S3 (design) et non un bug.** L'épinglage garantit la soundness du modèle : les frames de coroutine ne traversent jamais de frontière de thread (les pointeurs `frame`/`resume` de `CoroTask` sont `Send` seulement parce que « the task table hands each to exactly one consumer », `coro/types.rs:45-49`). Introduire le work-stealing exigerait de rendre les frames migrables entre boucles — un changement de contrat majeur, pas une optimisation runtime locale. À traiter comme orientation d'architecture, à cadrer côté `concurrency/` avant tout code.

**Correction.** Aucune locale. Piste d'architecture : un **pool de M boucles d'event-loop** avec une file de tâches runnable partagée et des frames rendus migrables (frame heap-alloué déjà — `coro/types.rs:23` — mais le contrat single-consumer devrait être relâché avec la synchronisation adéquate). C'est un design à part entière (interaction avec l'IO-reactor par-thread, l'ownership des strings cross-frame, le protocole `PARK_DEP` thread-local). À documenter comme jalon, **pas** à implémenter au fil de l'eau. `(à confirmer — orientation)`.

**Réf.** `coro_scheduler.rs:283-377` (round sur table locale), `coro/types.rs:45-49` (contrat single-consumer des frames), `coro/offload.rs:42-47` (le seul débordement de cœur = thread neuf, sprint-11 P1-b) ; doc `concurrency/` « deux mondes ».

---

### [S3] — coro_scheduler.rs:285-289 — `take_runnable_tasks` réalloue un Vec par passe interne

**Problème.** La boucle drain-until-stable de `run_one_round` (`coro_scheduler.rs:285-375`) appelle `tasks().lock().take_runnable_tasks()` à **chaque passe interne** (`coro_scheduler.rs:286`), qui retourne un `Vec<RunnableCoro>` fraîchement alloué. Le short-circuit eager-IO (une machine qui avance sans parker est re-queue et repêchée à la passe suivante, `coro_scheduler.rs:264-282`) peut faire tourner plusieurs passes internes par round — chacune ré-allouant son `Vec` de runnable, puis le drop en fin de passe.

**Pourquoi ça coûte.** Une allocation + libération de `Vec` par passe interne, sur un chemin qui peut boucler N fois pour N awaits d'IO instantanément résolue (le motif que le short-circuit vise justement à accélérer). Le `RunnableCoro` embarque plusieurs champs (`id`, `resume`, `frame`, `frame_size`, `owned_str_offsets`, `owned_str_count`, `result_owns_string`, `coro_scheduler.rs:292-300`) → le `Vec` n'est pas trivial. Sur un fan-out dense de coroutines, ce churn d'allocation s'ajoute par passe.

**Correction.** Réutiliser un **scratch buffer thread-local** (`RefCell<Vec<RunnableCoro>>` remis à zéro par passe) plutôt qu'un `Vec` neuf à chaque `take_runnable_tasks` — même motif que le fix sprint-11 P2-e pour les `pollfd` du park. Se combine naturellement avec le batch-settle de sprint-11 P2-a (accumuler les outcomes dans le même scratch). Sémantique préservée (l'ensemble drainé est identique). `(à confirmer)`.

**Réf.** `coro_scheduler.rs:285-289` (`take_runnable_tasks` par passe), `:291-300` (`RunnableCoro`) ; motif de fix : sprint-11 CONCURRENCY_IO [P2-e].

---

### [S4] — coro_scheduler.rs:303-333 — TLS et deref du mot d'état par resume

**Problème.** Chaque resume de coroutine bat les cellules thread-local `RESUMING` et `PARK_DEP` **quatre fois** : `RESUMING.set(id)` (`:307`), `PARK_DEP.set(0)` (`:308`), `PARK_DEP.get()` (`:310`), `RESUMING.set(0)` (`:311`). Il lit aussi le mot d'état (word 0 du frame) **deux fois** par deref pointeur brut : `state_before` (`:303`) et `state_after` (`:333`).

**Pourquoi ce n'est que S4.** Les accès `thread_local!` sont bon marché (bloc TLS déjà résolu) et les deux deref du mot d'état sont des `load` alignés d'une ligne de cache déjà chaude (le frame vient d'être resumé). Négligeable par coroutine ; noté uniquement parce qu'il se multiplie par le nombre de resumes par round sur un fan-out dense. Le protocole `RESUMING`/`PARK_DEP` est le canal sans-lock entre la garde de ré-entrée et l'ordonnanceur (`coro/types.rs:74-83`) — il est là pour une raison, pas à supprimer.

**Correction.** Aucune isolée justifiée. Marginale : `state_before`/`state_after` pourraient être un seul deref si le resume retournait l'état, mais le contrat word-0 (`coro_scheduler.rs:302`) est plus simple à garder tel quel. Ne pas toucher sans un profil qui l'exhibe. `(marginal)`.

**Réf.** `coro_scheduler.rs:302-333` (resume + TLS + deref word-0), `coro/types.rs:74-83` (`RESUMING`/`PARK_DEP`).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S3 | 2 | Pas de work-stealing, coroutines épinglées → parallélisme 1 cœur (coro_scheduler.rs:283-377) ; `Vec` de runnable réalloué par passe (coro_scheduler.rs:286) |
| S4 | 1 | TLS `RESUMING`/`PARK_DEP` ×4 + deref word-0 ×2 par resume (coro_scheduler.rs:303-333) |
| — | 3 | Renvois sprint-11 : batch-settle P2-a, busy-tick P2-b, offload spawn-par-op P1-b |

**Verdict.** L'ordonnanceur est un event-loop coopératif **mono-thread par thread OS**, sain et sound par construction — les frames de coroutine ne traversent jamais de frontière de thread, ce qui rend le contrat `Send` single-consumer trivialement correct. Le fait structurant, et le seul finding à impact potentiel large, est l'**absence de work-stealing** : un fan-out de coroutines CPU-bound plafonne à un cœur, le parallélisme ne venant que du monde threads (`spawn`) ou de l'offload (un thread neuf par op). Ce n'est **pas** un patch runtime — c'est une orientation d'architecture (pool de boucles + frames migrables) à cadrer côté `concurrency/` avant tout code, car elle relâcherait le contrat single-consumer qui garantit aujourd'hui la soundness. Les coûts par-passe (Vec de runnable réalloué, churn TLS) sont mineurs et se règlent avec les scratch-buffers/batch déjà tracés sprint-11. **Rien à corriger dans le runtime seul ; le levier réel (work-stealing) est un jalon de design, pas une optimisation.** À protéger : le short-circuit eager-IO, le protocole sans-lock `PARK_DEP`, le contrat word-0.
