# Perf runtime — IO-reactor (seam epoll/kqueue, batching, syscalls/tour)

**Date:** 2026-07-13
**Lens:** perf — io-reactor : mécanisme de veille noyau (poll vs epoll/kqueue), reconstruction de l'ensemble d'intérêt, syscalls par tour de park

Angle **mécanisme de veille**, distinct de `sprint-11/PERF_RUNTIME_CONCURRENCY_IO` [P1-a] qui pointait que `poll_fds` **ignore** les `revents` (readiness jetée → toutes les IO ré-attaquées) et [P2-e] qui pointait les **allocations** par park. Ici on regarde la couche en dessous : le **choix `poll(2)`/`WSAPoll` plutôt qu'un `epoll`/`kqueue` à ensemble d'intérêt persistant**, et le coût noyau O(N) qu'il impose à **chaque** park (recopie + scan de tout le fd-set), indépendamment du nombre de fds prêts. C'est le plafond de scalabilité du réacteur. Lecture seule ; chiffres `(à confirmer)`. Fichiers : `coro_scheduler.rs` (`poll_fds`, `park_with_cap`), `net/async_io_sys.rs` (le seam OS existant).

---

## Résumé

Le réacteur park via `poll(2)` sur unix et `WSAPoll` sur Windows (`coro_scheduler.rs:180-251`), avec un fallback `sleep` ailleurs. `poll` est un **primitif O(N) sans état** : à chaque appel, le noyau copie l'intégralité du tableau `pollfd` depuis l'espace utilisateur, scanne les N fds, écrit les `revents`, et copie tout en retour — pour N fds surveillés, chaque park coûte O(N) côté noyau **même si un seul fd est prêt**, et le tableau est **entièrement reconstruit** en espace utilisateur à chaque park (`pending_io_interests` alloue un `Vec<PollInterest>`, `poll_fds` alloue un `Vec<pollfd>`). C'est le modèle `select`/`poll` classique, dont la limite de scalabilité (des dizaines de milliers de connexions) est précisément ce que `epoll` (Linux) et `kqueue` (BSD/macOS) ont été créés pour lever : un **ensemble d'intérêt persistant** enregistré une fois côté noyau, réveillé en O(nombre de fds prêts). Le seam OS existant (`net/async_io_sys.rs`) ne couvre **que** l'extraction de fd brut et le connect — il n'y a **pas** de seam epoll/kqueue.

| Sévérité | Sujet |
|---|---|
| S2 | `poll(2)`/`WSAPoll` O(N) par park : coût noyau linéaire en fds surveillés, pas en fds prêts — plafond de scalabilité connexions |
| S2 | Ensemble d'intérêt reconstruit + re-soumis au noyau à **chaque** park (aucun état persistant côté noyau, contrairement à epoll/kqueue) |
| S3 | `nearest_timer_deadline()` prend `tasks().lock()` à chaque park, en plus du lock de `pending_io_interests` — 2 prises de table par park |
| S4 | Timeout planché à `ms.max(1)` : un park à échéance 0 ms dort ~1 ms → dérive de latence sur timers serrés |
| — | Renvois sprint-11 : readiness `poll` jetée (P1-a), 2 allocations par park (P2-e), MAX_PARK 50 ms (P3-a) |

---

## Findings

### [S2] — coro_scheduler.rs:180-195 — `poll(2)` O(N) par park : coût noyau linéaire en fds surveillés

**Problème.** `poll_fds` (unix, `coro_scheduler.rs:180-195`) construit un `Vec<libc::pollfd>` de **tous** les fds en attente et appelle `libc::poll(fds.as_mut_ptr(), fds.len(), ms)`. `poll(2)` est un appel **stateless** : le noyau ne conserve rien entre deux appels ; à chaque invocation il doit copier le tableau complet depuis l'utilisateur, parcourir les N descripteurs pour installer/désinstaller les callbacks de veille, dormir, puis re-parcourir pour collecter les `revents` et recopier le tableau. Pour N connexions surveillées, **chaque** park est O(N) côté noyau — même quand une seule connexion devient prête, et même si aucune ne l'est (réveil périodique `MAX_PARK`).

**Pourquoi ça coûte.** C'est la limite historique de `select`/`poll` : sur un serveur à 10 000 connexions majoritairement inactives, chaque tour de réacteur paie un scan noyau de 10 000 fds pour, typiquement, une poignée d'événements. `epoll` (Linux ≥ 2.6) et `kqueue` (BSD/macOS) ont été conçus exactement contre ça : l'ensemble d'intérêt est enregistré **une fois** (`epoll_ctl(ADD)`), et `epoll_wait` réveille en O(nombre de fds **prêts**) — indépendant du total surveillé. Le passage `poll → epoll/kqueue` est la différence entre un réacteur qui scale au millier de connexions et un qui scale à la centaine de milliers.

**Correction.** Introduire un **seam epoll/kqueue** derrière le même contrat que `poll_fds`, sélectionné par `cfg` (Linux → `epoll`, macOS/BSD → `kqueue`, Windows → conserver `WSAPoll` ou viser IOCP à terme, autres → fallback `poll`/`sleep`). Ce seam respecte la couture multiplateforme obligatoire (`check_platform_cross.sh`, cf. mémoire « couture multiplateforme ») : une seule couture OS, sémantique identique. Interaction forte avec sprint-11 [P1-a] — un epoll rend la readiness **naturellement** exploitable (`epoll_wait` retourne les fds prêts), donc les deux fixes convergent : l'ensemble prêt sert à cibler `try_complete`, et l'intérêt persistant supprime la reconstruction. C'est un **fix runtime** (aucune décision sema), mais de taille : il faut gérer le cycle de vie de l'intérêt (ADD à l'enregistrement d'une IO future, DEL à sa complétion/cancel) plutôt que de reconstruire à chaque park. À cadrer dans `concurrency/io-reactor.md`. `(à confirmer — gain d'un à deux ordres de grandeur sur le trafic syscall à N grand)`.

**Réf.** `coro_scheduler.rs:180-195` (unix `poll`), `:204-251` (Windows `WSAPoll`), `:255-258` (fallback) ; le seam existant `net/async_io_sys.rs:7-166` ne couvre que fd brut + connect ; croisé sprint-11 [P1-a].

---

### [S2] — coro_scheduler.rs:158-195 — ensemble d'intérêt reconstruit et re-soumis à chaque park

**Problème.** Chaque park refait tout le pipeline d'intérêt de zéro : `pending_io_interests` (`coro_scheduler.rs:166-174`) prend `tasks().lock()`, itère toutes les IO, et alloue un `Vec<PollInterest>` ; puis `poll_fds` (`:181-188`) alloue un **second** `Vec<pollfd>` en mappant le premier ; puis passe le tout au noyau. Rien n'est conservé entre deux parks — ni la structure utilisateur, ni un état noyau. Un serveur idle avec N connexions stables reconstruit et re-soumet les N descripteurs identiques à chaque réveil (y compris les réveils périodiques `MAX_PARK` toutes les 50 ms).

**Pourquoi ça coûte.** Double coût : (a) espace utilisateur — 2 allocations + un lock de table + O(N) de mapping par park (le volet allocation est sprint-11 [P2-e]) ; (b) espace noyau — la re-soumission force `poll` à ré-installer la veille sur chaque fd à chaque appel. Avec un ensemble d'intérêt persistant (epoll/kqueue), l'ensemble stable ne bouge pas : seuls les deltas (une IO future qui apparaît/disparaît) sont poussés au noyau, et le park n'alloue rien.

**Pourquoi c'est distinct du finding précédent.** Le S2 ci-dessus porte sur le **coût par appel** de `poll` (O(N) noyau) ; celui-ci porte sur l'**absence d'état persistant** côté utilisateur ET noyau (reconstruction totale). Les deux sont deux faces du même choix `poll` sans état, et le même fix (seam epoll/kqueue + cycle de vie d'intérêt) les règle ensemble — mais ils justifient séparément le passage : même à N modéré, la reconstruction+re-soumission est un travail que l'ensemble persistant supprime.

**Correction.** Couvert par le seam epoll/kqueue (finding précédent) : l'ensemble d'intérêt devient un état vivant du réacteur, mis à jour par delta à l'enregistrement/complétion d'une IO, jamais reconstruit au park. En attendant ce seam, le mitigant sprint-11 [P2-e] (scratch buffer thread-local réutilisé) supprime au moins les 2 allocations utilisateur par park, sans toucher au coût noyau. `(à confirmer)`.

**Réf.** `coro_scheduler.rs:158-174` (`pending_io_interests`), `:181-188` (2ᵉ Vec) ; mitigant partiel sprint-11 [P2-e].

---

### [S3] — coro_scheduler.rs:146-163,260-262 — deux prises de `tasks().lock()` par park

**Problème.** `park_with_cap` calcule d'abord l'échéance via `nearest_timer_deadline()` (`coro_scheduler.rs:147`), qui prend `tasks().lock()` (`:260-262`), puis appelle `pending_io_interests()` (`:158`) qui reprend `tasks().lock()` (`:168`). Soit **deux acquisitions distinctes** du verrou de la table de tâches par park, pour lire deux vues (timers, puis IO) de la même structure.

**Pourquoi ça coûte.** Sur une boucle qui park fréquemment (workload IO léger, réveils périodiques `MAX_PARK`), c'est un lock/unlock superflu par park — modéré car `parking_lot` non contendu est de l'ordre de quelques ns, et l'event-loop est mono-thread (contention faible sur *sa* table). Reste un aller-retour évitable sur un chemin pris à chaque idle.

**Correction.** Fusionner en une seule section : une méthode `tasks().lock()` qui retourne `(nearest_timer, interests)` en un passage — la table est déjà parcourue pour les interests, le nearest-timer peut être calculé dans la même itération. Se combine avec le scratch-buffer (sprint-11 P2-e) et la refonte epoll. Sémantique préservée. `(à confirmer)`.

**Réf.** `coro_scheduler.rs:146-163` (`park_with_cap`), `:166-174` (`pending_io_interests`), `:260-262` (`nearest_timer_deadline`).

---

### [S4] — coro_scheduler.rs:193 — timeout planché à 1 ms

**Problème.** `poll_fds` passe `ms.max(1)` au noyau (`coro_scheduler.rs:193` unix, `:250` Windows) : un timeout calculé à 0 ms (échéance de timer imminente) est relevé à 1 ms. La chaîne de calcul (`park_with_cap`, `:154-157`) court-circuite déjà `until <= now` (park sauté), donc le plancher ne mord que sur un timeout dans `]0, 1[` ms arrondi.

**Pourquoi ce n'est que S4.** Le `.max(1)` évite un `poll` à 0 ms qui reviendrait immédiatement en busy-loop — c'est une garde volontaire. L'effet de bord : un timer dû dans 200 µs peut être servi ~1 ms plus tard (dérive de latence ≤ ~800 µs sur les timers sub-milliseconde). Négligeable pour la plupart des workloads ; visible seulement sur des timers très serrés. `poll(2)` n'a de toute façon qu'une résolution milliseconde — un timing sub-ms précis exigerait `ppoll`/`epoll_pwait` (résolution ns). Noté pour complétude.

**Correction.** Si la précision sub-ms devient un besoin, viser `ppoll` (unix) / la résolution ns d'`epoll_pwait` dans le seam epoll (finding S2), qui acceptent un `timespec`. Sinon, statu quo. `(marginal)`.

**Réf.** `coro_scheduler.rs:189-194` (`ms.max(1)` unix), `:246-250` (Windows) ; croisé MAX_PARK sprint-11 [P3-a].

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 2 | `poll(2)`/`WSAPoll` O(N) par park (coro_scheduler.rs:180-195) ; ensemble d'intérêt reconstruit + re-soumis à chaque park (coro_scheduler.rs:158-195) |
| S3 | 1 | 2 prises de `tasks().lock()` par park (coro_scheduler.rs:147,168) |
| S4 | 1 | Timeout planché à 1 ms → dérive latence sur timers sub-ms (coro_scheduler.rs:193) |
| — | 3 | Renvois sprint-11 : readiness jetée P1-a, allocations park P2-e, MAX_PARK P3-a |

**Verdict.** Le réacteur repose sur `poll(2)`/`WSAPoll` — un primitif de veille **sans état, O(N) par appel** — et reconstruit son ensemble d'intérêt à chaque park. C'est correct et portable, mais c'est précisément le modèle dont `epoll`/`kqueue` lèvent la limite : un serveur à connexions nombreuses paie un scan noyau proportionnel au **total** surveillé, pas aux fds **prêts**, à chaque tour. Le levier structurant — et le seul à impact d'un à deux ordres de grandeur sur le trafic syscall à N grand — est l'introduction d'un **seam epoll/kqueue à ensemble d'intérêt persistant**, derrière la couture multiplateforme obligatoire (`check_platform_cross.sh`). C'est un **fix runtime** (aucune décision sema), mais de taille : il faut gérer le cycle de vie de l'intérêt (ADD/DEL par delta) au lieu de reconstruire. Il converge avec sprint-11 [P1-a] (la readiness devient naturellement exploitable) et absorbe [P2-e] (plus de reconstruction) — les trois se traitent ensemble dans une refonte du park. En attendant, les mitigants locaux (fusion des 2 locks, scratch-buffer) grattent le coût utilisateur sans lever le plafond noyau. **À planifier : le seam epoll/kqueue, cadré dans `concurrency/io-reactor.md` ; à protéger : le fallback portable `poll`/`sleep` et le `WSAPoll` Windows déjà en place.**
