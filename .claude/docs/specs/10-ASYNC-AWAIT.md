# 10 — ASYNC/AWAIT & CONCURRENCE (Spec unifiée)

> **Destinataire** : Agent Claude Code
> **Objectif** : Spécifier les deux modèles de concurrence d'Axle — threads (spawn) pour le CPU-bound, et async/await state-machines pour l'I/O-bound — ainsi que leur coexistence et leurs règles de compatibilité.
> **Prérequis** : Compilateur fonctionnel (HIR du rapport 1, stdlib précompilée du rapport 3).
> **Estimation** : 6-8 semaines.

---

## SOMMAIRE

1. [Philosophie — deux modèles, une frontière](#1-philosophie)
2. [Le modèle 1 : threads (spawn + Future)](#2-modèle-1--threads)
3. [Le modèle 2 : state-machines (async + AsyncFuture + await)](#3-modèle-2--state-machines)
4. [Règles sémantiques de compatibilité (E0240-E0245)](#4-règles-sémantiques)
5. [Syntaxe et parsing](#5-syntaxe-et-parsing)
6. [Types et AST](#6-types-et-ast)
7. [Transformation async fn → state machine](#7-transformation-async-fn--state-machine)
8. [Runtime : event loop basé sur mio](#8-runtime--event-loop-basé-sur-mio)
9. [Runtime : thread pool pour spawn](#9-runtime--thread-pool-pour-spawn)
10. [Synchronisation (synchronized, Mutex, RWLock)](#10-synchronisation)
11. [Channels et primitives de communication](#11-channels-et-primitives-de-communication)
12. [Modèle mémoire (shared, atomic, volatile)](#12-modèle-mémoire)
13. [FFI et intégration stdlib](#13-ffi-et-intégration-stdlib)
14. [Gestion des exceptions dans le monde async](#14-gestion-des-exceptions-dans-le-monde-async)
15. [Critères de validation](#15-critères-de-validation)
16. [Exemples complets](#16-exemples-complets)

---

## 1. Philosophie

Axle expose **deux modèles de concurrence distincts et incompatibles**. Le choix du modèle dépend du type de charge : CPU ou I/O.

### 1.1. Le tableau qu'il faut mémoriser

| Dimension                | Thread (`spawn`)                   | State-machine (`async`/`await`)         |
|--------------------------|------------------------------------|-----------------------------------------|
| **Charge ciblée**        | CPU-bound (calcul, compression)    | I/O-bound (réseau, disque, DB)          |
| **Abstraction OS**       | Thread OS via thread pool          | Aucun thread dédié, event loop partagé  |
| **Coût par tâche**       | ~200 Ko (pile OS)                  | ~100 octets (taille state struct)       |
| **Capacité typique**     | ~100 tâches simultanées            | 100 000+ tâches simultanées             |
| **Mécanisme noyau**      | `pthread_create`                    | `epoll_wait` / `kqueue` / IOCP         |
| **Syntaxe de lancement** | `spawn expr`                       | appel d'une `async fn`                  |
| **Type de retour**       | `Future<T>`                        | `AsyncFuture<T>`                        |
| **Syntaxe d'attente**    | `future.get()` (bloquant)          | `await future` (non-bloquant)           |
| **Contexte d'attente**   | n'importe où                       | uniquement dans une `async fn`          |

### 1.2. Pourquoi deux modèles

Le CPU-bound veut paralléliser un calcul sur plusieurs cœurs. Un thread OS est adapté : une tâche = un thread qui tourne jusqu'au résultat. Le coût de création est amorti sur la durée de calcul (millisecondes à secondes).

L'I/O-bound a un problème différent : on attend une réponse réseau ou disque, donc le CPU est inutilisé 99% du temps. Lancer 10 000 threads pour 10 000 requêtes HTTP gaspille 2 Go de pile pour rien. Le bon modèle est **l'inversion de contrôle** : au lieu de bloquer un thread, on inscrit le fd dans un multiplexeur noyau (`epoll`), on rend la main, et on est réveillé quand l'I/O est prête.

Axle fait les deux, proprement séparés, avec des règles statiques qui empêchent les mélanges incohérents.

### 1.3. Règle mnémotechnique

```
spawn fn()           → Thread OS      → CPU-bound     → retourne Future<T>
async fn() + await   → State machine  → I/O-bound     → retourne AsyncFuture<T>

future.get()         → Bloque le thread courant (OK dans sync ou async)
await asyncFuture    → Non-bloquant  (uniquement dans async fn)

ERREURS DE CONFUSION (statiques, détectées par axle_sema) :
await Future<T>              → E0243 : "Use future.get() instead"
.get() sur AsyncFuture<T>    → E0244 : "Use await in an async context"
spawn asyncFn()              → E0240 : "Cannot spawn an async function"
await dans fn sync           → E0241 : "await outside async function"
appel async fn en sync       → E0245 : "use await or assign to AsyncFuture<T>"
```

---

## 2. Modèle 1 : threads

### 2.1. Syntaxe `spawn`

```axle
// spawn prend une expression qui DOIT être un appel de fonction
// (function call, method call, ou lambda invoquée).

// Cas 1 : fonction nommée
fn computePrimes(n : i64) : i32 { /* CPU-bound */ }

fn main() : void {
    let f : Future<i32> = spawn computePrimes(1_000_000);
    let result : i32 = f.get();    // bloque jusqu'au résultat
}

// Cas 2 : méthode
let f : Future<string> = spawn service.fetchUser(42);

// Cas 3 : lambda invoquée
let f : Future<i32> = spawn (() => {
    let mut sum : i32 = 0;
    for (i in 0..1_000_000) { sum += i; }
    return sum;
})();

// Cas 4 : timeout sur get()
let f : Future<string> = spawn fetchFromDB(userId);
let data : string = f.get(5000);   // throws TimeoutException si > 5s
```

### 2.2. Type `Future<T>`

```axle
class Future<T> {
    // === Attente bloquante ===
    // Bloque le thread courant jusqu'à ce que la tâche termine.
    // Si la tâche a thrown, l'exception est re-thrown ici.
    native fn get() : T throws ExecutionException;

    // Attente bloquante avec timeout en millisecondes.
    // Lève TimeoutException si le délai est écoulé sans résultat.
    native fn get(timeoutMs : i64) : T throws TimeoutException, ExecutionException;

    // === Inspection non-bloquante ===
    // Retourne true si la tâche est terminée (avec succès ou erreur).
    native fn isDone() : boolean;

    // Retourne true si la tâche s'est terminée par une exception.
    // Précondition : isDone() == true.
    native fn isFailed() : boolean;

    // === Annulation ===
    // Tente d'annuler la tâche si elle n'a pas commencé.
    // Retourne true si l'annulation a réussi (tâche retirée de la queue du pool).
    // Retourne false si la tâche a déjà commencé ou terminé.
    // Après cancel() == true, get() lève CancellationException.
    native fn cancel() : boolean;

    // === Composition ===
    // Chaîne une fonction de transformation sur le résultat.
    // callback est exécuté dans le thread pool quand la Future est done.
    // Retourne immédiatement une nouvelle Future<U>.
    //
    // Exemple :
    //   Future<i32> f = spawn compute();
    //   Future<string> g = f.then((i : i32) => "result: " + toString(i));
    //   let msg : string = g.get();   // bloque jusqu'à ce que compute() puis then() terminent
    native fn then<U>(callback : fn(T) : U) : Future<U>;

    // Chaîne un handler d'exception. Si la Future a réussi, handler est ignoré
    // et la nouvelle Future<T> contient la valeur originale. Si la Future a
    // thrown, handler reçoit l'exception et doit fournir une valeur de repli.
    //
    // Exemple :
    //   Future<string> f = spawn fetchUrl("https://example.com");
    //   Future<string> safe = f.catchErr((e : Exception) => "fallback");
    //   let content : string = safe.get();
    native fn catchErr(handler : fn(Exception) : T) : Future<T>;
}
```

### 2.3. Utilitaires statiques

L'API statique suit la convention `Future.all(...)` / `Future.any(...)`, exposée
par le module `std/concurrent` comme méthodes **statiques** de la classe `Future`.
Le mapping FFI suit le rapport 3 (stdlib) : `Future.all` →
`__axle_stdlib_concurrent_Future_all`.

```axle
// Dans std/concurrent

class Future<T> {
    // ... méthodes d'instance ci-dessus ...

    // === Statiques ===
    // Attend que TOUTES les futures soient done. Retourne la liste des résultats
    // dans l'ordre d'entrée. Si une des futures throw, la Future retournée
    // propage cette exception (et n'attend pas forcément les autres).
    //
    // Exemple :
    //   let futures : array<Future<string>> = [
    //       spawn fetchUser(1),
    //       spawn fetchUser(2),
    //       spawn fetchUser(3),
    //   ];
    //   let results : array<string> = Future.all(futures).get();
    static native fn all<T>(futures : array<Future<T>>) : Future<array<T>>;

    // Attend la première future qui termine (succès ou erreur).
    // Les autres futures continuent en arrière-plan (pas d'annulation implicite).
    // Pour annuler les autres, utiliser .cancel() explicitement.
    static native fn any<T>(futures : array<Future<T>>) : Future<T>;
}
```

**Note** : les factory functions libres `futureAll()` / `futureAny()` que l'on
aurait pu imaginer ne sont PAS exposées. L'API officielle est 100 % static
methods sur `Future` (ergonomie + cohérence avec `AsyncFutures.all()` pour le
modèle async — voir §3.3).

### 2.4. Classe `Thread` — thread OS dédié

Pour les tâches longues (boucles infinies, workers), un thread pool est inadapté — on veut un thread OS dédié qu'on peut nommer, surveiller, arrêter.

```axle
class Thread {
    native fn name() : string;
    native fn start(body : fn() : void) : void throws ThreadException;
    native fn join() : void;
    native fn join(timeoutMs : i64) : boolean;   // false si timeout
    native fn isAlive() : boolean;

    // Static
    native fn currentId() : i64;
    native fn sleep(millis : i64) : void;
    native fn yieldNow() : void;
}
```

### 2.5. Différence `spawn` vs `Thread`

| Dimension          | `spawn expr`                            | `new Thread()` + `.start()`            |
|--------------------|-----------------------------------------|----------------------------------------|
| Création           | Thread pool (réutilisation)             | Thread OS dédié                        |
| Usage              | Tâche courte, résultat unique           | Tâche longue, boucle continue          |
| Coût               | ~microseconde (thread réutilisé)        | ~milliseconde (création OS)            |
| Résultat           | `Future<T>` avec valeur                 | Pas de résultat direct (utiliser Channel) |
| Nombre optimal     | Illimité (queued si saturé)             | ~1 par cœur pour les tâches CPU        |

---

## 3. Modèle 2 : state-machines

### 3.1. Syntaxe `async` + `await`

```axle
// async est un modificateur de déclaration, placé avant le return type.
async fn fetchUrl(url : string) : string throws IOException {
    // await peut apparaître n'importe où dans une fn async
    let response : Response = await http.get(url);
    return response.body();
}

// await peut apparaître dans des expressions, conditions, boucles :
async fn example() : void {
    let data : string = await fetch("url1");                    // simple
    let processed : string = process(await fetch("url2"));       // composé
    if (await checkAuth(token)) { /* ... */ }                    // condition
    for (url in urls) {
        let content : string = await http.get(url);              // boucle
        results.add(content);
    }
    await db.save(user);                                          // sans résultat
}
```

### 3.2. Type `AsyncFuture<T>`

```axle
class AsyncFuture<T> {
    // Pas de .get() — ce serait bloquant, ce qui casse le modèle.
    // Pour obtenir la valeur, on await dans une fn async.

    // Inspection non-bloquante (rarement utilisé)
    native fn isDone() : boolean;
    native fn isFailed() : boolean;
}
```

**L'absence de `.get()` est délibérée** : elle interdit par typage de bloquer un thread sur un `AsyncFuture<T>`, ce qui casserait le modèle event-loop. Pour attendre un `AsyncFuture<T>`, il faut être dans une `async fn` et utiliser `await`.

### 3.3. Composition parallèle

```axle
// Lancer 3 fetches en parallèle (les 3 démarrent immédiatement)
async fn aggregateData() : string {
    let f1 : AsyncFuture<string> = fetchUrl("url1");
    let f2 : AsyncFuture<string> = fetchUrl("url2");
    let f3 : AsyncFuture<string> = fetchUrl("url3");

    // Attendre tous simultanément — l'event loop les multiplex sur un même thread
    let results : array<string> = await AsyncFutures.all([f1, f2, f3]);
    return combine(results);
}

// Attendre le premier qui termine
async fn firstResponder() : string {
    let f1 : AsyncFuture<string> = api1.get();
    let f2 : AsyncFuture<string> = api2.get();
    return await AsyncFutures.any([f1, f2]);
}
```

L'API suit la même convention que `Future.all` / `Future.any` (§2.3) pour la
cohérence : les utilitaires sont des **static methods** d'une classe utilitaire.
Dans le monde async, c'est `AsyncFutures` (pluriel, pour éviter le shadow du
type `AsyncFuture<T>`) :

```axle
// Dans std/concurrent
class AsyncFutures {
    // Attend TOUS les AsyncFuture. Retourne la liste des résultats.
    // Se réveille (via event loop) quand le DERNIER termine.
    static native fn all<T>(futures : array<AsyncFuture<T>>) : AsyncFuture<array<T>>;

    // Attend le PREMIER AsyncFuture qui termine (succès ou erreur).
    static native fn any<T>(futures : array<AsyncFuture<T>>) : AsyncFuture<T>;
}
```

Mapping FFI : `AsyncFutures.all` → `__axle_stdlib_concurrent_AsyncFutures_all`
(cf. convention du rapport 3 §7).

### 3.4. Mix des deux modèles

```axle
async fn handleRequest(req : Request) : Response {
    // I/O — non-bloquant, state machine
    let rawData : string = await fetchExternalData(req.source);

    // CPU — parallèle, thread pool
    let analysisFuture : Future<Analysis> = spawn runHeavyAnalysis(rawData);

    // I/O pendant que le thread CPU tourne
    let meta : Metadata = await db.fetchMeta(req.id);

    // Attend le thread CPU (bloque CE thread async, mais l'event loop continue
    // à servir les autres tâches sur les autres threads)
    let result : Analysis = analysisFuture.get();

    return buildResponse(result, meta);
}
```

---

## 4. Règles sémantiques de compatibilité (E0240-E0245)

Ces règles sont **enforced par `axle_sema`** au type-checking (Pass 3). Toute violation est une erreur de compilation, pas un warning.

### 4.1. Tableau exhaustif

| Code  | Condition détectée                                    | Message                                          | Hint                                               |
|-------|-------------------------------------------------------|--------------------------------------------------|----------------------------------------------------|
| E0240 | `spawn X()` où `X` est `async fn`                     | Cannot spawn an async function                   | Call `X()` directly to get an AsyncFuture, then await it |
| E0241 | `await X()` dans une fn qui n'est pas `async`         | `await` outside async function                   | Declare the enclosing function as `async fn`       |
| E0242 | `async fn` appelée sans await ET résultat ignoré      | async function called without await or binding   | Use `await` or assign to `AsyncFuture<T>`          |
| E0243 | `await E` où `typeof(E) == Future<T>` (pas AsyncFuture)| `await` on Future<T> (produced by spawn)         | Use `future.get()` instead of `await`              |
| E0244 | `E.get()` où `typeof(E) == AsyncFuture<T>`            | `.get()` on AsyncFuture<T>                       | Use `await` in an async context                    |
| E0245 | Appel d'une `async fn` dans une fn sync ET le résultat n'est pas assigné à `AsyncFuture<T>` | async function called in sync context | Assign the result to `AsyncFuture<T>` and consume via .isDone() polling, or make the caller async |

### 4.2. Pseudocode de check — `check_await_expression`

```rust
// sema/pass3_typecheck/expr/await_expr.rs
pub fn check_await_expression(
    ctx: &mut SemaCtx,
    inner: &AstExpr,
    span: Span,
) -> HirExpr {
    // Règle E0241 : await requiert un contexte async.
    if !ctx.current_function_is_async() {
        ctx.err(SemanticError::AwaitOutsideAsync { span });
        return HirExpr::error(span);
    }

    let hir_inner = check_expression(ctx, inner);

    // Règle E0243 : await doit porter sur un AsyncFuture, pas un Future.
    match &hir_inner.ty {
        HirType::AsyncFuture(inner_ty) => {
            // Cas normal : type de await = T
            HirExpr {
                id: ctx.alloc_node_id(),
                span,
                ty: (**inner_ty).clone(),
                kind: HirExprKind::Await(Box::new(hir_inner)),
            }
        }
        HirType::Future(_) => {
            ctx.err(SemanticError::AwaitOnFuture {
                span,
                hint: "use `future.get()` instead of `await` for spawn results",
            });
            HirExpr::error(span)
        }
        other => {
            ctx.err(SemanticError::AwaitOnNonFuture {
                found: type_display(other),
                span,
            });
            HirExpr::error(span)
        }
    }
}
```

### 4.3. Pseudocode de check — `check_spawn_expression`

```rust
// sema/pass3_typecheck/expr/spawn_expr.rs
pub fn check_spawn_expression(
    ctx: &mut SemaCtx,
    inner: &AstExpr,
    span: Span,
) -> HirExpr {
    // `spawn` doit porter sur un appel (function, method, lambda-invocation).
    let (callee_info, args) = match extract_call_shape(inner) {
        Some(pair) => pair,
        None => {
            ctx.err(SemanticError::SpawnNotACall { span });
            return HirExpr::error(span);
        }
    };

    // Règle E0240 : la fonction appelée ne doit pas être async.
    if callee_info.is_async {
        ctx.err(SemanticError::SpawnOnAsyncFn {
            span,
            hint: "call the async function directly to get an AsyncFuture",
        });
        return HirExpr::error(span);
    }

    // Type de retour = Future<T> où T = type de retour de la fonction appelée.
    let inner_ret = callee_info.return_type.clone();
    HirExpr {
        id: ctx.alloc_node_id(),
        span,
        ty: HirType::Future(Box::new(inner_ret)),
        kind: HirExprKind::Spawn { callee: callee_info.hir_target, args },
    }
}
```

### 4.4. Pseudocode — détection du E0245

Appel implicite d'une `async fn` sans `await` et sans assignation :

```rust
// sema/pass3_typecheck/expr/function_call.rs, APRES résolution du callee
fn check_implicit_async_call(
    ctx: &mut SemaCtx,
    callee_info: &CalleeInfo,
    call_span: Span,
    call_context: CallContext,  // info : est-ce le RHS d'une assign ? un discard ?
) {
    if !callee_info.is_async { return; }

    // Dans une fn sync, appeler une async fn est OK à une condition :
    // le résultat est explicitement bindé à un AsyncFuture<T>.
    let enclosing_is_async = ctx.current_function_is_async();
    match (enclosing_is_async, call_context) {
        // async fn caller : appel d'une autre async fn est toujours OK
        (true, _) => {}
        // sync fn caller, assigné à AsyncFuture<T> : OK (cas rare mais valide)
        (false, CallContext::AssignedTo(HirType::AsyncFuture(_))) => {}
        // sync fn caller, résultat utilisé ou ignoré : E0245
        (false, _) => {
            ctx.err(SemanticError::AsyncFnInSyncContext {
                fn_name: callee_info.name.clone(),
                span: call_span,
                hint: "make the enclosing function `async` and use `await`, \
                       or assign the result to `AsyncFuture<T>`",
            });
        }
    }
}
```

### 4.5. Tests de non-régression

Les samples suivants DOIVENT échouer avec le bon code d'erreur :

```axle
// samples/compile_fail/async/E0240_spawn_on_async.axle
async fn fetchData() : string { return "x"; }
fn main() : void {
    spawn fetchData();  // expected: E0240
}
```

```axle
// samples/compile_fail/async/E0241_await_in_sync.axle
fn main() : void {
    let x : i32 = await somethingAsync();  // expected: E0241
}
```

```axle
// samples/compile_fail/async/E0243_await_on_future.axle
fn compute() : i32 { return 42; }
async fn main() : void {
    let f : Future<i32> = spawn compute();
    let x : i32 = await f;   // expected: E0243
}
```

```axle
// samples/compile_fail/async/E0244_get_on_asyncfuture.axle
async fn fetch() : string { return "x"; }
fn main() : void {
    let f : AsyncFuture<string> = fetch();
    let s : string = f.get();   // expected: E0244
}
```

```axle
// samples/compile_fail/async/E0245_async_in_sync.axle
async fn fetch() : string { return "x"; }
fn main() : void {
    let s : string = fetch();   // expected: E0245 — fetch() retourne AsyncFuture<string>, pas string
}
```

---

## 5. Syntaxe et parsing

### 5.1. Lexer — tokens déjà présents

```rust
// crates/axle_lexer — DÉJÀ IMPLÉMENTÉ
#[token("async")] Async,
#[token("await")] Await,
#[token("spawn")] Spawn,
```

### 5.2. Parser — `async` comme modificateur

```axle
// Forme 1 : fonction libre
async fn fetchUrl(url : string) : string { ... }

// Forme 2 : méthode de classe
class Service {
    async fn handleRequest(req : Request) : Response { ... }
}

// Forme 3 : async block (MVP : non supporté)
// async { ... }  — laisser pour plus tard
```

### 5.3. Parser — `await` comme expression préfixe

Le token `await` est parsé dans `parse_prefix` avec une précédence juste en dessous de `!` et `-` :

```rust
// parser/expressions/prefix.rs
Token::Await => {
    let start = self.current_span();
    self.advance();
    let inner = self.parse_expression(bp::AWAIT)?;
    let span = start.merge(self.current_span());
    Ok(make_expr(ExpressionKind::Await(Box::new(inner)), span))
}
```

Précédence : `await x.foo()` = `await (x.foo())`, pas `(await x).foo()`. La postfix (method call, field access, index) **lie plus fort** que `await`.

### 5.4. Parser — `spawn` comme expression préfixe

```rust
// parser/expressions/prefix.rs
Token::Spawn => {
    let start = self.current_span();
    self.advance();
    let inner = self.parse_expression(bp::SPAWN)?;
    let span = start.merge(self.current_span());
    Ok(make_expr(ExpressionKind::Spawn(Box::new(inner)), span))
}
```

Le parser **ne valide pas** que `inner` est un appel de fonction. C'est le sema qui émet l'erreur si `spawn 42` (§4.3).

---

## 6. Types et AST

### 6.1. Modifications AST

```rust
// crates/axle_ast/src/declaration.rs
pub struct FunctionDecl {
    pub is_async: bool,    // DÉJÀ PRÉSENT
    // ... autres champs ...
}

// crates/axle_ast/src/expression.rs
pub enum ExpressionKind {
    Spawn(Box<Expression>),          // DÉJÀ PRÉSENT
    Await(Box<Expression>),          // PRÉSENT mais sous forme Await { future, .. } — à simplifier
    AsyncBlock(Block),               // MVP : hors scope
    // ... autres variants ...
}
```

### 6.2. Modifications AxleType

```rust
// crates/axle_ast/src/types.rs
pub enum AxleType {
    Future(Box<AxleType>),            // DÉJÀ PRÉSENT
    AsyncFuture(Box<AxleType>),       // DÉJÀ PRÉSENT
    // ... autres variants ...
}
```

### 6.3. HirType correspondant (rapport 1)

```rust
// crates/axle_hir/src/types.rs
pub enum HirType {
    Future(Box<HirType>),             // spawn result
    AsyncFuture(Box<HirType>),        // async fn result

    // NOUVEAU : représentation interne d'une state machine.
    // Utilisée en codegen, jamais exposée en typage user.
    StateMachine {
        states_count: u32,
        fields: Vec<HirStateField>,
        source_fn: HirFunctionId,     // référence à la fn async dont cette SM est générée
    },
    // ...
}

pub struct HirStateField {
    pub name: String,
    pub ty: Box<HirType>,
    pub origin: HirStateFieldOrigin,
}

pub enum HirStateFieldOrigin {
    /// Paramètre capturé de la fn async
    Parameter { param_index: u32 },
    /// Variable locale qui survit à un await
    Local { local_id: HirLocalId },
    /// Résultat d'un await, stocké pour le state suivant
    AwaitResult { await_index: u32 },
    /// Meta : numéro d'état courant
    StateTag,
}
```

### 6.4. Wrapping du type de retour par le sema

Au Pass 2 (declaration collection), pour chaque `async fn`, le sema **wrap** le type de retour :

```rust
// sema/pass2_declare/functions.rs
fn register_function_declaration(ctx: &mut SemaCtx, decl: &FunctionDecl) {
    let declared_ret = resolve_type(&decl.return_type);
    let exposed_ret = if decl.is_async {
        HirType::AsyncFuture(Box::new(declared_ret.clone()))
    } else {
        declared_ret.clone()
    };
    ctx.symbols.register_function(HirFunctionMeta {
        name: decl.name.clone(),
        is_async: decl.is_async,
        declared_return_type: declared_ret,   // ce que l'user a écrit (T)
        exposed_return_type: exposed_ret,      // ce que les callers voient (AsyncFuture<T>)
        // ...
    });
}
```

**Règle** : dans le body de la fonction async, un `return expr` type-check `expr` contre `declared_return_type` (T). À l'extérieur, l'appel `fetchData(...)` a pour type `exposed_return_type` (AsyncFuture<T>).

---

## 7. Transformation `async fn` → state machine

C'est le cœur de la compilation async. Une `async fn` source devient une **struct LLVM** + une **fonction `poll`** qui avance d'un état au suivant sans bloquer.

### 7.1. Algorithme général

Exécuté au lowering HIR → LLVM dans `axle_codegen`, après typage :

```
Pour chaque HirFunction avec is_async == true :
    1. collect_await_points(func.body)        → liste ordonnée des await
    2. compute_live_across_awaits(func, awaits) → variables qui survivent à un await
    3. build_state_struct(func, captured_vars)  → %FnName_State = type { i32, T1, T2, ... }
    4. build_poll_function(func, state_struct, awaits)
       → define i8 @FnName_poll(%State*, %EventLoop*) { switch ... }
    5. build_entry_function(func, state_struct, poll_fn)
       → declare la fn async publique qui alloue la state + retourne AsyncFuture<T>
```

### 7.2. `collect_await_points`

Walker HIR qui traverse le body et numérote chaque `HirExprKind::Await` dans l'ordre d'exécution linéaire :

```rust
// codegen/src/async_lowering/collect_awaits.rs
pub fn collect_await_points(body: &HirBlock) -> Vec<AwaitPoint> {
    let mut collector = AwaitCollector { points: Vec::new(), counter: 0 };
    collector.visit_block(body);
    collector.points
}

pub struct AwaitPoint {
    pub index: u32,            // 0, 1, 2, ... (ordre linéaire dans le body)
    pub inner_expr_id: HirNodeId,
    pub result_type: HirType,  // T (type de T dans AsyncFuture<T>)
    pub span: Span,
}

impl HirVisit for AwaitCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Await(inner) = &expr.kind {
            self.points.push(AwaitPoint {
                index: self.counter,
                inner_expr_id: inner.id,
                result_type: expr.ty.clone(),
                span: expr.span,
            });
            self.counter += 1;
        }
        // descendre dans les sous-expressions (le body d'un await peut contenir un autre await)
        walk_expr(self, expr);
    }
}
```

### 7.3. `compute_live_across_awaits` — escape analysis locale

Une variable définie avant un `await` et utilisée après doit être **stockée dans la state struct**, sinon elle serait perdue quand la fonction rend la main à l'event loop.

```rust
// codegen/src/async_lowering/liveness.rs
pub fn compute_live_across_awaits(
    func: &HirFunction,
    awaits: &[AwaitPoint],
) -> Vec<HirLocalId> {
    // Phase 1 : construire un CFG du body (on peut réutiliser axle_sema HIR walker).
    let cfg = build_cfg(&func.body);

    // Phase 2 : pour chaque await point, trouver le block qui le contient.
    let await_blocks: HashMap<u32, BlockId> =
        awaits.iter().map(|a| (a.index, cfg.find_block_containing(a.inner_expr_id))).collect();

    // Phase 3 : liveness analysis sur le CFG. Une variable est "live-out" d'un block
    //           si elle est lue avant définition dans un successeur.
    let liveness = LivenessAnalysis::run(&cfg);

    // Phase 4 : pour chaque await, récupérer les variables live-out du block contenant
    //           l'await ET définies avant.
    let mut captured = HashSet::new();
    for (await_idx, block_id) in &await_blocks {
        let live_out = liveness.live_out(*block_id);
        let defined_before = cfg.vars_defined_before(*block_id);
        for var in live_out.intersection(&defined_before) {
            captured.insert(*var);
        }
    }

    // On ajoute aussi TOUS les paramètres de fonction (toujours capturés).
    for param in &func.params {
        captured.insert(param.local_id);
    }

    captured.into_iter().collect()
}
```

### 7.4. `build_state_struct`

```rust
// codegen/src/async_lowering/state_struct.rs
pub fn build_state_struct<'ctx>(
    ctx: &CgCtx<'ctx>,
    func: &HirFunction,
    captured_vars: &[HirLocalId],
    awaits: &[AwaitPoint],
) -> StructType<'ctx> {
    let mut fields: Vec<BasicTypeEnum> = Vec::new();

    // Field 0 : le state tag (i32).
    fields.push(ctx.context.i32_type().into());

    // Fields 1..P : les variables capturées.
    for var in captured_vars {
        let ty = func.locals[*var].ty.clone();
        fields.push(ctx.types.map_hir_type(&ty)?);
    }

    // Fields P+1..P+A : les résultats d'await (si la variable recevant await est elle-même
    // capturée, cet emplacement est redondant avec le précédent — l'optim LLVM DCE le gomme).
    for await_pt in awaits {
        fields.push(ctx.types.map_hir_type(&await_pt.result_type)?);
    }

    // Nom : mangle la fonction.
    let name = format!("{}_State", mangle_function_name(&func.name));
    ctx.context.opaque_struct_type(&name).set_body(&fields, false)
}
```

### 7.5. `build_poll_function`

La transformation cœur. Une `async fn` dont le body est :

```axle
async fn processRequest(req : Request) : string throws DbException {
    let userId : string = await auth.validate(req.token);
    let user : User = await db.fetchUser(userId);
    let result : string = await compute(user);
    return result;
}
```

devient :

```llvm
%ProcessRequest_State = type {
    i32,       ; state tag (0=init, 1=after_await_0, 2=after_await_1, 3=after_await_2, 4=done, 5=error)
    %Request*, ; req (paramètre capturé)
    %String,   ; userId (live across await 1)
    %User*,    ; user  (live across await 2)
    %String,   ; result (local, pas vraiment utile dans la state mais inclus par simplicité)
    i8         ; error flag + ptr vers l'exception si state == 5
}

define i8 @ProcessRequest_poll(%ProcessRequest_State* %self, %EventLoop* %loop) {
entry:
    %state_ptr = getelementptr inbounds %ProcessRequest_State, ptr %self, i32 0, i32 0
    %state = load i32, ptr %state_ptr

    switch i32 %state, label %state_invalid [
        i32 0, label %state_0
        i32 1, label %state_1
        i32 2, label %state_2
        i32 3, label %state_3
    ]

state_0:
    ; === Initier await 0 : auth.validate(req.token) ===
    %req_ptr = getelementptr inbounds %ProcessRequest_State, ptr %self, i32 0, i32 1
    %req = load %Request*, ptr %req_ptr
    %token = call %String @__axle_stdlib_http_Request_token(%Request* %req)
    ; Appel non-bloquant qui retourne (fd, pending_future_ptr) via out-params :
    %fd_out = alloca i32
    %fut_out = alloca ptr
    call void @__axle_stdlib_auth_validate_async(%String %token, ptr %fd_out, ptr %fut_out)
    %fd = load i32, ptr %fd_out
    ; Enregistrer dans l'event loop : réveille-moi avec state=1 quand fd est lisible
    store i32 1, ptr %state_ptr
    call void @__axle_async_register(%EventLoop* %loop, i32 %fd, ptr %self, ptr @ProcessRequest_poll)
    ret i8 0   ; PENDING

state_1:
    ; === Récupérer résultat await 0, initier await 1 ===
    ; (On arrive ici quand le fd est lisible. L'I/O a réussi, lire la réponse.)
    %auth_result = call %String @__axle_async_result_string(ptr %self)  ; lit depuis la SM
    %userId_ptr = getelementptr inbounds %ProcessRequest_State, ptr %self, i32 0, i32 2
    store %String %auth_result, ptr %userId_ptr

    ; Initier await 1 : db.fetchUser(userId)
    %userId_loaded = load %String, ptr %userId_ptr
    %fd1_out = alloca i32
    %fut1_out = alloca ptr
    call void @__axle_stdlib_db_fetchUser_async(%String %userId_loaded, ptr %fd1_out, ptr %fut1_out)
    %fd1 = load i32, ptr %fd1_out
    store i32 2, ptr %state_ptr
    call void @__axle_async_register(%EventLoop* %loop, i32 %fd1, ptr %self, ptr @ProcessRequest_poll)
    ret i8 0   ; PENDING

state_2:
    ; === Récupérer user, initier compute(user) ===
    %user = call %User* @__axle_async_result_ptr(ptr %self)
    %user_ptr = getelementptr inbounds %ProcessRequest_State, ptr %self, i32 0, i32 3
    store %User* %user, ptr %user_ptr

    ; compute(user) — c'est un await SUR UN FD aussi (l'action est async)
    %user_loaded = load %User*, ptr %user_ptr
    %fd2_out = alloca i32
    %fut2_out = alloca ptr
    call void @__axle_compute_async(%User* %user_loaded, ptr %fd2_out, ptr %fut2_out)
    %fd2 = load i32, ptr %fd2_out
    store i32 3, ptr %state_ptr
    call void @__axle_async_register(%EventLoop* %loop, i32 %fd2, ptr %self, ptr @ProcessRequest_poll)
    ret i8 0   ; PENDING

state_3:
    ; === Finalisation — récupérer compute result et signaler READY ===
    %final = call %String @__axle_async_result_string(ptr %self)
    %result_ptr = getelementptr inbounds %ProcessRequest_State, ptr %self, i32 0, i32 4
    store %String %final, ptr %result_ptr

    ; Remplir l'AsyncFuture<string> attachée à cette SM
    call void @__axle_async_complete_ok(ptr %self, %String %final)
    store i32 4, ptr %state_ptr   ; état "done"
    ret i8 1   ; READY

state_invalid:
    unreachable
}
```

### 7.6. `build_entry_function`

L'entry function est ce que les callers voient quand ils écrivent `fetchUrl("x")`. Elle alloue la state, démarre la machine, retourne l'`AsyncFuture<T>`.

```llvm
define ptr @fetchUrl(%String %url) {
    ; 1. Allouer la state machine
    %state_size = i64 mul (sizeof %FetchUrl_State), 1
    %state = call ptr @__axle_async_alloc(i64 %state_size)

    ; 2. Initialiser : state tag = 0, copier les paramètres
    %state_tag = getelementptr %FetchUrl_State, ptr %state, i32 0, i32 0
    store i32 0, ptr %state_tag
    %url_slot = getelementptr %FetchUrl_State, ptr %state, i32 0, i32 1
    store %String %url, ptr %url_slot

    ; 3. Créer l'AsyncFuture<T> attaché à la state machine
    %future = call ptr @__axle_async_future_new(ptr %state)

    ; 4. Soumettre au runtime : l'event loop appellera poll() une première fois
    call void @__axle_async_start(ptr %state, ptr @FetchUrl_poll)

    ret ptr %future
}
```

### 7.7. Gestion des exceptions dans la SM

Si une `native fn async` échoue (retourne `false` avec un `AxleException` rempli), le poll :

1. Lit l'exception depuis la SM (field réservé).
2. Saute au block `error_propagate`.
3. Marque la `AsyncFuture<T>` comme failed avec l'exception.
4. Retourne `i8 2` (ERROR — statut distinct de PENDING et READY).

Si la fonction a un `try/catch`, le switch du poll contient des states supplémentaires qui représentent les branches de catch. C'est une extension du CFG standard.

### 7.8. Interaction avec ownership / memory (rapport 2)

Les variables capturées dans la state struct doivent respecter l'ownership Axle :

- Variables `own<T>` : transférées dans la state struct (la SM devient propriétaire).
- Variables `ref<T>` : **erreur de compilation** si leur lifetime ne survit pas à tous les awaits.
- Variables `shared<T>` : copiées dans la state struct (refcount bump).
- Variables primitives : copiées par valeur.

Cette vérification est faite par `axle_sema::hir_builder::async_escape (future HirVisit)` (une nouvelle passe à ajouter, cf. §audit §11.4).

---

## 8. Runtime : event loop basé sur mio

### 8.1. Choix d'implémentation : mio

**Décision architecturale** : l'event loop s'appuie sur le crate `mio` (~400 Ko, portable Linux/macOS/BSD/Windows). On n'écrit **pas** d'abstraction directe sur epoll/kqueue/IOCP — ce serait 1500 lignes de `unsafe` à porter et maintenir. `mio` est la couche bas-niveau sous tokio, sans scheduler, parfaite pour exposer un event loop custom.

**Ce qu'on écrit** : le scheduler minimal qui pilote mio et appelle les `poll` fn des state machines.

### 8.2. Architecture du runtime

```
┌──────────────────────────────────────────────────────────────────┐
│ crates/axle_runtime/src/                                         │
│                                                                  │
│  event_loop/                                                     │
│  ├── mod.rs           EventLoop (struct principale)              │
│  ├── scheduler.rs     dispatch loop                              │
│  ├── task.rs          PendingTask { state_ptr, poll_fn }         │
│  └── registry.rs      mapping Token(fd) → Task                   │
│                                                                  │
│  thread_pool/                                                    │
│  ├── mod.rs           ThreadPool (pour `spawn`)                  │
│  ├── worker.rs        worker threads qui consomment la queue     │
│  └── future.rs        AxleFuture<T> (résultat d'un spawn)        │
│                                                                  │
│  sync/                                                           │
│  ├── mutex.rs         AxleMutex (utilisé par synchronized)       │
│  ├── rwlock.rs        AxleRWLock                                 │
│  └── atomic.rs        wrappers atomic<T>                         │
│                                                                  │
│  channel.rs           AxleChannel<T> (via crossbeam)             │
│  ffi.rs               #[no_mangle] extern "C" exports            │
└──────────────────────────────────────────────────────────────────┘
```

### 8.3. `EventLoop` — l'objet central

```rust
// crates/axle_runtime/src/event_loop/mod.rs
use mio::{Events, Interest, Poll, Token};
use std::collections::HashMap;
use std::sync::Mutex;

pub struct EventLoop {
    poll: Poll,
    registry: Mutex<HashMap<Token, PendingTask>>,
    next_token: Mutex<u64>,
}

pub struct PendingTask {
    pub state_ptr: *mut u8,
    pub poll_fn:   unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
    /// Le fd associé, pour dé-registration quand la tâche termine.
    pub fd: i32,
}

unsafe impl Send for PendingTask {}
unsafe impl Sync for PendingTask {}

impl EventLoop {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            poll: Poll::new()?,
            registry: Mutex::new(HashMap::new()),
            next_token: Mutex::new(0),
        })
    }

    /// Enregistre un fd pour réveil, associé à une state machine.
    /// Appelé depuis le code généré par codegen via __axle_async_register.
    pub fn register(
        &self,
        fd: i32,
        state_ptr: *mut u8,
        poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
    ) -> std::io::Result<Token> {
        let token = {
            let mut n = self.next_token.lock().unwrap();
            *n += 1;
            Token(*n as usize)
        };

        // SAFETY: mio attend un type qui implémente Source. On utilise SourceFd
        // qui wrap un raw fd sans ownership (on ne ferme pas le fd ici).
        let mut source = mio::unix::SourceFd(&fd);
        self.poll.registry().register(&mut source, token, Interest::READABLE | Interest::WRITABLE)?;

        self.registry.lock().unwrap().insert(token, PendingTask { state_ptr, poll_fn, fd });
        Ok(token)
    }

    /// Boucle principale. Appelée par le thread main (ou un thread dédié).
    pub fn run(&self) {
        let mut events = Events::with_capacity(1024);
        loop {
            self.poll.poll(&mut events, None).expect("mio poll failed");

            for event in events.iter() {
                let token = event.token();
                // On récupère la tâche mais on la remet dans la map après poll,
                // parce que poll peut re-register le même fd avec un state différent.
                let task = {
                    let mut reg = self.registry.lock().unwrap();
                    reg.remove(&token)
                };

                if let Some(task) = task {
                    // SAFETY: state_ptr vient de la state machine LLVM, poll_fn est la
                    // fonction LLVM générée qui prend &mut state + &mut loop.
                    let result = unsafe { (task.poll_fn)(task.state_ptr, self as *const _ as *mut _) };
                    match result {
                        0 => {
                            // PENDING — poll a re-registered un nouveau fd (ou le même).
                            // On ne remet PAS cette tâche dans la map ici : poll a fait
                            // l'appel à register() pour le new state.
                        }
                        1 => {
                            // READY — la fn async est terminée. La AsyncFuture<T> a été
                            // complétée par poll. On désinscrit le fd.
                            let mut source = mio::unix::SourceFd(&task.fd);
                            let _ = self.poll.registry().deregister(&mut source);
                        }
                        2 => {
                            // ERROR — exception levée. AsyncFuture<T> est marquée failed.
                            // Idem : désinscrire.
                            let mut source = mio::unix::SourceFd(&task.fd);
                            let _ = self.poll.registry().deregister(&mut source);
                        }
                        other => {
                            eprintln!("[axle_runtime] poll returned invalid status {}", other);
                        }
                    }
                }
            }
        }
    }
}
```

### 8.4. Le singleton global

```rust
// crates/axle_runtime/src/event_loop/mod.rs
use once_cell::sync::OnceCell;

static GLOBAL_EVENT_LOOP: OnceCell<EventLoop> = OnceCell::new();

pub fn global() -> &'static EventLoop {
    GLOBAL_EVENT_LOOP.get_or_init(|| {
        EventLoop::new().expect("failed to initialize axle event loop")
    })
}

/// Appelé automatiquement par axle_runtime_init().
pub fn start_dispatch_thread() {
    std::thread::Builder::new()
        .name("axle-event-loop".to_string())
        .spawn(|| { global().run(); })
        .expect("failed to spawn event loop thread");
}
```

### 8.5. FFI exposées au code LLVM

```rust
// crates/axle_runtime/src/ffi_async.rs

/// Alloue une state machine.
/// Appelé par l'entry function d'une async fn.
#[no_mangle]
pub extern "C" fn __axle_async_alloc(size: i64) -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(size as usize, 8).unwrap();
    unsafe { std::alloc::alloc_zeroed(layout) }
}

/// Libère une state machine (appelé quand l'AsyncFuture<T> est drop).
#[no_mangle]
pub extern "C" fn __axle_async_free(state_ptr: *mut u8, size: i64) {
    if state_ptr.is_null() { return; }
    let layout = std::alloc::Layout::from_size_align(size as usize, 8).unwrap();
    unsafe { std::alloc::dealloc(state_ptr, layout); }
}

/// Crée l'AsyncFuture<T> attachée à une state machine.
/// Retourne un pointeur opaque vers la Future.
#[no_mangle]
pub extern "C" fn __axle_async_future_new(state_ptr: *mut u8) -> *mut u8 {
    let future = Box::new(AsyncFutureHandle::new(state_ptr));
    Box::into_raw(future) as *mut u8
}

/// Démarre la SM — appelle poll() une première fois.
#[no_mangle]
pub extern "C" fn __axle_async_start(
    state_ptr: *mut u8,
    poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
) {
    let event_loop = event_loop::global();
    let result = unsafe { poll_fn(state_ptr, event_loop as *const _ as *mut _) };
    // Si l'appel retourne PENDING, poll a déjà registered le fd dans event_loop.
    // Si READY ou ERROR, la Future est complétée tout de suite.
    let _ = result;
}

/// Enregistre un fd dans l'event loop pour réveil au prochain I/O ready.
#[no_mangle]
pub extern "C" fn __axle_async_register(
    loop_ptr: *mut EventLoop,
    fd: i32,
    state_ptr: *mut u8,
    poll_fn: unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
) {
    let event_loop = unsafe { &*loop_ptr };
    let _ = event_loop.register(fd, state_ptr, poll_fn);
}

/// Complétion réussie d'une AsyncFuture<T>.
/// `value_ptr` pointe vers la valeur de retour (lue depuis la state struct).
#[no_mangle]
pub extern "C" fn __axle_async_complete_ok(state_ptr: *mut u8, value_ptr: *const u8) {
    // La future handle associée est récupérée via un champ de la state
    // (offset 0 du footer de la state struct, géré par convention codegen).
    unsafe {
        let future_slot = state_ptr.add(STATE_HEADER_SIZE) as *mut *mut AsyncFutureHandle;
        let future = &mut *(*future_slot);
        future.complete_ok(value_ptr);
    }
}

/// Complétion avec exception.
#[no_mangle]
pub extern "C" fn __axle_async_complete_err(state_ptr: *mut u8, exception_ptr: *const u8) {
    unsafe {
        let future_slot = state_ptr.add(STATE_HEADER_SIZE) as *mut *mut AsyncFutureHandle;
        let future = &mut *(*future_slot);
        future.complete_err(exception_ptr);
    }
}

const STATE_HEADER_SIZE: usize = 8;  // offset du future handle dans la state struct
```

### 8.6. L'`AsyncFutureHandle`

```rust
// crates/axle_runtime/src/event_loop/async_future.rs
use std::sync::{Arc, Condvar, Mutex};

pub struct AsyncFutureHandle {
    state: Mutex<FutureState>,
    cvar: Condvar,
}

enum FutureState {
    Pending,
    Done { value_ptr: *const u8 },
    Failed { exception_ptr: *const u8 },
}

impl AsyncFutureHandle {
    pub fn new(_state_ptr: *mut u8) -> Self {
        Self { state: Mutex::new(FutureState::Pending), cvar: Condvar::new() }
    }

    pub fn complete_ok(&self, value_ptr: *const u8) {
        let mut s = self.state.lock().unwrap();
        *s = FutureState::Done { value_ptr };
        self.cvar.notify_all();
    }

    pub fn complete_err(&self, exception_ptr: *const u8) {
        let mut s = self.state.lock().unwrap();
        *s = FutureState::Failed { exception_ptr };
        self.cvar.notify_all();
    }

    /// Utilisé UNIQUEMENT par le runtime pour sérialiser le résultat vers le caller.
    /// N'est PAS exposé à l'utilisateur Axle (qui doit utiliser `await`).
    pub fn peek_done(&self) -> Option<Result<*const u8, *const u8>> {
        let s = self.state.lock().unwrap();
        match &*s {
            FutureState::Pending => None,
            FutureState::Done { value_ptr } => Some(Ok(*value_ptr)),
            FutureState::Failed { exception_ptr } => Some(Err(*exception_ptr)),
        }
    }
}
```

### 8.7. Les native fn async de la stdlib

Les fonctions bas-niveau qui exposent des I/O async au code Axle suivent toutes la même convention ABI. Exemple : `http.get_async` :

```rust
// crates/axle_stdlib/native/http.rs
use crate::native::marshal::{AxleString, AxleException};

/// native fn __axle_stdlib_http_get_async(url: string, out_fd: *mut i32, out_fut: *mut *mut u8)
///
/// Initie une requête HTTP non-bloquante. Retourne un fd (socket en O_NONBLOCK)
/// sur lequel l'event loop attendra la complétion, et un pending future
/// handle pour lire le résultat quand l'I/O est prête.
#[axle_native]
fn __axle_stdlib_http_get_async(
    url: AxleString,
    out_fd: *mut i32,
    out_fut: *mut *mut u8,
) -> bool {
    match start_nonblocking_http_get(url.as_str()) {
        Ok((fd, fut_handle)) => {
            unsafe {
                *out_fd = fd;
                *out_fut = fut_handle;
            }
            true
        }
        Err(_) => false,
    }
}
```

### 8.8. Le cas des I/O non-fd

Certaines I/O async ne correspondent pas directement à un fd (ex: timers, résolution DNS). Pour ces cas, on utilise un **fd d'éveil** via `eventfd` (Linux) ou `pipe` (POSIX générique) : le worker thread qui termine l'opération écrit dans ce fd, ce qui réveille l'event loop.

```rust
// Pattern pour une op async sans fd naturel :
pub fn start_dns_resolve(host: String) -> (i32, *mut u8) {
    let (read_fd, write_fd) = make_eventfd_pair();
    let future = Box::new(AsyncFutureHandle::new(std::ptr::null_mut()));
    let future_ptr = Box::into_raw(future);

    // Thread worker qui fait la résolution DNS (bloquante) et notifie.
    std::thread::spawn(move || {
        match resolve_dns_sync(&host) {
            Ok(addrs) => {
                let result = serialize_addrs(&addrs);
                unsafe { (*future_ptr).complete_ok(result); }
            }
            Err(e) => {
                let exc = AxleException::dns_error(&e.to_string());
                unsafe { (*future_ptr).complete_err(&exc as *const _ as *const u8); }
            }
        }
        // Écrit 1 byte pour réveiller l'event loop.
        unsafe { libc::write(write_fd, b"x".as_ptr() as *const _, 1); }
    });

    (read_fd, future_ptr as *mut u8)
}
```

Ce pattern unifie : **tout** (I/O réseau, I/O disque, timers, DNS, appels FFI bloquants) se présente à l'event loop comme un fd.

---

## 9. Runtime : thread pool pour `spawn`

Simple en comparaison de l'event loop. Un thread pool classique avec work-stealing est parfait.

### 9.1. Implémentation

```rust
// crates/axle_runtime/src/thread_pool/mod.rs
use crossbeam_channel::{bounded, Sender, Receiver};
use std::sync::Arc;
use std::thread;

pub struct ThreadPool {
    sender: Sender<Job>,
    _workers: Vec<thread::JoinHandle<()>>,
}

type Job = Box<dyn FnOnce() + Send + 'static>;

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        let (sender, receiver) = bounded::<Job>(1024);
        let receiver = Arc::new(receiver);
        let workers = (0..size)
            .map(|i| Self::spawn_worker(i, Arc::clone(&receiver)))
            .collect();
        Self { sender, _workers: workers }
    }

    fn spawn_worker(id: usize, receiver: Arc<Receiver<Job>>) -> thread::JoinHandle<()> {
        thread::Builder::new()
            .name(format!("axle-pool-{}", id))
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    job();
                }
            })
            .expect("failed to spawn pool worker")
    }

    pub fn submit(&self, job: Job) -> Result<(), ()> {
        self.sender.send(job).map_err(|_| ())
    }
}
```

### 9.2. `AxleFuture<T>` (résultat d'un spawn)

Distinct de `AsyncFutureHandle` — un `AxleFuture` est un **condvar classique** qui bloque le thread appelant dans `.get()`.

```rust
// crates/axle_runtime/src/thread_pool/future.rs
pub struct AxleFuture {
    /// Résultat sérialisé (blob opaque côté Rust, décodé par le caller LLVM).
    result: Mutex<Option<Result<Vec<u8>, AxleException>>>,
    cvar: Condvar,
}

impl AxleFuture {
    pub fn get_blocking(&self) -> Result<Vec<u8>, AxleException> {
        let mut guard = self.result.lock().unwrap();
        while guard.is_none() {
            guard = self.cvar.wait(guard).unwrap();
        }
        guard.take().unwrap()
    }

    pub fn get_with_timeout(&self, timeout_ms: i64) -> Result<Vec<u8>, AxleException> {
        let mut guard = self.result.lock().unwrap();
        let timeout = std::time::Duration::from_millis(timeout_ms as u64);
        let (new_guard, wait_result) = self.cvar.wait_timeout(guard, timeout).unwrap();
        if wait_result.timed_out() {
            return Err(AxleException::timeout_exception("Future.get timeout"));
        }
        let mut guard = new_guard;
        guard.take().unwrap()
    }
}
```

### 9.3. FFI `__axle_spawn` et `__axle_future_get`

```rust
// crates/axle_runtime/src/ffi_spawn.rs

static GLOBAL_POOL: OnceCell<ThreadPool> = OnceCell::new();

pub fn global_pool() -> &'static ThreadPool {
    GLOBAL_POOL.get_or_init(|| ThreadPool::new(num_cpus::get()))
}

#[no_mangle]
pub extern "C" fn __axle_spawn(
    fn_ptr: *mut u8,
    arg_blob: *mut u8,
    result_size: i64,
) -> *mut u8 {
    let future = Arc::new(AxleFuture::new());
    let future_return = Arc::clone(&future);

    // SAFETY: fn_ptr est une fonction LLVM générée, de signature
    // `extern "C" fn(arg_blob: *mut u8) -> *mut u8` (le résultat pointe vers le blob de retour).
    let fn_typed: unsafe extern "C" fn(*mut u8) -> *mut u8 = unsafe { std::mem::transmute(fn_ptr) };
    let arg_blob_send = SendPtr(arg_blob);

    global_pool().submit(Box::new(move || {
        let _arg = arg_blob_send;
        let result_ptr = unsafe { fn_typed(arg_blob_send.0) };
        let result_vec = unsafe {
            std::slice::from_raw_parts(result_ptr, result_size as usize).to_vec()
        };
        future.complete_ok(result_vec);
    })).unwrap();

    Arc::into_raw(future_return) as *mut u8
}

#[no_mangle]
pub extern "C" fn __axle_future_get(future_ptr: *mut u8) -> *mut u8 {
    let future = unsafe { Arc::from_raw(future_ptr as *const AxleFuture) };
    let result = future.get_blocking();
    // Re-bump le refcount pour ne pas dropper
    let _ = Arc::into_raw(future);
    match result {
        Ok(blob) => {
            // Leak le blob — le caller LLVM libérera via __axle_async_result_free
            let boxed = blob.into_boxed_slice();
            Box::into_raw(boxed) as *mut u8
        }
        Err(_exc) => std::ptr::null_mut(),  // TODO: propager l'exception
    }
}

#[no_mangle]
pub extern "C" fn __axle_future_get_timeout(
    future_ptr: *mut u8,
    timeout_ms: i64,
) -> *mut u8 {
    // Similaire, utilise get_with_timeout. Lève TimeoutException si expired.
    unimplemented!("see spec §9.3")
}

struct SendPtr(*mut u8);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}
```

---

## 10. Synchronisation

### 10.1. `synchronized` — Mutex implicite

```axle
shared let counter : i64 = 0;

// synchronized sans argument : lock global (typiquement un mutex par objet this)
fn increment() {
    synchronized {
        counter = counter + 1;
    }
}

// synchronized avec objet mutex explicite
fn criticalSection() {
    synchronized (this.myLock) {
        // accès exclusif
    }
}
```

**Codegen** : chaque `synchronized` génère une paire acquire/release autour du body. Si le body throw, le release est fait via un handler d'exception qui walk le stack.

```llvm
; synchronized (lock_expr) { body }
%lock_ptr = call ptr @...    ; évalue lock_expr
call void @__axle_mutex_lock(ptr %lock_ptr)

; body — attention aux paths qui throw
%body_result = <codegen body>

call void @__axle_mutex_unlock(ptr %lock_ptr)
```

Si le body throw, le codegen enveloppe le body dans un `landingpad` qui unlocke avant de propager.

### 10.2. `Mutex` explicite

```axle
// stdlib/concurrent.axle
class Mutex {
    native fn lock() : void;
    native fn unlock() : void;
    native fn tryLock() : boolean;    // non-bloquant
}
```

Implémentation Rust :

```rust
#[axle_native]
fn __axle_stdlib_concurrent_Mutex_lock(self_ptr: *mut AxleMutex) {
    unsafe { (*self_ptr).lock(); }
}

#[axle_native]
fn __axle_stdlib_concurrent_Mutex_unlock(self_ptr: *mut AxleMutex) {
    unsafe { (*self_ptr).unlock(); }
}

#[axle_native]
fn __axle_stdlib_concurrent_Mutex_tryLock(self_ptr: *mut AxleMutex) -> bool {
    unsafe { (*self_ptr).try_lock() }
}

#[repr(C)]
pub struct AxleMutex {
    inner: parking_lot::RawMutex,
}
```

### 10.3. `RWLock`

```axle
class RWLock {
    native fn readLock() : void;
    native fn readUnlock() : void;
    native fn writeLock() : void;
    native fn writeUnlock() : void;
}
```

Impl avec `parking_lot::RawRwLock`, idem convention.

---

## 11. Channels et primitives de communication

```axle
// stdlib/concurrent.axle
class Channel<T> {
    native fn send(value : T) : void throws ChannelClosedException;
    native fn receive() : T throws ChannelClosedException;
    native fn trySend(value : T) : boolean;
    native fn tryReceive() : nullable<T>;
    native fn close() : void;
    native fn isClosed() : boolean;
    native fn isEmpty() : boolean;
    native fn size() : i64;
}

native fn channelBounded<T>(capacity : i64) : Channel<T>;
native fn channelUnbounded<T>() : Channel<T>;
```

Impl Rust : wrappers autour de `crossbeam_channel`.

**Note** : les channels sont des **primitives thread-safe**, utilisables depuis les fn sync. Pour l'équivalent async (channel qui se coordonne avec l'event loop), on ajoute une classe `AsyncChannel<T>` au MVP v2.

---

## 12. Modèle mémoire

### 12.1. `shared`

```axle
shared let counter : i64 = 0;   // accessible depuis plusieurs threads
shared let messages : ArrayList<string> = new ArrayList<string>();
```

Une variable `shared` DOIT être accédée via `synchronized`, un `Mutex`, ou être
`atomic`. La vérif est faite par `axle_sema::hir_builder::data_race (future HirVisit)` (rapport 2 §D) et
émet le code **E0303** en cas de violation.

#### Règle E0303 — accès non-synchronisé à une variable `shared`

```axle
shared let counter : i64 = 0;

// ❌ E0303 : accès direct à une variable shared sans synchronisation
fn wrong() {
    counter = counter + 1;   // error: unsynchronized access to `shared` variable
}

// ✅ OK : accès dans un bloc synchronized
fn rightSync() {
    synchronized {
        counter = counter + 1;
    }
}

// ✅ OK : via Mutex explicite
let lock : Mutex = new Mutex();
fn rightMutex() {
    lock.lock();
    try {
        counter = counter + 1;
    } finally {
        lock.unlock();
    }
}

// ✅ OK : la variable est déclarée atomic (pas shared — atomic est plus fort)
atomic let counterAtomic : i64 = 0;
fn rightAtomic() {
    counterAtomic = counterAtomic + 1;   // compilé en atomicrmw add
}
```

Message d'erreur attendu :

```
error[E0303]: unsynchronized access to `shared` variable `counter`

  --> src/main.axle:8:5
   |
 8 |     counter = counter + 1;
   |     ^^^^^^^^^^^^^^^^^^^^^
   |
   = help: `shared` variables must be accessed inside a `synchronized` block,
           via a `Mutex`, or declared `atomic` instead.
   = note: declared as `shared` at src/main.axle:3:1
```

La détection est faite par `axle_sema::hir_builder::data_race (future HirVisit)` (CFG-based). Toute lecture
ou écriture de la variable hors d'un scope `synchronized` actif OU sans
protection par un `Mutex`/`RWLock` déclenche E0303.

### 12.2. `atomic`

```axle
atomic let requestCount : i32 = 0;

fn handleRequest() {
    requestCount++;  // compilé en atomic_fetch_add(1)
}
```

Le codegen reconnaît `atomic<T>` et émet des `atomicrmw` LLVM au lieu d'un load/store classique.

### 12.3. `volatile`

```axle
volatile let shouldStop : boolean = false;

fn worker() {
    while (!shouldStop) {   // shouldStop lu depuis la mémoire à chaque itération
        doWork();
    }
}
```

Le codegen émet des `load volatile` LLVM. Pas de caching dans un registre.

---

## 13. FFI et intégration stdlib

### 13.1. Inventaire des symboles runtime async/spawn

Tous les symboles runtime introduits par cette spec, conforme au rapport 3 :

| Symbole                              | Rôle                                              |
|--------------------------------------|---------------------------------------------------|
| `__axle_async_alloc(size)`           | Allouer une state struct                          |
| `__axle_async_free(ptr, size)`       | Libérer une state struct                          |
| `__axle_async_future_new(state)`     | Créer l'AsyncFuture<T> attachée                   |
| `__axle_async_start(state, poll_fn)` | Démarrer la SM (premier poll)                     |
| `__axle_async_register(loop, fd, state, poll_fn)` | Enregistrer un fd pour réveil        |
| `__axle_async_complete_ok(state, value)` | Marquer AsyncFuture comme done                |
| `__axle_async_complete_err(state, exc)` | Marquer AsyncFuture comme failed               |
| `__axle_async_result_string(state)`  | Lire le résultat de la dernière I/O (type string) |
| `__axle_async_result_i64(state)`     | Lire le résultat (type i64)                       |
| `__axle_async_result_ptr(state)`     | Lire le résultat (type pointer)                   |
| `__axle_spawn(fn_ptr, args, size)`   | Soumettre au thread pool                          |
| `__axle_future_get(future)`          | Bloquer jusqu'au résultat                         |
| `__axle_future_get_timeout(future, ms)` | Bloquer avec timeout                           |
| `__axle_mutex_lock(ptr)`             | Acquire (utilisé par synchronized)                |
| `__axle_mutex_unlock(ptr)`           | Release                                           |

Tous ces symboles sont dans `axle_runtime` (pas `axle_stdlib`) car ils font partie du runtime système, pas de la stdlib utilisateur.

### 13.2. Les `native fn async` de la stdlib

Chaque I/O async exposée en stdlib suit la convention ABI :

```axle
// Dans axle_stdlib/axle/http.axle
class HttpClient {
    async native fn get(url : string) : Response throws HttpException;
    async native fn post(url : string, body : string) : Response throws HttpException;
}
```

**Important** : `async native fn` signifie "ceci est une fn async implémentée par un syscall bas-niveau qui retourne (fd, pending_future) en out-params". Le codegen ne génère **pas** de state machine pour elle — l'impl Rust fait directement l'I/O non-bloquante et retourne le fd.

Signature Rust correspondante :

```rust
#[axle_native]
fn __axle_stdlib_http_HttpClient_get(
    self_ptr: *const HttpClient,
    url: AxleString,
    out_fd: *mut i32,
    out_future: *mut *mut u8,   // pending AsyncFuture handle
) -> bool {
    // Ouvre un socket en O_NONBLOCK, initie le GET, retourne le fd.
    // La lecture effective de la réponse se fera dans un __axle_stdlib_http_result
    // appelé par le state N+1 de la SM appelante.
}
```

### 13.3. Paire `initiate_X_async` / `complete_X_result`

Convention : toute `async native fn` exposée est en réalité une **paire** au niveau FFI :

1. `__axle_stdlib_M_initiate_X_async` — lance l'I/O, retourne fd
2. `__axle_stdlib_M_complete_X_result` — appelée au réveil, lit le résultat depuis le fd

Le codegen de la SM appelle la première à l'entrée d'un state, la seconde à l'entrée du state suivant.

Cette paire est **générée automatiquement** par le compilateur stdlib à partir d'une unique déclaration `async native fn`. Le rapport 3 est étendu en §15.4 pour inclure cette génération.

---

## 14. Gestion des exceptions dans le monde async

### 14.1. Exception dans un body async

```axle
async fn safeRead(path : string) : string throws IOException {
    try {
        let f : FileHandle = await fs.open(path);
        let content : string = await f.read();
        await f.close();
        return content;
    } catch (IOException e) {
        print("Failed: " + e.message());
        throw e;
    }
}
```

Au codegen, la state machine a des states supplémentaires pour les catch clauses :

```
state_0 : try entry       → initie fs.open
state_1 : after open      → initie f.read (ou saute au catch si erreur)
state_2 : after read      → initie f.close
state_3 : success return
state_4 : catch body      → exécute print + throw
state_5 : done/failed
```

Le dispatch entre state normal et state de catch se fait dans le poll() : après le appel à `__axle_async_result_X`, on check un flag dans la state struct qui indique si l'I/O a thrown.

### 14.2. Propagation

Si une `async fn` throw sans catcher, son `AsyncFuture<T>` est marquée failed. L'await de cette future dans le caller **propage** l'exception :

```llvm
; state N : après await d'une AsyncFuture qui peut throw
%result_or_error = call i8 @__axle_async_read_result(ptr %state)
%is_err = icmp eq i8 %result_or_error, 2
br i1 %is_err, label %propagate, label %continue

propagate:
    %exc = call ptr @__axle_async_result_exception(ptr %state)
    call void @__axle_async_complete_err(ptr %self, ptr %exc)
    ret i8 2   ; ERROR

continue:
    ; ... suite normale ...
```

### 14.3. Intégration avec Pass 4 (exception-check)

La spec exception-check du rapport 1 (§2.2) est étendue : les exceptions thrown par les native async fn sont propagées via l'AsyncFuture. Le typage `throws X` d'une `async fn` reste identique — le caller voit la même signature, juste enveloppée dans `AsyncFuture<T>`.

---

## 15. Critères de validation

### 15.1. Parser

- [ ] `async fn foo() : void { }` parsé (is_async = true)
- [ ] `async fn fetch() : string throws HttpException { }` parsé
- [ ] `await expr` parsé en `ExpressionKind::Await(Box<Expression>)`
- [ ] `spawn expr` parsé en `ExpressionKind::Spawn(Box<Expression>)`
- [ ] `async` dans une méthode de classe : `class Service { async fn handle() { } }`

### 15.2. Sema — règles E0240-E0245

- [ ] Fonction async : type de retour exposé = `AsyncFuture<T>`
- [ ] `await` dans fn sync → **E0241** avec hint "make the enclosing function `async`"
- [ ] `await future : Future<T>` → **E0243** avec hint "use `.get()` instead"
- [ ] `.get()` sur `AsyncFuture<T>` → **E0244** avec hint "use await"
- [ ] `spawn asyncFn()` → **E0240** avec hint "call directly to get AsyncFuture"
- [ ] `async fn` appelée en sync sans bindage AsyncFuture → **E0245**

### 15.2b. data_race HIR pass — règle E0303

- [ ] Accès à `shared var` hors `synchronized`/`Mutex`/`atomic` → **E0303**
- [ ] E0303 détecté à la fois en lecture ET en écriture
- [ ] Variables déclarées `atomic` : pas de E0303 (équivalent à synchronized implicite)
- [ ] Accès dans un `synchronized (lock) { }` : E0303 supprimé pour toute variable shared dans le scope
- [ ] Accès via `Mutex.lock()` / `Mutex.unlock()` : E0303 supprimé entre lock et unlock

### 15.3. Sema — typing

- [ ] `await expr` type = T (si expr : AsyncFuture<T>)
- [ ] `spawn call()` type = Future<return_type_of_call>
- [ ] Dans body d'async fn, `return E` type-check E contre `declared_return_type`
- [ ] À l'extérieur, appel d'async fn donne `AsyncFuture<T>`

### 15.4. Codegen — state machines

- [ ] Chaque `async fn` génère une struct `%FnName_State`
- [ ] Le state tag est en field 0, type i32
- [ ] Les paramètres sont capturés dans la state struct
- [ ] Les variables live-across-await sont capturées
- [ ] `collect_await_points` numérote correctement les await
- [ ] `build_poll_function` génère un switch sur le state tag
- [ ] Chaque branche d'await re-register le fd avec le next state

### 15.5. Codegen — spawn

- [ ] `spawn expr` appelle `__axle_spawn` avec le fn ptr et les args sérialisés
- [ ] Le résultat typé `Future<T>` est retourné au caller
- [ ] `future.get()` appelle `__axle_future_get`
- [ ] `future.get(timeout)` appelle `__axle_future_get_timeout`

### 15.6. Runtime — event loop

- [ ] `mio::Poll` initialisé au démarrage du process (via `axle_runtime_init`)
- [ ] Thread dédié `axle-event-loop` démarré
- [ ] `__axle_async_register` ajoute un fd à mio correctement
- [ ] `epoll_wait` (via mio) réveille sur I/O ready
- [ ] Le poll() LLVM est rappelé avec le state pointer correct

### 15.7. Runtime — thread pool

- [ ] `ThreadPool::new(num_cpus)` crée le pool au démarrage
- [ ] `__axle_spawn` submit une tâche avec succès
- [ ] `__axle_future_get` bloque et réveille correctement
- [ ] Timeout fonctionne, lève `TimeoutException`

### 15.8. Performance

- [ ] 10 000 connexions simultanées avec < 50 Mo de RSS
- [ ] Latence P99 < 10 ms sous charge normale
- [ ] `AsyncFutures.all([f1, f2, f3])` parallélise effectivement (temps total ≈ max des 3, pas somme)
- [ ] 100 spawn sur 8 cœurs : throughput ≈ 8x séquentiel

### 15.9. Samples compile_fail

Les 5 samples §4.5 doivent produire les erreurs attendues.

### 15.10. Intégration

- [ ] Mix spawn + async dans une même fn (§3.4) compile et run
- [ ] Exception dans une async fn propagée correctement via AsyncFuture<T>
- [ ] `synchronized` dans une async fn génère lock/unlock, survit aux awaits
- [ ] Variables `shared` accédées dans un async fn avec synchronized : pas d'erreur sema

---

## 16. Exemples complets

### 16.1. Serveur HTTP avec 10k connexions

```axle
import { HttpServer, Request, Response } from "std/http";
import { Database } from "std/database";

shared let db : Database = Database.connect("postgresql://localhost/app");

async fn getUser(req : Request) : Response throws DatabaseException {
    let id : string = req.params.get("id");
    let rs : ResultSet = await db.query("SELECT * FROM users WHERE id = ?", [id]);
    if (rs.next()) {
        return Response.json(200, "{ \"id\": \"" + id + "\", \"name\": \"" + rs.getString("name") + "\" }");
    }
    return Response.text(404, "User not found");
}

fn main() : void {
    let server : HttpServer = new HttpServer(8080);
    server.get("/users/:id", getUser);
    server.start();   // bloque, dispatche sur l'event loop
}
```

### 16.2. Agrégation parallèle de 3 sources

```axle
async fn aggregateUserData(userId : i64) : string throws HttpException {
    let profile : AsyncFuture<string>   = fetchProfile(userId);
    let scores : AsyncFuture<i32>       = fetchScores(userId);
    let premium : AsyncFuture<boolean>  = checkPremium(userId);

    // Les 3 sont déjà lancés. await simultanément.
    let results : array<any> = await AsyncFutures.all([profile, scores, premium]);
    return serializeToJson(results);
}
```

### 16.3. Mix CPU + I/O

```axle
async fn analyzeImage(url : string) : AnalysisResult {
    // I/O
    let imageBytes : array<i8> = await download(url);

    // CPU
    let cpuFuture : Future<AnalysisResult> = spawn heavyImageAnalysis(imageBytes);

    // I/O pendant le CPU
    let meta : Metadata = await fetchMetadata(url);

    // Attend le CPU — bloque ce thread async mais l'event loop continue ailleurs
    let result : AnalysisResult = cpuFuture.get();

    return result.mergeWith(meta);
}
```

### 16.4. Gestion d'erreur

```axle
async fn safeOperation() : string {
    try {
        let a : string = await riskyCall1();
        let b : string = await riskyCall2(a);
        return b;
    } catch (IOException e) {
        print("Recovered from IO: " + e.message());
        return "fallback";
    } catch (TimeoutException e) {
        print("Timeout, retrying...");
        return await safeOperation();  // récursion, OK car tailcall possible
    }
}
```

---

## Annexe A — Checklist d'implémentation pour Claude Code

Ordre strict d'implémentation :

1. [ ] **Sema — règles E0240-E0245** (§4). Chaque règle avec son sample compile_fail.
2. [ ] **Sema — wrap async fn return type en AsyncFuture<T>** (§6.4)
3. [ ] **HirType::StateMachine** + HirStateField (§6.3)
4. [ ] **Pass de lowering async** (`codegen/src/async_lowering/`) :
   - [ ] collect_await_points (§7.2)
   - [ ] compute_live_across_awaits (§7.3)
   - [ ] build_state_struct (§7.4)
   - [ ] build_poll_function (§7.5)
   - [ ] build_entry_function (§7.6)
5. [ ] **Runtime event loop** (`axle_runtime/src/event_loop/`) (§8)
6. [ ] **Runtime thread pool** (`axle_runtime/src/thread_pool/`) (§9)
7. [ ] **FFI async** (`axle_runtime/src/ffi_async.rs`) (§8.5, §13.1)
8. [ ] **FFI spawn** (`axle_runtime/src/ffi_spawn.rs`) (§9.3)
9. [ ] **Stdlib Mutex, RWLock, Channel** via la convention rapport 3 (§10, §11)
10. [ ] **Pass async_escape** dans axle_sema (HirVisit) (§7.8)
11. [ ] **Exception propagation dans SM** (§14)
12. [ ] **Benchmarks** : 10k connexions, latence, throughput (§15.8)

## Annexe B — Runtime init/shutdown

```rust
// axle_runtime/src/lib.rs
#[no_mangle]
pub extern "C" fn axle_runtime_init() {
    // Démarre le thread du event loop
    event_loop::start_dispatch_thread();
    // Pré-alloue le thread pool
    let _ = thread_pool::global_pool();
}

#[no_mangle]
pub extern "C" fn axle_runtime_shutdown() {
    // Laisse les threads daemon finir naturellement.
    // Pour un shutdown propre des SM pending, on ne peut rien faire :
    // c'est le user code qui doit drainer ses AsyncFuture avant exit.
}
```

`axle_runtime_init` est appelée automatiquement au début de chaque `main()` généré par le codegen. `axle_runtime_shutdown` à la fin.

---

*Spec mise à jour le 17 avril 2026 — remplace 09-CONCURRENCY.md et 10-ASYNC-AWAIT.md originaux. Consolide les deux modèles de concurrence d'Axle.*
