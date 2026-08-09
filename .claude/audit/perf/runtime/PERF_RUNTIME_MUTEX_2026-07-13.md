# Perf runtime — Mutex (fast-path non contendu, futex, spin)

**Date:** 2026-07-13
**Lens:** perf — mécanique du primitif de verrou : fast-path non contendu, spin adaptatif/futex, comptage d'atomiques par section critique

Angle **primitif**, distinct de `sprint-11/PERF_RUNTIME_CONCURRENCY_IO` qui traitait la mécanique *de registre* du mutex (P1-c : le `Mutex<HashMap>` global sérialise toutes les clés ; P2-c : compteurs `LOCKS`/`UNLOCKS` non gardés ; P2-d : absence de court-circuit mono-thread). Ces trois findings restent valides et **ne sont pas répétés ici** — on les référence. La lentille neuve : **combien d'opérations atomiques** coûte un `synchronized` non contendu, ce que fournit déjà `parking_lot::RawMutex` (spin adaptatif + futex, à protéger), et pourquoi le **chemin ré-entrant** — censé être quasi gratuit — paie quand même un aller-retour sur le verrou global. Lecture seule ; chiffres `(à confirmer)`. Fichier : `crates/axle_runtime/src/mutex.rs`.

---

## Résumé

Le vrai primitif de blocage — `parking_lot::RawMutex` (`mutex.rs:40,72`) — est **excellent** : il embarque déjà un spin adaptatif puis un park futex (`futex` Linux / `WaitOnAddress` Windows), et n'est atteint (`raw.lock()`, `mutex.rs:158`) que sur contention réelle. C'est le bon socle, à ne pas régresser. Le coût est **au-dessus** : chaque `synchronized`, même non contendu et même **ré-entrant**, traverse d'abord le registre global (`keys().lock()` + lookup HashMap + `Arc::clone`) *avant* de consulter l'état de ré-entrance. Le fast-path non contendu accumule ainsi ~5-6 opérations atomiques là où un futex nu en demande 1, et le chemin ré-entrant (récursion sous `synchronized`) — qui devrait être un simple `fetch_add` thread-local — paie le même aller-retour registre.

| Sévérité | Sujet |
|---|---|
| S2 | Chemin ré-entrant : un `synchronized` ré-entrant paie `keys().lock()` + lookup + `Arc::clone` **avant** de voir qu'il est ré-entrant → global lock pour une opération thread-local |
| S3 | Fast-path non contendu ≈ 5-6 atomiques (registre + Arc + owner_tid load/store + reentries store) là où le futex nu en veut 1 |
| S4 | `axle_thread_id()` : accès TLS (`TID.with`) à chaque lock **et** unlock ; recalculé au lieu d'être caché en registre |
| — | `RawMutex` (spin+futex) déjà optimal — **à protéger** ; renvois sprint-11 pour registre/compteurs/mono-thread |

---

## Findings

### [S2] — mutex.rs:131-156 — le chemin ré-entrant paie le verrou de registre global

**Problème.** `axle_mutex_lock` acquiert **toujours** l'état de la clé via le registre global d'abord : `keys().lock()` (verrou `parking_lot::Mutex` global), `map.entry(key)` (hash + probe), `entry.refs += 1`, `entry.state.clone()` (un `Arc::clone` = inc atomique), puis relâche le verrou (`mutex.rs:131-150`). **Ensuite seulement** il teste `state.owner_tid.load(Acquire) == tid` pour détecter la ré-entrance (`mutex.rs:153`). Autrement dit, une acquisition **ré-entrante** — même thread re-verrouillant une clé qu'il détient déjà, le cas d'une fonction récursive ou de deux méthodes `synchronized` imbriquées sur le même moniteur — traverse le registre global complet juste pour arriver à un `reentries.fetch_add(1, Relaxed)` (`mutex.rs:154`) qui, lui, est purement thread-local.

**Pourquoi ça coûte.** La ré-entrance est le cas que le design promet gratuit (« a thread that already owns a lock can re-enter it without blocking », `mutex.rs:6-8`). Or il n'est pas gratuit : il paie un `keys().lock()` (contendu par **tous** les threads verrouillant n'importe quelle clé — cf. sprint-11 P1-c), un hash+probe de HashMap, et un `Arc::clone`/drop (2 atomiques). Sur du code à récursion sous `synchronized` (parcours d'arbre synchronisé, rappel réentrant sous moniteur), chaque niveau de récursion refait cet aller-retour global — transformant une opération qui devrait être un incrément de compteur local en une prise de verrou partagé processus-wide.

**Correction.** Le fix propre est celui déjà pointé sprint-11 P1-c : **loger le mot de verrou dans l'objet** (état de verrou embarqué pointé par `lock_ptr`), décision à stamper côté sema/codegen — le runtime lirait alors `owner_tid`/`reentries` directement depuis l'objet, sans registre ni `Arc`. Le chemin ré-entrant deviendrait un `fetch_add` sur un champ de l'objet, zéro lock global. À défaut de ce changement de fond : maintenir un **cache thread-local du dernier moniteur détenu** (`(key, Arc<PerKey>)`) permettrait au chemin ré-entrant de court-circuiter le registre quand `key` matche le cache et `owner_tid == tid` — un hit ré-entrant paie alors 0 lock global. Sémantique préservée (mêmes compteurs de ré-entrance, même éviction au dernier unlock). `(à confirmer)`.

**Réf.** `mutex.rs:126-161` (`axle_mutex_lock`), `:153-156` (test ré-entrance **après** le registre) ; fix de fond : sprint-11 CONCURRENCY_IO [P1-c].

---

### [S3] — mutex.rs:131-161 — ~5-6 atomiques sur le fast-path non contendu

**Problème.** Un `synchronized` non contendu, non ré-entrant, exécute dans l'ordre : `keys().lock()` (1 acquisition futex/atomique, non contendue), `Arc::clone` (1 inc atomique), `owner_tid.load(Acquire)` (1), `raw.lock()` (1 CAS non contendu), `owner_tid.store(Release)` (1), `reentries.store(Relaxed)` (1) — soit **~5-6 opérations atomiques** (`mutex.rs:131-160`). Le `unlock` symétrique en ajoute autant (`keys().lock()`, `Arc::clone`, `owner_tid.load`, `reentries.fetch_sub(AcqRel)`, `raw.unlock()`, puis un **second** `keys().lock()` pour l'éviction — `mutex.rs:174-241`). Un verrou uncontended idéal (futex nu type `std::sync::Mutex` non contendu) coûte **1** CAS à l'acquisition.

**Pourquoi ça coûte.** L'architecture registre-indexé-par-adresse impose cet empilement : parce que l'état vit dans un `HashMap` global partagé et non dans l'objet, chaque entrée/sortie doit le retrouver (lock+lookup) et maintenir sa liveness (`Arc` + `refs`). Les atomiques `owner_tid`/`reentries` ajoutent la ré-entrance par-dessus le `RawMutex`. En multi-thread, ces atomiques touchent des cache-lines partagées (l'`Arc` de la clé, le compteur `refs` sous le lock global) → coût de cohérence au-delà du seul nombre d'instructions.

**Pourquoi c'est S3 et non S2.** Le socle `RawMutex` **est** optimal (spin adaptatif + futex) et n'est atteint que sur contention réelle — l'empilement d'atomiques est le prix de la ré-entrance + du registre, deux features réelles. Le réduire demande le changement de fond (mot dans l'objet, S2 ci-dessus) ou le sharding/mono-thread déjà tracés sprint-11. Rien de neuf à faire ici au-delà de ces leviers ; noté pour quantifier l'écart au futex nu.

**Correction.** Couvert par S2 (état dans l'objet → 1 atomique) et par sprint-11 P2-d (court-circuit `!threads_spawned()` → 0 atomique en mono-thread, le cas dominant du corpus Axle). Ne pas toucher au `RawMutex`. `(à confirmer)`.

**Réf.** `mutex.rs:131-161` (acquisition), `:174-241` (libération + double `keys().lock()`), `:39-40` (`RawMutex` — socle à protéger).

---

### [S4] — mutex.rs:102-118,152,192 — `axle_thread_id()` recalculé par lock/unlock

**Problème.** `axle_thread_id()` lit un `thread_local!` via `TID.with(|v| *v)` (`mutex.rs:102-118`), appelé une fois dans `lock` (`mutex.rs:152`) et une fois dans `unlock` (`mutex.rs:192`). Chaque appel est un accès TLS (résolution du bloc thread-local + lecture).

**Pourquoi ce n'est que S4.** Un accès TLS est bon marché (souvent un `mov` depuis `fs`/`gs` sur x86) et le `TID` est déjà mis en cache après la première init lazy. Le noter seulement parce qu'il s'ajoute à l'empilement du fast-path (S3) : sur un chemin qui vise le minimum d'opérations, un id de thread pourrait être passé/caché plutôt que re-résolu à chaque bout. Marginal.

**Correction.** Aucune isolée. Si le cache thread-local du dernier moniteur (S2) est introduit, l'id peut y être stocké et lu avec l'état, économisant la résolution TLS séparée. `(marginal)`.

**Réf.** `mutex.rs:102-118` (`axle_thread_id`), `:152`, `:192` (appels).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 1 | Chemin ré-entrant paie le verrou de registre global (mutex.rs:131-156) |
| S3 | 1 | ~5-6 atomiques sur le fast-path non contendu vs 1 pour un futex nu (mutex.rs:131-161) |
| S4 | 1 | `axle_thread_id()` re-résolu par lock/unlock (mutex.rs:152,192) |

**Verdict.** Le **primitif de blocage est déjà idéal** : `parking_lot::RawMutex` embarque le spin adaptatif et le park futex, et n'est touché que sur contention réelle — c'est exactement ce qu'un fast-path non contendu doit avoir en dessous, **à protéger**. Le surcoût est entièrement dans la **couche registre** au-dessus du primitif : parce que l'état de verrou vit dans un `HashMap` global indexé par adresse (et non dans l'objet), chaque `synchronized` — y compris ré-entrant, y compris mono-thread — paie un aller-retour lock+lookup+`Arc` avant même de voir s'il y a contention. Les deux leviers qui comptent ne sont **pas** des patches runtime locaux : (1) le fix de fond — **loger le mot de verrou dans l'objet**, un fait à stamper côté sema/codegen (sprint-11 P1-c) — ramène le fast-path et la ré-entrance à 1 atomique ; (2) le **court-circuit `!threads_spawned()`** (sprint-11 P2-d) élimine tout coût en mono-thread, le cas dominant. En attendant, un cache thread-local du dernier moniteur détenu couperait le chemin ré-entrant du verrou global sans changer la sémantique. **Rien à corriger dans le runtime seul sans les leviers sema/sharding déjà tracés ; ne pas régresser `RawMutex`.**
