# AUDIT ASYNC/AWAIT & CONCURRENCE — REFONTE COMPLÈTE

> **Destinataire** : Claude Code (implémentation)
> **Objet** : auditer l'état actuel du pipeline async/spawn dans Axle,
> diagnostiquer les problèmes, et fournir un plan d'implémentation complet.
>
> **Complémentaire à** :
> - `AXLE_SEMA_CODEGEN_REARCHITECTURE.md` (rapport 1 — fournit le HIR)
> - `AXLE_ARCHITECTURE_HIERARCHY.md` (rapport 2 — fournit axle_memory + CFG)
> - `AXLE_STDLIB_REFONTE.md` (rapport 3 — fournit FFI + stdlib précompilée)
>
> **Se base sur** : `10-ASYNC-AWAIT.md` (spec mise à jour, à consulter en parallèle).
>
> **Thèse en une phrase** : aujourd'hui, le pipeline async d'Axle est constitué
> de trois stubs totalisant 95 lignes et d'un runtime de 376 lignes **sans
> event loop**. Rien ne fonctionne. La spec prescrit un modèle state-machines
> + epoll/kqueue exigeant ~5000 lignes d'implémentation. Ce rapport donne le
> plan complet pour y arriver.

---

## TABLE DES MATIÈRES

1. [Diagnostic de l'état actuel](#1-diagnostic-de-létat-actuel)
2. [Les 3 questions de l'audit, réponse directe](#2-les-3-questions-de-laudit-réponse-directe)
3. [Rappel : les deux modèles de concurrence](#3-rappel--les-deux-modèles-de-concurrence)
4. [Architecture cible — vue d'ensemble](#4-architecture-cible--vue-densemble)
5. [Les règles sémantiques E0240-E0245](#5-les-règles-sémantiques-e0240-e0245)
6. [Le wrapping AsyncFuture<T> du type de retour](#6-le-wrapping-asyncfuturet-du-type-de-retour)
7. [La transformation async fn → state machine](#7-la-transformation-async-fn--state-machine)
8. [L'event loop avec mio](#8-levent-loop-avec-mio)
9. [Le thread pool pour spawn](#9-le-thread-pool-pour-spawn)
10. [Les FFI et la convention ABI](#10-les-ffi-et-la-convention-abi)
11. [L'intégration avec les autres rapports](#11-lintégration-avec-les-autres-rapports)
12. [synchronized, mutex, channels](#12-synchronized-mutex-channels)
13. [Exceptions dans le monde async](#13-exceptions-dans-le-monde-async)
14. [Plan de migration en 12 phases](#14-plan-de-migration-en-12-phases)
15. [Critères de validation exhaustifs](#15-critères-de-validation-exhaustifs)
16. [Annexes](#16-annexes)

---

## 1. Diagnostic de l'état actuel

### 1.1. Ce qui existe déjà

| Composant                              | État            | Fichier                                                |
|----------------------------------------|-----------------|--------------------------------------------------------|
| Tokens lexer `async`, `await`, `spawn` | ✅ Fonctionnel  | `axle_lexer`                                           |
| AST `is_async: bool`                   | ✅ Présent      | `axle_ast/src/declaration.rs`                          |
| AST `ExpressionKind::Await`            | ✅ Présent      | `axle_ast/src/expression.rs`                           |
| AST `ExpressionKind::Spawn`            | ✅ Présent      | idem                                                   |
| `AxleType::Future(T)`                  | ✅ Présent      | `axle_ast/src/types.rs:188`                            |
| `AxleType::AsyncFuture(T)`             | ✅ Présent      | idem                                                   |
| Parser de `async fn` et `await`        | ✅ Fonctionnel  | `axle_parser`                                          |

**Constat** : la couche syntaxique est complète. Tous les tokens et variants AST existent. **Rien en dessous ne marche.**

### 1.2. Ce qui est cassé — preuves ligne par ligne

#### Preuve 1 — `crates/axle_codegen/src/ir/concurrency.rs` fait 95 lignes pour TOUT

Fichier intégral (les 95 lignes) :

```rust
pub fn codegen_spawn(&mut self, expr: &Expression)
    -> Result<BasicValueEnum<'ctx>, CodegenError> {
    eprintln!("warning: `spawn` not fully implemented (runtime stub, linker error may occur)");
    let task = self.codegen_expression(expr)?;
    let spawn_fn = self.get_runtime_function(fn_name::SPAWN)?;
    let result = self.builder.build_call(spawn_fn, &[task.into()], labels::SPAWN_CALL)
        .map_err(|_| llvm_err(error_messages::ERR_FAILED_SPAWN))?;
    result.try_as_basic_value().left()
        .ok_or(CodegenError::Internal { message: error_messages::ERR_SPAWN_VOID.to_string() })
}

pub fn codegen_synchronized(&mut self, lock: &Expression, body: &axle_ast::Block)
    -> Result<(), CodegenError> {
    eprintln!("warning: `synchronized` is a no-op (mutex not yet implemented)");
    let _lock_val = self.codegen_expression(lock)?;
    self.codegen_block(body)?;
    Ok(())
}

pub fn codegen_await(&mut self, future: &Expression, timeout: &Option<Box<Expression>>)
    -> Result<BasicValueEnum<'ctx>, CodegenError> {
    eprintln!("warning: `await` not fully implemented (runtime stub, linker error may occur)");
    let future_val = self.codegen_expression(future)?;
    let _timeout = timeout;
    let await_fn = self.get_runtime_function(fn_name::FUTURE_GET)?;
    let result = self.builder.build_call(await_fn, &[future_val.into()], labels::AWAIT_CALL)
        .map_err(|_| llvm_err(error_messages::ERR_FAILED_AWAIT))?;
    result.try_as_basic_value().left()
        .ok_or(CodegenError::Internal { message: error_messages::ERR_AWAIT_VOID.to_string() })
}
```

**Trois observations accablantes** :

1. **Chaque fonction émet un `eprintln!("warning: ... not fully implemented")`**. C'est un stub assumé.
2. **`codegen_spawn` et `codegen_await` appellent des fonctions runtime différentes** (`SPAWN` et `FUTURE_GET`), mais **aucune des deux ne génère quoi que ce soit qui ressemble à une state machine**. `await` est traité comme un appel bloquant ordinaire. C'est `future.get()` avec un autre nom.
3. **`codegen_synchronized` est un no-op**. Le `_lock_val` est calculé puis jeté. Le body s'exécute sans aucun locking. Une `shared var` dans `synchronized { }` n'a aucune protection.

#### Preuve 2 — Le runtime ne sait pas ce qu'il fait

`crates/axle_runtime/src/ffi.rs:329-342` :

```rust
// ============ Concurrency (stubs) ============

/// __axle_spawn(fn_ptr) → *mut u8 (opaque future handle)
/// Stub: runs synchronously for MVP (no thread pool yet).
#[no_mangle]
pub extern "C" fn __axle_spawn(_fn_ptr: *mut u8) -> *mut u8 {
    eprintln!("warning: __axle_spawn not fully implemented (runs synchronously)");
    std::ptr::null_mut()
}

/// __axle_future_get(future) → *mut u8
/// Stub: returns null since __axle_spawn returns null.
#[no_mangle]
pub extern "C" fn __axle_future_get(_future: *mut u8) -> *mut u8 {
    std::ptr::null_mut()
}
```

**Observations** :

1. `__axle_spawn` retourne `null_mut()` **sans exécuter la fonction passée**. Le commentaire dit "runs synchronously" — faux, ça ne run rien du tout.
2. `__axle_future_get` retourne `null_mut()`. Donc n'importe quel `future.get()` retourne null.
3. Un user qui écrit `let f : Future<i32> = spawn compute(); let x : i32 = f.get();` récupère un **pointeur null déguisé en i32**. Le premier load va segfault.

#### Preuve 3 — Pas d'event loop du tout

```
$ ls crates/axle_runtime/src/
ffi.rs  lib.rs

$ wc -l crates/axle_runtime/src/*.rs
355 ffi.rs
 21 lib.rs
376 total
```

**376 lignes au total**. Pas de fichier `event_loop.rs`. Pas de `thread_pool.rs`. Pas d'import de `mio` ou de `libc::epoll_*`. La spec dit qu'il faut un event loop de ~500 lignes minimum. **Zéro de ces lignes existe.**

```
$ grep -rn "epoll\|kqueue\|mio\|tokio\|event_loop\|EventLoop" crates/axle_runtime/
(aucun résultat)
```

#### Preuve 4 — Le sema ne vérifie rien

`crates/axle_sema/src/analyzer/type_infer.rs:94-97` :

```rust
ExpressionKind::Await { future, .. } => {
    // Delegate to future's type; real async resolution deferred to phase 07.
    self.infer_expr_type(future)
}
```

**Le commentaire est honnête** : "real async resolution deferred to phase 07". Mais le code vit en production depuis plusieurs phases. Conséquences directes :

- `await` dans une fn sync : **accepté** → devrait être E0241
- `await` sur un `Future<T>` : **accepté** → devrait être E0243
- Le type de `await expr` est le type de `expr` (au lieu d'être `T` pour `expr: AsyncFuture<T>`)

Recherche exhaustive :

```
$ grep -rn "E0240\|E0241\|E0242\|E0243\|E0244\|E0245" crates/axle_sema/
(aucun résultat)
```

**Aucune** des 6 règles de compatibilité async/sync n'est implémentée.

#### Preuve 5 — Le sample test viole explicitement la spec

`tests/samples/07_advanced/async_await.axle` :

```axle
async fn fetchData(url : string) : string {
    return "data from " + url;
}

fn main() : void {
    spawn fetchData("http://example.com");   // ← E0240 devrait fire
}
```

Ce sample est classé `compile_pass`. Il passe. Il ne devrait pas — la spec dit explicitement "spawn sur async fn → E0240". **Le test de non-régression est inversé.**

#### Preuve 6 — Tokio est dans les deps mais non utilisé

`crates/axle_stdlib/Cargo.toml` :

```toml
[dependencies]
tokio = { version = "1", features = ["full"] }
```

```
$ grep -rn "tokio\|#\[tokio::" crates/axle_stdlib/src/*.rs
(aucun résultat)
```

**Tokio est importé mais jamais utilisé.** Compile overhead pour rien (+100 Mo dans target/).

### 1.3. Tableau récapitulatif

| Dimension                      | État              | Lignes à écrire pour atteindre la spec |
|--------------------------------|-------------------|-----------------------------------------|
| Parser/AST async               | ✅ OK             | 0                                       |
| Sema — règles E0240-E0245      | ❌ 0%             | ~300                                    |
| Sema — wrapping AsyncFuture<T> | ❌ 0%             | ~80                                     |
| Codegen — state machine        | ❌ 0%             | ~1200                                   |
| Codegen — spawn                | ❌ stub           | ~150                                    |
| Runtime — event loop (mio)     | ❌ 0%             | ~500                                    |
| Runtime — thread pool          | ❌ 0%             | ~250                                    |
| Runtime — FFI async            | ❌ 0%             | ~400                                    |
| Runtime — synchronisation      | ❌ stub no-op     | ~200                                    |
| Stdlib — Channel/Mutex/RWLock  | ❌ Rust dispo mais pas FFI | ~300                          |
| Stdlib — async native fn       | ❌ 0%             | ~600                                    |
| Memory — async_escape pass     | ❌ 0%             | ~300                                    |
| Tests                          | ❌ 1 sample faux  | ~400                                    |
| **Total**                      | ❌ 95 lignes      | **~4680 lignes**                        |

---

## 2. Les 3 questions de l'audit, réponse directe

### Q1 — Les state machines sont-elles bien gérées ?

**NON, absolument pas.** Les preuves ci-dessus sont catégoriques :

- 95 lignes de stubs au lieu d'une vraie transformation.
- Zéro appel à `collect_await_points`, zéro génération de `struct + poll()`, zéro switch sur state.
- `await` et `.get()` compilent vers le même runtime call bidon (`__axle_future_get`).

### Q2 — `await` permet-il de paralléliser l'I/O sans thread bloquant ?

**Oui dans la spec, non dans l'implémentation actuelle.** La spec (10-ASYNC-AWAIT.md §1) écrit noir sur blanc :

```
spawn fn()       → Thread OS via thread pool → CPU-bound
async fn + await → State machine compilée   → I/O-bound (réseau, disque)
```

L'implémentation actuelle fait l'inverse : **`spawn` et `await` routent tous les deux vers des null pointers**, ce qui veut dire que **rien** ne se parallélise. Ni CPU-bound (pas de thread pool), ni I/O-bound (pas d'event loop).

### Q3 — Comment on délègue au kernel ?

**Dans la spec, ainsi** :

1. Une `async fn` est compilée en une **struct d'état** (qui stocke les variables live-across-awaits) + une **fonction `poll(state*, loop*) -> i8`**.
2. À l'appel, on alloue la state, on appelle `poll()` une première fois.
3. Le premier state initie l'I/O **en mode non-bloquant** (ex: `recv()` sur socket `O_NONBLOCK` → retourne `EWOULDBLOCK` immédiatement, fournit un fd).
4. Le state appelle `__axle_async_register(loop, fd, state_ptr, poll_fn)` qui fait un **`epoll_ctl(EPOLL_CTL_ADD)`** côté noyau (via le crate `mio` qui abstrait epoll/kqueue/IOCP).
5. La fonction `poll()` retourne `i8 = 0` (PENDING). Le thread est libre.
6. L'event loop est dans `epoll_wait()` — un **seul** syscall bloquant dans tout le process.
7. Quand le noyau réveille le process (un des 10 000 fd enregistrés est prêt), le scheduler récupère `(state_ptr, poll_fn)` dans une HashMap, appelle `poll(state_ptr, loop)`.
8. Le switch interne saute au bon state (le numéro suivant), lit le résultat de l'I/O (`recv()` qui a maintenant des données), lance l'I/O suivante ou retourne `i8 = 1` (READY) si terminé.

Aujourd'hui **rien de ceci n'est implémenté**. L'audit détaille ce qu'il faut écrire.

---

## 3. Rappel : les deux modèles de concurrence

Cf. spec §1. Résumé :

```
                        CHARGE CPU-bound                 CHARGE I/O-bound
                        ─────────────                    ────────────────
        Syntaxe          spawn expr                      async fn + await
        Ressource        Thread OS (via pool)            State machine (~100 octets)
        Capacité         ~100 simultanées                100 000+ simultanées
        Noyau            pthread_create                  epoll_wait / kqueue
        Retour           Future<T>                       AsyncFuture<T>
        Attente          future.get() [BLOQUE]          await future [CÈDE MAIN]
        Contexte         N'importe où                    Uniquement dans async fn
```

**Règle d'or** : si tu ne sais pas quoi choisir, regarde si ta fonction appelle du syscall bloquant (`read`, `recv`, `connect`, SQL query, HTTP call) → async. Si elle calcule (parsing CSV, compression, crypto) → spawn.

---

## 4. Architecture cible — vue d'ensemble

```
╔══════════════════════════════════════════════════════════════════════════╗
║   CRATES DU WORKSPACE — AJOUTS POUR ASYNC/SPAWN                          ║
╠══════════════════════════════════════════════════════════════════════════╣
║                                                                          ║
║   axle_sema/src/                                                         ║
║   └─ pass3_typecheck/expr/                                               ║
║      ├─ await_expr.rs       ← NOUVEAU : règles E0241, E0243              ║
║      ├─ spawn_expr.rs       ← NOUVEAU : règles E0240                     ║
║      └─ function_call.rs    ← MODIFIÉ  : E0244, E0245 + wrap AsyncFuture ║
║                                                                          ║
║   axle_hir/src/                                                          ║
║   └─ types.rs               ← MODIFIÉ  : HirType::StateMachine           ║
║                                                                          ║
║   axle_memory/src/                                                       ║
║   └─ async_escape/          ← NOUVEAU : live-across-await analysis       ║
║                                                                          ║
║   axle_codegen/src/                                                      ║
║   ├─ async_lowering/        ← NOUVEAU DOSSIER (voir §7)                  ║
║   │  ├─ mod.rs                                                           ║
║   │  ├─ collect_awaits.rs   ← collect_await_points                       ║
║   │  ├─ liveness.rs         ← compute_live_across_awaits                 ║
║   │  ├─ state_struct.rs     ← build_state_struct                         ║
║   │  ├─ poll_function.rs    ← build_poll_function (le gros morceau)      ║
║   │  └─ entry_function.rs   ← build_entry_function                       ║
║   └─ emit/expr/                                                          ║
║      ├─ await.rs            ← REMPLACE concurrency.rs partiellement      ║
║      └─ spawn.rs            ← idem                                       ║
║                                                                          ║
║   axle_runtime/src/                                                      ║
║   ├─ event_loop/            ← NOUVEAU DOSSIER                            ║
║   │  ├─ mod.rs              ← EventLoop singleton, 200 lignes            ║
║   │  ├─ scheduler.rs        ← dispatch loop, 100 lignes                  ║
║   │  ├─ registry.rs         ← Token(fd) → PendingTask                    ║
║   │  └─ async_future.rs     ← AsyncFutureHandle                          ║
║   ├─ thread_pool/           ← NOUVEAU DOSSIER                            ║
║   │  ├─ mod.rs              ← ThreadPool, 150 lignes                     ║
║   │  ├─ worker.rs                                                        ║
║   │  └─ future.rs           ← AxleFuture (résultat spawn)                ║
║   ├─ sync/                  ← NOUVEAU DOSSIER                            ║
║   │  ├─ mutex.rs            ← AxleMutex                                  ║
║   │  └─ rwlock.rs                                                        ║
║   ├─ ffi_async.rs           ← NOUVEAU : __axle_async_*                   ║
║   ├─ ffi_spawn.rs           ← NOUVEAU : __axle_spawn, __axle_future_get  ║
║   └─ ffi.rs                 ← STUBS EXISTANTS supprimés                  ║
║                                                                          ║
║   axle_stdlib/                                                           ║
║   ├─ axle/concurrent.axle   ← RÉÉCRIT : classes Mutex, RWLock, Channel   ║
║   ├─ axle/system.axle       ← NOUVEAU : Thread, etc.                     ║
║   └─ native/concurrent.rs   ← RÉÉCRIT : impl FFI conformes rapport 3     ║
║                                                                          ║
║   axle_cli/src/                                                          ║
║   └─ pipeline.rs            ← inject axle_runtime_init/shutdown          ║
║                                                                          ║
║   Cargo.toml des crates concernés : + mio, + num_cpus, + once_cell       ║
║                                                                          ║
╚══════════════════════════════════════════════════════════════════════════╝
```

### 4.1. Flot complet user → syscall

Exemple : un user écrit `let s : string = await http.get("https://api.example.com/x");` dans une `async fn`.

```
(1) PARSER :  Await { inner: FunctionCall { callee: http.get, args: ["url"] } }
                  │
                  ▼
(2) SEMA   :  Vérifie is_in_async() → OK
              Vérifie http.get retourne AsyncFuture<string> → OK
              Type de await = string
              Produit HIR :
                  HirExprKind::Await(HirExpr {
                      kind: HirExprKind::Call {
                          target: HirCallTarget::Stdlib("__axle_stdlib_http_get_async"),
                          args: [...]
                      },
                      ty: HirType::AsyncFuture(Box::new(HirType::String))
                  })
                  │
                  ▼
(3) MEMORY :  async_escape détecte que `url` est live across the await
              → capturée dans la state struct de la fn englobante
                  │
                  ▼
(4) CODEGEN : async_lowering génère :
              - %EnclosingFn_State = type { i32, %String /*url*/, ... }
              - @EnclosingFn_poll avec un switch :
                  state_0 : call @__axle_stdlib_http_get_async(%url, %fd_out, %fut_out)
                            store i32 1, %state_tag
                            call @__axle_async_register(%loop, %fd, %self, @EnclosingFn_poll)
                            ret i8 0 /* PENDING */
                  state_1 : call @__axle_async_result_string(%self) → %s
                            /* ... suite ... */
                  │
                  ▼
(5) LINKING : Le binaire user est linké avec :
              - libaxle_runtime.a (event_loop, mio, __axle_async_*)
              - libaxle_stdlib.a  (http_get_async impl)
                  │
                  ▼
(6) EXEC   :  main() démarre, axle_runtime_init() crée l'event loop
              Un thread dédié "axle-event-loop" tourne dans epoll_wait()
              L'user code appelle EnclosingFn(), qui alloue la state et retourne AsyncFuture
              Premier poll() : socket créé O_NONBLOCK, SYN envoyé, EWOULDBLOCK
                             fd enregistré dans epoll, state = 1, PENDING
              Le thread qui a appelé EnclosingFn est libre.
              Le noyau fait le round-trip réseau.
              Le serveur répond. epoll_wait() retourne avec le fd prêt.
              Scheduler appelle poll(state, loop).
              state_1 lit la réponse, éventuellement réveille un autre await, etc.
              In fine : state_done, AsyncFuture.complete_ok(string_value).
              Le caller en amont (peut-être un autre async await) est à son tour réveillé.
```

---

## 5. Les règles sémantiques E0240-E0245

### 5.1. Fichiers à créer

```
crates/axle_sema/src/pass3_typecheck/expr/
├── await_expr.rs       ← NOUVEAU
├── spawn_expr.rs       ← NOUVEAU
└── function_call.rs    ← MODIFIÉ (E0245)
```

### 5.2. `await_expr.rs` — implémentation complète

```rust
// crates/axle_sema/src/pass3_typecheck/expr/await_expr.rs
use axle_hir::{HirExpr, HirExprKind, HirType};
use axle_ast::Expression as AstExpr;
use axle_common::Span;
use crate::sema_ctx::SemaCtx;
use crate::error::SemanticError;

/// Type-check et lowering d'une expression `await expr`.
///
/// Règles enforcées :
/// - E0241 : `await` ne peut apparaître que dans une `async fn`
/// - E0243 : `await E` est invalide si E: Future<T> (produit par spawn)
/// - Type résultat : T (si E: AsyncFuture<T>)
pub fn check_await_expression(
    ctx: &mut SemaCtx,
    inner: &AstExpr,
    span: Span,
) -> HirExpr {
    // --- Règle E0241 : contexte async requis ---
    if !ctx.current_function_is_async() {
        ctx.err(SemanticError::AwaitOutsideAsync {
            span,
            hint: "declare the enclosing function as `async fn`",
        });
        return HirExpr::error(span);
    }

    // Type-check récursif de l'opérande.
    let hir_inner = super::check_expression(ctx, inner);

    match &hir_inner.ty {
        HirType::AsyncFuture(inner_ty) => {
            // Cas nominal : await sur AsyncFuture<T> → retourne T.
            HirExpr {
                id: ctx.alloc_node_id(),
                span,
                ty: (**inner_ty).clone(),
                kind: HirExprKind::Await(Box::new(hir_inner)),
            }
        }
        HirType::Future(_) => {
            // --- Règle E0243 : confusion Future vs AsyncFuture ---
            ctx.err(SemanticError::AwaitOnFuture {
                span,
                hint: "use `.get()` instead of `await` — `Future<T>` is produced by `spawn`, not `async`",
            });
            HirExpr::error(span)
        }
        other => {
            // await sur un type qui n'est ni Future ni AsyncFuture.
            ctx.err(SemanticError::AwaitOnNonFuture {
                span,
                found: format_hir_type(other),
                hint: "`await` requires an `AsyncFuture<T>` operand (from an async function call)",
            });
            HirExpr::error(span)
        }
    }
}
```

### 5.3. `spawn_expr.rs` — implémentation complète

```rust
// crates/axle_sema/src/pass3_typecheck/expr/spawn_expr.rs
use axle_hir::{HirExpr, HirExprKind, HirType, HirCallTarget};
use axle_ast::Expression as AstExpr;
use axle_common::Span;
use crate::sema_ctx::SemaCtx;
use crate::error::SemanticError;

/// Type-check et lowering d'une expression `spawn expr`.
///
/// Règles enforcées :
/// - expr doit être un appel (function, method, ou lambda invoquée)
/// - E0240 : la fonction appelée NE DOIT PAS être async
/// - Type résultat : Future<T> où T est le type de retour de la fonction
pub fn check_spawn_expression(
    ctx: &mut SemaCtx,
    inner: &AstExpr,
    span: Span,
) -> HirExpr {
    // Le spawn doit porter sur un appel. Extraire la "forme d'appel".
    let call_shape = match extract_call_shape(ctx, inner) {
        Some(shape) => shape,
        None => {
            ctx.err(SemanticError::SpawnRequiresCall {
                span,
                hint: "`spawn` must be followed by a function call, method call, or immediately-invoked lambda",
            });
            return HirExpr::error(span);
        }
    };

    // --- Règle E0240 : pas de spawn sur async fn ---
    if call_shape.callee_is_async {
        ctx.err(SemanticError::SpawnOnAsyncFn {
            span,
            fn_name: call_shape.callee_name.clone(),
            hint: "call the async function directly — it returns `AsyncFuture<T>` by itself. \
                   `spawn` is only for synchronous functions (CPU-bound tasks)",
        });
        return HirExpr::error(span);
    }

    // Construction du HirExpr.
    let inner_ret_ty = call_shape.callee_return_type.clone();
    HirExpr {
        id: ctx.alloc_node_id(),
        span,
        ty: HirType::Future(Box::new(inner_ret_ty)),
        kind: HirExprKind::Spawn {
            callee: call_shape.hir_target,
            args: call_shape.hir_args,
        },
    }
}

/// Structure interne du spawn extraite d'un appel.
struct CallShape {
    callee_name: String,
    callee_is_async: bool,
    callee_return_type: HirType,  // = type déclaré, sans le wrap AsyncFuture
    hir_target: HirCallTarget,
    hir_args: Vec<HirExpr>,
}

fn extract_call_shape(ctx: &mut SemaCtx, expr: &AstExpr) -> Option<CallShape> {
    use axle_ast::ExpressionKind as EK;
    match &expr.kind {
        EK::FunctionCall { callee, args, .. } => {
            let callee_hir = super::resolve_function_callee(ctx, callee)?;
            let args_hir = args.iter().map(|a| super::check_expression(ctx, a)).collect();
            Some(CallShape {
                callee_name: callee_hir.name.clone(),
                callee_is_async: callee_hir.is_async,
                callee_return_type: callee_hir.declared_return_type.clone(),
                hir_target: HirCallTarget::Function(callee_hir.id),
                hir_args: args_hir,
            })
        }
        EK::MethodCall { receiver, method, args, .. } => {
            // ... identique avec resolve_method_callee ...
            todo!("similar to function call")
        }
        EK::InvokedLambda { lambda, args } => {
            // Lambda invoquée immédiatement : OK
            todo!("invoked lambda shape")
        }
        _ => None,
    }
}
```

### 5.4. `function_call.rs` — modification pour E0244, E0245

```rust
// crates/axle_sema/src/pass3_typecheck/expr/function_call.rs
pub fn check_function_call(
    ctx: &mut SemaCtx,
    callee: &AstExpr,
    args: &[AstExpr],
    call_context: CallContext,  // NOUVEAU : contexte d'appel
    span: Span,
) -> HirExpr {
    let callee_info = resolve_function_callee(ctx, callee)?;
    let args_hir = args.iter().map(|a| super::check_expression(ctx, a)).collect();

    // Détection E0245 : appel async fn dans contexte sync
    if callee_info.is_async && !ctx.current_function_is_async() {
        let is_bound_to_asyncfuture = matches!(
            call_context,
            CallContext::AssignedTo(HirType::AsyncFuture(_))
        );
        if !is_bound_to_asyncfuture {
            ctx.err(SemanticError::AsyncFnInSyncContext {
                fn_name: callee_info.name.clone(),
                span,
                hint: "make the enclosing function `async` and use `await`, or assign to `AsyncFuture<T>`",
            });
            return HirExpr::error(span);
        }
    }

    // Type exposé au caller : si callee est async, c'est AsyncFuture<T>, pas T.
    let exposed_ty = if callee_info.is_async {
        HirType::AsyncFuture(Box::new(callee_info.declared_return_type.clone()))
    } else {
        callee_info.declared_return_type.clone()
    };

    HirExpr {
        id: ctx.alloc_node_id(),
        span,
        ty: exposed_ty,
        kind: HirExprKind::Call {
            target: HirCallTarget::Function(callee_info.id),
            args: args_hir,
        },
    }
}
```

Et pour E0244 (`.get()` sur AsyncFuture), c'est dans `method_call.rs` :

```rust
// crates/axle_sema/src/pass3_typecheck/expr/method_call.rs
pub fn check_method_call(
    ctx: &mut SemaCtx,
    receiver: &AstExpr,
    method_name: &str,
    args: &[AstExpr],
    span: Span,
) -> HirExpr {
    let recv_hir = super::check_expression(ctx, receiver);

    // --- Règle E0244 : .get() sur AsyncFuture ---
    if method_name == "get" && matches!(recv_hir.ty, HirType::AsyncFuture(_)) {
        ctx.err(SemanticError::GetOnAsyncFuture {
            span,
            hint: "use `await` instead of `.get()` — `AsyncFuture<T>` must be awaited in an async context",
        });
        return HirExpr::error(span);
    }

    // ... suite normale ...
}
```

### 5.5. Ajouts à `SemanticError` (enum)

```rust
// crates/axle_sema/src/error.rs
pub enum SemanticError {
    // ... existants ...

    /// E0240
    SpawnOnAsyncFn { span: Span, fn_name: String, hint: &'static str },

    /// E0241
    AwaitOutsideAsync { span: Span, hint: &'static str },

    /// E0242 (réservé : async fn appelée sans await ni binding)
    AsyncResultDiscarded { span: Span, fn_name: String },

    /// E0243
    AwaitOnFuture { span: Span, hint: &'static str },

    /// E0244
    GetOnAsyncFuture { span: Span, hint: &'static str },

    /// E0245
    AsyncFnInSyncContext { span: Span, fn_name: String, hint: &'static str },

    /// Erreur non numérotée : `spawn` sans appel.
    SpawnRequiresCall { span: Span, hint: &'static str },
    /// Erreur non numérotée : `await` sur autre chose que (Async)Future.
    AwaitOnNonFuture { span: Span, found: String, hint: &'static str },
}

impl SemanticError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::SpawnOnAsyncFn { .. }     => ErrorCode::E0240,
            Self::AwaitOutsideAsync { .. }  => ErrorCode::E0241,
            Self::AsyncResultDiscarded { .. }=> ErrorCode::E0242,
            Self::AwaitOnFuture { .. }      => ErrorCode::E0243,
            Self::GetOnAsyncFuture { .. }   => ErrorCode::E0244,
            Self::AsyncFnInSyncContext { .. }=> ErrorCode::E0245,
            Self::SpawnRequiresCall { .. }  => ErrorCode::E0246,
            Self::AwaitOnNonFuture { .. }   => ErrorCode::E0247,
            // ... existants ...
        }
    }
}
```

### 5.6. Samples compile_fail à créer

Créer `tests/samples/compile_fail/async/` avec 5 fichiers :

1. `E0240_spawn_on_async.axle`
2. `E0241_await_in_sync.axle`
3. `E0243_await_on_future.axle`
4. `E0244_get_on_asyncfuture.axle`
5. `E0245_async_in_sync.axle`

Contenus détaillés dans spec §4.5.

### 5.7. Test de non-régression à inverser

Le sample actuel `tests/samples/07_advanced/async_await.axle` viole E0240. Le **déplacer** en `compile_fail/async/E0240_spawn_on_async.axle` et créer un nouveau sample `compile_pass` plus sain :

```axle
// tests/samples/07_advanced/async_await.axle (REMPLACÉ)
async fn fetchData(url : string) : string {
    return "data from " + url;
}

async fn main() : void {
    let data : string = await fetchData("http://example.com");
    print(data);
}
```

---

## 6. Le wrapping AsyncFuture<T> du type de retour

**Problème fondamental** : dans le code source Axle, l'user écrit :

```axle
async fn fetchData(url : string) : string { ... }
```

Le type **déclaré** est `string`. Mais le type **observé par les callers** doit être `AsyncFuture<string>`. C'est une transformation non-triviale qui doit se produire au bon endroit.

### 6.1. Décision : wrap au Pass 2 (declaration collection)

Le type wrappé vit dans le HIR. Le type déclaré vit dans l'AST. Concrètement :

```rust
// axle_hir/src/function.rs
pub struct HirFunctionMeta {
    pub id: HirFunctionId,
    pub name: String,
    pub is_async: bool,
    pub params: Vec<HirParam>,

    /// Ce que l'user a écrit après les `:` — utilisé POUR TYPECHECKER LE BODY.
    /// Quand le body fait `return expr`, expr est checked contre ce type.
    pub declared_return_type: HirType,

    /// Ce que les callers voient — utilisé POUR TYPECHECKER LES APPELS.
    /// Si is_async, c'est AsyncFuture<declared_return_type>. Sinon égal à declared.
    pub exposed_return_type: HirType,

    pub throws: Vec<String>,
}
```

### 6.2. Construction au Pass 2

```rust
// crates/axle_sema/src/pass2_declare/functions.rs
pub fn register_function_declaration(
    ctx: &mut SemaCtx,
    decl: &FunctionDecl,
    decl_span: Span,
) -> HirFunctionId {
    let declared_ret = resolve_ast_type(&ctx.types, &decl.return_type, decl_span);

    let exposed_ret = if decl.is_async {
        // Pas de nested async : async fn foo() : AsyncFuture<T> n'est pas légal
        if matches!(declared_ret, HirType::AsyncFuture(_)) {
            ctx.err(SemanticError::AsyncFnReturnsAsyncFuture {
                fn_name: decl.name.clone(),
                span: decl_span,
            });
        }
        HirType::AsyncFuture(Box::new(declared_ret.clone()))
    } else {
        declared_ret.clone()
    };

    let meta = HirFunctionMeta {
        id: ctx.alloc_function_id(),
        name: decl.name.clone(),
        is_async: decl.is_async,
        params: resolve_params(ctx, &decl.params),
        declared_return_type: declared_ret,
        exposed_return_type: exposed_ret,
        throws: extract_throws(&decl.throws),
    };
    ctx.symbols.register_function(meta)
}
```

### 6.3. Usage dans le check du body

Quand on typecheck le `return expr` dans le body d'une async fn :

```rust
// pass3_typecheck/stmt/return_stmt.rs
pub fn check_return_statement(
    ctx: &mut SemaCtx,
    expr: Option<&AstExpr>,
    span: Span,
) {
    let enclosing = ctx.current_function().expect("return outside function");

    // IMPORTANT : on typecheck contre declared_return_type (= ce que l'user écrit).
    // Pas contre exposed_return_type (= AsyncFuture<T>).
    let expected_ty = &enclosing.declared_return_type;

    match expr {
        Some(e) => {
            let expr_hir = super::check_expression(ctx, e);
            if !is_assignable_to(&expr_hir.ty, expected_ty) {
                ctx.err(SemanticError::ReturnTypeMismatch {
                    expected: format_hir_type(expected_ty),
                    found: format_hir_type(&expr_hir.ty),
                    span,
                });
            }
        }
        None => {
            if !matches!(expected_ty, HirType::Void) {
                ctx.err(SemanticError::ReturnMissingValue {
                    expected: format_hir_type(expected_ty),
                    span,
                });
            }
        }
    }
}
```

### 6.4. Usage dans le check des appels

Quand on typecheck un call `fetchData("url")` :

```rust
// function_call.rs (déjà vu §5.4)
let exposed_ty = if callee_info.is_async {
    HirType::AsyncFuture(Box::new(callee_info.declared_return_type.clone()))
} else {
    callee_info.declared_return_type.clone()
};
```

**En pratique** : `exposed_ty` est déjà calculé dans `HirFunctionMeta.exposed_return_type`, donc on peut simplement faire `let exposed_ty = callee_info.exposed_return_type.clone();`.

---

## 7. La transformation async fn → state machine

C'est la partie la plus lourde de l'implémentation. ~1200 lignes dans `axle_codegen/src/async_lowering/`.

### 7.1. Dossier cible

```
crates/axle_codegen/src/async_lowering/
├── mod.rs                      ← orchestre ; 80 lignes
├── collect_awaits.rs           ← collect_await_points ; 100 lignes
├── liveness.rs                 ← compute_live_across_awaits ; 200 lignes
├── state_struct.rs             ← build_state_struct ; 150 lignes
├── poll_function.rs            ← build_poll_function ; 500 lignes (le gros morceau)
├── entry_function.rs           ← build_entry_function ; 120 lignes
└── tests/
    └── (tests unit)
```

### 7.2. Orchestration dans `mod.rs`

```rust
// crates/axle_codegen/src/async_lowering/mod.rs
use axle_hir::{HirFunction, HirType};
use crate::cg_ctx::CgCtx;

pub mod collect_awaits;
pub mod liveness;
pub mod state_struct;
pub mod poll_function;
pub mod entry_function;

use collect_awaits::{collect_await_points, AwaitPoint};
use liveness::compute_live_across_awaits;
use state_struct::{build_state_struct, StateStructInfo};
use poll_function::build_poll_function;
use entry_function::build_entry_function;

/// Compile une HirFunction async en :
/// 1. une state struct
/// 2. une fonction poll()
/// 3. une fonction d'entrée (qui alloue la state et retourne AsyncFuture<T>)
pub fn lower_async_function<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    func: &HirFunction,
) -> Result<(), CodegenError> {
    assert!(func.is_async, "lower_async_function called on non-async fn");

    let awaits: Vec<AwaitPoint> = collect_await_points(&func.body);
    let captured_vars = compute_live_across_awaits(func, &awaits);
    let state_info = build_state_struct(ctx, func, &captured_vars, &awaits)?;
    let poll_fn = build_poll_function(ctx, func, &state_info, &awaits)?;
    build_entry_function(ctx, func, &state_info, poll_fn)?;

    Ok(())
}
```

### 7.3. `collect_await_points` — détail

```rust
// crates/axle_codegen/src/async_lowering/collect_awaits.rs
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirNodeId, HirType};
use axle_hir::visitor::{HirVisit, walk_expr, walk_block};
use axle_common::Span;

#[derive(Debug, Clone)]
pub struct AwaitPoint {
    pub index: u32,
    pub await_expr_id: HirNodeId,
    /// L'expression **interne** au `await` (la partie qui produit l'AsyncFuture).
    pub inner_expr_id: HirNodeId,
    /// Le type T (résultat du await), utilisé pour le slot dans la state struct.
    pub result_type: HirType,
    pub span: Span,
}

pub fn collect_await_points(body: &HirBlock) -> Vec<AwaitPoint> {
    let mut visitor = AwaitCollector {
        points: Vec::new(),
        counter: 0,
    };
    walk_block(&mut visitor, body);
    visitor.points
}

struct AwaitCollector {
    points: Vec<AwaitPoint>,
    counter: u32,
}

impl HirVisit for AwaitCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Await(inner) = &expr.kind {
            // Pre-order : on enregistre ce await AVANT de descendre dans son inner.
            // Justification : un `await (await foo())` voit le outer await = index N,
            //                 inner await = index N+1. L'ordre d'exécution est
            //                 outer évalué d'abord → inner évalué pour produire son
            //                 AsyncFuture, puis outer attend. Donc inner = N+1.
            //
            // Convention : on numérote dans l'ordre textuel (DFS pre-order).
            //              Le state N correspond à "avant de déclencher l'await N",
            //              le state N+1 à "après que await N est revenu".
            self.points.push(AwaitPoint {
                index: self.counter,
                await_expr_id: expr.id,
                inner_expr_id: inner.id,
                result_type: expr.ty.clone(),
                span: expr.span,
            });
            self.counter += 1;
        }
        walk_expr(self, expr);
    }
}
```

### 7.4. `compute_live_across_awaits` — détail

La stratégie : on utilise le CFG du rapport 2 (`axle_memory::cfg`) + une liveness analysis standard.

```rust
// crates/axle_codegen/src/async_lowering/liveness.rs
use axle_hir::{HirFunction, HirLocalId};
use axle_memory::cfg::{Cfg, BlockId};
use axle_memory::dataflow::LivenessAnalysis;
use std::collections::HashSet;
use super::collect_awaits::AwaitPoint;

pub fn compute_live_across_awaits(
    func: &HirFunction,
    awaits: &[AwaitPoint],
) -> Vec<HirLocalId> {
    // 1. Construire le CFG du body.
    let cfg = Cfg::build_from_function(func);

    // 2. Pour chaque await, trouver le block qui le contient.
    let await_blocks: Vec<(u32, BlockId)> = awaits.iter()
        .map(|a| (a.index, cfg.find_block_containing(a.await_expr_id).unwrap()))
        .collect();

    // 3. Run liveness analysis (backward data-flow).
    let liveness = LivenessAnalysis::run(&cfg);

    // 4. Pour chaque await, récupérer les variables live-out du block.
    //    Ce sont celles qui sont lues par un successeur.
    let mut captured: HashSet<HirLocalId> = HashSet::new();
    for (_await_idx, block_id) in &await_blocks {
        let live_out = liveness.live_out(*block_id);
        for var in live_out.iter() {
            captured.insert(*var);
        }
    }

    // 5. TOUJOURS capturer les paramètres de fonction (utilisés partout).
    for param in &func.params {
        captured.insert(param.local_id);
    }

    let mut result: Vec<_> = captured.into_iter().collect();
    result.sort();   // stable ordering pour reproductibilité du codegen
    result
}
```

**Dépendance** : nécessite que `axle_memory::cfg` et `axle_memory::dataflow::LivenessAnalysis` existent (rapport 2). Si ces modules ne sont pas encore implémentés au moment où on attaque l'async, on peut faire une version approximative qui capture **toutes** les locals (sur-approximation sûre, état struct plus gros que nécessaire mais correcte).

### 7.5. `build_state_struct` — détail

```rust
// crates/axle_codegen/src/async_lowering/state_struct.rs
use axle_hir::{HirFunction, HirLocalId, HirType};
use inkwell::types::{BasicTypeEnum, StructType};
use crate::cg_ctx::CgCtx;
use crate::error::CodegenError;
use super::collect_awaits::AwaitPoint;

pub struct StateStructInfo<'ctx> {
    pub ty: StructType<'ctx>,
    /// Nom LLVM (ex: "%FetchData_State")
    pub name: String,
    /// Offsets pour accéder aux différents fields.
    pub state_tag_index: u32,
    pub future_handle_index: u32,
    /// local_id → field_index pour les variables capturées.
    pub captured_vars: Vec<(HirLocalId, u32)>,
    /// await_index → field_index pour le slot de résultat d'await.
    pub await_result_slots: Vec<(u32, u32)>,
}

pub fn build_state_struct<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    func: &HirFunction,
    captured_vars: &[HirLocalId],
    awaits: &[AwaitPoint],
) -> Result<StateStructInfo<'ctx>, CodegenError> {
    let mut fields: Vec<BasicTypeEnum<'ctx>> = Vec::new();
    let mut current_idx = 0u32;

    // Field 0 : state tag (i32)
    fields.push(ctx.context.i32_type().into());
    let state_tag_index = current_idx;
    current_idx += 1;

    // Field 1 : pointer vers l'AsyncFutureHandle associé
    fields.push(ctx.context.ptr_type(Default::default()).into());
    let future_handle_index = current_idx;
    current_idx += 1;

    // Fields N : variables capturées
    let mut captured_mapping = Vec::new();
    for local_id in captured_vars {
        let local = func.local(*local_id);
        let llvm_ty = ctx.types.map_hir_type(&local.ty)?;
        fields.push(llvm_ty);
        captured_mapping.push((*local_id, current_idx));
        current_idx += 1;
    }

    // Fields M : slots pour résultats d'await
    let mut await_slots = Vec::new();
    for await_pt in awaits {
        let llvm_ty = ctx.types.map_hir_type(&await_pt.result_type)?;
        fields.push(llvm_ty);
        await_slots.push((await_pt.index, current_idx));
        current_idx += 1;
    }

    // Nom mangled
    let name = format!("{}_State", mangle_function_name(&func.name));
    let struct_ty = ctx.context.opaque_struct_type(&name);
    struct_ty.set_body(&fields, false);

    Ok(StateStructInfo {
        ty: struct_ty,
        name,
        state_tag_index,
        future_handle_index,
        captured_vars: captured_mapping,
        await_result_slots: await_slots,
    })
}

fn mangle_function_name(name: &str) -> String {
    // Même règle que dans rapport 3 §7 (FFI name mangling), sans le prefix stdlib.
    name.replace('.', "_")
}
```

### 7.6. `build_poll_function` — l'algo principal

Le plus gros morceau. Le principe : on découpe le body de la fonction async en **segments** séparés par les `await`. Chaque segment devient un `state_i` basic block dans la fonction poll. Les variables live sont lues/écrites dans la state struct.

```rust
// crates/axle_codegen/src/async_lowering/poll_function.rs
use axle_hir::{HirFunction, HirBlock, HirStmt, HirStmtKind, HirExpr, HirExprKind, HirType};
use inkwell::values::{FunctionValue, BasicValueEnum, IntValue};
use inkwell::basic_block::BasicBlock;
use inkwell::IntPredicate;
use crate::cg_ctx::CgCtx;
use crate::error::CodegenError;
use super::state_struct::StateStructInfo;
use super::collect_awaits::AwaitPoint;

/// Résultat de poll :
/// 0 = PENDING (I/O non terminée, re-register ailleurs)
/// 1 = READY   (AsyncFuture<T> complétée avec valeur)
/// 2 = ERROR   (AsyncFuture<T> complétée avec exception)
const POLL_PENDING: i8 = 0;
const POLL_READY:   i8 = 1;
const POLL_ERROR:   i8 = 2;

pub fn build_poll_function<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    func: &HirFunction,
    state_info: &StateStructInfo<'ctx>,
    awaits: &[AwaitPoint],
) -> Result<FunctionValue<'ctx>, CodegenError> {
    // Signature : i8 @FnName_poll(StatePtr, EventLoopPtr)
    let i8_ty = ctx.context.i8_type();
    let ptr_ty = ctx.context.ptr_type(Default::default());
    let fn_ty = i8_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let poll_name = format!("{}_poll", mangle_function_name(&func.name));
    let poll_fn = ctx.module.add_function(&poll_name, fn_ty, None);

    let entry_bb = ctx.context.append_basic_block(poll_fn, "entry");
    let invalid_bb = ctx.context.append_basic_block(poll_fn, "state_invalid");

    // On pré-crée un BB par state. Nombre de states = len(awaits) + 2
    // (state 0 = avant le 1er await, state N = après le Nème await...)
    // + le final state qui retourne la valeur.
    let num_states = (awaits.len() + 1) as u32;
    let state_bbs: Vec<BasicBlock> = (0..num_states)
        .map(|i| ctx.context.append_basic_block(poll_fn, &format!("state_{}", i)))
        .collect();

    // === ENTRY BLOCK : charger le state tag, switch ===
    ctx.builder.position_at_end(entry_bb);
    let state_ptr = poll_fn.get_nth_param(0).unwrap().into_pointer_value();
    let loop_ptr = poll_fn.get_nth_param(1).unwrap().into_pointer_value();

    let state_tag_ptr = ctx.builder.build_struct_gep(
        state_info.ty, state_ptr, state_info.state_tag_index, "state_tag_ptr"
    )?;
    let state_tag: IntValue = ctx.builder.build_load(
        ctx.context.i32_type(), state_tag_ptr, "state_tag"
    )?.into_int_value();

    let mut switch_cases: Vec<(IntValue, BasicBlock)> = Vec::new();
    for (i, bb) in state_bbs.iter().enumerate() {
        let case_val = ctx.context.i32_type().const_int(i as u64, false);
        switch_cases.push((case_val, *bb));
    }
    ctx.builder.build_switch(state_tag, invalid_bb, &switch_cases)?;

    // === INVALID BLOCK ===
    ctx.builder.position_at_end(invalid_bb);
    ctx.builder.build_unreachable()?;

    // === STATES ===
    // Découper le body en segments linéaires.
    // segment[0] = code avant le 1er await
    // segment[i] = code entre await[i-1] et await[i], avec le store du résultat de await[i-1]
    // segment[N] = code après le dernier await, jusqu'au return
    let segments = split_body_by_awaits(&func.body, awaits);
    debug_assert_eq!(segments.len(), num_states as usize);

    for (state_idx, segment) in segments.iter().enumerate() {
        ctx.builder.position_at_end(state_bbs[state_idx]);

        // 1. Si state_idx > 0 : ce state commence par lire le résultat de await[state_idx - 1]
        //    et le stocker dans la variable de destination (si la Await était dans un
        //    `let x = await expr;` par exemple).
        if state_idx > 0 {
            let prev_await = &awaits[state_idx - 1];
            emit_read_await_result(ctx, poll_fn, state_info, state_ptr, prev_await, segment)?;
        }

        // 2. Emit le corps du segment (code entre les awaits, OU code final).
        emit_segment_body(ctx, poll_fn, func, state_info, state_ptr, segment)?;

        // 3. Si ce segment se termine par un await (state_idx < num_states - 1),
        //    générer la transition :
        //        - appeler la fonction native async qui initie l'I/O
        //        - store le next state
        //        - call __axle_async_register
        //        - ret i8 POLL_PENDING
        //    Si c'est le segment final, retourner la valeur :
        //        - call __axle_async_complete_ok
        //        - ret i8 POLL_READY
        if state_idx < awaits.len() {
            let next_await = &awaits[state_idx];
            emit_await_transition(
                ctx, poll_fn, state_info, state_ptr, loop_ptr,
                next_await, state_idx as u32 + 1
            )?;
        } else {
            emit_final_completion(ctx, poll_fn, state_info, state_ptr, segment)?;
        }
    }

    Ok(poll_fn)
}
```

### 7.7. Sous-fonctions de `build_poll_function`

Voici les signatures et comportements des helpers. L'implémentation complète représente ~400 lignes.

```rust
/// Découpe le body d'une fn async en N+1 segments linéaires par await.
fn split_body_by_awaits<'a>(
    body: &'a HirBlock,
    awaits: &[AwaitPoint],
) -> Vec<BodySegment<'a>>;

struct BodySegment<'a> {
    /// Statements avant le prochain await (ou tous si dernier segment)
    pub stmts: Vec<&'a HirStmt>,
    /// Le await qui suit, si ce n'est pas le dernier segment.
    pub trailing_await: Option<&'a HirExpr>,
    /// Si le await est dans `let x = await y;`, on a besoin de savoir à
    /// quelle variable l'assigner au state suivant.
    pub result_binding: Option<HirLocalId>,
}

/// Genère les stores/loads pour les locals capturés qui sont écrits/lus dans
/// ce segment. Remplace les accesses HIR par des GEP dans la state struct.
fn emit_segment_body<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    poll_fn: FunctionValue<'ctx>,
    func: &HirFunction,
    state_info: &StateStructInfo<'ctx>,
    state_ptr: PointerValue<'ctx>,
    segment: &BodySegment,
) -> Result<(), CodegenError>;

/// Au début d'un state > 0, lit le résultat du await précédent depuis la state
/// struct et l'assigne à la variable cible (si binding).
fn emit_read_await_result<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    poll_fn: FunctionValue<'ctx>,
    state_info: &StateStructInfo<'ctx>,
    state_ptr: PointerValue<'ctx>,
    prev_await: &AwaitPoint,
    segment: &BodySegment,
) -> Result<(), CodegenError>;

/// Emet le code de transition entre states :
/// 1. Appel native fn async qui retourne (fd, pending_future_handle)
/// 2. Store le résultat d'init dans le slot d'await
/// 3. Store le next state tag
/// 4. call __axle_async_register
/// 5. ret POLL_PENDING
fn emit_await_transition<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    poll_fn: FunctionValue<'ctx>,
    state_info: &StateStructInfo<'ctx>,
    state_ptr: PointerValue<'ctx>,
    loop_ptr: PointerValue<'ctx>,
    await_pt: &AwaitPoint,
    next_state: u32,
) -> Result<(), CodegenError>;

/// Segment final : la fonction a atteint son return.
/// 1. Évalue l'expression de retour
/// 2. call __axle_async_complete_ok(state, value)
/// 3. ret POLL_READY
fn emit_final_completion<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    poll_fn: FunctionValue<'ctx>,
    state_info: &StateStructInfo<'ctx>,
    state_ptr: PointerValue<'ctx>,
    segment: &BodySegment,
) -> Result<(), CodegenError>;
```

### 7.8. `build_entry_function` — ce que les callers appellent

```rust
// crates/axle_codegen/src/async_lowering/entry_function.rs
use inkwell::values::{FunctionValue, PointerValue};
use crate::cg_ctx::CgCtx;
use crate::error::CodegenError;
use super::state_struct::StateStructInfo;

/// Construit la fonction d'entrée d'une `async fn` :
/// signature = ce que les callers voient (params + AsyncFuture<T> return).
///
/// Elle :
/// 1. Alloue la state struct via __axle_async_alloc
/// 2. Initialise : state_tag = 0, copie les params dans leurs slots
/// 3. Crée l'AsyncFutureHandle via __axle_async_future_new
/// 4. Stocke le handle dans state.future_handle
/// 5. Démarre la SM via __axle_async_start
/// 6. Retourne le handle (type AsyncFuture<T> côté Axle)
pub fn build_entry_function<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    func: &HirFunction,
    state_info: &StateStructInfo<'ctx>,
    poll_fn: FunctionValue<'ctx>,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    // Signature : ptr @FnName(T1 %p1, T2 %p2, ...)
    let ptr_ty = ctx.context.ptr_type(Default::default());
    let param_types: Vec<_> = func.params.iter()
        .map(|p| ctx.types.map_hir_type(&p.ty).unwrap().into())
        .collect();
    let fn_ty = ptr_ty.fn_type(&param_types, false);
    let entry_fn = ctx.module.add_function(&func.name, fn_ty, None);

    let bb = ctx.context.append_basic_block(entry_fn, "entry");
    ctx.builder.position_at_end(bb);

    // 1. Allouer la state struct via __axle_async_alloc
    let size_ty = ctx.context.i64_type();
    let size_val = state_info.ty.size_of().unwrap();
    let alloc_fn = ctx.runtime.get("__axle_async_alloc")?;
    let state_ptr_raw = ctx.builder.build_call(
        alloc_fn, &[size_val.into()], "state_alloc"
    )?.try_as_basic_value().left().unwrap().into_pointer_value();

    // 2. Initialiser state_tag = 0
    let tag_ptr = ctx.builder.build_struct_gep(
        state_info.ty, state_ptr_raw, state_info.state_tag_index, "tag_ptr"
    )?;
    ctx.builder.build_store(tag_ptr, ctx.context.i32_type().const_int(0, false))?;

    // 3. Copier les params dans leurs slots (ceux qui sont dans captured_vars)
    for (local_id, field_idx) in &state_info.captured_vars {
        if let Some(param_idx) = find_param_index(func, *local_id) {
            let param_val = entry_fn.get_nth_param(param_idx as u32).unwrap();
            let slot_ptr = ctx.builder.build_struct_gep(
                state_info.ty, state_ptr_raw, *field_idx, &format!("slot_{}", field_idx)
            )?;
            ctx.builder.build_store(slot_ptr, param_val)?;
        }
    }

    // 4. Créer l'AsyncFutureHandle
    let future_new = ctx.runtime.get("__axle_async_future_new")?;
    let future_handle = ctx.builder.build_call(
        future_new, &[state_ptr_raw.into()], "future_handle"
    )?.try_as_basic_value().left().unwrap().into_pointer_value();

    // 5. Stocker le handle dans state.future_handle
    let fh_ptr = ctx.builder.build_struct_gep(
        state_info.ty, state_ptr_raw, state_info.future_handle_index, "fh_ptr"
    )?;
    ctx.builder.build_store(fh_ptr, future_handle)?;

    // 6. Démarrer : appelle poll() une première fois
    let start_fn = ctx.runtime.get("__axle_async_start")?;
    ctx.builder.build_call(
        start_fn,
        &[state_ptr_raw.into(), poll_fn.as_global_value().as_pointer_value().into()],
        "async_start"
    )?;

    // 7. Retourner le handle
    ctx.builder.build_return(Some(&future_handle))?;
    Ok(entry_fn)
}

fn find_param_index(func: &HirFunction, local_id: HirLocalId) -> Option<usize> {
    func.params.iter().position(|p| p.local_id == local_id)
}
```

### 7.9. Résumé du pipeline de codegen async

```
HirFunction { is_async: true, body: ... }
    │
    ▼ lower_async_function()
    │
    ├─ collect_await_points(body)  →  [AwaitPoint(0), AwaitPoint(1), ...]
    │
    ├─ compute_live_across_awaits(func, awaits)  →  [HirLocalId(url), HirLocalId(user), ...]
    │
    ├─ build_state_struct(func, captured, awaits)
    │     → %FnName_State = type { i32, ptr, <captured types>, <await result slots> }
    │
    ├─ build_poll_function(func, state_info, awaits)
    │     → define i8 @FnName_poll(%FnName_State*, %EventLoop*) {
    │           entry: switch i32 state_tag [ ... ]
    │           state_0: <segment 0> + init await 0 + ret POLL_PENDING
    │           state_1: read result 0 + <segment 1> + init await 1 + ret POLL_PENDING
    │           state_N: read result N-1 + <segment N> + complete + ret POLL_READY
    │       }
    │
    └─ build_entry_function(func, state_info, poll_fn)
          → define ptr @FnName(T1 p1, ...) {
                alloc state, init tag, copy params, create future, start, ret future
            }
```

---

## 8. L'event loop avec mio

### 8.1. Dépendance `mio`

Ajouter à `axle_runtime/Cargo.toml` :

```toml
[dependencies]
mio = { version = "0.8", features = ["os-poll", "net"] }
once_cell = "1"
num_cpus = "1"
parking_lot = "0.12"
crossbeam-channel = "0.5"
```

On n'ajoute **pas** tokio (trop lourd, impose le trait `Future` de Rust). Le crate `mio` seul fournit l'abstraction portable epoll/kqueue/IOCP sans scheduler.

### 8.2. `EventLoop` — l'objet central

```rust
// crates/axle_runtime/src/event_loop/mod.rs
use mio::{Events, Interest, Poll, Token};
use parking_lot::Mutex;
use std::collections::HashMap;

pub mod scheduler;
pub mod async_future;

pub use async_future::AsyncFutureHandle;

pub struct EventLoop {
    poll: Mutex<Poll>,
    registry: Mutex<HashMap<Token, PendingTask>>,
    next_token: Mutex<u64>,
}

pub struct PendingTask {
    pub state_ptr: *mut u8,
    pub poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
    pub fd: i32,
}

unsafe impl Send for PendingTask {}
unsafe impl Sync for PendingTask {}

impl EventLoop {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            poll: Mutex::new(Poll::new()?),
            registry: Mutex::new(HashMap::new()),
            next_token: Mutex::new(0),
        })
    }

    /// Enregistre un fd dans epoll/kqueue, associé à une state machine.
    /// Appelé depuis le code LLVM via __axle_async_register, typiquement
    /// à la fin d'un state qui vient d'initier une I/O non-bloquante.
    pub fn register(
        &self,
        fd: i32,
        state_ptr: *mut u8,
        poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
    ) -> std::io::Result<Token> {
        let token = {
            let mut n = self.next_token.lock();
            *n = n.wrapping_add(1);
            Token(*n as usize)
        };

        #[cfg(unix)]
        {
            use mio::unix::SourceFd;
            let mut source = SourceFd(&fd);
            let poll = self.poll.lock();
            poll.registry().register(
                &mut source, token,
                Interest::READABLE | Interest::WRITABLE,
            )?;
        }

        self.registry.lock().insert(token, PendingTask { state_ptr, poll_fn, fd });
        Ok(token)
    }

    /// Dispatch loop — appelé par le thread `axle-event-loop`.
    pub fn run(&self) {
        let mut events = Events::with_capacity(1024);
        loop {
            {
                let mut poll = self.poll.lock();
                if poll.poll(&mut events, None).is_err() {
                    eprintln!("[axle_runtime] mio poll() error");
                    continue;
                }
            }

            for event in events.iter() {
                let token = event.token();
                let task = self.registry.lock().remove(&token);

                if let Some(task) = task {
                    // Appel de la fonction LLVM générée.
                    let status = unsafe {
                        (task.poll_fn)(task.state_ptr, self as *const _ as *mut _)
                    };
                    match status {
                        0 => { /* PENDING : poll() a re-registered un nouveau state */ }
                        1 | 2 => self.deregister_fd(task.fd),
                        other => eprintln!("[axle_runtime] invalid poll status {}", other),
                    }
                }
            }
        }
    }

    fn deregister_fd(&self, fd: i32) {
        #[cfg(unix)]
        {
            use mio::unix::SourceFd;
            let mut source = SourceFd(&fd);
            let poll = self.poll.lock();
            let _ = poll.registry().deregister(&mut source);
        }
    }
}
```

### 8.3. Le singleton global

```rust
use once_cell::sync::OnceCell;

static GLOBAL_EVENT_LOOP: OnceCell<EventLoop> = OnceCell::new();

pub fn global() -> &'static EventLoop {
    GLOBAL_EVENT_LOOP.get_or_init(|| {
        EventLoop::new().expect("failed to initialize axle event loop")
    })
}

/// Démarre le thread dédié du event loop. Appelé par axle_runtime_init().
pub fn start_dispatch_thread() {
    std::thread::Builder::new()
        .name("axle-event-loop".to_string())
        .spawn(|| { global().run(); })
        .expect("failed to spawn event loop thread");
}
```

### 8.4. `AsyncFutureHandle`

```rust
// crates/axle_runtime/src/event_loop/async_future.rs
use parking_lot::{Condvar, Mutex};

pub struct AsyncFutureHandle {
    state: Mutex<FutureState>,
    cvar: Condvar,
}

enum FutureState {
    Pending,
    Done { value_ptr: *mut u8 },
    Failed { exception_ptr: *mut u8 },
}

unsafe impl Send for AsyncFutureHandle {}
unsafe impl Sync for AsyncFutureHandle {}

impl AsyncFutureHandle {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(FutureState::Pending),
            cvar: Condvar::new(),
        }
    }

    pub fn complete_ok(&self, value_ptr: *mut u8) {
        *self.state.lock() = FutureState::Done { value_ptr };
        self.cvar.notify_all();
    }

    pub fn complete_err(&self, exception_ptr: *mut u8) {
        *self.state.lock() = FutureState::Failed { exception_ptr };
        self.cvar.notify_all();
    }

    pub fn is_done(&self) -> bool {
        matches!(*self.state.lock(), FutureState::Done { .. } | FutureState::Failed { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(*self.state.lock(), FutureState::Failed { .. })
    }
}
```

### 8.5. Les FFI runtime pour l'async

```rust
// crates/axle_runtime/src/ffi_async.rs
use crate::event_loop::{self, EventLoop, AsyncFutureHandle};
use std::sync::Arc;

#[no_mangle]
pub extern "C" fn __axle_async_alloc(size: i64) -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(size as usize, 8)
        .expect("invalid state struct layout");
    unsafe { std::alloc::alloc_zeroed(layout) }
}

#[no_mangle]
pub extern "C" fn __axle_async_free(state_ptr: *mut u8, size: i64) {
    if state_ptr.is_null() { return; }
    let layout = std::alloc::Layout::from_size_align(size as usize, 8).unwrap();
    unsafe { std::alloc::dealloc(state_ptr, layout); }
}

#[no_mangle]
pub extern "C" fn __axle_async_future_new(_state_ptr: *mut u8) -> *mut u8 {
    let future = Arc::new(AsyncFutureHandle::new());
    Arc::into_raw(future) as *mut u8
}

#[no_mangle]
pub extern "C" fn __axle_async_start(
    state_ptr: *mut u8,
    poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
) {
    let event_loop_ref = event_loop::global();
    let _status = unsafe {
        poll_fn(state_ptr, event_loop_ref as *const _ as *mut _)
    };
}

#[no_mangle]
pub extern "C" fn __axle_async_register(
    loop_ptr: *mut EventLoop,
    fd: i32,
    state_ptr: *mut u8,
    poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
) {
    let event_loop = unsafe { &*loop_ptr };
    if let Err(e) = event_loop.register(fd, state_ptr, poll_fn) {
        eprintln!("[axle_runtime] __axle_async_register failed: {}", e);
    }
}

#[no_mangle]
pub extern "C" fn __axle_async_complete_ok(
    future_handle: *mut u8,
    value_ptr: *mut u8,
) {
    let future = unsafe { Arc::from_raw(future_handle as *const AsyncFutureHandle) };
    future.complete_ok(value_ptr);
    let _ = Arc::into_raw(future);
}

#[no_mangle]
pub extern "C" fn __axle_async_complete_err(
    future_handle: *mut u8,
    exception_ptr: *mut u8,
) {
    let future = unsafe { Arc::from_raw(future_handle as *const AsyncFutureHandle) };
    future.complete_err(exception_ptr);
    let _ = Arc::into_raw(future);
}

#[no_mangle]
pub extern "C" fn __axle_async_is_done(future_handle: *mut u8) -> bool {
    let future = unsafe { Arc::from_raw(future_handle as *const AsyncFutureHandle) };
    let done = future.is_done();
    let _ = Arc::into_raw(future);
    done
}

#[no_mangle]
pub extern "C" fn __axle_async_is_failed(future_handle: *mut u8) -> bool {
    let future = unsafe { Arc::from_raw(future_handle as *const AsyncFutureHandle) };
    let failed = future.is_failed();
    let _ = Arc::into_raw(future);
    failed
}
```

### 8.6. Portage Windows (IOCP) — hors v1

**Important** : la spec Axle cible Linux + macOS pour le MVP. Windows est OS "secondaire".

`mio` gère IOCP sur Windows, mais avec un modèle différent :

- **epoll/kqueue** : readiness-based. Le noyau dit "ce fd est prêt à être lu", Axle lit.
- **IOCP** : completion-based. Axle poste une demande "lis ces bytes", le noyau notifie quand c'est fait.

Cette différence change la structure du code généré. **Décision** : v1 Linux + macOS seulement. Windows = Phase 13 (post-v1).

### 8.7. Intégration dans `main()`

Le codegen injecte `axle_runtime_init()` au début de chaque `main()` :

```rust
// crates/axle_codegen/src/emit/function.rs — prologue de main
fn emit_main_function_prologue(&mut self, _main_fn: FunctionValue<'ctx>) {
    let init_fn = self.runtime.get("axle_runtime_init").unwrap();
    self.builder.build_call(init_fn, &[], "").unwrap();
}
```

Et dans `axle_runtime/src/lib.rs` :

```rust
#[no_mangle]
pub extern "C" fn axle_runtime_init() {
    crate::event_loop::start_dispatch_thread();
    let _ = crate::thread_pool::global_pool();
}

#[no_mangle]
pub extern "C" fn axle_runtime_shutdown() {
    // v1 : no-op. Threads daemon finissent à process exit.
}
```

---

## 9. Le thread pool pour spawn

Plus simple que l'event loop — thread pool classique avec work-stealing.

### 9.1. Structure

```
crates/axle_runtime/src/thread_pool/
├── mod.rs       ← ThreadPool singleton ; 100 lignes
├── worker.rs    ← Worker thread logic ; 50 lignes
└── future.rs    ← AxleFuture (résultat spawn) ; 100 lignes
```

### 9.2. `ThreadPool`

```rust
// crates/axle_runtime/src/thread_pool/mod.rs
use crossbeam_channel::{bounded, Sender, Receiver};
use once_cell::sync::OnceCell;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub mod worker;
pub mod future;

pub use future::AxleFuture;

pub struct ThreadPool {
    sender: Sender<Job>,
    #[allow(dead_code)]
    workers: Vec<JoinHandle<()>>,
}

type Job = Box<dyn FnOnce() + Send + 'static>;

static GLOBAL_POOL: OnceCell<ThreadPool> = OnceCell::new();

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        let (sender, receiver) = bounded::<Job>(4096);
        let receiver = Arc::new(receiver);
        let workers = (0..size)
            .map(|i| worker::spawn_worker(i, Arc::clone(&receiver)))
            .collect();
        Self { sender, workers }
    }

    pub fn submit(&self, job: Job) -> Result<(), ()> {
        self.sender.send(job).map_err(|_| ())
    }
}

pub fn global_pool() -> &'static ThreadPool {
    GLOBAL_POOL.get_or_init(|| ThreadPool::new(num_cpus::get()))
}
```

### 9.3. `AxleFuture` — résultat d'un spawn

```rust
// crates/axle_runtime/src/thread_pool/future.rs
use parking_lot::{Condvar, Mutex};
use std::time::Duration;

pub struct AxleFuture {
    result: Mutex<FutureResult>,
    cvar: Condvar,
}

enum FutureResult {
    Pending,
    Done { value: Vec<u8> },
    Failed { exception_ptr: *mut u8 },
}

unsafe impl Send for AxleFuture {}
unsafe impl Sync for AxleFuture {}

impl AxleFuture {
    pub fn new() -> Self {
        Self {
            result: Mutex::new(FutureResult::Pending),
            cvar: Condvar::new(),
        }
    }

    pub fn complete_ok(&self, value: Vec<u8>) {
        *self.result.lock() = FutureResult::Done { value };
        self.cvar.notify_all();
    }

    pub fn complete_err(&self, exception_ptr: *mut u8) {
        *self.result.lock() = FutureResult::Failed { exception_ptr };
        self.cvar.notify_all();
    }

    pub fn get(&self) -> Result<Vec<u8>, *mut u8> {
        let mut guard = self.result.lock();
        loop {
            match &*guard {
                FutureResult::Pending => self.cvar.wait(&mut guard),
                FutureResult::Done { .. } => {
                    if let FutureResult::Done { value } = std::mem::replace(&mut *guard, FutureResult::Pending) {
                        return Ok(value);
                    }
                    unreachable!()
                }
                FutureResult::Failed { exception_ptr } => return Err(*exception_ptr),
            }
        }
    }

    pub fn get_with_timeout(&self, timeout_ms: i64) -> Result<Result<Vec<u8>, *mut u8>, ()> {
        let mut guard = self.result.lock();
        loop {
            if !matches!(&*guard, FutureResult::Pending) { break; }
            let result = self.cvar.wait_for(&mut guard, Duration::from_millis(timeout_ms as u64));
            if result.timed_out() { return Err(()); }
        }
        match std::mem::replace(&mut *guard, FutureResult::Pending) {
            FutureResult::Done { value } => Ok(Ok(value)),
            FutureResult::Failed { exception_ptr } => Ok(Err(exception_ptr)),
            FutureResult::Pending => unreachable!(),
        }
    }

    pub fn is_done(&self) -> bool {
        !matches!(*self.result.lock(), FutureResult::Pending)
    }

    pub fn is_failed(&self) -> bool {
        matches!(*self.result.lock(), FutureResult::Failed { .. })
    }
}
```

### 9.4. FFI spawn

```rust
// crates/axle_runtime/src/ffi_spawn.rs
use crate::thread_pool::{global_pool, AxleFuture};
use std::sync::Arc;

#[no_mangle]
pub extern "C" fn __axle_spawn(
    fn_ptr: *mut u8,
    arg_blob: *mut u8,
    arg_blob_size: i64,
    result_size: i64,
) -> *mut u8 {
    let future = Arc::new(AxleFuture::new());
    let future_return = Arc::clone(&future);

    // Convention : extern "C" fn(arg_ptr, result_ptr) -> i32 (0 = OK, 1 = throw)
    let fn_typed: unsafe extern "C" fn(*const u8, *mut u8) -> i32 =
        unsafe { std::mem::transmute(fn_ptr) };

    let arg_vec = unsafe {
        std::slice::from_raw_parts(arg_blob, arg_blob_size as usize).to_vec()
    };
    let result_size_usize = result_size as usize;

    global_pool().submit(Box::new(move || {
        let mut result_vec = vec![0u8; result_size_usize];
        let status = unsafe { fn_typed(arg_vec.as_ptr(), result_vec.as_mut_ptr()) };
        match status {
            0 => future.complete_ok(result_vec),
            _ => {
                let exc_ptr = unsafe { *(result_vec.as_ptr() as *const *mut u8) };
                future.complete_err(exc_ptr);
            }
        }
    })).ok();

    Arc::into_raw(future_return) as *mut u8
}

#[no_mangle]
pub extern "C" fn __axle_future_get(future_ptr: *mut u8) -> *mut u8 {
    let future = unsafe { Arc::from_raw(future_ptr as *const AxleFuture) };
    let result = future.get();
    let _ = Arc::into_raw(future);
    match result {
        Ok(blob) => Box::into_raw(blob.into_boxed_slice()) as *mut u8,
        Err(_exc) => std::ptr::null_mut(),  // TODO: propager via __axle_throw
    }
}

#[no_mangle]
pub extern "C" fn __axle_future_get_timeout(
    future_ptr: *mut u8,
    timeout_ms: i64,
) -> *mut u8 {
    let future = unsafe { Arc::from_raw(future_ptr as *const AxleFuture) };
    let result = future.get_with_timeout(timeout_ms);
    let _ = Arc::into_raw(future);
    match result {
        Ok(Ok(blob)) => Box::into_raw(blob.into_boxed_slice()) as *mut u8,
        _ => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn __axle_future_is_done(future_ptr: *mut u8) -> bool {
    let future = unsafe { Arc::from_raw(future_ptr as *const AxleFuture) };
    let done = future.is_done();
    let _ = Arc::into_raw(future);
    done
}

#[no_mangle]
pub extern "C" fn __axle_future_free(future_ptr: *mut u8) {
    if future_ptr.is_null() { return; }
    unsafe { Arc::from_raw(future_ptr as *const AxleFuture) };
}
```

### 9.5. Codegen de `spawn`

Le codegen de `spawn expr` :

1. Génère un **trampoline** pour le callee : `extern "C" fn(arg_ptr, result_ptr) -> i32`.
2. Sérialise les args dans un blob stack-alloué.
3. Appelle `__axle_spawn(fn_ptr, arg_blob, arg_blob_size, result_size)`.
4. Retourne le `Future<T>` handle.

```llvm
; Exemple : let f : Future<i32> = spawn compute(42);

; 1. Le trampoline compute_spawn_trampoline est généré une fois par fn spawned :
; define i32 @compute_spawn_trampoline(ptr %arg_ptr, ptr %result_ptr) {
;   %arg0 = load i32, ptr %arg_ptr
;   %r = call i32 @compute(i32 %arg0)
;   store i32 %r, ptr %result_ptr
;   ret i32 0   ; success
; }

; 2. Au site d'appel spawn :
%arg_blob = alloca i32
store i32 42, ptr %arg_blob
%fut = call ptr @__axle_spawn(
    ptr @compute_spawn_trampoline,
    ptr %arg_blob,
    i64 4,                     ; arg_blob_size
    i64 4                      ; result_size = sizeof(i32)
)
```

---

## 10. Les FFI et la convention ABI

Référence rapide. Tous ces symboles sont dans `axle_runtime`, exportés `extern "C"`.

| Symbole                                        | Signature                                           | Rôle                         |
|------------------------------------------------|-----------------------------------------------------|------------------------------|
| `axle_runtime_init()`                          | `()`                                                | Init event loop + pool       |
| `axle_runtime_shutdown()`                      | `()`                                                | Cleanup (no-op v1)           |
| `__axle_async_alloc(size)`                     | `(i64) -> *mut u8`                                  | Allouer state struct         |
| `__axle_async_free(ptr, size)`                 | `(*mut u8, i64)`                                    | Libérer state struct         |
| `__axle_async_future_new(state)`               | `(*mut u8) -> *mut u8`                              | Créer AsyncFutureHandle      |
| `__axle_async_start(state, poll_fn)`           | `(*mut u8, *mut u8)`                                | Premier poll                 |
| `__axle_async_register(loop, fd, state, poll)` | `(*mut u8, i32, *mut u8, *mut u8)`                  | Enregistrer fd               |
| `__axle_async_complete_ok(fut, value)`         | `(*mut u8, *mut u8)`                                | Marquer done                 |
| `__axle_async_complete_err(fut, exc)`          | `(*mut u8, *mut u8)`                                | Marquer failed               |
| `__axle_async_is_done(fut)`                    | `(*mut u8) -> bool`                                 | Inspection                   |
| `__axle_async_is_failed(fut)`                  | `(*mut u8) -> bool`                                 | Inspection                   |
| `__axle_spawn(fn, args, asz, rsz)`             | `(*mut u8, *mut u8, i64, i64) -> *mut u8`           | Submit au pool               |
| `__axle_future_get(fut)`                       | `(*mut u8) -> *mut u8`                              | Blocking wait                |
| `__axle_future_get_timeout(fut, ms)`           | `(*mut u8, i64) -> *mut u8`                         | Wait avec timeout            |
| `__axle_future_is_done(fut)`                   | `(*mut u8) -> bool`                                 | Inspection                   |
| `__axle_future_free(fut)`                      | `(*mut u8)`                                         | Libération                   |
| `__axle_mutex_lock(mtx)`                       | `(*mut u8)`                                         | Utilisé par synchronized     |
| `__axle_mutex_unlock(mtx)`                     | `(*mut u8)`                                         | idem                         |

---

## 11. L'intégration avec les autres rapports

### 11.1. Dépendance au rapport 1 (HIR)

Cet audit **suppose** que le HIR est implémenté. Sans HIR :
- Pas de `HirFunction`, `HirExpr`, `HirStmt` propres à consommer.
- Pas de `HirType::AsyncFuture(T)` comme type first-class.
- Pas de visitor HIR pour `collect_await_points`.

**Phase recommandée** : attendre que le rapport 1 soit en Phase H (HIR introduction) avant d'attaquer cet audit. Sinon, implémenter sur l'AST directement — possible mais ~30% plus de code (pas de types résolus, pas de call_target résolue, vérifications ad-hoc).

### 11.2. Dépendance au rapport 2 (CFG + data-flow)

Le `compute_live_across_awaits` (§7.4) s'appuie sur :
- `axle_memory::cfg::Cfg`
- `axle_memory::dataflow::LivenessAnalysis`

**Fallback si pas prêt** : version naïve qui capture **tous** les locals. Sur-approximation sûre mais état struct gonflé (peut tripler la taille pour une fn avec 20 locals). Remplacer par la vraie analyse dès que les passes memory sont disponibles.

### 11.3. Dépendance au rapport 3 (stdlib précompilée)

Les `async native fn` (HTTP client, DB client, etc.) sont exposées via la convention `#[axle_native]` du rapport 3. Pattern typique :

```rust
// crates/axle_stdlib/native/http.rs
#[axle_native]
fn __axle_stdlib_http_get_async(
    url: AxleString,
    out_fd: *mut i32,
    out_future: *mut *mut u8,
) -> bool {
    // Ouvre un socket O_NONBLOCK, initie le SYN, retourne fd + pending future.
}
```

**Fallback si pas prêt** : `axle_runtime` peut définir les native fn async critiques directement (sans passer par la stdlib). Pas idéal mais débloquant.

### 11.4. Nouvelle passe `async_escape` dans axle_memory

À ajouter à `axle_memory/` (rapport 2, §D) :

- **Rôle** : vérifier que les variables `ref<T>` ne survivent pas à un await (sinon dangling ref pendant que la fn dort).
- **Entrée** : HirFunction avec `is_async = true`.
- **Sortie** : liste d'erreurs `RefSurvivingAwait { var, await_point }`.

```rust
// crates/axle_memory/src/async_escape/mod.rs
pub fn check_async_escape(func: &HirFunction) -> Vec<AsyncEscapeError> {
    if !func.is_async { return vec![]; }
    let awaits = collect_await_points_hir(&func.body);
    let cfg = Cfg::build_from_function(func);
    let liveness = LivenessAnalysis::run(&cfg);

    let mut errors = Vec::new();
    for await_pt in &awaits {
        let block = cfg.find_block_containing(await_pt.await_expr_id).unwrap();
        let live_out = liveness.live_out(block);
        for var_id in live_out.iter() {
            let local = func.local(*var_id);
            if matches!(local.ownership, HirOwnership::Ref(_)) {
                errors.push(AsyncEscapeError::RefSurvivingAwait {
                    var_name: local.name.clone(),
                    await_span: await_pt.span,
                    var_decl_span: local.span,
                });
            }
        }
    }
    errors
}
```

---

## 12. synchronized, mutex, channels

### 12.1. `synchronized` — codegen

Chaque `synchronized (lock_expr) { body }` génère :

```llvm
%lock_ptr = <evaluate lock_expr>
call void @__axle_mutex_lock(ptr %lock_ptr)

; Wrap le body dans un landingpad pour déverrouiller sur exception
invoke void @body_block()
    to label %normal
    unwind label %unlock_and_rethrow

normal:
    call void @__axle_mutex_unlock(ptr %lock_ptr)
    br label %continue

unlock_and_rethrow:
    %exc = landingpad { ptr, i32 } cleanup
    call void @__axle_mutex_unlock(ptr %lock_ptr)
    resume { ptr, i32 } %exc

continue:
```

### 12.2. `Mutex`, `RWLock` — FFI stdlib

Via la convention rapport 3, dans `axle_stdlib/axle/concurrent.axle` :

```axle
class Mutex {
    private handle : i64,   // opaque handle côté runtime
    native fn lock() : void;
    native fn unlock() : void;
    native fn tryLock() : boolean;
}

class RWLock {
    private handle : i64,
    native fn readLock() : void;
    native fn readUnlock() : void;
    native fn writeLock() : void;
    native fn writeUnlock() : void;
}

fn mutexNew() : Mutex { /* ... */ }
fn rwlockNew() : RWLock { /* ... */ }
```

Impl Rust dans `axle_stdlib/native/concurrent.rs` via `parking_lot::RawMutex` et `parking_lot::RawRwLock`.

### 12.3. `Channel<T>` — FFI stdlib

```axle
class Channel<T> {
    private handle : i64,
    native fn send(value : T) : void throws ChannelClosedException;
    native fn receive() : T throws ChannelClosedException;
    native fn trySend(value : T) : boolean;
    native fn tryReceive() : nullable<T>;
    native fn close() : void;
    native fn isClosed() : boolean;
    native fn size() : i64;
}

native fn channelBounded<T>(capacity : i64) : Channel<T>;
native fn channelUnbounded<T>() : Channel<T>;
```

Impl Rust : wrappers autour de `crossbeam_channel::bounded` / `unbounded`.

**Note** : les channels MVP sont des primitives **thread-safe synchrones**. Un `AsyncChannel<T>` (coordonné avec l'event loop) est prévu en v2.

---

## 13. Exceptions dans le monde async

### 13.1. Propagation via AsyncFuture

Une `async fn` qui `throw` propage l'exception via son `AsyncFuture<T>` :

```axle
async fn doIt() : string throws IOException {
    throw new IOException("boom");
}

async fn caller() : void {
    try {
        let s : string = await doIt();   // <- IOException jetée ici
    } catch (IOException e) {
        print(e.message());
    }
}
```

### 13.2. Codegen

Quand une `async fn` throw :

1. Le state courant dans `poll()` lit l'exception interne.
2. Appelle `__axle_async_complete_err(future, exception_ptr)`.
3. Retourne `POLL_ERROR` (i8 = 2).

Quand un `await` revient avec une AsyncFuture failed :

```llvm
; state N : après un await potentiellement failed
%is_failed = call i1 @__axle_async_is_failed(ptr %inner_future)
br i1 %is_failed, label %propagate, label %continue

propagate:
    %exc = call ptr @__axle_async_get_exception(ptr %inner_future)
    call void @__axle_async_complete_err(ptr %enclosing_future, ptr %exc)
    ret i8 2   ; POLL_ERROR

continue:
    ; ... suite normale ...
```

### 13.3. try/catch dans une async fn

Si le `await` est dans un `try`, le codegen branche vers le catch block au lieu de `propagate`. Cela requiert que les catch blocks soient des **states** distincts dans la SM (pas de simples basic blocks LLVM).

Exemple :

```axle
async fn safe() : string {
    try {
        return await riskyCall();
    } catch (IOException e) {
        return "fallback";
    }
}
```

Génère :

```
state_0 : try entry → initie riskyCall
state_1 : après await — si ok, aller à state_2 (return); si exception, aller à state_3 (catch)
state_2 : return la valeur — complete_ok — POLL_READY
state_3 : catch body — return "fallback" — complete_ok — POLL_READY
```

---

## 14. Plan de migration en 12 phases

### Phase 1 — Règles sémantiques (1 semaine, risque nul)

- [ ] Ajouter `SemanticError::{SpawnOnAsyncFn, AwaitOutsideAsync, AwaitOnFuture, GetOnAsyncFuture, AsyncFnInSyncContext}` (§5.5).
- [ ] Créer `sema/pass3_typecheck/expr/await_expr.rs` avec `check_await_expression` (§5.2).
- [ ] Créer `sema/pass3_typecheck/expr/spawn_expr.rs` avec `check_spawn_expression` (§5.3).
- [ ] Modifier `function_call.rs` pour E0244 et E0245 (§5.4).
- [ ] Créer les 5 samples `compile_fail/async/E0240` à `E0245` (§5.6).
- [ ] Déplacer le sample `async_await.axle` actuel vers `compile_fail` et créer un nouveau compile_pass sain (§5.7).

**Critère de fin** : les 5 samples compile_fail produisent les bonnes erreurs; le compile_pass passe.

### Phase 2 — Wrapping AsyncFuture<T> (3 jours)

- [ ] Ajouter `declared_return_type` et `exposed_return_type` à `HirFunctionMeta` (§6.1).
- [ ] Modifier Pass 2 pour calculer les deux types (§6.2).
- [ ] `return` type-check contre `declared_return_type` (§6.3).
- [ ] Appels de callee async utilisent `exposed_return_type` (§6.4).

**Critère de fin** : une `async fn foo() : string { return "x"; }` est bien typée, et `let f = foo();` donne `f : AsyncFuture<string>`.

### Phase 3 — HirType::StateMachine (2 jours)

- [ ] Ajouter variant `HirType::StateMachine { states_count, fields, source_fn }` (§6.3 spec).
- [ ] Visitor HIR supporte le nouveau variant.

### Phase 4 — collect_await_points (3 jours)

- [ ] Créer `axle_codegen/src/async_lowering/collect_awaits.rs` (§7.3).
- [ ] Tests unitaires : fonction async avec 0, 1, 3, 10 awaits.

### Phase 5 — liveness analysis (1 semaine)

- [ ] Créer `axle_codegen/src/async_lowering/liveness.rs` (§7.4).
- [ ] Dépend du CFG de `axle_memory`. Si pas prêt : fallback naïf (capturer tous les locals).
- [ ] Tests : vérifier que les vars live-across-awaits sont bien identifiées.

### Phase 6 — state struct (3 jours)

- [ ] Créer `axle_codegen/src/async_lowering/state_struct.rs` (§7.5).
- [ ] Tests : vérifier la structure LLVM générée.

### Phase 7 — poll function — la grosse phase (2 semaines)

- [ ] Créer `axle_codegen/src/async_lowering/poll_function.rs` (§7.6, §7.7).
- [ ] `split_body_by_awaits` — découpage linéaire.
- [ ] `emit_segment_body` — codegen du corps entre awaits, avec stores/loads state.
- [ ] `emit_read_await_result` — lecture du résultat au début d'un state.
- [ ] `emit_await_transition` — appel native async + register + ret PENDING.
- [ ] `emit_final_completion` — complete_ok + ret READY.
- [ ] Tests : une async fn simple à 1 await, puis 2 awaits, puis dans une boucle.

### Phase 8 — entry function (3 jours)

- [ ] Créer `axle_codegen/src/async_lowering/entry_function.rs` (§7.8).
- [ ] Tests : l'appel de la fn async alloue, initialise, retourne AsyncFuture.

### Phase 9 — runtime event loop (1.5 semaines)

- [ ] Créer `axle_runtime/src/event_loop/` (§8.2, §8.3, §8.4).
- [ ] Ajouter dep `mio` à `Cargo.toml`.
- [ ] Écrire les FFI `__axle_async_*` (§8.5).
- [ ] Intégrer `axle_runtime_init()` + thread dispatch (§8.7).
- [ ] Test : un programme async minimal qui fait un `await sleep(100)` termine correctement.

### Phase 10 — runtime thread pool + spawn codegen (1 semaine)

- [ ] Créer `axle_runtime/src/thread_pool/` (§9.2, §9.3).
- [ ] FFI spawn (§9.4).
- [ ] Codegen de `spawn expr` + trampoline (§9.5).
- [ ] Tests : `spawn compute(42)` run dans le pool, `.get()` retourne la valeur.

### Phase 11 — synchronized, Mutex, Channel, exceptions (2 semaines)

- [ ] Refaire `codegen_synchronized` (§12.1) avec vraie lock/unlock + landingpad.
- [ ] Stdlib Mutex/RWLock/Channel via convention rapport 3 (§12.2, §12.3).
- [ ] Exception propagation dans SM (§13).
- [ ] Pass `async_escape` dans axle_memory (§11.4).

### Phase 12 — Stdlib async native fns + benchmarks (2 semaines)

- [ ] Stdlib : ajouter les premières `async native fn` utiles (HTTP client minimal, fs read async).
- [ ] Benchmarks : 10k connexions simultanées, latence P99, throughput.
- [ ] Documentation + cleanup.

### Timeline agrégée

| Phase | Durée      | Parallélisable avec |
|-------|------------|---------------------|
| 1     | 1 semaine  | —                   |
| 2     | 3 jours    | Phase 1             |
| 3     | 2 jours    | Phases 1-2          |
| 4     | 3 jours    | Phase 3             |
| 5     | 1 semaine  | Phase 4             |
| 6     | 3 jours    | Phases 3-5          |
| 7     | 2 semaines | Phase 6             |
| 8     | 3 jours    | Phase 7             |
| 9     | 1.5 sem    | (indep de 1-8)      |
| 10    | 1 semaine  | Phase 9             |
| 11    | 2 semaines | Phases 7-10         |
| 12    | 2 semaines | Phase 11            |

**Total** : ~10 semaines (2.5 mois) pour un dev solo, ~6 semaines en parallélisant sema/runtime.

---

## 15. Critères de validation exhaustifs

### 15.1. Parser

- [ ] `async fn foo() : void { }` parsé (is_async = true)
- [ ] `async fn fetch() : string throws HttpException { }` parsé
- [ ] `await expr` → `ExpressionKind::Await(Box<Expression>)`
- [ ] `spawn expr` → `ExpressionKind::Spawn(Box<Expression>)`
- [ ] `async` dans méthode de classe OK

### 15.2. Sema — règles E0240-E0245

- [ ] E0240 : `spawn asyncFn()` rejeté
- [ ] E0241 : `await` dans fn sync rejeté
- [ ] E0243 : `await future : Future<T>` rejeté
- [ ] E0244 : `.get()` sur AsyncFuture<T> rejeté
- [ ] E0245 : appel async fn en sync sans bindage rejeté

### 15.3. Sema — typing

- [ ] Fn async : `exposed_return_type = AsyncFuture<T>`, `declared = T`
- [ ] `await expr` type = T
- [ ] `spawn call()` type = Future<T>
- [ ] `return E` dans async : E type-check contre T, pas AsyncFuture<T>

### 15.4. Codegen — state machines

- [ ] Chaque async fn génère `%FnName_State`
- [ ] State tag i32 en field 0
- [ ] Paramètres capturés, variables live capturées
- [ ] `collect_await_points` numérote correctement
- [ ] `build_poll_function` génère switch sur state_tag
- [ ] Chaque branche await re-register le fd avec next state

### 15.5. Codegen — spawn

- [ ] Trampoline généré pour chaque callee spawn
- [ ] Args sérialisés dans un blob
- [ ] `__axle_spawn` appelé avec bons params
- [ ] Result type = Future<T>

### 15.6. Runtime — event loop

- [ ] `mio::Poll` init au démarrage
- [ ] Thread `axle-event-loop` démarré
- [ ] `__axle_async_register` ajoute fd à mio
- [ ] `epoll_wait` réveille sur I/O ready
- [ ] poll() rappelé avec state correct

### 15.7. Runtime — thread pool

- [ ] `ThreadPool::new(num_cpus)` démarre
- [ ] `__axle_spawn` submit avec succès
- [ ] `__axle_future_get` bloque puis réveille
- [ ] `__axle_future_get_timeout` lève TimeoutException correctement

### 15.8. Performance (benchmarks Phase 12)

- [ ] 10 000 connexions simultanées < 50 Mo RSS
- [ ] Latence P99 < 10 ms sous charge normale
- [ ] `asyncAll([f1, f2, f3])` parallélise (≈ max, pas somme)
- [ ] 100 spawn sur 8 cores : throughput ≈ 8x séquentiel

### 15.9. Intégration

- [ ] Mix spawn + async : `spawn heavyCompute(); await fetch();` compile
- [ ] Exception dans async fn propagée via AsyncFuture
- [ ] `synchronized` dans async fn : lock/unlock survit aux awaits
- [ ] `shared var` accédée dans async fn + synchronized : pas d'erreur sema

### 15.10. Samples de test

- [ ] Hello async : `async fn main() { print("hi"); }` (un seul state, pas d'await)
- [ ] Fetch simple : GET HTTP compile et run
- [ ] Parallèle : 100 fetches en parallèle plus rapides que séquentiels
- [ ] Error handling : exception dans async fn catchée correctement
- [ ] Mix : async + spawn dans une même fn

---

## 16. Annexes

### A. Fichiers à créer (inventaire exhaustif)

| Fichier                                                        | Lignes | Phase |
|----------------------------------------------------------------|--------|-------|
| `axle_sema/src/pass3_typecheck/expr/await_expr.rs`             | ~100   | 1     |
| `axle_sema/src/pass3_typecheck/expr/spawn_expr.rs`             | ~130   | 1     |
| `tests/samples/compile_fail/async/E0240_spawn_on_async.axle`   | ~10    | 1     |
| `tests/samples/compile_fail/async/E0241_await_in_sync.axle`    | ~10    | 1     |
| `tests/samples/compile_fail/async/E0243_await_on_future.axle`  | ~10    | 1     |
| `tests/samples/compile_fail/async/E0244_get_on_asyncfuture.axle`| ~10   | 1     |
| `tests/samples/compile_fail/async/E0245_async_in_sync.axle`    | ~10    | 1     |
| `axle_codegen/src/async_lowering/mod.rs`                       | ~80    | 3-8   |
| `axle_codegen/src/async_lowering/collect_awaits.rs`            | ~100   | 4     |
| `axle_codegen/src/async_lowering/liveness.rs`                  | ~200   | 5     |
| `axle_codegen/src/async_lowering/state_struct.rs`              | ~150   | 6     |
| `axle_codegen/src/async_lowering/poll_function.rs`             | ~500   | 7     |
| `axle_codegen/src/async_lowering/entry_function.rs`            | ~120   | 8     |
| `axle_runtime/src/event_loop/mod.rs`                           | ~200   | 9     |
| `axle_runtime/src/event_loop/scheduler.rs`                     | ~100   | 9     |
| `axle_runtime/src/event_loop/async_future.rs`                  | ~80    | 9     |
| `axle_runtime/src/ffi_async.rs`                                | ~150   | 9     |
| `axle_runtime/src/thread_pool/mod.rs`                          | ~100   | 10    |
| `axle_runtime/src/thread_pool/worker.rs`                       | ~30    | 10    |
| `axle_runtime/src/thread_pool/future.rs`                       | ~100   | 10    |
| `axle_runtime/src/ffi_spawn.rs`                                | ~120   | 10    |
| `axle_runtime/src/sync/mutex.rs`                               | ~50    | 11    |
| `axle_runtime/src/sync/rwlock.rs`                              | ~50    | 11    |
| `axle_memory/src/async_escape/mod.rs`                          | ~150   | 11    |
| `axle_stdlib/axle/concurrent.axle` (refondu)                   | ~80    | 11    |
| `axle_stdlib/native/concurrent.rs` (refondu)                   | ~200   | 11    |

**Total approx** : ~2800 lignes de nouveau code, sans compter les tests.

### B. Fichiers à modifier ou supprimer

| Fichier                                        | Action                                      |
|------------------------------------------------|---------------------------------------------|
| `axle_codegen/src/ir/concurrency.rs`           | **SUPPRIMER** — remplacé par async_lowering/ et emit/expr/spawn.rs |
| `axle_runtime/src/ffi.rs` (section stubs)      | **NETTOYER** — retirer `__axle_spawn` et `__axle_future_get` stubs, déplacés dans ffi_spawn.rs |
| `axle_sema/src/analyzer/type_infer.rs:94`      | **REMPLACER** — délégation vers await_expr::check |
| `axle_hir/src/types.rs`                        | **AJOUTER** `HirType::StateMachine`         |
| `axle_hir/src/function.rs`                     | **AJOUTER** `declared_return_type` + `exposed_return_type` |
| `axle_runtime/src/lib.rs`                      | **MODIFIER** — init + shutdown implémentés  |
| `axle_runtime/Cargo.toml`                      | **AJOUTER** deps mio, once_cell, crossbeam-channel, num_cpus |
| `tests/samples/07_advanced/async_await.axle`   | **REMPLACER** par sample compile_pass sain  |

### C. Checklist de validation finale

- [ ] `grep -rn "eprintln!(\"warning:" crates/axle_codegen/src/ir/concurrency.rs` → fichier inexistant
- [ ] `grep -rn "Stub: " crates/axle_runtime/src/` → 0 résultat
- [ ] `ls crates/axle_runtime/src/event_loop/` → 3+ fichiers
- [ ] `ls crates/axle_runtime/src/thread_pool/` → 3+ fichiers
- [ ] `nm target/release/libaxle_runtime.a | grep __axle_async_` → 10+ symboles
- [ ] `nm target/release/libaxle_runtime.a | grep __axle_spawn` → symbole présent
- [ ] Sample `hello_async.axle` compile, link, run, affiche "hi"
- [ ] Les 5 samples compile_fail/async produisent les bonnes erreurs
- [ ] Benchmark 10k connexions HTTP tient en < 50 Mo RSS

### D. Glossaire

| Terme                          | Définition                                                     |
|--------------------------------|----------------------------------------------------------------|
| **State machine**              | Struct + fn poll() générées à partir d'une `async fn`         |
| **State tag**                  | Entier i32 au début de la state struct, indique le state courant |
| **Poll function**              | Fonction `i8 fn(state*, loop*)` qui avance d'un state au suivant |
| **Event loop**                 | Thread dédié qui attend dans `mio::poll()` et dispatche        |
| **Await point**                | Un `ExpressionKind::Await` dans le body d'une async fn         |
| **Live across await**          | Variable utilisée après un await — doit être capturée dans state |
| **Entry function**             | Fn publique d'une async fn : alloue state + retourne AsyncFuture |
| **Trampoline**                 | Wrapper généré pour spawn : `(arg_ptr, res_ptr) -> i32`        |
| **AsyncFutureHandle**          | Représentation runtime d'une `AsyncFuture<T>` (Rust side)      |
| **AxleFuture**                 | Représentation runtime d'une `Future<T>` (pour spawn)          |
| **PENDING / READY / ERROR**    | Les 3 valeurs de retour de poll() (0, 1, 2)                    |
| **Readiness vs completion**    | Deux modèles I/O async : epoll = readiness, IOCP = completion  |

### E. FAQ pour Claude Code

**Q** — Dans quel ordre dois-je attaquer ces phases ?

**R** — Strictement dans l'ordre §14. Phase 1 (sema) en premier car elle débloque les tests `compile_fail` sans toucher au codegen. Phase 9 (runtime event loop) peut démarrer en parallèle dès que Phase 1 est finie — elle est indépendante du codegen. Phase 7 (poll function) est le goulot d'étranglement du codegen.

**Q** — Si le HIR n'est pas prêt (rapport 1), puis-je démarrer ?

**R** — Phases 1 et 9 oui (sur AST + standalone). Phases 3-8 non — il faut le HIR au minimum pour les types, pour la résolution de call_target, et pour le visitor.

**Q** — Que faire si `axle_memory::cfg` n'existe pas ?

**R** — Fallback §7.4 : `compute_live_across_awaits` retourne simplement tous les locals de la fonction. Surcoût mémoire (state struct ~3x plus grosse) mais correct. À remplacer par la vraie analyse dès que le CFG est dispo.

**Q** — Les benchmarks 10k connexions sont obligatoires pour v1 ?

**R** — Non. Le critère minimal v1 : un programme async qui fait 1 await compile, link, run, et affiche le bon résultat. Les benchmarks de scale sont nice-to-have, à valider en Phase 12 avant le release.

**Q** — Pourquoi pas tokio directement ?

**R** — Trois raisons. (1) tokio impose son trait `Future` de Rust — la state machine générée par Axle devrait implémenter `poll(&mut self, cx: &mut Context) -> Poll<T>`, ce qui est sensiblement plus compliqué qu'un simple `i8 poll(state*, loop*)`. (2) tokio embarque un scheduler work-stealing — redondant avec notre thread pool simple pour `spawn`, et impose sa propre sémantique pour les tâches async. (3) +2 Mo sur chaque binaire user. `mio` fait juste ce qu'il faut : abstraction portable epoll/kqueue/IOCP, sans scheduler.

**Q** — Comment tester une state machine sans event loop ?

**R** — Tests unit du codegen : générer le LLVM, vérifier que la structure (states_count, fields, switch) est correcte via inspection du Module inkwell. Tests d'intégration : programme complet qui compile et run avec le runtime complet. Pas besoin de mocker l'event loop — il est léger et déjà testé par mio upstream.

---

## Conclusion

L'état actuel de l'async dans Axle est un désert : 95 lignes de stubs côté codegen, 15 lignes de stubs côté runtime, 0 ligne d'event loop, 0 règle sémantique. Rien ne fonctionne ; un programme user réaliste produit un binaire qui **segfault au premier `.get()` ou au premier `await`**.

La spec existante (10-ASYNC-AWAIT.md) est correcte mais n'a jamais été implémentée. Le design est solide :
- **State machines** pour l'I/O-bound : zero-cost concurrency, 100 000+ tâches.
- **Thread pool** pour le CPU-bound : parallélisme OS classique.
- **Séparation stricte** enforced par le typage (E0240-E0245).

Le plan de migration en 12 phases (§14) livre ~2800 lignes de code réparties sur 10 semaines, avec chaque phase indépendamment validable. Le livrable est un pipeline complet qui compile, link, et run un programme async réaliste avec `mio` comme couche noyau.

Le résultat : **Axle passe d'un langage qui promet l'async à un langage qui le livre**, avec un modèle qui tient la route à grande échelle (10k+ connexions simultanées, < 50 Mo de RSS, latence P99 < 10ms).

---

*Document produit le 17 avril 2026 — audit async/await & concurrence pour le
projet Axle. À consommer par Claude Code pour implémentation. Complémentaire
aux trois rapports précédents et à la spec `10-ASYNC-AWAIT.md` mise à jour.*
