# Axle — Plan complet `async` / multithread / IO

> **RÉCONCILIATION 2026-06-08.** Plan greenfield (state-machine async, executor, reactor, IO) =
> **Phase F** du plan de remédiation — multi-semaines, à replanifier en propre quand les phases
> A-E sont vertes. B-2 (refcount cross-thread) déjà vérifié *sound* (cf. §1.3). Document conservé
> tel quel comme source de la Phase F.


> Périmètre exact : `axle_parser`, `axle_ast`, `axle_hir`, `axle_sema`, `axle_codegen`, `axle_runtime`, `axle_common`, `axle_stdlib` (uniquement pour brancher).
> Hors périmètre : `axle_lsp`, `axle_bench`, `axle_doc`, `axle_diagnostics`.
> Objectif : finir totalement async / multithread / IO en niveau prod, sans casser un seul test existant (ni les `compile_pass` ni les `is_failed` volontaires).

---

## Table des matières

0. [Préambule — lectures effectuées et périmètre](#0-preambule)
1. [Rapport d'audit](#1-audit)
   1. [Vue d'ensemble — état réel par couche](#11-etat-couches)
   2. [Trous critiques (P0)](#12-p0)
   3. [Bugs subtils & UB latente](#13-bugs-ub)
   4. [Violations de responsabilité de couche](#14-responsabilites)
   5. [Doublons & symétries non factorisées](#15-doublons)
   6. [Naming / sémantique](#16-naming)
   7. [Garde-fous sema manquants](#17-sema-gaps)
   8. [Trous runtime](#18-runtime-gaps)
   9. [Trous codegen](#19-codegen-gaps)
   10. [Trous IO — état zéro](#110-io-zero)
   11. [Stdlib `concurrent` — ce qui marche / ce qui ment](#111-stdlib)
   12. [Synthèse priorisée](#112-synthese)
2. [Architecture cible](#2-archi)
   1. [Modèle conceptuel — les deux mondes](#21-modele)
   2. [Arborescence proposée](#22-arbo)
   3. [Flux parser → HIR → state machine → LLVM](#23-flux-lowering)
   4. [Flux executor ↔ scheduler ↔ thread pool ↔ reactor ↔ waker](#24-flux-runtime)
   5. [Cycle de vie d'une `Task`](#25-task-lifecycle)
3. [Plan algorithmique complet](#3-plan-algo)
   1. [Sema async — arbre d'appel](#31-algo-sema)
   2. [Codegen async — arbre d'appel](#32-algo-cg)
   3. [Runtime executor](#33-algo-exec)
   4. [Runtime reactor](#34-algo-reactor)
   5. [Runtime primitives sync async](#35-algo-sync)
   6. [Cas pathologiques couverts](#36-paths)
   7. [Hooks d'optimisation HIR identifiés](#37-hir-opt)
4. [Plan d'implémentation ordonné](#4-plan-impl)
5. [Invariants sema ↔ codegen](#5-invariants)
6. [Annexes](#6-annexes)
   1. [ABI runtime étendue — symboles à ajouter](#61-abi)
   2. [Constantes centralisées à créer](#62-constants)
   3. [Catalogue d'erreurs E0511..E0530](#63-errors)
   4. [Conventions de naming sémantique](#64-naming-conv)

---

<a name="0-preambule"></a>
## 0. Préambule — lectures effectuées

Sources lues intégralement avant ce plan :

| Source                                                                              | Pourquoi pertinent                                                          |
| ----------------------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| `CLAUDE.md`                                                                         | Règles archi L1-L4, no-panic, no-unwrap, erreurs par phase                  |
| `.claude/docs/codegen/lowering/concurrency.md`                                      | Spec actuelle `spawn`/`await` thread-based + statut "STATE-MACHINE : SPEC"  |
| `.claude/docs/stdlib/concurrent.md`                                                 | Surface stdlib avec stubs UOE explicites                                    |
| `.claude/docs/sema/checks/range-and-double-await.md`                                | E0510 + ses limites (pas branch-aware)                                      |
| `.claude/roadmap/remaining.md` entier                                               | Tripwires §14, décisions §11.3, bugs §2                                     |
| `.claude/audit/sprint-02/AUDIT_HIR_BUILDER_CODEGEN_18_05_2026.md`                   | Contrat « sema décide / codegen transcrit »                                 |
| `axle_runtime/src/{lib, thread, mutex, ffi, marshal, arena, refcount, exception}.rs`| ABI exacte exposée                                                          |
| `axle_runtime/axle/{lang, console}.axle`                                            | Root types + classe Closeable                                               |
| `axle_stdlib/axle/concurrent/concurrent.axle`                                       | Surface user-visible                                                        |
| `axle_stdlib/native/concurrent/{atomics, channels, latch, locks, threads}.rs`       | Implé réelle, vrais stubs/UOE                                               |
| `axle_codegen/src/hir_codegen/concurrency/{mod, spawn, await_op, thunk, spawn_args_layout}.rs` | Lowering thread-based complet, contrat thunk/EmitState         |
| `axle_hir/src/{ty, expr/mod, expr/payloads, program/function}.rs`                   | `HirType::Future`, `HirType::AsyncFuture`, `HirAwait`, `HirFunction.is_async` |
| `axle_sema/src/hir_builder/{mod, checks/double_await, checks/unsupported_features, expr/dispatch/concurrency}.rs` + `error/msg/concurrency.rs` | Pipeline sema, ordre des checks/analyses, E0509/E0510/E0701   |
| `axle_parser/src/{expressions/prefix, declarations/functions}.rs`                   | Parsing déjà câblé pour `async fn`, `async { ... }`, `await`, `spawn`       |
| `axle_common/src/abi.rs` (zones runtime + stdlib_naming + mod_path)                 | Symboles ABI centralisés, contrat mangling                                  |
| `tests/samples/compile_pass/concurrency/*.axle` + `stdlib/concurrent/*.axle`        | Vérité terrain (8 samples concurrency + 8 samples stdlib)                   |

Choses **importantes constatées** que toute proposition doit respecter :

- `HirType::Future(T)` (thread-based) **et** `HirType::AsyncFuture(T)` (réservé state-machine) coexistent déjà dans le HIR. Le distinguo conceptuel est posé ; il faut le matérialiser dans le lowering.
- `FunctionSig.is_async` et `HirFunction.is_async` + `HirLambda.is_async` portent l'info, mais aucun consommateur ne la lit pour l'instant (point d'accroche prêt).
- Le contrat « 9 cross-pass invariants » + « `mcg.functions` figé pour FunctionId.0 » est non négociable. Toute génération de fonctions internes (thunks state-machine) doit passer par le même mécanisme que les thunks `spawn` actuels : `module.add_function` hors `mcg.functions`.
- Le runtime expose une ABI uniforme `i64 handle / i64 (*mut u8) → i64`. La conserver pour `spawn` thread-based ; pour les state machines `async`, introduire une ABI distincte plutôt que de la surcharger.
- Le tripwire §9 du roadmap proscrit `spawn builtin(args)` — on ne tente pas de le revisiter.
- Les exceptions sont thread-local (`marshal::raise` → `axle_native_throw` → slot thread-local). Toute propagation cross-thread doit être explicite.

---

<a name="1-audit"></a>
## 1. Rapport d'audit

<a name="11-etat-couches"></a>
### 1.1 Vue d'ensemble — état réel par couche

| Couche                | État `spawn`/thread-based                                            | État `async fn` / state machine             | État IO non-bloquant     |
| --------------------- | -------------------------------------------------------------------- | ------------------------------------------- | ------------------------ |
| `axle_lexer`          | Tokens `Spawn`, `Async`, `Await` présents                            | Idem                                        | N/A                      |
| `axle_parser`         | `Spawn(expr)`, `Await{future, timeout}`, `AsyncBlock(block)`, `is_async` sur fn et lambda — câblés | Câblé syntaxiquement ; aucune sortie sémantique | N/A                  |
| `axle_ast`            | Variantes complètes                                                  | Idem                                        | N/A                      |
| `axle_hir`            | `HirExprKind::Spawn/Await`, `HirType::Future`                        | `HirExprKind::AsyncBlock`, `HirType::AsyncFuture`, `HirFunction.is_async` — présents mais **morts** | N/A          |
| `axle_sema`           | `dispatch/concurrency.rs` lowering, E0509 borrow capture, E0510 double-await, pipeline | `checks::unsupported_features` rejette `AsyncBlock` (E0701) et `Lambda` (E0700) | N/A      |
| `axle_codegen`        | `concurrency/{spawn, thunk, await_op}` complet, box composite return, fence acq_rel | `expr/stubs.rs::async_block` → `internal_err` | N/A                    |
| `axle_runtime`        | `axle_spawn_i64`, `axle_await_i64`, `axle_raw_alloc/free`, mutex re-entrant par clé pointeur, `THREADS_SPAWNED` flag | Rien                          | Rien                     |
| `axle_stdlib`         | `AtomicInteger/Long/Boolean`, `ReentrantLock`, `RwLock`, `Semaphore`, `CountDownLatch`, `UnboundedChannel`, `BoundedChannel` opérationnels | `Thread.start(Runnable)` et `ThreadPoolExecutor.execute(Runnable)` lèvent UOE | Pas de classe `Reactor`, `Selector`, `Poller`, etc. |

**Verdict** : le thread-based marche en prod pour le shape `spawn fn()` + `await fut`. Tout le reste — `async fn`, state machine, reactor IO, composition (`select`/`join`/`race`/`timeout`), cancellation, `Channel<T>` générique, work-stealing thread pool exploitable, Runnable callback ABI — est soit absent, soit une coquille vide.

<a name="12-p0"></a>
### 1.2 Trous critiques (P0)

#### P0-1. Aucun lowering `async fn` → state machine

`HirFunction.is_async = true` ne déclenche **aucun** comportement différent en codegen — c'est une propriété morte. Une `async fn foo() : i32 { let x = await bar(); return x; }` est aujourd'hui lowée comme une fonction normale qui retourne `i32` (et non un `Future<i32>` ou une state machine). Si sema n'avait pas rejeté `async { ... }` via E0701, codegen produirait un blob LLVM incorrect.

#### P0-2. `await` dans un `async fn` n'a pas de "suspend point"

Aujourd'hui `await fut` lower **inconditionnellement** vers `call axle_await_i64(handle)` — un appel **bloquant**. Dans une `async fn`, ce comportement bloque le worker de l'executor au lieu de céder la main. La distinction `HirType::Future` vs `HirType::AsyncFuture` n'est jamais utilisée par `await_op.rs` (le type cible est seulement consulté pour le narrowing du `i64` retour).

#### P0-3. Aucun executor, scheduler, ou reactor

Pas de runtime async au sens Tokio / async-std du terme. Pas de boucle d'événements, pas de file d'attente de tâches prêtes, pas d'enregistrement de wakers, pas d'epoll/kqueue/IOCP, pas de timer wheel.

#### P0-4. Le thunk free l'args struct AVANT le return — pas de chemin "panic-safe"

`thunk.rs` émet :
```
call target(...)             ; peut paniquer (Rust panic ou exception Axle)
call axle_raw_free(args, sz) ; <-- jamais atteint si target panique
ret i64 widened
```
Une exception Axle levée *dans le thunk* contourne `axle_raw_free` et leak la struct args. Combiné avec le fait que `axle_await_i64` swallow le panic en `eprintln + return 0`, on perd l'erreur **et** on leak.

#### P0-5. Aucune propagation d'exception cross-thread

`marshal::raise` écrit dans un slot **thread-local**. Si le thunk lève via `axle_native_throw`, le thread d'origine (qui fait `await`) ne voit rien — son slot d'exception reste vide. `axle_await_i64` retourne `0` et le caller continue comme si tout allait bien.

#### P0-6. `Channel<T>` est monomorphisé en dur pour `i32`

La docstring du `concurrent.axle` annonce un `interface Channel<T>` mais l'ABI réelle figée est `i32` uniquement (cf. `crates/axle_stdlib/native/concurrent/channels.rs` : `type ConcurrentChannel = Channel<i32>;`). L'utilisateur ne peut **pas** envoyer un objet, un `string`, ou un `Future<U>` à travers un canal.

#### P0-7. Aucune cancellation coopérative

Une task spawnée tourne jusqu'à finir ou paniquer. Pas de `task.cancel()`, pas de point de cancellation, pas de `with_timeout(fut, ms)`. Le paramètre `timeout` de `HirAwait` est lu par le parser et l'AST mais codegen le rejette via `unsupported(msg::await_timeout_unsupported())`.

#### P0-8. `Thread.start(Runnable)` et `ThreadPoolExecutor.execute(Runnable)` lèvent UOE

L'utilisateur Axle qui écrit du code OOP idiomatique (`new Thread("worker").start(task)`) tombe sur UOE. Le seul shape qui marche est `spawn fn()` — qui contourne l'objet Thread.

<a name="13-bugs-ub"></a>
### 1.3 Bugs subtils & UB latente

#### B-1. Arena thread-local + spawn ⇒ UB silencieuse

L'arena Axle est strictement thread-local (cf. `axle_runtime/src/arena.rs::thread_local! { ... }`). Rien n'empêche un utilisateur d'écrire :

```axle
fn spawned(p : ArenaRef<Foo>) : void { p.bar(); }
fn main() : i32 {
    arena {
        let p : ArenaRef<Foo> = arena Foo { ... };
        let f = spawn spawned(p);   // <-- UB : p pointe dans l'arena du thread main
        await f;
    }
    return 0;
}
```

Le worker thread accède à de la mémoire qui sera libérée par `axle_arena_reset` sur le thread parent. **Aucune analyse sema ne détecte ça aujourd'hui.** E0509 ne capture que `&local` ; un `ArenaRef<T>` passé par valeur (qui est un pointeur déguisé) passe complètement à travers.

#### B-2. `HeapShared<T>` (refcount) + spawn — refcount non atomique sur le path FFI

`axle_runtime/src/refcount.rs` (que je n'ai pas pu lire intégralement mais dont l'ABI est connue) doit utiliser des op atomiques (`AtomicI64::fetch_add(1, AcqRel)` etc.) pour rester sound en présence de threads. Si l'implé actuelle est `*ptr += 1` non atomique (probable pour le path single-threaded), le passage d'un `shared<T>` à un thread spawné est une race. À vérifier ; en attendant, le flag `THREADS_SPAWNED` est précisément la condition d'aiguillage qu'il faut câbler ici.

> **RÉSOLU / obsolète (vérification faite).** La crainte d'un refcount non atomique ne tient pas : `crates/axle_runtime/src/refcount.rs` utilise bien un `AtomicU64` avec l'ordering correct (`AcqRel` sur l'incrément, `Release` + barrière `Acquire` sur le décrément final), miroir exact de `std::sync::Arc`. La race redoutée n'existe pas ; le passage d'un `shared<T>` à un thread spawné est sound. Aucune action requise sur ce point.

#### B-3. `axle_await_i64` retire l'entrée AVANT join — pas de view safe pour query l'état

L'appel séquentiel `tasks().lock().remove(&handle)` + `jh.join()` retire le handle de la HashMap **avant** de bloquer. Pendant la fenêtre entre les deux, `outstanding()` est faussé (le handle n'est plus dans la map alors que le worker tourne toujours). Pas un bug majeur, mais empêche de bâtir un `is_complete(handle)` non destructif.

#### B-4. `THREADS_SPAWNED` est sticky — jamais reset

Une fois flippé à `true`, le flag reste `true` pour toute la vie du process. Un programme qui spawn 1 task au début puis tourne mono-threadé pendant le reste paye le coût de locking sur **toutes** les opérations stdlib pour rien. Pour un compilateur "prod", c'est un anti-pattern de perf — pas critique, mais à documenter ou compteur.

#### B-5. Pas de barrière acquire côté `await` — la fence est asymétrique

`spawn` émet `fence AcquireRelease` AVANT `axle_spawn_i64`. `await_op.rs` n'émet **aucune** fence. Justification implicite : `axle_await_i64` fait `jh.join()` qui contient une barrière de synchronisation (release du worker → acquire du joiner via Rust std). C'est correct, mais la **dépendance** sur l'implé interne de `JoinHandle::join` n'est documentée nulle part. Une réécriture de `axle_await_i64` qui retournerait sans passer par `jh.join()` (e.g. handle async polled) casserait la visibilité mémoire silencieusement.

#### B-6. Double-`unlock` sur mutex inconnu — re-entre dans la registry sous lock

`mutex.rs::axle_mutex_unlock` fait :
```rust
let map = keys().lock();
match map.get(&key) { ... None => { drop(map); raise(...); ... } }
```
Le `drop(map)` est correct mais c'est facile à régresser. Pattern fragile, devrait être structurellement impossible (clone du Arc + drop avant raise systématique).

#### B-7. `axle_thread_id()` — risque de collision avec `JoinHandle`'s own id

`mutex.rs` invente un id thread basé sur un `AtomicU64::fetch_add` thread-local. Si on introduit un waker système qui aussi mint un id, on peut avoir deux espaces d'id incompatibles. Centraliser un service `runtime_thread_id::current()` partagé entre mutex / waker / scheduler / TLS.

#### B-8. `axle_raw_alloc(0)` retourne null — vs `axle_raw_alloc(size)` qui peut retourner null aussi (OOM)

Le caller ne peut pas distinguer "taille zéro" (toujours null par convention) de "OOM" (null par échec d'alloc). En zero-args case, le path est `pack_args` → ptr = `const_null` (sans aller via `axle_raw_alloc`), donc OK pour les spawn args. Mais d'autres appelants futurs vont être piégés. Régler avec une sentinelle ou un OOM exception dédiée.

#### B-9. `THREADS_SPAWNED` lu en `Acquire` mais incrémenté en `Release` — le pattern marche, mais le doc est faux

Le commentaire dans `thread.rs` dit "the spawned thread can only observe `true` (the `thread::spawn` below is a happens-before edge)". Vrai pour le worker. Pour les **autres** threads présents qui n'ont pas spawn, la visibilité repose sur le fait que `Release` sur le store et `Acquire` sur le load forment une paire — mais ce pattern n'a de sens que si on a synchronisé sur la **même** variable. Pour un autre thread déjà tournant qui n'a pas fait de spawn, il faut une autre primitive de synchronisation pour qu'il observe la transition. Le code fonctionne en pratique parce que tout thread "déjà tournant" l'est parce qu'il a été spawné — mais c'est circulaire et pas clair.

#### B-10. `outstanding()` n'est pas drainée au shutdown

Si l'utilisateur fait `spawn fn()` puis `exit` sans await, le `JoinHandle` reste dans la `TASKS` map jusqu'à process exit. Pas un leak (process exit libère tout) mais le destructeur de la `Mutex<HashMap>` n'est jamais exécuté et un `cargo test` qui répète peut bizarroïdement accumuler.

<a name="14-responsabilites"></a>
### 1.4 Violations de responsabilité de couche

| Site                                                                          | Couche actuelle | Couche correcte | Symptôme                                                                                  |
| ----------------------------------------------------------------------------- | --------------- | --------------- | ----------------------------------------------------------------------------------------- |
| `concurrency/spawn.rs::is_stdlib_handle(class)` lookup                        | codegen         | sema            | codegen interroge `cg.is_stdlib_handle` pour rejeter — c'est de la décision typée         |
| `concurrency/await_op.rs::narrow_i64_to_hir_type` switch sur `HirType`        | codegen         | codegen (OK)    | Mais la décision « ce type est-il box-required ? » serait mieux stampée sur `HirAwait`     |
| `concurrency/thunk.rs::widen_value_to_i64` switch (value-kind, fut-ty)        | codegen         | codegen (OK)    | Idem ; un champ `HirSpawn.return_strategy: ReturnStrategy { Scalar/Float/Ptr/Box }` éviterait le match géant |
| `dispatch/concurrency.rs::check_spawn_borrow_capture` walk les args          | sema            | sema (OK)       | Mais ne walk QUE les top-level args ; pas transitif                                       |
| `axle_await_i64::axle_await_i64` raise IllegalStateException pour double-await | runtime        | runtime (OK)    | Mais sema E0510 devrait rendre cette branche **inaccessible** en code sema-clean          |
| `THREADS_SPAWNED` lu directement par `axle_stdlib::handles::with_mut`         | runtime + stdlib | runtime exposé via API | Couplage runtime↔stdlib indirect — la stdlib lit un flag de l'autre crate         |

<a name="15-doublons"></a>
### 1.5 Doublons & symétries non factorisées

| # | Site A                                              | Site B                                                  | Pourquoi un doublon                                              |
| - | --------------------------------------------------- | ------------------------------------------------------- | ---------------------------------------------------------------- |
| D-1 | `await_op.rs::narrow_i64_to_hir_type`             | `thunk.rs::widen_value_to_i64`                          | Symétriques par construction, mais les arms ne sont pas alignées par un type partagé. Risque de drift quand on ajoute `Vec`, `String`, etc. |
| D-2 | `spawn.rs::pack_args` (callee side)               | `thunk.rs::unpack_args` (caller side)                   | Déjà factorisé via `SpawnArgsLayout` (bien fait, à conserver)    |
| D-3 | `Semaphore` impl maison (Mutex + Condvar)         | `BoundedChannel` (crossbeam bounded) + `tryAcquire`/tryReceive | Deux mécanismes de "permit pool" différents — `Semaphore` pourrait être réimplé par-dessus une primitive commune. Non critique. |
| D-4 | `axle_raw_alloc/free` runtime                     | `axle_heap_alloc/free` runtime (présumé exister)        | Deux APIs heap parallèles ; au minimum doc le partage, au mieux unifier |
| D-5 | Format `Mutex<HashMap<i64, JoinHandle<i64>>>` (TASKS) | `Mutex<HashMap<usize, Arc<PerKey>>>` (KEYS in mutex.rs) | Pattern "registry process-global avec mutex + clé i64/usize" répété — un `Registry<K,V>` générique factoriserait |
| D-6 | `with::<T, R>`, `with_locked`, `with_or_default`, `with_or_raise`, `with_some_or_raise` (handles.rs) | 5 variantes vivantes côté stdlib | Cf. roadmap §4.2 — ~125 sites à mécanique. Reste un bruit visuel énorme. |
| D-7 | Raise dispatch : `marshal::raise(class, msg)` ou `AxleException::raise(class, msg)` ou `AxleException::io_exception(msg)` etc. | 8 entry-points (un par classe usuelle) | Constructive factory pattern OK ; mais la fonction "any class" + factories typées coexistent → 2 chemins pour le même but |

<a name="16-naming"></a>
### 1.6 Naming / sémantique

| Constat | Pourquoi gênant | Correction |
| ------- | --------------- | ---------- |
| `axle_spawn_i64` / `axle_await_i64` (suffix `_i64`) | Le `i64` suggère un type — mais c'est l'ABI uniforme du handle/result, pas un overload. Comparé à `axle_printf_d`/`axle_printf_s` (vrais overloads), c'est incohérent. | Renommer en `axle_thread_spawn` / `axle_thread_await` (le `i64` est implicite par l'ABI uniforme). |
| `HirType::AsyncFuture(T)` vs `HirType::Future(T)` | Names ambigus ; on ne sait pas lequel est l'OS-thread vs lequel est state-machine. | `HirType::ThreadFuture(T)` (1 OS thread / valeur produite par `spawn`) et `HirType::AsyncFuture(T)` (state machine / valeur produite par `async fn` ou `async { ... }`). Le second nom existant convient, c'est le premier qu'il faut renommer. |
| `is_async` sur `HirFunction` | Propriété morte. Aucun consommateur. | Soit on l'enlève (mais ça force à recalculer en codegen via le shape `body`), soit on en fait un dispatch pivot lu par codegen pour décider state-machine vs régulier. La 2ᵉ est la voie ; à confirmer dans la spec. |
| `HirAwait.timeout : Option<Box<HirExpr>>` | Parsé, transporté dans le HIR, mais codegen le rejette. Champ trompe-l'œil. | Cf. plan §3.2 — le câbler vers `axle_task_await_timeout(handle, ms)`. |
| `outstanding()` | Public sous `#[doc(hidden)]` mais accessible aux tests downstream. Nom vague — c'est en réalité "task handles encore enregistrés". | `enqueued_task_count()` ou `live_handle_count()`. |
| `THREADS_SPAWNED` | Variable globale process-wide, raisonnable mais le commentaire la décrit comme un "happens-before edge" qui n'en est pas un strictement (cf. B-9). | Conserver le nom, **clarifier** le commentaire : "le flag bascule à `true` au premier spawn ; les lecteurs qui voient `true` ne disposent pas d'une garantie de happens-before avec l'écrivain *sans une seconde synchronisation*". |
| `axle_raw_alloc` / `axle_raw_free` | "raw" est OK ; mais sera confus quand l'executor aura besoin d'allouer des frames de state-machine. Distinguer. | `axle_spawn_args_alloc` / `_free` pour le path actuel ; le nouvel allocateur de state-machine vit sous un autre symbole. |

<a name="17-sema-gaps"></a>
### 1.7 Garde-fous sema manquants

Liste **exhaustive** des checks/règles qu'il faut introduire pour que le sema attrape à la compilation tout ce que le runtime ne devrait jamais voir :

| Code (à allouer) | Règle                                                                                 | Cas pratique attrapé                                                                                                       |
| ---------------- | ------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| E0511            | `await` hors d'un contexte async — *ou*, plus précisément, `await` sur une `AsyncFuture<T>` dans une fn non `async` (`spawn`/`Future` reste autorisé) | `fn f() { let g = AsyncGen::next(); await g; }` — `g` est un AsyncFuture, on ne peut pas l'await ici |
| E0512            | Capture d'un type non-`Send` envoyé à `spawn` ou stocké dans une `async fn`           | `spawn fn(t: ThreadLocalThing)` où `ThreadLocalThing` est marqué `!Send`                                                  |
| E0513            | `ArenaRef<T>` traverse une frontière `spawn` ou un await async                        | Cas B-1 ci-dessus                                                                                                          |
| E0514            | Borrow `&T` traverse une frontière await dans `async fn` sans `pin`                  | Self-referential state machine ; en pratique sema déjà rejette `&` dans signatures async via E0509-étendu                  |
| E0515            | `async fn` qui ne contient aucun `await` — warning (non bloquant) suggérant `fn`     | UX, pas safety                                                                                                             |
| E0516            | `await` sur une expression **déjà awaitée** par flow (branch-aware, étend E0510)     | Le cas du roadmap §5.3 — `if cond { await f } else { await f }` doit passer, pas être rejeté                              |
| E0517            | `.await` manquant sur une expression de type `Future<T>` qui se cast en T            | Warning : utilisateur a écrit `let v : i32 = spawn fn()` au lieu de `let v : i32 = await spawn fn()`                       |
| E0518            | `select { ... }` sur une expression non-future                                       | Quand la syntaxe `select` arrive                                                                                           |
| E0519            | Méthode `cancel()` appelée après que la task soit `complete`                         | Tracking simple : `Task<T>` est state-tracked (Spawned/Pending/Completed/Cancelled)                                       |
| E0520            | `synchronized (lock) { ... await fut ... }` — détient un mutex à travers un suspend  | Classique deadlock async ; à rejeter avec hint clair                                                                       |
| E0521            | Recursive `async fn` sans boxage (state machine taille infinie)                      | `async fn f(n) { if n == 0 return 1; return await f(n-1) + 1; }` — sema doit forcer `Box<AsyncFuture<T>>` au call récursif |
| E0522            | `spawn` sur un closure capturant un local par référence (extension E0509 transitive) | Cas B-1 généralisé                                                                                                         |
| E0523            | Type qui implémente `interface Channel` mais avec un `T` non-`Send` à travers spawn  | Channels génériques                                                                                                        |

> Note : tous ces codes doivent être ajoutés à `axle_sema/src/error/code.rs` en respectant la convention `E0xxx`. Aucun ne doit déclencher un panic.

<a name="18-runtime-gaps"></a>
### 1.8 Trous runtime

Ce qu'il manque en `axle_runtime` pour atteindre le niveau prod sur le modèle de concurrence :

1. **Executor** — `axle_runtime/src/async_rt/executor/`. Aujourd'hui zéro.
2. **Scheduler work-stealing** — MPMC lock-free per-worker + injection queue globale, choix justifié `crossbeam-deque` (déjà dans le graphe via `crossbeam-channel`).
3. **Reactor** — `axle_runtime/src/async_rt/reactor/` avec backend epoll (Linux), kqueue (macOS/BSD), IOCP (Windows). Wrapper crate de référence : `mio` (rust-lang).
4. **Waker** — `RawWakerVTable` + Arc-refcounted `WakerData { task_id, executor_ptr, scheduler_ptr }`. À ne **pas** confondre avec le `axle_thread_id` de mutex.rs.
5. **Task** — `Task<T>` = `Arc<TaskInner<T>>` contenant `state: AtomicU8 { Idle/Scheduled/Running/Complete/Cancelled }`, `output: UnsafeCell<MaybeUninit<T>>`, `waker: AtomicWaker`, `state_machine: Box<dyn StateMachine<Output = T>>`.
6. **Timer wheel** — `axle_runtime/src/async_rt/timer/`. Hierarchical timing wheel (Tokio-style) ou simple binary heap pour V1 ; le second suffit jusqu'à charge soutenue.
7. **Atomic primitives async** — `AsyncMutex<T>` (sync mutex côté Rust qui parke le waker au lieu du thread), `AsyncChannel<T>` (bounded/unbounded asynchrone), `OnceCell<T>` async, `Barrier`, `Semaphore` async.
8. **Cancellation** — `CancellationToken` partageable, propagation par scope, `cancel_safe!` macro pour les futures.
9. **Panic→Exception bridge** — quand une `async fn` panique dans son `poll`, intercepter avec `std::panic::catch_unwind` et convertir en exception Axle thread-local au moment du `await` du Task par le caller.

<a name="19-codegen-gaps"></a>
### 1.9 Trous codegen

1. **`async fn` body → state machine**. Aujourd'hui : aucun. Doit produire une struct `__StateMachine_<fid>` avec discriminant + slot par variable vivante à un suspend point, plus une fonction `__poll_<fid>(ptr, waker_ptr) → Poll<T>` qui switch sur le discriminant.
2. **`await fut` dans contexte async** : différencier `HirType::Future` (thread-based, `axle_thread_await` bloquant) de `HirType::AsyncFuture` (state machine, génère un nouveau case du switch et un `return Poll::Pending`).
3. **`async { block }`** : lowering vers une state machine anonyme, exposée comme `AsyncFuture<T>` du type de retour du bloc.
4. **Timeout `await fut, timeout: T_ms`** : ABI `axle_task_await_timeout(handle, ms) → i64` côté thread-based ; côté async, registration timer + `select` interne.
5. **`select { ... }` / `join` / `race` / `Task.all` / `Task.timeout`** : lowering vers une composition de state machines internes (un seul switch combiné).
6. **Cancellation point insertion** : à chaque `await`, sema stamp un flag `HirAwait.cancellation_safe: bool` ; codegen check `axle_task_is_cancelled()` avant de progresser.
7. **`SemaStamped::StateMachineLayout`** : sema doit décider quelles variables sont vivantes à chaque suspend point et populer un `HirAsyncFunction.frame_layout: AsyncFrameLayout { slots: Vec<AsyncSlot>, discriminant_ty: HirType }`. Codegen transcrit, ne décide pas.
8. **Pinning** : la state machine `__StateMachine_<fid>` est auto-référentielle si elle contient un `&local_var` qui survit à un suspend. Le frame doit être pinné (en pratique : alloué une fois sur le heap et référencé par pointeur stable jusqu'à completion).

<a name="110-io-zero"></a>
### 1.10 Trous IO — état zéro

Il n'y a **rien** d'IO non-bloquant aujourd'hui. La stdlib `io` (`std::io`) expose vraisemblablement un `FileInputStream`/`OutputStream` synchrone via `native/` Rust qui appelle `std::fs::File` (mode bloquant). Pour atteindre le niveau prod il faut :

1. Couche `axle_runtime::syscall` (déjà identifiée au roadmap §3.4 comme pré-condition) : `fs::`, `process::`, `time::`, `net::` cross-platform.
2. Sous `axle_runtime::async_rt::reactor` :
   - `Reactor` singleton process-wide
   - Registration handle → `(fd, interest, waker)`
   - Dispatch via `epoll_wait` (Linux) / `kqueue` (BSD/macOS) / IOCP completion port (Windows)
   - Timer integration (le reactor poll les timers via le timeout du `epoll_wait`)
3. `AsyncFile`, `AsyncTcpStream`, `AsyncTcpListener`, `AsyncUdpSocket` côté stdlib, qui passent par le reactor.
4. Pas de `mio` direct côté Axle user — wrap dans la stdlib `std::io::async::*`.

<a name="111-stdlib"></a>
### 1.11 Stdlib `concurrent` — ce qui marche / ce qui ment

| Classe / méthode                          | État réel                                                      | Verdict                                                          |
| ----------------------------------------- | -------------------------------------------------------------- | ---------------------------------------------------------------- |
| `AtomicInteger.{get,set,increment,decrement,addAndGet}` | Fonctionne (`SeqCst`)                              | OK ; ajouter `compareAndSet`                                     |
| `AtomicLong` idem                         | Idem                                                           | OK                                                               |
| `AtomicBoolean.{get,set,compareAndSet}`   | Fonctionne                                                     | OK                                                               |
| `ReentrantLock.{lock,unlock,tryLock,isLocked}` | Fonctionne (`parking_lot::RawReentrantMutex`)             | OK                                                               |
| `ReadWriteLock.{readLock,readUnlock,writeLock,writeUnlock,tryReadLock,tryWriteLock}` | Fonctionne (`parking_lot::RawRwLock`) | OK ; le doc dit "ReadWriteLock`.isLocked()` always reads false" — c'est en fait `ReentrantLock` qui a ce problème (cf. doc/concurrent.md ⚠) |
| `Semaphore.{acquire,tryAcquire,release,availablePermits}` | Fonctionne (Mutex+Condvar maison)              | OK                                                               |
| `CountDownLatch.{countDown,waitFor,waitForWithTimeout,getCount}` | Fonctionne (Mutex+Condvar)              | OK                                                               |
| `UnboundedChannel.{send,receive,trySend,tryReceive,close}` | Fonctionne **pour `i32` seulement**             | OK pour i32 ; à généraliser                                     |
| `BoundedChannel(capacity).{...}`          | Idem                                                           | Idem                                                             |
| `Thread(name).{start,join,joinWithTimeout,getName,isAlive,getId,isDaemon,setDaemon}` | `start` lève UOE, `join` lève UOE, `joinWithTimeout` UOE, `getName` OK, `isAlive` OK, `getId` OK, `isDaemon`/`setDaemon` UOE | Méta OK, lifecycle stub. **Ne pas l'utiliser en code prod.** |
| `ThreadPoolExecutor(core,max).{execute,shutdown,waitForTermination,waitForTerminationWithTimeout}` | `execute` UOE, `shutdown` OK (joint les workers déjà créés, mais il n'y en a pas), wait UOE | Coquille |
| `interface Runnable`, `interface Channel`, `interface Executor`, `interface Condition` | Déclarés, mais inutilisables (pas de Runnable ABI) | Spec only |

**Tripwire §14.9 roadmap** : `spawn builtin(args)` est intentionally unsupported. À conserver, à documenter dans le rapport d'audit.

<a name="112-synthese"></a>
### 1.12 Synthèse priorisée

| Sévérité | Catégorie | Items                                                                          |
| -------- | --------- | ------------------------------------------------------------------------------ |
| P0       | **State-machine async**       | P0-1, P0-2, P0-3 (executor/scheduler/reactor entiers)            |
| P0       | **Safety mémoire cross-thread**| P0-4, P0-5, B-1 (arena), B-2 (refcount — _vérifié safe, atomique AtomicU64/AcqRel ; cf. §1.3 B-2_) |
| P0       | **Cancellation + timeout**    | P0-7                                                              |
| P0       | **Channel générique**         | P0-6                                                              |
| P0       | **Runnable callback ABI**     | P0-8 (`Thread.start`, `ThreadPoolExecutor.execute`)              |
| P1       | **Sema garde-fous**           | E0511..E0523 (cf. §1.7)                                          |
| P1       | **HIR enrichi pour décisions** | sema stamp `frame_layout`, `is_send`, `return_strategy` etc.    |
| P1       | **Unification ABI raw alloc** | D-4 + clarification `axle_raw_alloc`                              |
| P2       | **Doublons handles::with***   | roadmap §4.2 (~125 sites)                                         |
| P2       | **Naming sémantique**         | §1.6 corrections                                                  |
| P3       | **`Send`/`Sync` trait**       | Modèle conceptuel : on ne re-fait pas Rust, mais on a besoin d'un marker `!Send` interne pour `ThreadLocal`, `JoinHandle`, etc. |

---

<a name="2-archi"></a>
## 2. Architecture cible

<a name="21-modele"></a>
### 2.1 Modèle conceptuel — les deux mondes

Axle expose **deux** modèles de concurrence qui cohabitent et qui sont **explicitement distincts au niveau du type** :

#### Modèle A — Thread-based (`spawn` + `Future<T>`)

```
spawn target(args)  →  Future<T>  (ABI : i64 handle)
await fut          →  T          (bloque le thread courant)
```

* 1 task = 1 OS thread (déjà câblé)
* L'utilisateur a le droit d'écrire du code **bloquant** dans la `fn` cible (file IO, mutex, sleep, etc.)
* Pas de coût d'ordonnancement coopératif, mais 1 stack par task
* Convient à : workers I/O bloquants, tâches CPU lourdes courtes, code legacy
* **Sema interdit** : capture de `&local`, `ArenaRef<T>`, types `!Send`

#### Modèle B — State-machine async (`async fn` + `AsyncFuture<T>`)

```
async fn target() : T { ... await ... }  →  fn target() : AsyncFuture<T>
await async_fut                          →  T  (cède la main si pas prêt)
```

* N tasks sur M threads (work-stealing thread pool de taille `num_cpus`)
* L'utilisateur **doit** écrire du code coopératif (chaque `await` est un point de yield)
* IO non-bloquant via reactor (epoll/kqueue/IOCP)
* Convient à : serveurs I/O à forte concurrence, pipelines de tâches courtes
* **Sema interdit** : appel bloquant détecté (warning E0524 si on a une heuristique), `synchronized` à travers un await (E0520), récursion async sans `Box` (E0521)

#### Composition

`Future<T>` et `AsyncFuture<T>` ne sont **pas** interchangeables. Sema rejette :

```axle
let f : Future<i32> = spawn work();
async fn caller() { await f; }            // ERREUR E0525 : Future<T> ne peut pas être awaité dans un contexte async
                                          // (il bloquerait le worker)
```

L'utilisateur doit explicitement wrapper :

```axle
async fn caller() {
    let af : AsyncFuture<i32> = AsyncFuture.from_blocking(f);  // spawn_blocking-style adapter
    await af;
}
```

Et symétriquement, `await async_fut` dans une fn non-async bloque le **thread courant** via un mini-driver (`block_on(async_fut) → T`).

<a name="22-arbo"></a>
### 2.2 Arborescence proposée

#### Runtime — `crates/axle_runtime/src/`

```
axle_runtime/src/
├── lib.rs                          (re-exports inchangés)
├── arena.rs                        (inchangé — thread-local ; cf. invariant I-3)
├── exception.rs                    (étendu : panic→exception bridge §1.8.9)
├── ffi.rs                          (inchangé)
├── marshal.rs                      (étendu : raise_to_thread(target_tid, ...))
├── memory.rs                       (inchangé)
├── mutex.rs                        (renommage axle_thread_id → runtime_thread_id::current ; cf. B-7)
├── refcount.rs                     (audit P0-Cf. B-2 ; vérifier ordering atomique)
├── thread.rs                       (étendu : panic→exception capture dans le thunk wrap)
├── async_rt/                       (NOUVEAU module)
│   ├── mod.rs                      (re-exports + axle_async_init / axle_async_shutdown)
│   ├── runtime_id.rs               (centralise runtime_thread_id, partagé avec mutex)
│   ├── task/
│   │   ├── mod.rs                  (re-exports)
│   │   ├── task_inner.rs           (TaskInner<T>, state atomic)
│   │   ├── task_handle.rs          (TaskHandle = Arc<TaskInner<T>>, exposé à l'utilisateur)
│   │   ├── task_state.rs           (enum TaskState { Idle, Scheduled, Running, Complete, Cancelled, Panicked })
│   │   └── join_error.rs           (JoinError pour propagation panic→Axle exception)
│   ├── waker/
│   │   ├── mod.rs
│   │   ├── raw_vtable.rs           (RawWakerVTable statique partagé)
│   │   ├── waker_data.rs           (WakerData refcounted Arc<WakerInner>)
│   │   ├── atomic_waker.rs         (slot atomique pour 1-shot wake)
│   │   └── registry.rs             (WakerRegistry par task : enregistrement → token)
│   ├── executor/
│   │   ├── mod.rs                  (Executor singleton + ExecutorHandle pour spawn_async)
│   │   ├── worker.rs               (worker loop : pop tâche, poll, dispatch resume)
│   │   ├── parking.rs              (park/unpark worker via parking_lot::Condvar)
│   │   └── shutdown.rs             (drain + join workers)
│   ├── scheduler/
│   │   ├── mod.rs
│   │   ├── work_stealing.rs        (crossbeam_deque per-worker + injection queue globale)
│   │   ├── run_queue.rs            (interface RunQueue + impl)
│   │   └── steal_policy.rs         (random siblings ou autre)
│   ├── reactor/
│   │   ├── mod.rs                  (Reactor singleton)
│   │   ├── platform/
│   │   │   ├── mod.rs              (cfg-dispatch)
│   │   │   ├── epoll_linux.rs      (#[cfg(target_os="linux")])
│   │   │   ├── kqueue_bsd.rs       (#[cfg(any(target_os="macos", target_os="freebsd", ...))])
│   │   │   └── iocp_windows.rs     (#[cfg(target_os="windows")])
│   │   ├── registration.rs         (Handle ↔ (fd, interest, waker))
│   │   ├── dispatch.rs             (event → wake matching waker)
│   │   └── interest.rs             (enum Interest { Read, Write, ReadWrite })
│   ├── timer/
│   │   ├── mod.rs
│   │   ├── timer_wheel.rs          (simple binary heap pour V1)
│   │   ├── delay.rs                (Delay future)
│   │   └── timeout.rs              (Timeout<F> composer)
│   ├── sync/
│   │   ├── mod.rs
│   │   ├── async_mutex.rs          (AsyncMutex<T> — parke le waker, pas le thread)
│   │   ├── async_channel.rs        (AsyncChannel<T> mpmc bounded/unbounded)
│   │   ├── oneshot.rs              (OneshotSender<T>/Receiver<T>)
│   │   ├── broadcast.rs            (BroadcastSender<T>/Receiver<T>)
│   │   ├── notify.rs               (Notify primitive)
│   │   └── barrier.rs              (AsyncBarrier)
│   ├── cancel/
│   │   ├── mod.rs
│   │   ├── token.rs                (CancellationToken Arc-shared)
│   │   ├── guard.rs                (DropGuard pour scope-cancel)
│   │   └── child_token.rs          (sous-tokens hiérarchiques)
│   ├── compose/
│   │   ├── mod.rs
│   │   ├── select.rs               (select! macro-equivalent — primitif `axle_select_N`)
│   │   ├── join.rs                 (Task.all — toutes complètes)
│   │   ├── race.rs                 (Task.race — première complète)
│   │   └── timeout_fut.rs          (Task.timeout — équivaut à Timeout<F> sucré)
│   └── block_on.rs                 (driver synchrone pour bloquer sur AsyncFuture<T>
│                                    depuis un contexte non-async)
└── syscall/                         (NOUVEAU — cf. roadmap §3.4)
    ├── mod.rs
    ├── fs.rs                        (file ops, cross-platform)
    ├── net.rs                       (socket ops)
    ├── process.rs                   (spawn, env, getpid)
    └── time.rs                      (monotonic_now, sleep, instant)
```

**Justification dossier par dossier :**

- `async_rt/` est isolé du reste du runtime parce que c'est un **monde** auto-suffisant. Le code mono-thread synchrone qui n'utilise jamais `async` ne paye pas le coût d'init de l'executor.
- `task/` regroupe la définition du Task et son cycle de vie ; ne dépend que de `waker/` et `runtime_id`.
- `waker/` est séparé de `task/` parce qu'il est consommé aussi par le `reactor/` et le `timer/`.
- `executor/` dépend de `scheduler/` (le mécanisme de pousser/voler), `parking/` (l'animation des workers), et `task/`.
- `scheduler/` ne dépend que de structures de données — clean.
- `reactor/` dépend de `waker/` et `platform/`. Le `cfg`-dispatch est confiné à `platform/mod.rs`.
- `timer/` dépend de `waker/` ; integration avec reactor via `epoll_wait(timeout=next_timer_deadline)`.
- `sync/` regroupe toutes les primitives qui consomment des wakers ; chaque primitive est un fichier — ajoutable indépendamment.
- `cancel/` est isolé — le token est utilisable même sans `executor` (e.g. lifecycle de threads bloquants).
- `compose/` ne dépend que de `task/` + `waker/` + `executor/`. Les composer (select/join/race/timeout) sont eux-mêmes des `AsyncFuture<T>`.
- `block_on.rs` au sommet — utilise `executor/` pour piloter localement, sans avoir besoin d'enregistrer la task dans le scheduler global.
- `syscall/` parallèle à `async_rt/` : c'est la couche fine OS, consommée à la fois par le reactor et par les ops bloquantes du modèle A.

#### Sema — `crates/axle_sema/src/hir_builder/`

```
axle_sema/src/hir_builder/
├── checks/
│   ├── double_await.rs             (étendu : devient branch-aware via flow)
│   ├── async_context/              (NOUVEAU dossier)
│   │   ├── mod.rs                  (entry point check)
│   │   ├── await_context.rs        (E0511 : await sur AsyncFuture hors async fn)
│   │   ├── missing_await.rs        (E0517 : Future<T> assigné à T sans await — warning)
│   │   ├── recursive_async.rs      (E0521 : récursion async sans boxage)
│   │   ├── async_no_await.rs       (E0515 : async fn sans aucun await — warning)
│   │   └── lock_across_await.rs    (E0520 : synchronized + await dans le même scope)
│   ├── send/                       (NOUVEAU dossier)
│   │   ├── mod.rs
│   │   ├── send_table.rs           (table : TypeId → Send-status, calculée 1x)
│   │   ├── spawn_capture.rs        (E0512 : type !Send capturé par spawn ; étend E0509)
│   │   ├── arena_escape.rs         (E0513 : ArenaRef<T> traverse spawn / async frontier)
│   │   └── borrow_across_await.rs  (E0514 : &T traverse un suspend point)
│   └── cancel/                     (NOUVEAU)
│       └── cancel_after_complete.rs (E0519 — tracking state d'une Task)
├── analysis/
│   ├── async_frame_layout.rs       (NOUVEAU — calcule HirAsyncFunction.frame_layout)
│   ├── suspend_points.rs           (NOUVEAU — list of HirAwait sites par fn async)
│   ├── live_across_await.rs        (NOUVEAU — escape analysis spécialisée pour les awaits)
│   ├── send_inference.rs           (NOUVEAU — TypeId → Send (Some(true)/Some(false)/None))
│   └── ... (existants conservés : may_throw, tail_call, purity, etc.)
├── expr/
│   └── dispatch/
│       └── concurrency.rs          (étendu : sépare spawn/await/async_block/select/join/race/timeout)
└── ... (reste inchangé)
```

#### Codegen — `crates/axle_codegen/src/hir_codegen/`

```
axle_codegen/src/hir_codegen/
├── concurrency/                    (existant ; renommé conceptuellement "thread_concurrency")
│   ├── mod.rs                      (inchangé)
│   ├── spawn.rs                    (inchangé)
│   ├── await_op.rs                 (étendu : dispatch sur HirType::Future vs AsyncFuture)
│   ├── thunk.rs                    (étendu : capture panic, propage exception cross-thread)
│   └── spawn_args_layout.rs        (inchangé)
├── async_lowering/                 (NOUVEAU dossier, parallèle de concurrency/)
│   ├── mod.rs                      (entry point : async_function, async_block_expr, async_await)
│   ├── state_machine_builder.rs    (StateMachineBuilder { discriminant, slots, switch })
│   ├── frame_layout.rs             (rend HirAsyncFunction.frame_layout en LLVM struct type)
│   ├── poll_fn.rs                  (génère __poll_<fid>(ptr, waker) → Poll<T>)
│   ├── suspend_emit.rs             (émet : save discriminant, return Poll::Pending)
│   ├── resume_emit.rs              (émet : restore discriminant via switch, charge variables)
│   ├── ctor_fn.rs                  (génère __ctor_<fid>(args...) → ptr de state machine)
│   ├── drop_fn.rs                  (génère __drop_<fid>(ptr) : libère slots vivants)
│   ├── select_emit.rs              (lowering select { ... })
│   ├── join_emit.rs                (lowering Task.all)
│   ├── race_emit.rs                (lowering Task.race)
│   └── timeout_emit.rs             (lowering Task.timeout / await fut, timeout: ms)
└── ... (reste inchangé)
```

#### Common — `crates/axle_common/src/abi.rs`

* Ajouter la section `mod symbol { /* async runtime */ }` avec `ASYNC_TASK_NEW`, `ASYNC_TASK_POLL`, `ASYNC_TASK_AWAIT_BLOCKING`, `ASYNC_TASK_CANCEL`, `ASYNC_TASK_IS_CANCELLED`, `ASYNC_REACTOR_REGISTER`, `ASYNC_REACTOR_DEREGISTER`, `ASYNC_TIMER_REGISTER`, `ASYNC_WAKER_WAKE_BY_REF`, `ASYNC_WAKER_CLONE`, `ASYNC_WAKER_DROP`, `ASYNC_BLOCK_ON`. Cf. annexe §6.1.

<a name="23-flux-lowering"></a>
### 2.3 Flux parser → HIR → state machine → LLVM

```
                                                                       
   source.axle                                                         
        │                                                              
        ▼                                                              
  ┌───────────┐                                                        
  │  Lexer    │  Token::{Async, Await, Spawn, Fn, ...}                 
  └─────┬─────┘                                                        
        │                                                              
        ▼                                                              
  ┌───────────┐  AST :                                                 
  │  Parser   │   FunctionDecl { is_async: bool, body, ... }           
  └─────┬─────┘   ExpressionKind::{Spawn, Await{fut, timeout},          
        │                          AsyncBlock(Block), Lambda{is_async}}
        ▼                                                              
  ┌─────────────────────────────────────────────────────────────────┐  
  │                            Sema                                 │  
  │                                                                 │  
  │  hir_builder/passes/preregister_signatures.rs                   │  
  │     ↓ FunctionSig{ is_async }                                   │  
  │  hir_builder/passes/lower_decls.rs                              │  
  │     ↓ HirFunction{ is_async, body: HirBlock }                   │  
  │                                                                 │  
  │  expr/dispatch/concurrency.rs                                   │  
  │     ↓ HirExprKind::{Spawn, Await(HirAwait), AsyncBlock(block)}  │  
  │  expr/ctrl/lambda.rs                                            │  
  │     ↓ HirLambda{ is_async }                                     │  
  │                                                                 │  
  │  checks/ ──────────────────────────────────────────────────┐    │  
  │   • ownership::check                                       │    │  
  │   • exception_check::check                                 │    │  
  │   • flow::check                                            │    │  
  │   • return_type::check                                     │    │  
  │   • range_check::check                                     │    │  
  │   • double_await::check (étendu branch-aware via flow)     │    │  
  │   • async_context/await_context::check (E0511)             │    │  
  │   • async_context/missing_await::check (E0517 warn)        │    │  
  │   • async_context/recursive_async::check (E0521)           │    │  
  │   • async_context/async_no_await::check (E0515 warn)       │    │  
  │   • async_context/lock_across_await::check (E0520)         │    │  
  │   • send/spawn_capture::check (E0509 étendu transitif      │    │  
  │       + E0512)                                             │    │  
  │   • send/arena_escape::check (E0513)                       │    │  
  │   • send/borrow_across_await::check (E0514)                │    │  
  │   • cancel/cancel_after_complete::check (E0519)            │    │  
  │   • unsupported_features::check (mis à jour : AsyncBlock   │    │  
  │       n'est plus rejeté inconditionnellement)              │    │  
  │  ──────────────────────────────────────────────────────────┘    │  
  │                                                                 │  
  │  analysis/ ────────────────────────────────────────────────┐    │  
  │   • may_throw::compute                                     │    │  
  │   • tail_call::compute                                     │    │  
  │   • purity::run                                            │    │  
  │   • termination::compute                                   │    │  
  │   • arena_usage::compute                                   │    │  
  │   • ctor_init::run                                         │    │  
  │   • loop_shape::run                                        │    │  
  │   • main_signature::run                                    │    │  
  │   • param_abi_attrs::run                                   │    │  
  │   • inline_decision::run                                   │    │  
  │   • suspend_points::compute            ⇐ NOUVEAU           │    │  
  │       (HirFunction.suspend_points : Vec<SuspendPointId>)   │    │  
  │   • live_across_await::compute         ⇐ NOUVEAU           │    │  
  │       (par SuspendPoint : set de LocalId/ParamId vivants)  │    │  
  │   • async_frame_layout::compute        ⇐ NOUVEAU           │    │  
  │       (HirAsyncFunction.frame_layout)                      │    │  
  │   • send_inference::compute            ⇐ NOUVEAU           │    │  
  │       (program.send_table : HashMap<TypeId, SendStatus>)   │    │  
  │  ──────────────────────────────────────────────────────────┘    │  
  │                                                                 │  
  │  Output : HirProgram avec, pour chaque async fn :               │  
  │    HirFunction {                                                │  
  │      is_async: true,                                            │  
  │      return_type: HirType::AsyncFuture(T),                      │  
  │      body: HirBlock,                                            │  
  │      frame_layout: Some(AsyncFrameLayout {                      │  
  │        slots: Vec<AsyncSlot>,                                   │  
  │        discriminant_ty: HirType::I32,                           │  
  │        suspend_points: Vec<SuspendPointId>,                     │  
  │      }),                                                        │  
  │      ...                                                        │  
  │    }                                                            │  
  └─────────────────────────────┬───────────────────────────────────┘  
                                │                                      
                                ▼                                      
  ┌─────────────────────────────────────────────────────────────────┐  
  │                          Codegen                                │  
  │                                                                 │  
  │  hir_codegen/expr/dispatcher.rs :                               │  
  │   • HirExprKind::Spawn(inner) → concurrency::spawn_expr         │  
  │   • HirExprKind::Await(a) :                                     │  
  │       if a.future.ty is HirType::Future(_)                      │  
  │         → concurrency::await_expr (thread blocking await)       │  
  │       if a.future.ty is HirType::AsyncFuture(_)                 │  
  │         → async_lowering::async_await (suspend point)           │  
  │   • HirExprKind::AsyncBlock(b) →                                │  
  │     async_lowering::async_block_expr (nested state machine)     │  
  │                                                                 │  
  │  hir_codegen/functions/lower_function.rs :                      │  
  │   if hir_fn.is_async :                                          │  
  │     → async_lowering::async_function (génère :                  │  
  │           __ctor_<fid>(args) → ptr<StateMachine>                │  
  │           __poll_<fid>(ptr, waker) → i32 (Poll discriminant)    │  
  │             + i64 (Output if Ready)                             │  
  │           __drop_<fid>(ptr) → void                              │  
  │       )                                                         │  
  │   else :                                                        │  
  │     → emit_body classique                                       │  
  │                                                                 │  
  │  async_lowering/state_machine_builder.rs :                      │  
  │   • read HirAsyncFunction.frame_layout (sema-stamped)           │  
  │   • build LLVM StructType { i32 discriminant, slot0, slot1, ... }│  
  │   • emit __poll : switch(discriminant) → case 0 (entry),        │  
  │     case 1 (resume from suspend point 1), ...                   │  
  │   • à chaque HirExprKind::Await dans un contexte async :        │  
  │     - emit poll_inner(child)                                    │  
  │     - if Pending : save discriminant ← next_suspend_id,         │  
  │       return Poll::Pending                                      │  
  │     - if Ready(v) : load v, continue                            │  
  │                                                                 │  
  └─────────────────────────────┬───────────────────────────────────┘  
                                │                                      
                                ▼                                      
                          LLVM IR (.ll)                                
                                │                                      
                                ▼                                      
                            .o / binary                                
```

<a name="24-flux-runtime"></a>
### 2.4 Flux executor ↔ scheduler ↔ thread pool ↔ reactor ↔ waker

```
                ┌───────────────────────────────────────────┐
                │            User Axle Program              │
                │                                           │
                │   let t = task_spawn(async_fut);          │
                │   let r = await t;                        │
                └─────────┬─────────────────────────────────┘
                          │
                          ▼
         ┌────────────────────────────────────┐
         │     axle_async_runtime (singleton) │
         │                                    │
         │  Executor                          │
         │  ├── workers : [Worker; N]         │
         │  ├── injection : InjectionQueue    │
         │  ├── parker   : Parker             │
         │  └── shutdown : Shutdown           │
         │                                    │
         │  Reactor (process-wide)            │
         │  ├── platform : Epoll/Kqueue/IOCP  │
         │  ├── registry : Registration map   │
         │  └── timers   : TimerWheel         │
         └────────┬───────────────────────────┘
                  │
                  │ task_spawn(fut)                        ┌────────────────────┐
                  ▼                                       │   TaskHandle<T>     │
       ┌──────────────────────┐  ─────────────────────►  │   = Arc<TaskInner> │
       │ TaskInner<T>          │                          │   exposé user-side  │
       │  state: AtomicU8     │                          └─────────┬──────────┘
       │  output: UnsafeCell  │                                    │
       │  waker_slot: Atomic  │                                    │
       │  state_machine: Box  │                                    ▼
       │  cancel_token: Arc   │                          await TaskHandle<T>
       └─────────┬────────────┘                                    │
                 │                                                 │
                 │ injection.push(self)                            │
                 ▼                                                 │
       ┌────────────────────────┐                                  │
       │ InjectionQueue         │                                  │
       │ (crossbeam_deque       │                                  │
       │  Injector<Arc<TaskInner>>)                                │
       └────────┬───────────────┘                                  │
                │                                                  │
                │ steal                                            │
                ▼                                                  │
       ┌────────────────────────────────────────────────────────┐  │
       │  Worker thread × N (N = num_cpus by default)           │  │
       │                                                         │  │
       │  loop {                                                 │  │
       │      let task = local_deque.pop()                       │  │
       │              .or_else(|| inject.steal_one(local_deque)) │  │
       │              .or_else(|| steal_from_siblings())         │  │
       │              .or_else(|| { parker.park(); None })?;     │  │
       │                                                         │  │
       │      let waker = make_waker(&task);                     │  │
       │      let mut cx = Context::from(&waker);                │  │
       │      match task.state_machine.poll(&mut cx) {           │  │
       │          Poll::Ready(v) => task.complete(v),            │  │
       │          Poll::Pending  => { /* waker takes over */ }   │  │
       │      }                                                  │  │
       │  }                                                      │  │
       └─────────────────────┬──────────────────────────────────┘  │
                             │                                     │
                             │ wake_by_ref(waker)                  │
                             ▼                                     │
       ┌────────────────────────────────────────┐                  │
       │  Waker.wake_by_ref()                   │                  │
       │   - lookup task via WakerData.task_id  │                  │
       │   - if task.state == Idle :            │                  │
       │       task.state = Scheduled           │                  │
       │       scheduler.push(task)             │                  │
       │   else : no-op (already scheduled)     │                  │
       └─────────────────────┬──────────────────┘                  │
                             │                                     │
                  ╔══════════╧═══════════╗                         │
                  ║                      ║                         │
                  ▼                      ▼                         │
        ┌──────────────────┐   ┌──────────────────┐                │
        │ Reactor          │   │ TimerWheel       │                │
        │  - epoll_wait    │   │  - check expired │                │
        │    (timeout=     │   │  - wake waker    │                │
        │     next_timer)  │   │                  │                │
        │  - event → fd    │   └──────────────────┘                │
        │  - lookup waker  │                                       │
        │  - waker.wake()  │                                       │
        └──────────────────┘                                       │
                                                                   │
                ┌──────────────────────────────────────────────────┘
                │ task.complete(v) :
                │  - output.write(v)
                │  - state = Complete
                │  - if join_waker.is_some() : wake the caller
                ▼
       ┌────────────────────────┐
       │  Caller (await side)   │
       │   - re-poll TaskHandle │
       │   - state == Complete  │
       │   - Poll::Ready(output)│
       └────────────────────────┘
```

**Légendes :**

* `local_deque` : crossbeam_deque::Worker<Arc<TaskInner>> par worker. Lock-free pour le worker propriétaire.
* `inject` : injection queue partagée, lock-free (`crossbeam_deque::Injector`).
* `Parker` : encapsule un `parking_lot::Condvar` par worker. Park si rien à voler.
* `make_waker` : reconstruit un `Waker` Rust à partir d'un `Arc<TaskInner>` via la `RawWakerVTable` statique.

<a name="25-task-lifecycle"></a>
### 2.5 Cycle de vie d'une `Task`

```
                  task_spawn(future)
                          │
                          ▼
                  ┌───────────────┐
                  │   Created     │   state = Idle
                  │   Arc::new    │   output = uninit
                  │   TaskInner   │   waker_slot = None
                  └───────┬───────┘
                          │ executor.schedule(self.clone())
                          ▼
                  ┌───────────────┐
                  │   Scheduled   │   pushed in injection queue
                  └───────┬───────┘
                          │ stolen / popped by a worker
                          ▼
                  ┌───────────────┐
                  │   Running     │   state = Running (CAS Scheduled→Running)
                  └───────┬───────┘
                          │
            ┌─────────────┼─────────────────────────┐
            │             │                         │
            ▼             ▼                         ▼
   ┌─────────────┐ ┌─────────────────┐  ┌──────────────────────┐
   │ poll Ready  │ │ poll Pending    │  │ poll panics          │
   │ (v)         │ │ (waker stored)  │  │                      │
   └──────┬──────┘ └────────┬────────┘  └──────────┬───────────┘
          │                 │                      │
          ▼                 ▼                      ▼
  ┌─────────────────┐ ┌─────────────┐  ┌──────────────────────────┐
  │ output.write(v) │ │   Idle      │  │ catch_unwind             │
  │ state =         │ │             │  │ state = Panicked         │
  │  Complete       │ │ (returns to │  │ store panic msg          │
  │ wake join_waker │ │  worker     │  │ wake join_waker          │
  └─────────┬───────┘ │  loop)      │  └──────────┬───────────────┘
            │         └──────┬──────┘             │
            │                │                    │
            │                ▼                    │
            │       waker.wake() fires            │
            │       (later, from reactor          │
            │        or timer or another task)    │
            │                │                    │
            │                ▼                    │
            │       ┌─────────────────┐           │
            │       │  Scheduled      │           │
            │       │  (CAS Idle→     │           │
            │       │   Scheduled)    │           │
            │       └────────┬────────┘           │
            │                │                    │
            │                └──── re-loop ───────┤
            │                                     │
            ├─────────────────────────────────────┤
            │                                     │
            ▼                                     ▼
  ┌─────────────────┐                  ┌──────────────────────────┐
  │ awaiter polls   │                  │ awaiter polls            │
  │ TaskHandle      │                  │ TaskHandle               │
  │ → Poll::Ready(v)│                  │ → Poll::Ready             │
  │   drop TaskInner│                  │   (raise via marshal)    │
  │   (last Arc)    │                  │   drop TaskInner          │
  └─────────────────┘                  └──────────────────────────┘


  Cancellation path :
  -------------------
  task_handle.cancel()
         │
         ▼
  cancel_token.cancel()  ──► future inspects via cx.cancel_check()
                              at each await point ; returns
                              Poll::Ready(Err(Cancelled)) ASAP
                              OR detects via TaskInner.state
                              transition Idle → Cancelled
                                       │
                                       ▼
                              next poll : state machine drops
                              its frame ; output never written
                              → state = Cancelled
                              → wake join_waker
                              → awaiter raises CancelledException


  Drop pendant poll (rare) :
  --------------------------
  Should not happen — TaskInner held via Arc, drop only after
  state ∈ {Complete, Cancelled, Panicked}. Asserted by ref-count
  invariant : the executor holds one Arc, the awaiter holds one,
  drop sequences are deterministic.
```

**Invariants vie/mort** :

* `TaskInner` est *toujours* tenu par au moins un `Arc` tant qu'il est dans une queue, en train d'être pollé, ou que son join_waker n'a pas été notifié.
* `output: UnsafeCell<MaybeUninit<T>>` n'est lu qu'après `state == Complete` (lecture sécurisée par la transition d'état).
* Le `state_machine: Box<dyn StateMachine>` est *aussi* dropé que `TaskInner` lui-même — donc à la dernière `Arc::drop`. Cela garantit que les slots vivants (qui peuvent porter des `HeapOwned<T>` à libérer) sont dropés exactement une fois.
* Si la task est cancellée pendant qu'elle suspendait au reactor, la déregistration du fd se fait dans `__drop_<fid>` (le destructeur de la state machine), pas dans le code utilisateur.

---

<a name="3-plan-algo"></a>
## 3. Plan algorithmique complet — arbre d'appel des fonctions

Chaque fonction listée porte :
- **R** : sa responsabilité unique
- **Pre** : préconditions
- **Post** : postconditions
- **Module** : son emplacement de référence

<a name="31-algo-sema"></a>
### 3.1 Sema async — arbre d'appel

```
analyze_with_opts(program, opts) [crate::lib]
└─ build_hir_with_opts(program, opts) [hir_builder::mod]
   ├─ passes::preregister_ids::run(ast, &mut ctx)
   ├─ passes::preregister_signatures::run(ast, &mut ctx)
   │   └─ pour chaque FunctionDecl : produit FunctionSig.is_async
   ├─ passes::lower_decls::run(ast, &mut ctx)
   │   └─ pour chaque FunctionDecl is_async : HirFunction { is_async, ... }
   │       └─ body : HirBlock où chaque AsyncBlock / Await(AsyncFuture) reste typé
   │           AsyncFuture par convert_expression()
   │
   ├─ checks::ownership::check
   ├─ checks::exception_check::check
   ├─ checks::flow::check          ← élargi : tracke aussi les awaits par branche
   ├─ checks::return_type::check
   ├─ checks::range_check::check
   ├─ checks::double_await::check  ← devient branch-aware
   │
   ├─ checks::async_context::check                                  ⇐ NOUVEAU
   │   ├─ await_context::check(prog, errors)
   │   │   └─ visit HirAwait :
   │   │      if a.future.ty is AsyncFuture(_)
   │   │        and enclosing fn.is_async == false :
   │   │          push SemanticError::await_async_outside_async (E0511)
   │   │
   │   ├─ missing_await::check(prog, errors)
   │   │   └─ visit assignment / call-arg :
   │   │      if rhs.ty is Future(T) or AsyncFuture(T) and lhs.ty == T :
   │   │          push SemanticError::future_assigned_without_await (E0517, warn)
   │   │
   │   ├─ recursive_async::check(prog, errors)
   │   │   └─ for each async fn f :
   │   │      walk body for direct/indirect call to f
   │   │      if found and target type is AsyncFuture without Box wrapper :
   │   │          push SemanticError::recursive_async_unboxed (E0521)
   │   │
   │   ├─ async_no_await::check(prog, errors)
   │   │   └─ for each async fn f :
   │   │      if f.body contains no HirExprKind::Await :
   │   │          push SemanticError::async_without_await (E0515, warn)
   │   │
   │   └─ lock_across_await::check(prog, errors)
   │       └─ flow-walk : pour chaque `synchronized { ... await ... }` :
   │          push SemanticError::lock_across_await (E0520)
   │
   ├─ checks::send::check                                           ⇐ NOUVEAU
   │   ├─ spawn_capture::check(prog, errors, send_table)
   │   │   └─ visite chaque HirExprKind::Spawn(inner) :
   │   │      walk inner pour chaque (Call|HeapAlloc).args[i] :
   │   │        si type non-Send :
   │   │          push SemanticError::spawn_captures_non_send (E0512)
   │   │   (étend E0509 : maintenant transitif, pas juste &local)
   │   │
   │   ├─ arena_escape::check(prog, errors)
   │   │   └─ visit Spawn / Await(AsyncFuture) :
   │   │      walk args/captures pour ArenaRef<T> :
   │   │          push SemanticError::arena_escapes_thread (E0513)
   │   │
   │   └─ borrow_across_await::check(prog, errors)
   │       └─ pour chaque async fn : pour chaque suspend point sp :
   │          si live_across_await(sp) contient un Borrow(_) :
   │              push SemanticError::borrow_across_await (E0514)
   │
   ├─ checks::cancel::cancel_after_complete::check                  ⇐ NOUVEAU
   │   └─ flow-walk : tracke état de Task<T> ;
   │      .cancel() après .complete observée → E0519
   │
   ├─ checks::unsupported_features::check
   │   ⚠ retiré : AsyncBlock n'est plus rejeté inconditionnellement.
   │     Conservé : Lambda (E0700), TryResources, Unset, NestedItem.
   │
   ├─ analysis::may_throw::compute
   ├─ analysis::tail_call::compute
   ├─ analysis::purity::run
   ├─ analysis::termination::compute
   ├─ analysis::arena_usage::compute
   ├─ analysis::ctor_init::run
   ├─ analysis::loop_shape::run
   ├─ analysis::main_signature::run
   ├─ analysis::param_abi_attrs::run
   ├─ analysis::inline_decision::run
   │
   ├─ analysis::suspend_points::compute(&mut prog)                  ⇐ NOUVEAU
   │   └─ pour chaque async fn :
   │       walk HirBlock, à chaque HirExprKind::Await(_) :
   │           assign nouveau SuspendPointId, push dans
   │           hir_fn.suspend_points
   │
   ├─ analysis::live_across_await::compute(&mut prog)               ⇐ NOUVEAU
   │   └─ pour chaque async fn :
   │       liveness pass classique mais arrêtée aux suspend points
   │       (les locals vivantes au moment d'un suspend doivent être
   │       préservées dans le frame de la state machine)
   │
   ├─ analysis::async_frame_layout::compute(&mut prog)              ⇐ NOUVEAU
   │   └─ pour chaque async fn :
   │       slots = live_across_await(hir_fn).flatten().dedup()
   │       layout = AsyncFrameLayout {
   │           discriminant_ty: HirType::I32,  // ou I8 si <= 256 SP
   │           slots: slots.map(|local| AsyncSlot {
   │               local_id, ty: local.ty, offset, align
   │           }),
   │           suspend_points: hir_fn.suspend_points.clone(),
   │       }
   │       hir_fn.frame_layout = Some(layout)
   │
   └─ analysis::send_inference::compute(&mut prog)                  ⇐ NOUVEAU
       └─ pour chaque TypeId :
           SendStatus = if def is class { fields all Send } else Send
           (built-in : *_mut deny ; *_const deny ; AtomicX allow ; Arena deny ; HeapShared depend on refcount atomic flag)
           prog.send_table[tid] = SendStatus
```

#### Fonctions individuelles — détail par module

**`async_context/await_context.rs`** (NOUVEAU)
- `check(prog: &HirProgram, errors: &mut Vec<SemanticError>)`
  - **R** : émettre E0511 sur tout `await async_fut` rencontré dans une fn non-async
  - **Pre** : sema a déjà construit `HirProgram` complet ; `HirFunction.is_async` est settled
  - **Post** : tout `HirAwait` dont `future.ty` est `AsyncFuture(T)` est soit dans une `async fn`, soit a généré une erreur

**`async_context/lock_across_await.rs`** (NOUVEAU)
- `check(prog, errors)`
  - **R** : E0520 — détecte `synchronized (m) { ... await x ... }` dans une async fn
  - **Pre** : `HirStmtKind::Synchronized` est intact
  - **Post** : tout async-walk avec un `await` enclavé dans un `synchronized` a généré une erreur

**`send/spawn_capture.rs`** (NOUVEAU, étend l'actuel `check_spawn_borrow_capture`)
- `check(prog, errors, send_table)`
  - **R** : E0509 (transitif) + E0512 (non-Send)
  - **Pre** : `send_table` est populé par `send_inference`
  - **Post** : chaque `Spawn(call)` dont un arg/capture a `SendStatus::No` a généré une erreur

**`send/arena_escape.rs`** (NOUVEAU)
- `check(prog, errors)`
  - **R** : E0513 — `ArenaRef<T>` ne peut pas traverser `spawn` ni un suspend point dans une async fn
  - **Pre** : sema a typé tous les args
  - **Post** : tout site arena→thread a généré une erreur

**`send/borrow_across_await.rs`** (NOUVEAU)
- `check(prog, errors)`
  - **R** : E0514 — `Borrow<T>` vivant à travers un suspend point dans une async fn
  - **Pre** : `live_across_await` a tourné
  - **Post** : sema rejette tout shape qui rendrait la state machine self-référentielle

**`analysis/suspend_points.rs`** (NOUVEAU)
- `compute(prog: &mut HirProgram)`
  - **R** : numéroter les awaits dans chaque async fn (SP1=entry, SP2..SPn aux awaits)
  - **Pre** : HIR construit
  - **Post** : `HirFunction.suspend_points: Vec<SuspendPointId>` populé

**`analysis/live_across_await.rs`** (NOUVEAU)
- `compute(prog: &mut HirProgram)`
  - **R** : pour chaque SuspendPoint, calculer le set de LocalId/ParamId vivants après le suspend (≈ analyse de liveness arrêtée aux awaits)
  - **Pre** : `suspend_points::compute` a tourné
  - **Post** : `HirFunction.live_across_await: HashMap<SuspendPointId, BTreeSet<LiveSlot>>`

**`analysis/async_frame_layout.rs`** (NOUVEAU)
- `compute(prog: &mut HirProgram)`
  - **R** : produire `AsyncFrameLayout` complet (slots, offsets, discriminant)
  - **Pre** : `live_across_await` a tourné
  - **Post** : pour chaque async fn, `frame_layout` est `Some(...)` ; pour les autres, `None`

**`analysis/send_inference.rs`** (NOUVEAU)
- `compute(prog: &mut HirProgram)`
  - **R** : `prog.send_table: HashMap<TypeId, SendStatus>` complet
  - **Pre** : tous les TypeId résolus
  - **Post** : monotone (un type devient Yes/No, jamais Unknown après)

<a name="32-algo-cg"></a>
### 3.2 Codegen async — arbre d'appel

```
compile_hir_to_binary(hir, out, opts)
└─ ProgramCodegen::lower_program(hir)
   ├─ for each HirFunction hf in hir.functions :
   │   if hf.is_async :
   │     async_lowering::async_function(cg, hf)    ⇐ NOUVEAU PATH
   │       │
   │       ├─ build_state_machine_struct(cg, hf.frame_layout)
   │       │   └─ Type LLVM : { i32 discriminant,
   │       │                    slot_0_ty, slot_1_ty, ..., slot_N_ty,
   │       │                    [refcount or pin pad] }
   │       │
   │       ├─ ctor_fn::emit_ctor(cg, hf)
   │       │   └─ extern "C" fn __ctor_<fid>(arg0, arg1, ...) → ptr<SM> :
   │       │      - malloc(size_of(StateMachine))
   │       │      - store discriminant ← 0 (initial entry SP)
   │       │      - store args dans slots dédiés (mapping from
   │       │        HirParameter → AsyncSlot)
   │       │      - return ptr
   │       │
   │       ├─ poll_fn::emit_poll(cg, hf)
   │       │   └─ extern "C" fn __poll_<fid>(ptr, waker_ptr) → Poll :
   │       │      Poll est lowered en { i8 tag, i64 value } où :
   │       │         tag=0 → Pending (value undef)
   │       │         tag=1 → Ready (value = bitcast du T)
   │       │      Body :
   │       │      let disc = load ptr.discriminant
   │       │      switch disc {
   │       │          0 => block_entry,
   │       │          1 => block_resume_sp1,
   │       │          ...
   │       │      }
   │       │      block_entry :
   │       │          unpack args from slots → SSA values
   │       │          lower body normally, mais à chaque
   │       │          HirExprKind::Await(child) :
   │       │            ┌─ suspend_emit::emit(cg, child, sp_id, scope)
   │       │            │  - poll child :
   │       │            │      if AsyncFuture : recursive poll (child.__poll(child_ptr, waker_ptr))
   │       │            │      if Future (thread) : call axle_thread_await — bloque (interdit en strict async,
   │       │            │                            sema E0525 — sauf si l'utilisateur écrit await_blocking)
   │       │            │  - if Poll::Ready(v) : SSA-bind v, fallthrough
   │       │            │  - if Poll::Pending  :
   │       │            │      save live slots into ptr (write slots from SSA values that are
   │       │            │        in live_across_await[sp_id])
   │       │            │      store discriminant ← sp_id
   │       │            │      return Poll::Pending
   │       │            └─
   │       │          (point reprise sp_id : reload slots into SSA values,
   │       │           continue the lowering of the rest of the block)
   │       │      block_end :
   │       │          return Poll::Ready(result)
   │       │
   │       └─ drop_fn::emit_drop(cg, hf)
   │           └─ extern "C" fn __drop_<fid>(ptr) → void :
   │              - load discriminant
   │              - switch : pour chaque sp, run les destructeurs
   │                des slots vivants à ce sp
   │              - free(ptr)
   │
   │   else :
   │     functions::lower_body(cg, hf)   ⇐ path existant inchangé
   │
   └─ expr/dispatcher.rs (dans les bodies) :
       ├─ HirExprKind::Spawn(inner) → concurrency::spawn_expr(cg, inner)
       │   (path existant : OS thread + i64 handle ABI)
       │
       ├─ HirExprKind::Await(a) :
       │   match a.future.ty :
       │     HirType::Future(t)        → concurrency::await_expr (thread-blocking)
       │     HirType::AsyncFuture(t)   :
       │       if enclosing fn.is_async :
       │           async_lowering::async_await(cg, a)
       │             └─ suspend_emit::emit(cg, &a.future, current_sp_id, live_slots)
       │       else :
       │           async_lowering::block_on_await(cg, a)
       │             └─ call axle_async_block_on(child_ptr) → i64
       │                  (le runtime fait tourner un mini-executor jusqu'à completion)
       │     _ → internal_err(AWAIT_ON_NON_FUTURE_TYPE_LEAKED_PAST_SEMA)
       │
       └─ HirExprKind::AsyncBlock(b) → async_lowering::async_block_expr(cg, b)
           (génère une state machine anonyme inline, retourne son ptr widened en i64
            via la même ABI que les autres AsyncFuture)
```

#### Composers — `select` / `join` / `race` / `timeout`

Ces opérateurs sont **fournis comme builtins** (par sema, pas par stdlib pure) parce qu'ils ont besoin de la machinerie de poll. Leur lowering :

```
async_lowering/select_emit.rs :
  select { fut1 → handler1, fut2 → handler2 } in async ctx
    1. Allocate child state machines for fut1, fut2 in current frame
    2. Poll each in turn :
       - if any Ready(v) : run its handler, complete with handler's result
       - if all Pending  : save state, return Pending
    3. Wakers : the waker passed to each child is a "fan-in waker"
       that on wake schedules THIS task

async_lowering/join_emit.rs :
  Task.all(fut1, fut2, ...) in async ctx
    1. Allocate child SMs
    2. Poll each ; collect results ; if any Pending, save, return Pending
    3. When all Ready : return tuple of results

async_lowering/race_emit.rs :
  Task.race(fut1, fut2, ...) in async ctx
    1. Same as select but no handler — return whichever resolves first

async_lowering/timeout_emit.rs :
  Task.timeout(fut, ms) in async ctx
    1. Register timer (call axle_async_timer_register(ms, waker_ptr))
    2. Poll fut :
       - Ready(v) → cancel timer, return Ok(v)
       - Pending  → if timer fired (via state in frame) :
                      cancel fut (call its __drop), return Err(TimeoutException)
                    else : save, return Pending
```

#### Path `await` thread-future depuis fn non-async (statu quo amélioré)

```
async_lowering/block_on_await.rs (NOUVEAU sur le chemin AsyncFuture-from-sync)
  fn block_on_await(cg, await_expr) :
    let child_ptr = lower(await_expr.future)        ; i64 = ptr to child SM
    let result_i64 = call axle_async_block_on(child_ptr)
    narrow_i64_to_hir_type(result_i64, target_ty)   ; même helper que aujourd'hui

axle_runtime::async_rt::block_on::axle_async_block_on(sm_ptr) → i64 :
  1. mini-executor local : un seul thread (le caller), un seul task
  2. loop {
       waker = make_local_waker()
       match sm_ptr.poll(waker) :
         Ready(v) → return v
         Pending  → park current thread on the local waker's
                    park-handle, wait notification, re-loop
     }
```

<a name="33-algo-exec"></a>
### 3.3 Runtime executor

```
axle_async_init() → Result<(), InitError>           ; appelé par le prologue de main()
  ├─ install_panic_handler()                        ; capture panic → exception bridge
  ├─ Reactor::global_init()
  │   ├─ platform::Backend::new() (epoll/kqueue/IOCP)
  │   ├─ Registration::new_table()
  │   └─ TimerWheel::new()
  ├─ Executor::global_init(num_workers)
  │   ├─ for i in 0..num_workers :
  │   │    spawn worker thread :
  │   │      worker_loop(worker_id=i)
  │   ├─ InjectionQueue::new()
  │   └─ Parker::new(num_workers)
  └─ register shutdown hook (atexit) → axle_async_shutdown()

worker_loop(worker_id) :
  let local_deque = LOCAL_DEQUE.get(worker_id)
  loop :
    let task = next_task(worker_id, &local_deque)
    match task :
      Some(t) → run_task(t, worker_id)
      None    → parker.park(worker_id)
                if shutdown.is_requested() : break
    yield_now() ; (occasionnel pour OS fairness)

next_task(worker_id, local_deque) → Option<Arc<TaskInner>> :
  1. local_deque.pop()                              ; LIFO local
  2. ?? InjectionQueue::global().steal_one(local_deque)
  3. ?? steal_policy::pick_victim(worker_id).steal()
  4. None

run_task(t, worker_id) :
  match t.state.compare_exchange(Scheduled, Running) :
    Err(_)      → return  ; déjà running ailleurs ou complet/cancelled
    Ok(_)       :
       let waker = make_waker_for(t.clone())
       let cx = Context::from(&waker)
       let outcome = std::panic::catch_unwind(|| t.state_machine.poll(&mut cx))
       match outcome :
         Ok(Poll::Ready(v))   → t.set_complete(v)
         Ok(Poll::Pending)    → t.state.store(Idle)
                                ; (le waker re-schedule plus tard)
         Err(panic_payload)   → t.set_panicked(panic_payload)

t.set_complete(v) :
  unsafe { (*t.output.get()).write(v) }
  t.state.store(Complete)
  if let Some(join_waker) = t.join_waker.take() :
      join_waker.wake()

t.set_panicked(payload) :
  let msg = panic_payload_to_string(payload)
  t.panic_msg.store(msg)
  t.state.store(Panicked)
  if let Some(join_waker) = t.join_waker.take() :
      join_waker.wake()
  ; (l'awaiter convertira en exception Axle)

axle_async_shutdown() :
  shutdown.request()
  parker.unpark_all()                               ; réveille tous les workers
  for w in workers : w.join()                       ; (best-effort drain)
  Reactor::global_shutdown()
```

<a name="34-algo-reactor"></a>
### 3.4 Runtime reactor

```
Reactor::global_init() → Result<(), InitError> :
  let backend = platform::Backend::new()?           ; cfg-dispatch
  let registry = Registration::new_table()
  REACTOR.set(Reactor { backend, registry, timers })

axle_async_reactor_register(fd, interest, waker_data_ptr) → RegistrationId
  let reg_id = Registration::insert(fd, interest, waker_data_ptr)
  backend.add_fd(fd, interest, reg_id as token)
  reg_id

axle_async_reactor_deregister(reg_id) → void
  let reg = Registration::take(reg_id)
  if let Some(r) = reg :
    backend.remove_fd(r.fd)

axle_async_timer_register(deadline_ms, waker_data_ptr) → TimerId
  let timer_id = TimerWheel::push(deadline_ms, waker_data_ptr)
  if deadline_ms < next_wakeup :
    backend.wakeup_self()                           ; force epoll_wait to return
  timer_id

reactor_thread_loop()
  (dédié, hors des workers)
  loop :
    let timeout = TimerWheel::next_deadline_or(MAX)
    let events = backend.poll(timeout)
    for ev in events :
       let waker_data = Registration::lookup(ev.token)
       Waker::from_raw(waker_data).wake()
    TimerWheel::process_expired() :
       for expired in expired_timers :
         Waker::from_raw(expired.waker_data_ptr).wake()
```

<a name="35-algo-sync"></a>
### 3.5 Runtime primitives sync async

```
AsyncMutex<T>::lock(&self) → AsyncFuture<MutexGuard<T>>
  state machine :
    SP0 (entry) :
      if try_lock() : return Ready(guard)
      register self into wait_queue (atomic push)
      register waker
      return Pending
    SP1 (resume) :
      try_lock again — if success : return Ready(guard)
      else : re-register, Pending

AsyncChannel<T>::send(&self, v: T) → AsyncFuture<void>
  state machine :
    SP0 :
      if buffer.try_push(v) : return Ready(())
      enqueue (v, waker), return Pending
    SP1 :
      already enqueued ; signal handled by recv-side wake

AsyncChannel<T>::recv(&self) → AsyncFuture<T>
  symétrique

Oneshot<T>::send / recv : variantes single-shot

Notify : pendant des paires send/recv ; pas de payload, juste un signal
```

<a name="36-paths"></a>
### 3.6 Cas pathologiques couverts

| Cas                                                                    | Détection                                                                  | Comportement attendu                                                                 |
| ---------------------------------------------------------------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| `await fut` ; `await fut` (séquentiel)                                 | Sema E0510 (déjà)                                                          | Refus à la compilation                                                              |
| `if c { await fut } else { await fut }` (branchy)                      | Sema E0510 branch-aware (NOUVEAU, étendu par `flow`)                       | Accepté (chaque branche n'awaite qu'une fois)                                       |
| `await async_fut` dans fn non-async                                    | Sema E0511                                                                 | Refus, hint vers `block_on` ou `async fn`                                            |
| `spawn fn(&local)`                                                     | Sema E0509 (déjà)                                                          | Refus                                                                                |
| `spawn fn(struct_with_borrow)`                                         | Sema E0509 transitif + E0512                                               | Refus                                                                                |
| `spawn fn(arena_ref)`                                                  | Sema E0513                                                                 | Refus                                                                                |
| `spawn fn(shared<T>)` quand `T` !Send                                  | Sema E0512                                                                 | Refus                                                                                |
| `async fn f() { synchronized (m) { await x; } }`                       | Sema E0520                                                                 | Refus                                                                                |
| `async fn f(n) { if n==0 return 1; return await f(n-1); }`             | Sema E0521                                                                 | Refus si non-boxé ; hint `Box<AsyncFuture<i32>>`                                    |
| Task spawnée qui ne complete jamais (deadlock)                         | Runtime (pas détectable statiquement)                                      | Le scheduler reste vivant ; pas de leak (Arc maintient)                              |
| Task panique dans son poll                                             | Runtime `catch_unwind`                                                     | `state = Panicked` ; awaiter reçoit `RuntimeException` avec le message               |
| Wake après `state == Complete`                                         | Runtime — `wake_by_ref` regarde l'état                                     | No-op (CAS Idle→Scheduled échoue, plus rien à faire)                                |
| Drop d'une `Task<T>` encore registered dans le reactor                 | Runtime `Drop` impl de `TaskInner`                                         | Le drop appelle `__drop_<fid>` qui dérégistre tout fd/timer ; ASSERT en debug si une `Registration` reste vivante après drop |
| Cancellation pendant un suspend                                        | Runtime check `cx.cancel_check()` au prochain poll                          | Frame dropé, awaiter reçoit `CancelledException`                                    |
| `select { ... }` où une branche panique                                | Runtime catch_unwind sur poll de chaque enfant                              | Les autres branches sont droppées ; le panic remonte au sélecteur parent             |
| `Task.timeout(fut, 0)`                                                 | Runtime — timer expiré immédiatement                                       | fut polled une fois ; si Pending → cancel + `TimeoutException`                       |
| Double-cancel d'une task                                               | Runtime — `cancel()` idempotent (CAS)                                      | Second appel est un no-op                                                            |
| Spawn pendant `axle_async_shutdown()`                                  | Runtime — Executor flag `is_shutting_down`                                  | `task_spawn` raise `IllegalStateException("runtime shutting down")`                  |

<a name="37-hir-opt"></a>
### 3.7 Hooks d'optimisation HIR identifiés

Avant que codegen ne lower vers LLVM, les opportunités suivantes sont implémentables purement sur le HIR — et **doivent l'être** côté sema (contrat "sema décide, codegen transcrit") :

1. **Inlining d'une `async fn` triviale qui ne contient pas d'`await`** — sema détecte ce shape via `analysis::async_no_await` ; transform à émettre : `transforms/async/inline_trivial_async.rs` qui remplace l'appel par le body (et le call site n'a plus besoin d'une state machine).

2. **Fusion de state machines** — quand `async fn A` n'awaite que `async fn B` exactement une fois et `B` est inlinable, le frame de B est fondu dans celui de A : un seul discriminant, slots concaténés. Transform : `transforms/async/fuse_state_machines.rs`.

3. **Élision de waker trivial** — quand un `await` peut être prouvé "always Ready on first poll" (e.g. `await Future.ready(v)`), pas besoin de génération de SuspendPoint. Transform : `transforms/async/ready_elision.rs`. Détecte `HirAwait { future: HirExpr { kind: HirCall { target: Builtin(BuiltinFn::FutureReady), ... } } }` et remplace par la valeur directement.

4. **Élision de slot pour variables non-vivantes après l'await** — la pass `live_across_await` détecte qu'une `local` n'est plus utilisée après le suspend ; elle ne va pas dans le frame. Implicite via le contenu de `live_across_await` ; pas un transform séparé.

5. **Discriminant 1-bit pour 1 suspend point seul** — `async fn f() { await one(); other(); }` n'a qu'un seul suspend ; le discriminant peut être `i1`. Optimization à `frame_layout::compute` : si `len(suspend_points) <= 1`, `discriminant_ty = I1` ; ≤ 256, `I8` ; sinon `I32`. Réduit la taille du frame.

6. **Hoisting de body pré-premier-await** — dans `__poll`, tout le code avant le premier suspend tourne *exactement une fois* (entry case). LLVM le hoiste tout seul si le code est trivial, mais on peut **pré-extraire** dans `__ctor_<fid>` (et stocker les résultats en slots) pour rendre `__poll` plus chaud. Transform : `transforms/async/hoist_pre_first_await.rs`.

7. **`select { fut1 | fut2 }` où une branche est `Future.ready(v)`** — résout statiquement à la première branche. Transform : `transforms/async/select_const_resolve.rs`.

8. **Spawn → inline si la callee ne fait pas d'IO et n'utilise pas le scheduler** — détecte quand `spawn fn(); await` peut être remplacé par `fn()` direct (pas de parallélisme à gagner, ex. dans une boucle où chaque iter await immédiatement). Conservative : ne pas spéculer.

---

<a name="4-plan-impl"></a>
## 4. Plan d'implémentation ordonné

Règles **dures** :

- À chaque étape, `cargo build --workspace` et `cargo test --workspace` restent verts.
- Les samples `compile_pass/` continuent de compiler et de produire le même `EXPECTED_EXIT`.
- Les samples `is_failed` restent failing avec le même error code.
- Une étape ne touche **jamais** plus d'un crate à la fois, sauf les étapes étiquetées "Cross-crate" qui font un commit atomique.
- Aucun `panic!` / `unwrap` introduit hors tests.
- Aucune feature gratuite.

### Étape 0 — Cleanup + naming

Avant de toucher la mécanique, mettre l'existant en ordre.

- **0.1** [`axle_runtime`] Renommer `axle_spawn_i64` → `axle_thread_spawn`, `axle_await_i64` → `axle_thread_await`. Conserver les anciens noms comme alias `#[no_mangle] pub unsafe extern "C" fn axle_spawn_i64(...)` qui délègue, le temps de la migration codegen.
- **0.2** [`axle_common::abi::symbol`] Mettre à jour `SPAWN_I64` → `THREAD_SPAWN`, `AWAIT_I64` → `THREAD_AWAIT`. Garder l'ancien const pointant vers le nouveau pour la transition.
- **0.3** [`axle_codegen`] Migrer les call sites vers les nouveaux noms. Compile + test green.
- **0.4** [`axle_runtime`] Retirer les alias de 0.1.
- **0.5** [`axle_runtime`] Renommer `axle_raw_alloc/free` en `axle_spawn_args_alloc/free` (même mécanique d'alias temporaire). `axle_raw_*` sera ressuscité plus tard pour un usage différent.
- **0.6** [`axle_hir`] Renommer `HirType::Future(T)` en `HirType::ThreadFuture(T)`. Mise à jour : sema, codegen, tests. `HirType::AsyncFuture(T)` reste tel quel.
- **0.7** [`axle_sema`] Renommer `future_consumed` → `await_consumed_future` (déjà fait, vérification). Renommer le sample test si nécessaire.
- **0.8** Audit Cross-crate : `cargo clippy --workspace -- -D warnings` clean, `cargo fmt --check` clean.

**Sortie d'étape** : Codebase identique fonctionnellement ; les noms reflètent la sémantique. Aucun nouveau code.

### Étape 1 — Sema branch-aware double-await

- **1.1** [`axle_sema/hir_builder/checks/double_await.rs`] Faire que la passe consomme le résultat de `checks/flow` (déjà runné avant) : utiliser le `flow_state` plutôt qu'un `HashSet` globalisé.
- **1.2** Mettre à jour les tests : ajouter un sample `compile_pass/concurrency/await_in_if_else.axle` qui aujourd'hui échoue, devra passer.
- **1.3** Sample `compile_fail/concurrency/double_await_sequential.axle` reste failing avec E0510.

**Sortie d'étape** : E0510 ne donne plus de faux positifs sur branches mutuellement exclusives.

### Étape 2 — Sema send_inference + table

- **2.1** [`axle_hir`] Ajouter `pub send_table: HashMap<TypeId, SendStatus>` à `HirProgram`. `enum SendStatus { Send, NotSend, Unknown }`.
- **2.2** [`axle_sema/analysis/send_inference.rs`] Implémenter `compute(&mut HirProgram)` :
  - Built-in : primitives, String → Send.
  - Pointer-like : `HeapShared<T>` → Send seulement si `refcount.atomic == true` (cf. B-2 ; runtime doit exposer ça, première version peut hard-coder `true` car parking_lot/std::Arc utilisent atomics).
  - `ArenaRef<T>` → NotSend (toujours).
  - `Borrow<T>` → NotSend (toujours).
  - User class : tous les fields Send → Send ; sinon NotSend.
  - Stdlib handle classes (`AtomicInteger`, channels, locks) → Send (par construction).
- **2.3** Tests unitaires de `send_inference`.

**Sortie d'étape** : Tous les TypeId ont un `SendStatus`. Pas encore consommé.

### Étape 3 — Sema async_context checks + flow async-aware

- **3.1** [`axle_sema/checks/async_context/mod.rs`] Créer la dispatch.
- **3.2** Implémenter dans l'ordre `await_context` (E0511), `async_no_await` (E0515, warn), `lock_across_await` (E0520), `recursive_async` (E0521), `missing_await` (E0517, warn).
- **3.3** Ajouter les nouveaux `SemanticError::*` factories dans `error/msg/concurrency.rs` (nouveau fichier `error/msg/async_context.rs` si plus de 5 nouveaux codes).
- **3.4** Mettre à jour `error/code.rs` pour `E0511..E0521`.
- **3.5** [`axle_sema/checks/unsupported_features.rs`] Retirer le rejet inconditionnel de `AsyncBlock`. Les rejets restent pour Lambda, TryResources, Unset, NestedItem.
- **3.6** Samples : `compile_fail/concurrency/await_outside_async.axle`, `compile_fail/concurrency/lock_across_await.axle`, `compile_fail/concurrency/recursive_async.axle`, etc.
- **3.7** Pas encore de lowering codegen — `AsyncBlock` n'est plus rejeté par sema mais codegen le rejette toujours via `stubs::async_block`. Tester que l'erreur change : avant E0701, après `internal_err(ASYNC_BLOCK_LEAKED_PAST_SEMA)` — qui ne devrait pas apparaître en surface utilisateur tant que sema rejette ce shape via E0511 (le contexte exigeant un `await`). À cette étape, on s'attend à ce que **les samples actuels** ne touchent pas à `AsyncBlock`, donc OK.

**Sortie d'étape** : Sema détecte tous les misusages async. Codegen ne change pas. Les samples existants restent verts.

### Étape 4 — Sema send/spawn_capture + arena_escape + borrow_across_await

- **4.1** [`axle_sema/checks/send/mod.rs`] Créer.
- **4.2** `send/spawn_capture.rs` : étend l'actuel `check_spawn_borrow_capture` :
  - Walk transitif (descend dans `StructInit`, `TupleInit`).
  - Consulte `send_table` pour rejeter les NotSend.
  - Code E0512.
- **4.3** `send/arena_escape.rs` : E0513.
- **4.4** `send/borrow_across_await.rs` : E0514 (dépend de `suspend_points` + `live_across_await` — étape 5 — donc câbler avec un assert "à activer après étape 5").
- **4.5** Samples failing.

**Sortie d'étape** : Tous les misusages cross-thread sont rejetés à la compilation, sauf borrow_across_await (laissé pour étape 5).

### Étape 5 — Sema analysis : suspend_points + live_across_await + async_frame_layout

- **5.1** [`axle_hir/program/function.rs`] Étendre `HirFunction` avec `pub frame_layout: Option<AsyncFrameLayout>`. Ajouter `pub suspend_points: Vec<SuspendPointId>` et `pub live_across_await: HashMap<SuspendPointId, BTreeSet<LiveSlot>>` ou plus directement le tout dans `AsyncFrameLayout`.
- **5.2** [`axle_hir`] Types nouveaux : `SuspendPointId(u32)`, `AsyncSlot { local_id, ty, offset, align }`, `AsyncFrameLayout { discriminant_ty, slots, suspend_points }`.
- **5.3** [`axle_sema/analysis/suspend_points.rs`] Implémenter `compute`.
- **5.4** [`axle_sema/analysis/live_across_await.rs`] Implémenter `compute`.
- **5.5** [`axle_sema/analysis/async_frame_layout.rs`] Implémenter `compute` (consomme les deux précédentes).
- **5.6** Activer E0514 (borrow_across_await — dépendait de cette étape).
- **5.7** Pour les fns NON-async, ces analyses sont no-op (early return).

**Sortie d'étape** : Sema produit un HIR complet avec frame layout pour chaque async fn. Codegen ne le lit pas encore — donc rien ne change visiblement. Les samples non-async sont verts.

### Étape 6 — Runtime : foundation async_rt (sans poll réel)

- **6.1** [`axle_runtime/src/async_rt/mod.rs`] Stubs des modules vides + `axle_async_init` / `axle_async_shutdown` qui ne font rien encore.
- **6.2** `task/`, `waker/`, `runtime_id.rs` complets (TaskInner, Waker vtable). Pas encore d'executor.
- **6.3** Tests unitaires sur Task lifecycle (state machine atomique, wake idempotent, drop balance).
- **6.4** Pas d'intégration codegen — c'est un module Rust isolé pour l'instant.

**Sortie d'étape** : Runtime compile avec `async_rt::task/`/`waker/` ; aucun changement observable côté Axle.

### Étape 7 — Runtime : executor + scheduler

- **7.1** [`axle_runtime/src/async_rt/scheduler/`] crossbeam_deque-based MPMC.
- **7.2** [`axle_runtime/src/async_rt/executor/`] Worker loop, parker, shutdown.
- **7.3** Tests unitaires : N tasks spawnées → toutes complètent ; wake fonctionne ; cancellation propagée.
- **7.4** Pas encore d'API exposée côté codegen — internal API Rust only.

### Étape 8 — Runtime : reactor + timer

- **8.1** [`axle_runtime/src/async_rt/reactor/platform/`] backend epoll (Linux d'abord, autres en parallèle).
- **8.2** Reactor singleton + Registration table.
- **8.3** TimerWheel basique (binary heap pour V1).
- **8.4** Tests d'intégration : enregistrer un fd pipe, write d'un autre thread, vérifier le wake.

### Étape 9 — Runtime : symboles `extern "C"` pour codegen

- **9.1** Ajouter à `axle_common::abi::symbol` les constantes async (`ASYNC_TASK_NEW`, `ASYNC_TASK_POLL`, etc. — cf. annexe §6.1).
- **9.2** [`axle_runtime/src/async_rt/ffi.rs`] (NOUVEAU) — `#[no_mangle] pub unsafe extern "C" fn axle_async_*` qui pontent vers les APIs Rust.
- **9.3** `axle_async_init` désormais effectivement initialise reactor + executor.
- **9.4** `axle_async_block_on(sm_ptr) -> i64`.

### Étape 10 — Codegen : `async_lowering/` (V1)

- **10.1** [`axle_codegen/src/hir_codegen/async_lowering/mod.rs`] dispatch.
- **10.2** `state_machine_builder.rs` : LLVM struct type generation depuis `AsyncFrameLayout`.
- **10.3** `ctor_fn.rs`, `poll_fn.rs`, `drop_fn.rs` — squelettes qui produisent un `__poll` qui retourne immédiatement Ready (V1 sans suspend).
- **10.4** [`axle_codegen/src/hir_codegen/expr/dispatcher.rs`] Mise à jour : `AsyncBlock` → `async_lowering::async_block_expr` au lieu de `stubs::async_block`. Et `Await(a)` dispatch sur `a.future.ty` (ThreadFuture vs AsyncFuture).
- **10.5** [`axle_codegen/src/hir_codegen/functions/lower_function.rs`] : `if hf.is_async { async_lowering::async_function(cg, hf) }`.
- **10.6** À ce stade : `async fn f() { return 42; }` compile et produit un `Future<i32>` qui résout immédiatement. Aucun suspend impliqué.
- **10.7** Tests : `compile_pass/concurrency/async_fn_no_await.axle` (`async fn f() { return 42; }` puis `block_on(f()) == 42`).

### Étape 11 — Codegen : suspend / resume

- **11.1** `async_lowering/suspend_emit.rs` : à chaque `HirExprKind::Await` rencontré dans un poll_fn :
  - Lower l'enfant (récursif poll).
  - Insérer le branch sur `Poll::Pending` → save slots + discriminant ← next_sp_id, `return Pending`.
  - Insérer le block_resume_sp_id étiqueté correctement.
- **11.2** `async_lowering/resume_emit.rs` : à l'entrée du `poll_fn`, switch sur le discriminant, branche vers le bon block_resume.
- **11.3** Tests : `compile_pass/concurrency/async_fn_one_await.axle`, `compile_pass/concurrency/async_fn_loop_await.axle`.

### Étape 12 — Composers + cancellation + timeout

- **12.1** Runtime : `cancel/`, `compose/`, `timer/timeout.rs`.
- **12.2** Codegen : `async_lowering/select_emit.rs`, `join_emit.rs`, `race_emit.rs`, `timeout_emit.rs`.
- **12.3** Parser : token `Select` + grammaire `select { fut → handler, ... }`.
- **12.4** AST + HIR : `ExpressionKind::Select { arms: Vec<SelectArm> }` + `HirExprKind::Select`.
- **12.5** Sema : E0518 (select sur non-future).
- **12.6** `await fut, timeout: T` câblé : `HirAwait.timeout` était mort, maintenant lower vers `axle_async_task_await_with_timeout(handle, ms_i64)`.
- **12.7** Samples.

### Étape 13 — Channel<T> générique

- **13.1** [`axle_stdlib/axle/concurrent/concurrent.axle`] Réécrire `Channel<T>`, `UnboundedChannel<T>`, `BoundedChannel<T>` avec un vrai paramètre de type.
- **13.2** Monomorphisation via le path Phase 3 mono déjà landed (cf. roadmap §3.2 "Phase 3 FFI monomorphisation").
- **13.3** Native side : `__axle_stdlib_concurrent_UnboundedChannel_<T>_send` etc. pour `T ∈ {i32, i64, f64, string}`.
- **13.4** Samples étendus.

### Étape 14 — IO non-bloquant stdlib

- **14.1** [`axle_runtime/src/syscall/`] couche fs/net/time/process.
- **14.2** [`axle_stdlib/native/io/async/`] `AsyncFile`, `AsyncTcpStream`, etc. — handles vers Reactor.
- **14.3** [`axle_stdlib/axle/io/async.axle`] surface.
- **14.4** Sema/codegen : aucun changement (utilise les builtins déjà câblés).

### Étape 15 — Runnable callback ABI (débloque `Thread.start`, `ThreadPoolExecutor.execute`)

- **15.1** Dépend du landing des lambdas / closures (roadmap §3.5). Si pas encore prêt, laisser en stub UOE comme aujourd'hui — pas bloquant pour le modèle de concurrence (le user peut utiliser `spawn fn()`).
- **15.2** Si lambdas disponibles : la trampoline `extern "C" fn run_runnable_callback(closure_ptr) -> void` permet à `Thread.start(r)` de fonctionner. Mécanique identique au thunk `spawn` (un pointeur + un thunk).

### Étape 16 — Accessibilité `Process` / `System` / `console`

- **16.1** Auditer pourquoi ce sont les seules classes qui devraient être "free access". Probablement parce qu'elles sont déjà importées dans le prélude.
- **16.2** Vérifier que `console.println("...")` fonctionne sans `use`. Si oui, OK ; sinon ajouter au prélude `axle_sema::prelude::DEFAULT_USES`.

### Étape 17 — Documentation + tripwires + cleanup

- **17.1** Mettre à jour `.claude/docs/codegen/lowering/concurrency.md` (status: complet, plus "SPEC ONLY").
- **17.2** Créer `.claude/docs/runtime/async_rt.md` avec l'archi.
- **17.3** Ajouter `.claude/docs/sema/checks/async_context.md` + `send_check.md`.
- **17.4** Mettre à jour la roadmap `.claude/roadmap/remaining.md` : marquer P0-1..P0-8 comme done, ajouter les nouveaux tripwires.
- **17.5** `cargo clippy --workspace -- -D warnings` clean.

**Ordre justifié** : Étapes 0-5 sont 100% sema/HIR — aucun effet visible sur les binaires compilés. Étape 6-9 ajoutent du runtime Rust isolé. Étape 10-12 connecte enfin codegen → runtime → user. Étape 13-15 enrichit la stdlib. Étape 16-17 closure documentaire.

**À chaque étape**, smoke test :
```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --check
cargo run -p axle_cli -- build tests/samples/compile_pass/concurrency/spawn_await_basic.axle
./build/spawn_await_basic ; test $? -eq 42
```

---

<a name="5-invariants"></a>
## 5. Invariants sema ↔ codegen — contrat clair entre couches

Liste **exhaustive** des invariants que sema garantit, donc que codegen **peut** présumer sans re-vérifier. Inverse interdit : codegen ne décide rien que sema pourrait décider.

### I-1. `HirFunction.is_async ⟹ return_type is HirType::AsyncFuture(T)`

Sema garantit que toute fn marquée `async` retourne un `AsyncFuture<T>`. Codegen peut faire `if hf.is_async { assert!(matches!(hf.return_type, HirType::AsyncFuture(_))); ... }`.

### I-2. `HirFunction.is_async ⟹ frame_layout.is_some()`

Sema appelle `async_frame_layout::compute` après toutes les autres analyses, et populer `frame_layout` est sa post-condition. Codegen peut `unwrap` (avec assert) sans crainte.

### I-3. Une `ArenaRef<T>` ne survit jamais à son arena de naissance

Garanti par :
- L'arena est thread-local en runtime (jamais shared).
- Sema E0513 rejette `spawn fn(ArenaRef<T>)` et tout suspend point qui capture un `ArenaRef`.
- L'`escape::promote_stack_allocations` n'a aucun effet sur les `ArenaRef`.

Codegen ne fait **pas** de check runtime sur les arena refs.

### I-4. `HirExprKind::Await(a)` ⟹ `a.future.ty ∈ { ThreadFuture(T), AsyncFuture(T) }`

Toute autre forme génère sema E0511 (await sur non-future). Codegen peut faire un `match` exhaustif sur ces deux cas et `internal_err` sur le défaut.

### I-5. `HirExprKind::Await(a)` dans une fn non-async ⟹ `a.future.ty == ThreadFuture(_)`

Pour `AsyncFuture(_)` dans non-async fn, sema émet E0511. Codegen peut donc dispatcher directement sans vérifier le contexte.

### I-6. Un `Spawn(call)` capture uniquement des valeurs `Send` ou non-pointer

Sema E0509/E0512/E0513 garantit ça. Codegen n'a aucun `cfg(send_check)` ou cast unsafe à faire.

### I-7. Un `await` n'est jamais consommé deux fois sur le même path d'exécution

Sema E0510 (branch-aware) garantit ça. Le runtime `axle_thread_await` peut être plus strict (panic au lieu de retourner 0) — d'ailleurs il l'est déjà.

### I-8. Tous les `HirAwait` dans une async fn ont un `SuspendPointId` unique populé

Garanti par `analysis::suspend_points::compute`. Le HIR sortant assigne un id à chaque await en pré-ordre. Codegen peut faire `hir_fn.suspend_points[await.sp_id.0 as usize]` sans bornes-check.

### I-9. `frame_layout.slots` énumère **tous** les `LocalId` vivants à au moins un suspend point

Garanti par `analysis::live_across_await::compute` + `async_frame_layout::compute`. Codegen alloue exactement `slots.len()` slots dans la struct, dans cet ordre.

### I-10. `frame_layout.discriminant_ty` est un entier de taille minimale pour le nombre de suspend points

`I1` si 1 SP, `I8` si ≤ 256, `I32` sinon. Codegen utilise ce type tel quel, ne re-décide pas.

### I-11. Aucune `HirFunction.is_native == true` n'est `is_async == true`

Sema rejette `native async fn` à la grammaire (le combine n'a pas de sens) — à ajouter explicitement dans `checks/unsupported_features` ou parser.

### I-12. Tout `HirCallTarget::Function(fid)` que codegen voit dans `HirExprKind::Spawn(...)` pointe vers une `HirFunction` non-native, non-async, non-builtin, non-import, non-lambda

Sema rejette ces shapes à `expr/dispatch/concurrency::spawn` (E0001 / E0512 / unsupported). Codegen peut faire un `let target = resolve_function(fid)?` sans re-vérifier la nature de la cible.

### I-13. `axle_thread_spawn` et `axle_thread_await` sont les seuls symboles runtime appelés par le path `spawn`/`await`(ThreadFuture)

Le code généré n'appelle pas `axle_async_task_*` pour les Spawn — c'est l'autre monde. Inversement, le code généré pour `async fn` n'appelle jamais `axle_thread_*`.

### I-14. `__poll_<fid>` retourne `{ i8 tag, i64 value }` où `tag == 0` ⟹ Pending, `tag == 1` ⟹ Ready

ABI uniforme. Codegen génère, runtime consomme via cast.

### I-15. Le `waker_ptr` reçu par `__poll_<fid>` est valide pour la durée du poll

Runtime garantit (le caller détient un Arc<Waker> qui survit au poll). Codegen peut appeler `axle_async_waker_clone(waker_ptr)` / `wake_by_ref` / `drop` sans null-check.

### I-16. `axle_async_init()` est appelé une fois avant tout `axle_async_*` autre

Le prologue de `main()` insère `axle_async_init()` quand sema voit au moins un `async fn` ou `async {` dans le programme. Pas d'init lazy au sein du runtime — déterministe.

### I-17. `HirType::ThreadFuture(T)` et `HirType::AsyncFuture(T)` sont **non convertibles** entre eux sans builtin explicite

Pas de coercion implicite. Sema E0525 (à ajouter) si tentative.

### I-18. `synchronized (m) { ... }` ne peut contenir aucun `await async_fut`

Sema E0520. Codegen peut générer le `axle_mutex_unlock` sans craindre qu'un suspend point sépare le lock du unlock.

### I-19. La numérotation des `SuspendPointId` est stable d'une compilation à l'autre

Pas d'aléa dans `suspend_points::compute` (pré-ordre déterministe). Permet de comparer des snapshots HIR.

### I-20. Le `frame_layout.discriminant` du `__StateMachine_<fid>` vaut `0` à l'entrée

`__ctor_<fid>` initialise à 0 ; `0` correspond toujours à l'état "entry" (avant le 1er suspend). Pas de magique value autre que 0 pour entry.

---

<a name="6-annexes"></a>
## 6. Annexes

<a name="61-abi"></a>
### 6.1 ABI runtime étendue — symboles à ajouter dans `axle_common::abi::symbol`

```rust
// =============================================================================
// Async runtime — state-machine path
// =============================================================================

/// `axle_async_init() -> i32` — initialise reactor + executor.
/// Returns 0 on success, non-zero on init failure (sema must ensure
/// this is called exactly once, in the prologue of `main`).
pub const ASYNC_INIT: &str = "axle_async_init";

/// `axle_async_shutdown()` — graceful drain + worker join.
/// Registered as an atexit hook by `axle_async_init`.
pub const ASYNC_SHUTDOWN: &str = "axle_async_shutdown";

/// `axle_async_task_spawn(sm_ptr, drop_fn_ptr) -> i64`
/// Wraps a freshly-`__ctor_<fid>`-allocated state machine into a Task,
/// schedules it on the executor, returns a TaskHandle id.
pub const ASYNC_TASK_SPAWN: &str = "axle_async_task_spawn";

/// `axle_async_task_poll(handle, waker_ptr) -> {i8, i64}`
/// Polls the TaskHandle as a future. Used by the executor to drive
/// composite operations (select/join/race) and by `block_on`.
pub const ASYNC_TASK_POLL: &str = "axle_async_task_poll";

/// `axle_async_task_cancel(handle)` — request cancellation.
pub const ASYNC_TASK_CANCEL: &str = "axle_async_task_cancel";

/// `axle_async_task_is_cancelled(handle) -> bool`
pub const ASYNC_TASK_IS_CANCELLED: &str = "axle_async_task_is_cancelled";

/// `axle_async_block_on(sm_ptr) -> i64`
/// Drives a state machine to completion on the current thread,
/// blocking it. Used when an `await` is in a non-async fn.
pub const ASYNC_BLOCK_ON: &str = "axle_async_block_on";

// =============================================================================
// Waker
// =============================================================================

pub const ASYNC_WAKER_CLONE: &str = "axle_async_waker_clone";
pub const ASYNC_WAKER_WAKE: &str = "axle_async_waker_wake";
pub const ASYNC_WAKER_WAKE_BY_REF: &str = "axle_async_waker_wake_by_ref";
pub const ASYNC_WAKER_DROP: &str = "axle_async_waker_drop";

// =============================================================================
// Reactor
// =============================================================================

/// `axle_async_reactor_register(fd, interest, waker_ptr) -> i64`
/// Returns RegistrationId for later deregister.
pub const ASYNC_REACTOR_REGISTER: &str = "axle_async_reactor_register";

/// `axle_async_reactor_deregister(reg_id)`
pub const ASYNC_REACTOR_DEREGISTER: &str = "axle_async_reactor_deregister";

// =============================================================================
// Timer
// =============================================================================

/// `axle_async_timer_register(deadline_ms, waker_ptr) -> i64`
pub const ASYNC_TIMER_REGISTER: &str = "axle_async_timer_register";

/// `axle_async_timer_cancel(timer_id)`
pub const ASYNC_TIMER_CANCEL: &str = "axle_async_timer_cancel";

// =============================================================================
// Thunk naming pour state machines
// =============================================================================

/// Prefix utilisé pour les fonctions générées par `async fn`.
pub const ASYNC_POLL_PREFIX: &str = "__axle_async_poll_";
pub const ASYNC_CTOR_PREFIX: &str = "__axle_async_ctor_";
pub const ASYNC_DROP_PREFIX: &str = "__axle_async_drop_";

pub fn async_poll_name(fid: u32) -> String { format!("{}{}", ASYNC_POLL_PREFIX, fid) }
pub fn async_ctor_name(fid: u32) -> String { format!("{}{}", ASYNC_CTOR_PREFIX, fid) }
pub fn async_drop_name(fid: u32) -> String { format!("{}{}", ASYNC_DROP_PREFIX, fid) }
```

<a name="62-constants"></a>
### 6.2 Constantes centralisées à créer

| Module                                           | Constante                                     | Valeur / Sens                                                       |
| ------------------------------------------------ | --------------------------------------------- | ------------------------------------------------------------------- |
| `axle_runtime::async_rt::executor::config`       | `DEFAULT_WORKER_COUNT`                        | `num_cpus::get().max(1)`                                            |
| `axle_runtime::async_rt::executor::config`       | `MAX_WORKER_COUNT`                            | `128`                                                               |
| `axle_runtime::async_rt::scheduler::config`      | `LOCAL_DEQUE_CAPACITY`                        | `256` (crossbeam_deque defaults)                                    |
| `axle_runtime::async_rt::reactor::config`        | `EVENT_BUFFER_SIZE`                           | `1024`                                                              |
| `axle_runtime::async_rt::timer::config`          | `TIMER_HEAP_INITIAL_CAPACITY`                 | `64`                                                                |
| `axle_runtime::async_rt::task::state`            | `STATE_IDLE` etc.                             | enum discriminants                                                  |
| `axle_codegen::labels`                           | `LL_ASYNC_POLL_ENTRY_BB`, `LL_ASYNC_POLL_SP_PREFIX`, `LL_ASYNC_POLL_END_BB` | labels LLVM dédiés au poll fn          |
| `axle_codegen::labels`                           | `LL_ASYNC_DISCRIMINANT_PTR`, `LL_ASYNC_SLOT_PTR_PREFIX`               | labels GEP                          |
| `axle_codegen::error::msg::async`                | `ASYNC_BLOCK_LEAKED_PAST_SEMA`                | déjà existant ; à conserver                                         |
| `axle_codegen::error::msg::async`                | `ASYNC_AWAIT_ON_NON_FUTURE_LEAKED_PAST_SEMA`  | NOUVEAU                                                             |
| `axle_codegen::error::msg::async`                | `ASYNC_FRAME_LAYOUT_MISSING`                  | NOUVEAU (assert sema a tourné)                                      |
| `axle_codegen::error::msg::async`                | `ASYNC_SUSPEND_POINT_OUT_OF_RANGE`            | NOUVEAU                                                             |
| `axle_sema::error::msg::async_context`           | `AWAIT_OUTSIDE_ASYNC`, `LOCK_ACROSS_AWAIT`, etc. | factories nommées des nouveaux codes                             |

<a name="63-errors"></a>
### 6.3 Catalogue d'erreurs E0511..E0530

| Code  | Nom factory                            | Sévérité | Quand                                                                          |
| ----- | -------------------------------------- | -------- | ------------------------------------------------------------------------------ |
| E0511 | `await_async_outside_async`            | error    | `await` sur un `AsyncFuture<T>` dans une fn non-async                          |
| E0512 | `spawn_captures_non_send`              | error    | Type !Send capturé par `spawn` ou dans une `async fn`                          |
| E0513 | `arena_escapes_thread`                 | error    | `ArenaRef<T>` traverse `spawn` ou un suspend point                             |
| E0514 | `borrow_across_await`                  | error    | `Borrow<T>` vivant à travers un suspend point                                  |
| E0515 | `async_without_await`                  | warning  | `async fn` qui ne contient aucun `await`                                       |
| E0516 | `await_consumed_future_in_branch`      | error    | Variante branch-aware d'E0510 (préfère "consume sur path déjà awaité")         |
| E0517 | `future_assigned_without_await`        | warning  | `let x : T = future_expr` (suggest `.await()`)                                 |
| E0518 | `select_on_non_future`                 | error    | `select { ... }` avec une branche dont l'expr n'est pas un Future              |
| E0519 | `cancel_after_complete`                | error    | `.cancel()` appelé après `.complete` observé                                   |
| E0520 | `lock_across_await`                    | error    | `synchronized (m) { ... await ... }` dans une `async fn`                       |
| E0521 | `recursive_async_unboxed`              | error    | Récursion async sans `Box<AsyncFuture<T>>`                                     |
| E0522 | `spawn_captures_caller_local_transitive` | error  | Variante transitive d'E0509 (struct contenant un borrow capturé)               |
| E0523 | `channel_element_not_send`             | error    | `Channel<T>` instancié avec `T` non-Send dans contexte spawn                   |
| E0524 | `async_in_blocking_call`               | warning  | (heuristique) `async fn` qui appelle un `sleep`/`File.read` synchrone — hint   |
| E0525 | `future_kind_mismatch`                 | error    | Tentative de await un `ThreadFuture<T>` dans une `async fn` sans `block_on` wrapper, ou symétrique |
| E0526 | `async_fn_marked_native`               | error    | `native async fn` — combinaison interdite                                      |
| E0527 | `select_branches_empty`                | error    | `select { }` vide                                                              |
| E0528 | `task_handle_used_after_drop`          | error    | flow-tracking : usage d'une `TaskHandle` après son `drop` explicite             |
| E0529 | `cancellation_token_after_consume`     | error    | re-use d'un `CancellationToken` consommé                                       |
| E0530 | `async_method_on_handle_class`         | error    | déclarer une méthode `async` sur une stdlib handle class (sémantique incohérente) |

<a name="64-naming-conv"></a>
### 6.4 Conventions de naming sémantique

#### Fichiers Rust

- **Verbes en début** pour les fichiers qui contiennent **une action** : `compute.rs`, `dispatch.rs`, `register.rs`, `poll.rs`.
- **Noms en début** pour les fichiers qui contiennent **un type principal** : `task_inner.rs`, `executor.rs`, `reactor.rs`.
- **Suffix `_emit`** pour les fichiers codegen qui produisent du LLVM : `suspend_emit.rs`, `select_emit.rs`.
- **Pas de `mod.rs` god-file** : `mod.rs` ne contient que des `pub mod`/`pub use`, jamais de logique.

#### Symboles ABI (FFI)

- Préfixe `axle_` toujours.
- Domain marker : `axle_thread_*` (thread-based), `axle_async_*` (state-machine), `axle_arena_*`, `axle_mutex_*`, etc.
- Action verb : `_spawn`, `_await`, `_init`, `_shutdown`, `_register`, `_deregister`, `_poll`, `_cancel`, `_wake`.
- **Pas** de suffix de type (`_i64`, `_i32`) sauf si vraiment overloadé — sinon c'est trompeur.

#### Erreurs

- Sema : `E0xxx` où xxx ∈ catégorie connue (5xx = concurrence). Factory function snake_case verb-noun : `await_async_outside_async`, `lock_across_await`.
- Codegen : `msg::CONSTANT_UPPER_CASE` ou `msg::factory_fn(args)` selon si message contient des args.

#### Modules

- `analysis/` : passes de **lecture pure** qui produisent du metadata HIR.
- `checks/` : passes de **lecture pure** qui produisent des `SemanticError`.
- `transforms/` : passes qui **réécrivent** le HIR (sema-side optimizations).
- `lowering/` côté codegen : produit du LLVM IR.

#### Tests

- Snake_case verb-scenario-outcome : `test_await_outside_async_emits_e0511`, `test_double_await_branch_aware_accepts_if_else`.

#### Constantes

- `SCREAMING_SNAKE_CASE` toujours.
- Préfixe sémantique : `ASYNC_*`, `THREAD_*`, `REACTOR_*`, `LL_*` (LLVM labels).

---

## Fin du livrable

> Ce plan est **opérationnel** au sens où chaque étape de §4 produit un état du compilateur qui :
> 1. compile en green,
> 2. ne fait régresser **aucun** test existant,
> 3. ajoute soit une garantie nouvelle (sema), soit une capability nouvelle (codegen/runtime), soit un cleanup architectural.
>
> Volumes estimés (LoC nets neufs, hors tests) :
> - Sema : ~3 500 LoC (analyses + checks + transforms)
> - HIR : ~400 LoC (types + accesseurs)
> - Codegen async_lowering : ~2 800 LoC
> - Runtime async_rt : ~4 500 LoC
> - Stdlib (channels génériques, AsyncFile, etc.) : ~1 200 LoC
> - Tests samples : ~50 nouveaux fichiers `.axle`
>
> Volume total : **≈ 12 400 LoC** sur l'ensemble du projet, à étaler sur 17 étapes ordonnées sans interdépendance bloquante avec le reste de la roadmap.



