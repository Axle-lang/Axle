# Perf runtime — Ordonnanceur de coroutines (réveil, parallélisme)

**Date:** 2026-07-13
**Lens:** perf — ordonnanceur de coroutines : modèle d'exécution (work-stealing ?), mécanique de réveil, churn par passe

Angle **ordonnancement/parallélisme**, distinct de `sprint-11/PERF_RUNTIME_CONCURRENCY_IO` qui visait le *contenu des rounds*. La lentille neuve : la **structure d'exécution** de l'ordonnanceur — l'absence de work-stealing (une boucle mono-thread par thread OS, coroutines épinglées), la façon dont un thread d'event-loop est réveillé, et le coût par-passe de la boucle drain-until-stable. Lecture seule ; chiffres `(à confirmer)`. Fichiers : `crates/4-runtime/axle_runtime/src/concurrency/{coro_scheduler.rs, coro_round.rs, task_table.rs, thread.rs}`, `concurrency/coro/{types,offload}.rs`.

---

## Résumé

L'ordonnanceur est un **event-loop coopératif mono-thread par thread OS** : `run_one_round` (`coro_round.rs:64`) draine les coroutines runnable du `task_table` **local au thread** (`with_tasks`, `thread.rs:107-109`, sur le `TASKS` thread-local `:91`), les resume en séquence, et park sur la file d'événements de l'OS (`coro_scheduler.rs:193` → `io_poller::wait_ready`). Il n'y a **aucun work-stealing** ni pool d'exécution partagé pour les coroutines — une coroutine est épinglée à la boucle du thread qui l'a créée, et le seul moyen d'obtenir du parallélisme CPU est de `spawn` un thread OS (monde threads) ou d'offloader (pool borné de workers persistants, `coro/offload.rs:185-237`). Le modèle est cohérent et documenté (`concurrency/` : « deux mondes »), mais il plafonne le débit d'un fan-out de coroutines CPU-bound à **un seul cœur**. Les coûts par-passe (Vecs de runnable réalloués, TLS `RESUMING`/`PARK_DEP` battu 7× par resume, deux deref du mot d'état) sont mineurs.

| Sévérité | Sujet |
|---|---|
| S3 | Pas de work-stealing : coroutines épinglées à leur thread créateur → un fan-out de N coroutines CPU-bound sature 1 cœur, pas M |
| S3 | `take_runnable_tasks` réalloue deux `Vec` à chaque passe interne de la boucle drain-until-stable |
| S4 | 7 accès TLS (`RESUMING`/`PARK_DEP` save/set/get/restore) + 2 deref du mot d'état par resume de coroutine |

---

## Findings

### [S3] — coro_round.rs:64-207 — pas de work-stealing : coroutines épinglées, parallélisme plafonné à 1 cœur

**Problème.** `run_one_round` opère exclusivement sur le `task_table` **thread-local** (`thread.rs:91`, accédé via `with_tasks`, `:107-109` — un `RefCell`, pas un `Mutex`). Une coroutine créée sur le thread T est insérée dans la table de T et ne peut être resumée que par la boucle de T (`coro_round.rs:67` draine `take_runnable_tasks` de la table locale). Il n'existe pas de file globale de tâches runnable ni de mécanisme par lequel un thread d'event-loop **inactif** volerait du travail à un thread **saturé**. Un programme qui `spawn`-async un millier de coroutines depuis `main` les exécute toutes sur la boucle de `main`, **en séquence**, sur un seul cœur — les autres cœurs restent oisifs quoi qu'il arrive.

**Pourquoi ça coûte.** C'est le trade-off assumé du modèle « deux mondes » : le monde async est coopératif mono-thread (pas de synchronisation sur l'état des machines, frames non-`Send` entre boucles), le parallélisme CPU passe par le monde threads (`spawn` → `Task<T>` sur un thread OS). Le coût apparaît quand un workload est **naturellement exprimé en coroutines mais CPU-bound** : sur une machine 16 cœurs, un fan-out de coroutines de calcul plafonne à 1/16 du débit crête, sans signal pour l'utilisateur. Les runtimes async à work-stealing (tokio multi-thread, Go) répartiraient ces machines sur tous les cœurs. Ici, seul l'offload (pool borné de workers persistants, `coro/offload.rs:185-237`, soumission `:367`) ou un `spawn` explicite déborde du cœur courant — et l'offload prend un *job*, pas une coroutine : il ne migre aucune frame.

**Pourquoi c'est S3 (design) et non un bug.** L'épinglage garantit la soundness du modèle : les frames de coroutine ne traversent jamais de frontière de thread (les pointeurs `frame`/`resume` de `CoroTask` sont `Send` seulement parce que « the task table hands each `CoroTask` to exactly one consumer — the thread that resumes it — and never aliases the raw frame / resume pointers across threads », `coro/types.rs:146-150`). Introduire le work-stealing exigerait de rendre les frames migrables entre boucles — un changement de contrat majeur, pas une optimisation runtime locale. À traiter comme orientation d'architecture, à cadrer côté `concurrency/` avant tout code.

**Correction.** Aucune locale. Piste d'architecture : un **pool de M boucles d'event-loop** avec une file de tâches runnable partagée et des frames rendus migrables (frame heap-alloué déjà, mais le contrat single-consumer devrait être relâché avec la synchronisation adéquate). C'est un design à part entière (interaction avec le poller par-thread — un `Poller` par boucle, `io_poller.rs:38` —, l'ownership des strings cross-frame, le protocole `PARK_DEP` thread-local). À documenter comme jalon, **pas** à implémenter au fil de l'eau. `(à confirmer — orientation)`.

**Réf.** `coro_round.rs:64-207` (round sur table locale), `thread.rs:91,107-109` (la table thread-local), `coro/types.rs:146-150` (contrat single-consumer des frames), `coro/offload.rs:185-237,367` (le débordement de cœur = pool de workers, pas migration de frame) ; doc `concurrency/` « deux mondes ».

---

### [S3] — task_table.rs:278-296 — `take_runnable_tasks` réalloue deux Vecs par passe interne

**Problème.** La boucle drain-until-stable de `run_one_round` (`coro_round.rs:66-207`) appelle `with_tasks(|t| t.take_runnable_tasks())` à **chaque passe interne** (`coro_round.rs:67`), et `take_runnable_tasks` (`task_table.rs:278`) alloue **deux** `Vec` frais par appel : la liste d'ids (`:279`) puis le `collect` des `RunnableCoro` (`:296`). Le short-circuit eager-IO (une machine qui avance sans parker est re-queue par `mark_runnable`, `coro_round.rs:189`, et repêchée à la passe suivante) peut faire tourner plusieurs passes internes par round — chacune ré-allouant ses deux `Vec`, puis les droppant en fin de passe.

**Pourquoi ça coûte.** Deux allocations + libérations par passe interne, sur un chemin qui peut boucler N fois pour N awaits d'IO instantanément résolue (le motif que le short-circuit vise justement à accélérer). Le `RunnableCoro` embarque plusieurs champs (`id`, `resume`, `frame`, `frame_size`, `owned_str_offsets`, `owned_str_count`, `result_drop`, `task_table.rs:121-131`) → le `Vec` n'est pas trivial. Sur un fan-out dense de coroutines, ce churn d'allocation s'ajoute par passe.

**Correction.** Réutiliser un **scratch buffer thread-local** (`RefCell<Vec<RunnableCoro>>` remis à zéro par passe) plutôt que des `Vec` neufs à chaque `take_runnable_tasks` — le même motif que le `EVENTS: RefCell<Events>` réutilisé du poller (`io_poller.rs:45`). Sémantique préservée (l'ensemble drainé est identique). `(à confirmer)`.

**Réf.** `task_table.rs:278-296` (les deux allocations), `:121-131` (`RunnableCoro`), `coro_round.rs:67` (l'appel par passe), `:189` (la re-queue qui fait boucler).

---

### [S4] — coro_round.rs:85-143 — TLS et deref du mot d'état par resume

**Problème.** Chaque resume de coroutine bat les cellules thread-local `RESUMING` et `PARK_DEP` **sept fois** (`coro_round.rs:95-98`, `:113-115`) : `RESUMING.get()` et `PARK_DEP.get()` pour sauvegarder, `RESUMING.set(id)`, `PARK_DEP.set(0)`, `PARK_DEP.get()`, puis `RESUMING.set(prev)` et `PARK_DEP.set(prev)` pour restaurer. Il lit aussi le mot d'état (word 0 du frame) **deux fois** par deref pointeur brut : `state_before` (`:85`) et `state_after` (`:143`).

**Pourquoi ce n'est que S4, et pourquoi c'est sept et non quatre.** Le save-and-restore a remplacé une remise à zéro parce que celle-ci cassait la ré-entrée sur un `await` inline imbriqué (rationale `coro_round.rs:88-94`) — c'est de la correction, pas du gras. Les accès `thread_local!` sont bon marché (bloc TLS déjà résolu) et les deux deref du mot d'état sont des `load` alignés d'une ligne de cache déjà chaude (le frame vient d'être resumé). Négligeable par coroutine ; noté uniquement parce qu'il se multiplie par le nombre de resumes par round sur un fan-out dense. Le protocole `RESUMING`/`PARK_DEP` est le canal sans-lock entre la garde de ré-entrée et l'ordonnanceur — il est là pour une raison, pas à supprimer.

**Correction.** Aucune isolée justifiée. Marginale : `state_before`/`state_after` pourraient être un seul deref si le resume retournait l'état, mais le contrat word-0 est plus simple à garder tel quel. Ne pas toucher sans un profil qui l'exhibe. `(marginal)`.

**Réf.** `coro_round.rs:85-143` (resume + TLS + deref word-0), `:88-94` (pourquoi save/restore).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S3 | 2 | Pas de work-stealing, coroutines épinglées → parallélisme 1 cœur (coro_round.rs:64-207) ; deux `Vec` de runnable réalloués par passe (task_table.rs:278-296) |
| S4 | 1 | TLS `RESUMING`/`PARK_DEP` ×7 + deref word-0 ×2 par resume (coro_round.rs:85-143) |

**Verdict.** L'ordonnanceur est un event-loop coopératif **mono-thread par thread OS**, sain et sound par construction — les frames de coroutine ne traversent jamais de frontière de thread, ce qui rend le contrat `Send` single-consumer trivialement correct. Le fait structurant, et le seul finding à impact potentiel large, est l'**absence de work-stealing** : un fan-out de coroutines CPU-bound plafonne à un cœur, le parallélisme ne venant que du monde threads (`spawn`) ou de l'offload, qui prend un job et non une coroutine. Ce n'est **pas** un patch runtime — c'est une orientation d'architecture (pool de boucles + frames migrables) à cadrer côté `concurrency/` avant tout code, car elle relâcherait le contrat single-consumer qui garantit aujourd'hui la soundness. Les coûts par-passe (Vecs de runnable réalloués, churn TLS) sont mineurs. **Rien à corriger dans le runtime seul ; le levier réel (work-stealing) est un jalon de design, pas une optimisation.** À protéger : le short-circuit eager-IO, le protocole sans-lock `PARK_DEP`, le contrat word-0.
