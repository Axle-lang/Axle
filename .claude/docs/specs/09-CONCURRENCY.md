# 09 — CONCURRENCE (spawn, Thread, Future)

> **Destinataire** : Agent Claude Code
> **Objectif** : Spécifier et implémenter le modèle de concurrence basé sur les threads natifs.
> **Prérequis** : Compilateur fonctionnel (01-07), std/thread implémenté
> **Specs** : Model `spawn` + `Thread` + `Future<T>` + synchronisation Java-style
> **Estimation** : 3-4 semaines

---

## SOMMAIRE

1. [Philosophie — deux modèles distincts](#1-philosophie)
2. [spawn — Thread pool](#2-spawn)
3. [Thread — Thread dédié](#3-thread)
4. [Future<T> — Résultat asynchrone d'un spawn](#4-future)
5. [Synchronisation Java-style](#5-synchronisation)
6. [Channel<T> — Communication inter-thread](#6-channel)
7. [Modèle mémoire](#7-modèle-mémoire)
8. [Runtime Rust](#8-runtime-rust)
9. [Critères de validation](#9-critères-de-validation)

---

## 1. Philosophie — Deux Modèles Distincts

Axle sépare clairement deux cas d'usage :

| Modèle | Keyword | Usage | Thread ? | Retour |
|--------|---------|-------|---------|--------|
| **Thread pool** | `spawn expr` | CPU-bound, parallélisme | Oui (OS thread) | `Future<T>` |
| **Async/Await** | `async fn` + `await` | I/O-bound, concurrence | Non (state machine) | `AsyncFuture<T>` |

Ces deux modèles sont **incompatibles** :
- `spawn asyncFn()` → erreur de compilation (E0240)
- `await syncFn()` → erreur de compilation (E0241)
- `await Future<T>` → erreur de compilation (E0243)
- `syncFn().get()` sur une `AsyncFuture<T>` → erreur de compilation (E0244)

**Ce fichier couvre uniquement le modèle thread (spawn + Thread + Future<T>).**
L'async/await est couvert dans [10-ASYNC-AWAIT.md](10-ASYNC-AWAIT.md).

---

## 2. spawn — Thread Pool

### Syntaxe

```axle
// spawn suivi d'une expression (généralement un appel de fonction)
// Retourne Future<T> où T est le type de retour de la fonction

// Exemple 1 : spawn d'un appel simple
int result = computePrimes(1_000_000);  // Synchrone et bloquant

Future<int> f = spawn computePrimes(1_000_000);  // Non-bloquant
int result = f.get();  // Bloque jusqu'au résultat

// Exemple 2 : spawn avec timeout
Future<string> f = spawn fetchFromDB(userId);
string data = f.get(5000);  // Timeout 5 secondes (long, en ms)
// Si timeout dépassé : throws TimeoutException

// Exemple 3 : plusieurs spawn en parallèle
Future<int>    f1 = spawn computeA(data);
Future<string> f2 = spawn computeB(data);
Future<boolean> f3 = spawn verifyData(data);

int    a = f1.get();
string b = f2.get();
boolean ok = f3.get();

// Exemple 4 : spawn avec lambda (fonction courte)
Future<int> f = spawn (() => {
    int sum = 0;
    for (int i in 0..1000000) { sum += i; }
    return sum;
})();
```

### Règles sémantiques

```
spawn expr
  → expr DOIT être un appel de fonction (FunctionCall ou MethodCall ou Lambda)
  → La fonction appelée NE DOIT PAS être async
  → Le type de retour est Future<ReturnType>
  → La fonction est soumise au thread pool global
  → Si le thread pool est saturé, la tâche est mise en file d'attente
```

### Codegen

```rust
// Dans axle_codegen — ExpressionKind::Spawn(inner)
fn codegen_spawn(&mut self, inner: &Expression) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // 1. Obtenir le pointeur vers la fonction à exécuter
    let fn_ptr = self.codegen_function_pointer(inner)?;

    // 2. Appeler __axle_spawn(fn_ptr) → retourne ptr opaque vers Future<T>
    let spawn_fn = self.runtime_fns.get(axle_common::abi::ABI_SPAWN)
        .ok_or(CodegenError::MissingRuntimeFn { name: axle_common::abi::ABI_SPAWN })?;

    let result = self.builder.build_call(*spawn_fn, &[fn_ptr.into()], "future")
        .map_err(CodegenError::from)?;

    Ok(result.try_as_basic_value().left().unwrap())
}
```

---

## 3. Thread — Thread Dédié

La classe `Thread` permet de créer un thread OS dédié (hors thread pool).

```axle
import { Thread } from "std/thread";

// Thread dédié pour une tâche longue durée
Thread workerThread = new Thread(() => {
    while (running) {
        processQueue();
        Thread.sleep(100);
    }
});

workerThread.start();
// ... faire d'autres choses ...
workerThread.join();  // Attendre la fin

// Thread courant
long myId = Thread.currentId();
Thread.sleep(1000);  // Pause 1 seconde
```

### Différence spawn vs Thread

| | `spawn expr` | `Thread` |
|-|--------------|----------|
| Création | Via thread pool (réutilisation) | Thread OS dédié |
| Usage | Tâche courte, résultat unique | Tâche longue, boucle infinie |
| Retour | `Future<T>` avec résultat | Pas de retour direct |
| Coût | Faible (thread réutilisé) | Élevé (création OS) |

---

## 4. Future<T> — Résultat Asynchrone d'un spawn

### API

```axle
// Future<T> est retourné par spawn uniquement.
// Il n'est PAS utilisé avec async/await (voir AsyncFuture<T> dans 10-ASYNC-AWAIT.md).

Future<T> {
    // Attendre le résultat (bloque le thread courant)
    T get();

    // Attendre avec timeout. Lève TimeoutException si dépassé.
    T get(long timeoutMs) throws TimeoutException;

    // Callbacks (non-bloquants, exécutés dans le thread pool quand disponible)
    Future<U> then(fn(T) : U callback);
    Future<T> catch(fn(Exception) : T handler);

    // Vérifier sans bloquer
    boolean isDone();
    boolean isFailed();

    // Annuler si pas encore commencé
    boolean cancel();
}
```

### Utilitaires statiques

```axle
import { Future } from "std/thread";

// Attendre plusieurs Futures en parallèle
Future<ArrayList<T>> all  = Future.all(ArrayList<Future<T>> futures);
Future<T>            any  = Future.any(ArrayList<Future<T>> futures);  // Le plus rapide

// Exemple
ArrayList<Future<string>> futures = new ArrayList<Future<string>>();
futures.add(spawn fetchUser(1));
futures.add(spawn fetchUser(2));
futures.add(spawn fetchUser(3));

Future<ArrayList<string>> allFutures = Future.all(futures);
ArrayList<string> results = allFutures.get(10000);  // Timeout 10s
```

### Implémentation Runtime Rust

```rust
// crates/axle_runtime/src/future.rs

use std::sync::{Arc, Mutex, Condvar};
use std::sync::atomic::{AtomicBool, Ordering};

pub struct AxleFuture<T: Send + 'static> {
    result:    Arc<Mutex<Option<Result<T, String>>>>,
    completed: Arc<AtomicBool>,
    condvar:   Arc<(Mutex<bool>, Condvar)>,
}

impl<T: Send + 'static> AxleFuture<T> {
    pub fn new() -> (Self, AxleFutureResolver<T>) {
        let result    = Arc::new(Mutex::new(None));
        let completed = Arc::new(AtomicBool::new(false));
        let condvar   = Arc::new((Mutex::new(false), Condvar::new()));

        let future = Self {
            result:    Arc::clone(&result),
            completed: Arc::clone(&completed),
            condvar:   Arc::clone(&condvar),
        };
        let resolver = AxleFutureResolver { result, completed, condvar };
        (future, resolver)
    }

    pub fn get(&self, timeout_ms: Option<i64>) -> Result<T, String> {
        let (lock, cvar) = &*self.condvar;
        let mut done = lock.lock().unwrap();

        loop {
            if self.completed.load(Ordering::Acquire) { break; }
            if let Some(timeout) = timeout_ms {
                let (new_done, timed_out) = cvar.wait_timeout(
                    done,
                    std::time::Duration::from_millis(timeout as u64),
                ).unwrap();
                done = new_done;
                if timed_out.timed_out() {
                    return Err("TimeoutException".to_string());
                }
            } else {
                done = cvar.wait(done).unwrap();
            }
        }

        self.result.lock().unwrap().take()
            .expect("Future completed but no result")
    }

    pub fn is_done(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }
}

// FFI exports
#[no_mangle]
pub extern "C" fn axle_future_get(future_ptr: *mut u8) -> *mut u8 {
    // Cast vers AxleFuture<*mut u8>, appeler get()
    std::ptr::null_mut() // placeholder
}

#[no_mangle]
pub extern "C" fn axle_future_get_timeout(future_ptr: *mut u8, timeout_ms: i64) -> *mut u8 {
    std::ptr::null_mut() // placeholder
}

#[no_mangle]
pub extern "C" fn axle_future_free(future_ptr: *mut u8) {
    // Libérer la mémoire de la Future
}
```

---

## 5. Synchronisation Java-style

### Mutex implicite via `synchronized`

```axle
shared long counter = 0;

// synchronized sans argument → lock sur l'objet courant (this ou un lock global)
void increment() {
    synchronized {
        counter++;
    }
}

// synchronized avec un objet mutex explicite
Mutex myLock = new Mutex();
void criticalSection() {
    synchronized (myLock) {
        // Accès exclusif garanti
        counter++;
    }
}
```

**Codegen pour `synchronized (lock) { body }` :**

```
__axle_mutex_lock(lock_ptr)
<body>
__axle_mutex_unlock(lock_ptr)
```

### Mutex explicite (pour plus de contrôle)

```axle
import { Mutex } from "std/thread";

Mutex lock = new Mutex();

void writeData(string data) {
    lock.lock();
    try {
        doWrite(data);
    } finally {
        lock.unlock();  // Toujours déverrouiller, même si exception
    }
}

// Ou avec try-lock (non-bloquant)
boolean acquired = lock.tryLock();
if (acquired) {
    try { doWrite(data); }
    finally { lock.unlock(); }
}
```

### RWLock — Lecture simultanée, écriture exclusive

```axle
import { RWLock } from "std/thread";

RWLock rwl = new RWLock();

string read() {
    rwl.readLock();
    try { return sharedData; }
    finally { rwl.readUnlock(); }
}

void write(string data) {
    rwl.writeLock();
    try { sharedData = data; }
    finally { rwl.writeUnlock(); }
}
```

---

## 6. Channel<T> — Communication Inter-Thread

```axle
import { Channel } from "std/thread";

// Channel bounded (avec buffer)
Channel<string> ch = new Channel<string>(100);  // Buffer de 100 messages

// Producteur
Future<void> producer = spawn (() => {
    for (int i in 0..1000) {
        ch.send("message_${i}");  // Bloque si le buffer est plein
    }
    ch.close();
})();

// Consommateur
Future<void> consumer = spawn (() => {
    while (!ch.isClosed() || !ch.isEmpty()) {
        try {
            string msg = ch.receive();  // Bloque si vide
            process(msg);
        } catch (ChannelClosedException e) {
            break;
        }
    }
})();

producer.get();
consumer.get();
```

### Implémentation Runtime

```rust
// crates/axle_runtime/src/channel.rs

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Condvar};

pub struct AxleChannel<T: Send> {
    buffer:   Arc<Mutex<VecDeque<T>>>,
    capacity: usize,
    closed:   Arc<std::sync::atomic::AtomicBool>,
    not_empty: Arc<Condvar>,
    not_full:  Arc<Condvar>,
    lock:      Arc<Mutex<()>>,
}
```

---

## 7. Modèle Mémoire

### Variables `shared`

Une variable déclarée `shared` est accessible depuis plusieurs threads. La safety analysis (05) vérifie qu'elle est toujours accédée dans un bloc `synchronized` ou via un `Mutex`.

```axle
shared long globalCounter = 0;  // Accessible depuis tous les threads
shared ArrayList<string> messages = new ArrayList<string>();

// Accès protégé
void addMessage(string msg) {
    synchronized {
        messages.add(msg);
    }
}
```

### Variables `atomic`

Opérations atomiques sans lock pour les types primitifs.

```axle
atomic int requestCount = 0;   // Incrémentation atomique

void handleRequest() {
    requestCount++;  // Compilé en atomic increment (fetch_add)
    // ...
}
```

### Variables `volatile`

Empêche les optimisations CPU qui pourraient cacher les changements d'un autre thread.

```axle
volatile boolean shouldStop = false;

void worker() {
    while (!shouldStop) {   // shouldStop lu depuis la mémoire à chaque fois
        doWork();
    }
}
```

---

## 8. Runtime Rust

### Structure globale

```rust
// crates/axle_runtime/src/lib.rs

pub mod allocator;
pub mod thread_pool;
pub mod future;
pub mod channel;
pub mod sync;
pub mod io;
pub mod http;

// Initialisation du runtime (appelée depuis main() généré)
#[no_mangle]
pub extern "C" fn axle_runtime_init() {
    // Initialiser le thread pool avec num_cpus() threads
    // Initialiser l'event loop pour async/await
    // Initialiser le système de canaux
}

#[no_mangle]
pub extern "C" fn axle_runtime_shutdown() {
    // Attendre la fin de toutes les futures
    // Fermer le thread pool
    // Libérer les ressources
}
```

Le codegen injecte automatiquement `axle_runtime_init()` au début de `main()` et `axle_runtime_shutdown()` à la fin.

---

## 9. Critères de Validation

- [ ] `spawn fn()` soumet au thread pool et retourne `Future<T>`
- [ ] `future.get()` bloque et retourne la valeur
- [ ] `future.get(timeout)` lève `TimeoutException` si dépassé
- [ ] `Future.all(list)` attend tous les futures
- [ ] `Thread.start()` + `Thread.join()` fonctionnent
- [ ] `synchronized` génère lock/unlock autour du bloc
- [ ] `Mutex.lock()` / `Mutex.unlock()` en Axle fonctionnent
- [ ] `Channel.send()` / `Channel.receive()` sans deadlock
- [ ] `shared var` sans synchronized → E0303 dans axle_safety
- [ ] spawn sur fonction async → E0240 dans axle_sema
- [ ] Pas de confusion entre `Future<T>` (spawn) et `AsyncFuture<T>` (async fn)
- [ ] Tests de stress : 1000 spawns concurrents sans crash

**Prochaine étape** → [specs/10-ASYNC-AWAIT.md](10-ASYNC-AWAIT.md)
