# Perf runtime — Mutex (fast-path non contendu, futex, spin)

**Date:** 2026-07-13
**Lens:** perf — mécanique du primitif de verrou : fast-path non contendu, spin adaptatif/futex, comptage d'atomiques par section critique

Angle **primitif**, distinct de `sprint-11/PERF_RUNTIME_CONCURRENCY_IO` qui traitait la mécanique *de registre* du mutex (P1-c : le `Mutex<HashMap>` global sérialise toutes les clés ; P2-c : compteurs `LOCKS`/`UNLOCKS` non gardés ; P2-d : absence de court-circuit mono-thread). Ces trois findings restent valides et **ne sont pas répétés ici** — on les référence. La lentille neuve : **combien d'opérations atomiques** coûte un `synchronized` non contendu, ce que fournit déjà `parking_lot::RawMutex` (spin adaptatif + futex, à protéger), et pourquoi le **chemin ré-entrant** — censé être quasi gratuit — paie quand même un aller-retour sur le verrou global. Lecture seule ; chiffres `(à confirmer)`. Fichier : `crates/4-runtime/axle_runtime/src/concurrency/mutex.rs`.

---

## Résumé

Le vrai primitif de blocage — `parking_lot::RawMutex` (`mutex.rs:46,71`) — est **excellent** : il embarque déjà un spin adaptatif puis un park futex (`futex` Linux / `WaitOnAddress` Windows), et n'est atteint (`state.raw.lock()`, `mutex.rs:217`) que sur contention réelle. C'est le bon socle, à ne pas régresser. Le registre au-dessus est **shardé** — 16 shards indépendants (`MUTEX_SHARD_COUNT`, `mutex.rs:109` ; `Registry` `:120-122` ; index Fibonacci `shard_index` `:138-142` ; accesseur `keys(key)` `:146-148`) — donc deux clés distinctes ne se sérialisent plus. Ce qui subsiste est l'**ordre des opérations** : chaque `synchronized`, même non contendu et même **ré-entrant**, traverse d'abord son shard (`keys(key).lock()` + lookup HashMap + `Arc::clone`) *avant* de consulter l'état de ré-entrance. Le fast-path non contendu accumule ainsi ~5-6 opérations atomiques là où un futex nu en demande 1, et le chemin ré-entrant (récursion sous `synchronized`) — qui devrait être un simple `fetch_add` thread-local — paie le même aller-retour registre.

| Sévérité | Sujet |
|---|---|
| S2 | Chemin ré-entrant : un `synchronized` ré-entrant paie `keys(key).lock()` + lookup + `Arc::clone` **avant** de voir qu'il est ré-entrant → verrou partagé pour une opération thread-local |
| S3 | Fast-path non contendu ≈ 5-6 atomiques (registre + Arc + owner_tid load/store + reentries store) là où le futex nu en veut 1 |
| S4 | `axle_thread_id()` : accès TLS (`TID.with`) à chaque lock **et** unlock ; recalculé au lieu d'être caché en registre |
| — | `RawMutex` (spin+futex) déjà optimal et registre déjà shardé — **à protéger** |

---

## Findings

### [S2] — mutex.rs:187-213 — le chemin ré-entrant paie le verrou du shard

**Problème.** `axle_mutex_lock` acquiert **toujours** l'état de la clé via le registre d'abord : `keys(key).lock()` (`mutex.rs:187`, verrou `parking_lot::Mutex` du shard), `map.entry(key).or_insert_with(…)` (`:203-206`, hash + probe), `entry.refs += 1` (`:207`), `entry.state.clone()` (`:208`, un `Arc::clone` = inc atomique), puis relâche le verrou. **Ensuite seulement** il lit `axle_thread_id()` (`:211`) et teste `state.owner_tid.load(Acquire) == tid` pour détecter la ré-entrance (`:212`). Autrement dit, une acquisition **ré-entrante** — même thread re-verrouillant une clé qu'il détient déjà, le cas d'une fonction récursive ou de deux méthodes `synchronized` imbriquées sur le même moniteur — traverse le registre complet juste pour arriver à un `reentries.fetch_add(1, Relaxed)` (`:213`) qui, lui, est purement thread-local.

**Pourquoi ça coûte.** La ré-entrance est le cas que le design promet gratuit (« a thread that already owns a lock can re-enter it without blocking », `mutex.rs:5-9`). Or il n'est pas gratuit : il paie un `keys(key).lock()`, un hash+probe de HashMap, et un `Arc::clone`/drop (2 atomiques). Le sharding en 16 (`mutex.rs:109`) borne la *contention* — les threads verrouillant d'autres clés tombent le plus souvent sur d'autres shards — mais ne retire **aucune** de ces opérations du chemin ré-entrant. Sur du code à récursion sous `synchronized` (parcours d'arbre synchronisé, rappel réentrant sous moniteur), chaque niveau de récursion refait cet aller-retour — transformant une opération qui devrait être un incrément de compteur local en une prise de verrou partagé.

**Correction.** Le fix propre reste de **loger le mot de verrou dans l'objet** (état de verrou embarqué pointé par `lock_ptr`), décision à stamper côté sema/codegen — le runtime lirait alors `owner_tid`/`reentries` directement depuis l'objet, sans registre ni `Arc`. Le chemin ré-entrant deviendrait un `fetch_add` sur un champ de l'objet, zéro verrou partagé. À défaut de ce changement de fond : maintenir un **cache thread-local du dernier moniteur détenu** (`(key, Arc<PerKey>)`) permettrait au chemin ré-entrant de court-circuiter le registre quand `key` matche le cache et `owner_tid == tid` — un hit ré-entrant paie alors 0 verrou partagé. Aucun cache de ce genre n'existe aujourd'hui. Sémantique préservée (mêmes compteurs de ré-entrance, même éviction au dernier unlock). `(à confirmer)`.

**Réf.** `mutex.rs:187-213` (`axle_mutex_lock`), `:211-213` (test ré-entrance **après** le registre), `:109,120-148` (le sharding, qui borne la contention sans raccourcir le chemin).

---

### [S3] — mutex.rs:187-217 — ~5-6 atomiques sur le fast-path non contendu

**Problème.** Un `synchronized` non contendu, non ré-entrant, exécute dans l'ordre : `keys(key).lock()` (1 acquisition futex/atomique, non contendue), `Arc::clone` (1 inc atomique), `owner_tid.load(Acquire)` (1), `raw.lock()` (1 CAS non contendu), `owner_tid.store(Release)` (1), `reentries.store(Relaxed)` (1) — soit **~5-6 opérations atomiques** (`mutex.rs:187-217`). Le `unlock` (`:230`) en ajoute autant, et prend le verrou du shard **deux fois** : une pour le corps (`:234`), une pour l'éviction (`:290`) — un découpage délibéré, jamais tenir le lock de la map à travers `raw.unlock()` sous peine d'inversion d'ordre (`:282-288`). Un verrou uncontended idéal (futex nu type `std::sync::Mutex` non contendu) coûte **1** CAS à l'acquisition.

**Pourquoi ça coûte.** L'architecture registre-indexé-par-adresse impose cet empilement : parce que l'état vit dans un `HashMap` partagé et non dans l'objet, chaque entrée/sortie doit le retrouver (lock+lookup) et maintenir sa liveness (`Arc` + `refs`). Les atomiques `owner_tid`/`reentries` ajoutent la ré-entrance par-dessus le `RawMutex`. En multi-thread, ces atomiques touchent des cache-lines partagées (l'`Arc` de la clé, le compteur `refs` sous le lock du shard) → coût de cohérence au-delà du seul nombre d'instructions.

**Pourquoi c'est S3 et non S2.** Le socle `RawMutex` **est** optimal (spin adaptatif + futex) et n'est atteint que sur contention réelle — l'empilement d'atomiques est le prix de la ré-entrance + du registre, deux features réelles. Le réduire demande le changement de fond (mot dans l'objet, S2 ci-dessus). Rien de neuf à faire ici au-delà de ce levier ; noté pour quantifier l'écart au futex nu.

**Correction.** Couvert par S2 (état dans l'objet → 1 atomique). Ne pas toucher au `RawMutex`, ni au découpage en deux prises du verrou de shard, qui est un anti-inversion et non un oubli. `(à confirmer)`.

**Réf.** `mutex.rs:187-217` (acquisition), `:230-290` (libération + deux prises du shard, rationale `:282-288`), `:46,71` (`RawMutex` — socle à protéger).

---

### [S4] — mutex.rs:156-171,211,251 — `axle_thread_id()` recalculé par lock/unlock

**Problème.** `axle_thread_id()` (`mutex.rs:156`) lit un `thread_local! TID` (`:157-170`) via `TID.with(|v| *v)` (`:171`), appelé une fois dans `lock` (`mutex.rs:211`) et une fois dans `unlock` (`mutex.rs:251`). Chaque appel est un accès TLS (résolution du bloc thread-local + lecture).

**Pourquoi ce n'est que S4.** Un accès TLS est bon marché (souvent un `mov` depuis `fs`/`gs` sur x86) et le `TID` est déjà mis en cache après la première init lazy. Le noter seulement parce qu'il s'ajoute à l'empilement du fast-path (S3) : sur un chemin qui vise le minimum d'opérations, un id de thread pourrait être passé/caché plutôt que re-résolu à chaque bout. Marginal.

**Correction.** Aucune isolée. Si le cache thread-local du dernier moniteur (S2) est introduit, l'id peut y être stocké et lu avec l'état, économisant la résolution TLS séparée. `(marginal)`.

**Réf.** `mutex.rs:156-171` (`axle_thread_id`), `:211`, `:251` (appels).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 1 | Chemin ré-entrant paie le verrou du shard (mutex.rs:187-213) |
| S3 | 1 | ~5-6 atomiques sur le fast-path non contendu vs 1 pour un futex nu (mutex.rs:187-217) |
| S4 | 1 | `axle_thread_id()` re-résolu par lock/unlock (mutex.rs:211,251) |

**Verdict.** Le **primitif de blocage est déjà idéal** : `parking_lot::RawMutex` embarque le spin adaptatif et le park futex, et n'est touché que sur contention réelle — c'est exactement ce qu'un fast-path non contendu doit avoir en dessous, **à protéger**. Le registre au-dessus a été shardé, ce qui retire la sérialisation inter-clés. Le surcoût restant est le **chemin** : parce que l'état de verrou vit dans un `HashMap` indexé par adresse (et non dans l'objet), chaque `synchronized` — y compris ré-entrant — paie un aller-retour lock+lookup+`Arc` avant même de voir s'il y a contention, et le sharding ne raccourcit pas ce chemin, il en réduit seulement la contention. Le levier qui compte n'est **pas** un patch runtime local : **loger le mot de verrou dans l'objet**, un fait à stamper côté sema/codegen, ramène le fast-path et la ré-entrance à 1 atomique. En attendant, un cache thread-local du dernier moniteur détenu couperait le chemin ré-entrant du registre sans changer la sémantique.

**Un court-circuit mono-thread est écarté, pas oublié.** Une garde `!threads_spawned()` sur le chemin de verrouillage a été implémentée puis retirée : un `spawn` à l'intérieur d'un bloc déjà détenu bascule le drapeau processus-wide **au milieu de la section critique**, et les mises à jour se perdent. Le drapeau existe toujours (`crate::thread::threads_spawned`, posé par `coro/offload.rs:220`) mais n'est lu que par `mem/frame_pool.rs` ; aucune occurrence dans `mutex.rs`. Rétablir la même forme rouvrirait le même trou — il faudrait un suivi de contention **par verrou**, pas un drapeau global. **Rien à corriger dans le runtime seul sans le levier sema ; ne pas régresser `RawMutex`.**
