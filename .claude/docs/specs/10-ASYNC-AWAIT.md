# 10 — ASYNC/AWAIT (State Machine I/O)

> **Destinataire** : Agent Claude Code
> **Objectif** : Spécifier et implémenter le modèle async/await basé sur les state machines.
> **Prérequis** : Compilateur fonctionnel (01-07), Runtime (09)
> **Estimation** : 4-6 semaines

---

## SOMMAIRE

1. [Philosophie — State machine, zéro thread](#1-philosophie)
2. [Syntaxe async/await](#2-syntaxe)
3. [AsyncFuture<T> vs Future<T>](#3-asyncfuture-vs-future)
4. [Changements AST](#4-changements-ast)
5. [Changements lexer/parser](#5-changements-lexerparser)
6. [Changements sémantique](#6-changements-sémantique)
7. [Compilation en state machine](#7-compilation-en-state-machine)
8. [Event loop (epoll/kqueue)](#8-event-loop)
9. [Exemples complets](#9-exemples)
10. [Critères de validation](#10-critères-de-validation)

---

## 1. Philosophie — State Machine, Zéro Thread

### async/await ≠ threads

```
spawn fn()       → Thread OS via thread pool → CPU-bound
async fn + await → State machine compilée   → I/O-bound (réseau, disque)
```

### Pourquoi les state machines ?

| Métrique | Thread pool (spawn) | Async/Await |
|----------|---------------------|-------------|
| Connexions simultanées | ~100 | 100 000+ |
| Mémoire pour 10k conx. | 200 MB | 10 MB |
| Latence P99 | 500ms | 10ms |
| Context switches | Beaucoup | ~0 |
| Usage CPU idle | Élevé | ~0 |

### Principe de compilation

Une fonction `async` est compilée en une **state machine** : une struct avec un état, et une méthode `poll()` qui avance d'un `await` au suivant sans bloquer aucun thread.

```axle
// Code source
async string fetchData(string url) {
    Response r = await http.get(url);
    return r.body();
}

// Ce que le compilateur génère conceptuellement :
struct FetchData_State {
    int state;       // 0 = initial, 1 = après await http.get, 2 = terminé
    string url;
    Response? r;
}

// poll() est appelé par l'event loop quand le socket est prêt
PollResult poll(FetchData_State* s, EventLoop* loop) {
    switch (s->state) {
        case 0:
            // Initier http.get sans bloquer
            int fd = http_get_async(s->url, loop);
            s->state = 1;
            return PENDING(fd);  // "Réveille-moi quand fd est lisible"

        case 1:
            // fd est lisible, lire la réponse
            s->r = read_response(s->fd);
            s->state = 2;
            return READY(s->r.body());  // Résultat disponible
    }
}
```

L'event loop utilise `epoll` (Linux) ou `kqueue` (macOS/BSD) pour réveiller les state machines quand les I/O sont prêtes.

---

## 2. Syntaxe

### Déclaration d'une fonction async

```axle
// Syntaxe : async devant void/Type de retour
async void processRequest() { ... }
async string fetchUser(long id) { ... }
async ArrayList<string> batchFetch(ArrayList<string> urls) { ... }

// Dans une classe
class ApiService {
    async Response handleGet(Request req) { ... }
    async void backgroundSync() { ... }
}
```

**Règle** : `async` est un modificateur sur la déclaration, comme `public` ou `static`.

### Expression await

```axle
// await peut apparaître n'importe où dans une fonction async
async void example() {
    // await simple
    string data = await fetch("https://api.example.com/data");

    // await dans une expression
    string processed = process(await fetch("url"));

    // await dans une condition
    if (await checkAuth(token)) {
        // ...
    }

    // await dans une boucle
    for (string url of urls) {
        string content = await httpClient.get(url);
        results.add(content);
    }

    // await sans utiliser le résultat
    await db.save(user);
}
```

### Appel d'une fonction async

```axle
// Depuis une fonction async : utiliser await
async void caller() {
    string result = await fetchData("url");
}

// Depuis une fonction sync : impossible d'utiliser await
// → Si on veut le résultat dans un contexte sync, utiliser spawn pour exécuter
//   dans un thread qui peut appeler .get() sur l'AsyncFuture
// (Cas rare — en général, si tu as besoin d'async, ta fonction devient async)
```

### Composition de futures async

```axle
import { AsyncFutures } from "std/thread";

async void parallelFetch() {
    // Lancer plusieurs fetches en parallèle (sans await immédiat)
    AsyncFuture<string> f1 = fetchUrl("url1");   // Commence immédiatement
    AsyncFuture<string> f2 = fetchUrl("url2");   // Commence immédiatement
    AsyncFuture<string> f3 = fetchUrl("url3");   // Commence immédiatement

    // Attendre tous
    ArrayList<string> results = await AsyncFutures.all([f1, f2, f3]);

    // Ou attendre le premier disponible
    string first = await AsyncFutures.any([f1, f2, f3]);
}
```

### Gestion des erreurs avec await

```axle
async string safeRead(string path) throws IOException {
    try {
        FileHandle f = await fs.open(path);
        string content = await f.read();
        await f.close();
        return content;
    } catch (IOException e) {
        print("Failed to read: ${e.message()}");
        throw e;
    }
}
```

---

## 3. AsyncFuture<T> vs Future<T>

**Ces deux types sont INCOMPATIBLES et ne doivent JAMAIS être confondus.**

| | `Future<T>` | `AsyncFuture<T>` |
|-|-------------|-----------------|
| Produit par | `spawn fn()` | `async fn()` |
| Mécanisme | Thread OS | State machine |
| Attente | `f.get()` (bloquant) | `await f` (non-bloquant) |
| Thread consommé | Oui (bloque le thread appelant) | Non |
| Usage | Fonctions sync | Fonctions async uniquement |
| Type LLVM | `ptr opaque` → `__axle_future_*` | `ptr opaque` → `__axle_async_*` |

### Erreurs de confusion (détectées par axle_sema)

```axle
// ❌ E0243 : await sur Future<T> (pas AsyncFuture<T>)
void compute() : int { return 42; }
async void main() {
    Future<int> f = spawn compute();
    int x = await f;  // ERREUR E0243 : use f.get() instead
}

// ❌ E0244 : .get() sur AsyncFuture<T>
async int fetchInt() { return await apiCall(); }
void main() {
    AsyncFuture<int> f = fetchInt();
    int x = f.get();  // ERREUR E0244 : use await in an async context instead
}

// ❌ E0240 : spawn sur fonction async
async string fetchData() { ... }
Future<string> f = spawn fetchData();  // ERREUR E0240

// ✅ Correct : spawn sur sync, await sur async
void computeSync() : int { return heavyWork(); }
async string fetchAsync() { return await http.get("url"); }

async void main() {
    Future<int> f1     = spawn computeSync();    // spawn OK
    string data        = await fetchAsync();      // await OK
    int computedResult = f1.get();               // .get() OK sur Future<T>
}
```

---

## 4. Changements AST

Déjà présent dans 02-AST.md. Résumé des points clés :

```rust
// FunctionDecl a is_async: bool
pub struct FunctionDecl {
    pub is_async: bool,  // true → function async → retourne AsyncFuture<T>
    // ...
}

// ExpressionKind::Await pour le mot-clé await
ExpressionKind::Await(Box<Expression>)  // await expr

// AxleType distingue Future vs AsyncFuture
AxleType::Future(Box<AxleType>)       // Produit par spawn
AxleType::AsyncFuture(Box<AxleType>)  // Produit par async fn
```

---

## 5. Changements Lexer/Parser

### Lexer (01-LEXER)

`async` et `await` sont déjà des tokens dans le lexer :
```rust
#[token("async")] Async,
#[token("await")] Await,
```

Aucun changement nécessaire.

### Parser (03-PARSER)

**Déclaration de fonction async :**
```
// Syntaxe reconnue par le parser
async void foo() { }
async string fetch() { }
async ArrayList<User> getAll() { }

// Dans une classe
class Service {
    async Response handle(Request req) { }
}
```

Le modificateur `async` est parsé avant le type de retour et le nom de la fonction :

```rust
// Dans parse_declaration() et parse_class_member() :
let is_async = self.match_token(&Token::Async);
// Puis parser le type de retour, le nom, les paramètres...
```

**Expression await :**
```axle
string data = await fetch("url");
await db.save(user);
boolean ok = condition && await checkAuth();
```

Dans `parse_prefix()` :
```rust
Token::Await => {
    self.advance();
    let expr = self.parse_expression(0)?;
    let span = start.merge(self.current_span());
    Ok(self.make_expr_span(ExpressionKind::Await(Box::new(expr)), span))
}
```

---

## 6. Changements Sémantique

### Règles ajoutées dans axle_sema (04-SEMA)

1. **Fonction async** : son type de retour réel est `AsyncFuture<T>` (pas `T` directement)
2. **await dans fonction sync** → erreur E0241
3. **await sur non-AsyncFuture** → erreur E0243
4. **.get() sur AsyncFuture<T>** → erreur E0244
5. **spawn sur async fn** → erreur E0240
6. **Appel d'async fn dans contexte sync** → erreur E0245 (utiliser await ou AsyncFuture)

```rust
// Dans check_expression — ExpressionKind::Await
ExpressionKind::Await(inner) => {
    // 1. Vérifier qu'on est dans une fonction async
    let is_in_async = self.current_function
        .as_ref()
        .map(|ctx| ctx.is_async)
        .unwrap_or(false);

    if !is_in_async {
        self.error(SemanticError::AwaitInSyncFunction { span: expr.span });
        return AxleType::Error;
    }

    // 2. Vérifier que l'expression est un AsyncFuture<T>
    let inner_ty = self.check_expression(inner);
    match inner_ty {
        AxleType::AsyncFuture(inner) => *inner,  // → retourne T
        AxleType::Future(_) => {
            // Confusion Future vs AsyncFuture
            self.error(SemanticError::AwaitOnFutureNotAsyncFuture {
                hint: "Use future.get() instead of await for spawn results".into(),
                span: expr.span,
            });
            AxleType::Error
        }
        _ => {
            self.error(SemanticError::AwaitOnNonFuture { found: inner_ty, span: expr.span });
            AxleType::Error
        }
    }
}
```

---

## 7. Compilation en State Machine

### Transformation d'une fonction async

Le codegen transforme chaque fonction `async fn` en une struct + une fonction `poll`.

```axle
// Code source Axle
async string processRequest(Request req) {
    string userId = await auth.validate(req.token);
    User user     = await db.fetchUser(userId);
    string result = await compute(user);
    return result;
}
```

```llvm
; State machine struct
%ProcessRequest_State = type {
    i32,       ; state (0, 1, 2, 3, ...)
    %Request*, ; req (capturé depuis les paramètres)
    %String,   ; userId (résultat de l'état 0→1)
    %User*,    ; user (résultat de l'état 1→2)
    %String,   ; result (résultat de l'état 2→3)
}

; Fonction poll générée
define i8 @ProcessRequest_poll(%ProcessRequest_State* %self, %EventLoop* %loop) {
entry:
    %state = load i32, i32* getelementptr ...
    switch i32 %state, label %state_default [
        i32 0, label %state_0
        i32 1, label %state_1
        i32 2, label %state_2
        i32 3, label %state_3
    ]

state_0:
    ; await auth.validate(req.token) — initier sans bloquer
    %auth_future = call ptr @__axle_async_call(...)
    ; Enregistrer dans l'event loop : réveille-moi quand auth_future est prêt
    call void @__axle_async_register(%loop, %auth_future, %self, 1)
    ret i8 0  ; PENDING

state_1:
    ; auth.validate est terminé → récupérer le résultat
    %userId = call ptr @__axle_async_result(...)
    ; Stocker dans la state machine
    store %userId, ...
    ; Initier db.fetchUser
    %db_future = call ptr @__axle_async_call(...)
    call void @__axle_async_register(%loop, %db_future, %self, 2)
    ret i8 0  ; PENDING

state_2:
    ; ... etc.

state_3:
    ; Terminé → retourner result
    ret i8 1  ; READY
}
```

### Algorithme de transformation

```rust
// Dans axle_codegen — codegen d'une fonction async
fn codegen_async_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
    // 1. Identifier tous les points await dans le body
    let await_points = collect_await_points(&func.body);

    // 2. Créer la struct de state machine
    let state_struct = self.create_state_machine_struct(func, &await_points);

    // 3. Créer la fonction poll(state*, event_loop*) -> i8 (0=pending, 1=ready, 2=error)
    let poll_fn = self.create_poll_function(func, &state_struct, &await_points);

    // 4. Créer la fonction d'entrée (alloue la state machine, l'enregistre dans l'event loop)
    self.create_async_entry_function(func, &state_struct, poll_fn)?;

    Ok(())
}

fn collect_await_points(block: &Block) -> Vec<AwaitPoint> {
    let mut points = Vec::new();
    let mut counter = 0u32;

    visit_all_expressions(block, |expr| {
        if let ExpressionKind::Await(inner) = &expr.kind {
            points.push(AwaitPoint {
                id: counter,
                expr: inner.clone(),
                span: expr.span,
            });
            counter += 1;
        }
    });

    points
}
```

---

## 8. Event Loop

### Architecture

```
Thread principal (ou thread pool pour HTTP)
    │
    ▼ axle_event_loop_run()
    │
    ├─ epoll_wait() / kqueue() — attend que n'importe quel fd soit prêt
    │
    ├─ Pour chaque fd prêt :
    │   → Trouver la state machine associée
    │   → Appeler poll(state, loop)
    │   │
    │   ├─ Retourne PENDING → ré-enregistrer pour la prochaine I/O
    │   └─ Retourne READY   → compléter l'AsyncFuture<T>
    │
    └─ Répéter
```

### Runtime Rust

```rust
// crates/axle_runtime/src/event_loop.rs

#[cfg(target_os = "linux")]
use libc::{epoll_create1, epoll_ctl, epoll_wait, EPOLLIN, EPOLLOUT, EPOLLET};

pub struct EventLoop {
    epoll_fd: i32,
    // Map fd → (state_machine_ptr, poll_fn_ptr, next_state)
    pending: HashMap<i32, PendingTask>,
}

pub struct PendingTask {
    state_ptr: *mut u8,
    poll_fn:   unsafe extern "C" fn(*mut u8, *mut EventLoop) -> i8,
}

impl EventLoop {
    pub fn new() -> Self {
        let fd = unsafe { epoll_create1(0) };
        Self { epoll_fd: fd, pending: HashMap::new() }
    }

    pub fn register(&mut self, fd: i32, task: PendingTask) {
        let mut event = libc::epoll_event {
            events: (EPOLLIN | EPOLLET) as u32,
            u64: fd as u64,
        };
        unsafe { epoll_ctl(self.epoll_fd, libc::EPOLL_CTL_ADD, fd, &mut event); }
        self.pending.insert(fd, task);
    }

    pub fn run(&mut self) {
        let mut events = vec![libc::epoll_event { events: 0, u64: 0 }; 1024];
        loop {
            let n = unsafe {
                epoll_wait(self.epoll_fd, events.as_mut_ptr(), 1024, -1)
            };
            for i in 0..n as usize {
                let fd = events[i].u64 as i32;
                if let Some(task) = self.pending.remove(&fd) {
                    let result = unsafe { (task.poll_fn)(task.state_ptr, self) };
                    if result == 0 { /* PENDING → re-enregistré par poll */ }
                    if result == 1 { /* READY → AsyncFuture complétée */ }
                }
            }
        }
    }
}

// FFI exports (noms depuis axle_common::abi)
#[no_mangle]
pub extern "C" fn __axle_async_spawn(poll_fn: *const u8, state_ptr: *mut u8) -> *mut u8 {
    // Créer une AsyncFuture, enregistrer la state machine dans l'event loop
    std::ptr::null_mut() // placeholder
}

#[no_mangle]
pub extern "C" fn __axle_async_register(
    loop_ptr: *mut u8,
    fd: i32,
    state_ptr: *mut u8,
    next_state: i32,
) {
    // Enregistrer le fd dans epoll, associé à la state machine
}

#[no_mangle]
pub extern "C" fn __axle_async_result(state_ptr: *mut u8) -> *mut u8 {
    // Récupérer le résultat de l'I/O complétée
    std::ptr::null_mut()
}
```

---

## 9. Exemples Complets

### Serveur HTTP haute performance

```axle
import { HttpServer, Request, Response } from "std/http";
import { Database, Connection } from "std/database";

Database db = Database.connect("postgresql://localhost/mydb");

async Response getUser(Request req) throws DatabaseException {
    string id = req.params.get("id");
    // await est non-bloquant — le thread est libéré pendant la requête DB
    ResultSet rs = await db.query("SELECT * FROM users WHERE id = ?", [id]);
    if (rs.next()) {
        string json = "{ \"id\": \"${id}\", \"name\": \"${rs.getString("name")}\" }";
        return Response.json(200, json);
    }
    return Response.text(404, "User not found");
}

public void main() {
    HttpServer server = new HttpServer(8080);
    server.get("/users/:id", (Request req, Response res) => {
        // L'handler peut être async
        AsyncFuture<Response> future = getUser(req);
        // Le serveur attend le résultat via l'event loop (non-bloquant)
        res.send(await future);
    });
    server.start();
}
```

### Agrégation de plusieurs sources async

```axle
import { AsyncFutures } from "std/thread";

async string aggregateData(long userId) throws HttpException, DatabaseException {
    // Lancer 3 requêtes en parallèle
    AsyncFuture<string>  userFuture    = fetchUserProfile(userId);
    AsyncFuture<int>     scoreFuture   = fetchUserScore(userId);
    AsyncFuture<boolean> premiumFuture = checkPremiumStatus(userId);

    // Attendre toutes les 3 simultanément (event loop les multiplex)
    ArrayList<object> results = await AsyncFutures.all([userFuture, scoreFuture, premiumFuture]);

    string profile = results.get(0) as string;
    int    score   = results.get(1) as int;
    boolean premium = results.get(2) as boolean;

    return "{ \"profile\": ${profile}, \"score\": ${score}, \"premium\": ${premium} }";
}
```

### Mix CPU-bound + I/O-bound

```axle
async Response handleAnalysis(Request req) {
    // I/O : charger les données (non-bloquant, state machine)
    string rawData = await fetchExternalData(req.params.get("source"));

    // CPU : analyse lourde (parallèle, thread pool)
    Future<AnalysisResult> analysisFuture = spawn runHeavyAnalysis(rawData);

    // I/O : pendant ce temps, charger les métadonnées (non-bloquant)
    Metadata meta = await db.fetchMetadata(req.params.get("id"));

    // Attendre l'analyse CPU (bloquant sur ce thread async, mais d'autres continuent)
    AnalysisResult result = analysisFuture.get();

    return Response.json(200, serializeResult(result, meta));
}
```

---

## 10. Critères de Validation

### Parser / Lexer
- [ ] `async void foo()` parsé correctement (is_async = true)
- [ ] `async string fetch()` avec type de retour parsé
- [ ] `await expr` parsé comme `ExpressionKind::Await`
- [ ] `async` dans les méthodes de classe

### Sémantique
- [ ] Fonction async → type de retour réel `AsyncFuture<T>`
- [ ] `await` dans fonction sync → E0241
- [ ] `await Future<T>` → E0243 avec hint "use .get()"
- [ ] `.get()` sur `AsyncFuture<T>` → E0244 avec hint "use await"
- [ ] `spawn asyncFn()` → E0240
- [ ] Appel d'async fn dans contexte sync → E0245

### Codegen
- [ ] Fonction async compilée en struct state machine + poll()
- [ ] Points await identifiés et numérotés correctement
- [ ] `__axle_async_spawn` appelé pour créer la state machine
- [ ] `__axle_async_register` appelé pour enregistrer dans l'event loop

### Runtime
- [ ] Event loop avec epoll (Linux) / kqueue (macOS) fonctionnel
- [ ] 10 000 connexions simultanées avec < 50 MB de mémoire
- [ ] Latence P99 < 10ms sous charge normale
- [ ] `AsyncFutures.all()` attend correctement plusieurs futures

### Tests
- [ ] Test hello-world async : `async void main() { print("hello"); }`
- [ ] Test fetch + await : GET HTTP simple
- [ ] Test parallélisme : 100 fetches en parallèle plus rapides que séquentiels
- [ ] Test error handling : exception dans une fonction async propagée correctement
- [ ] Benchmark : 10k connexions HTTP concurrentes, throughput > 50k req/s

---

## Résumé des règles spawn vs async (à mémoriser)

```
spawn fn()           → Thread OS → CPU-bound     → retourne Future<T>
async fn() + await   → State machine → I/O-bound → retourne AsyncFuture<T>

future.get()         → Bloque le thread courant (OK dans sync ou async)
await asyncFuture    → Non-bloquant (uniquement dans async fn)

ERREURS DE CONFUSION :
await Future<T>              → E0243 : "Use future.get() instead"
Future<T>.get() sur AsyncFuture → E0244 : "Use await in an async context"
spawn asyncFn()              → E0240 : "Cannot spawn an async function"
await syncResult()           → E0241 : "await outside async function"
```
