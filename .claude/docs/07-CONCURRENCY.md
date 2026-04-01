# 07 — CONCURRENCY RUNTIME (nexus_runtime)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le runtime de concurrence : thread pool, spawn/Future, channels, mutex.
> **Prérequis** : Codegen basique (06) fonctionnel
> **Crate** : `crates/nexus_runtime/`
> **Note** : Ce crate est compilé en bibliothèque statique et linké à chaque programme Nexus.
> **Estimation** : 3-4 semaines

---

## SOMMAIRE

1. [Architecture du runtime](#1-architecture-du-runtime)
2. [Thread Pool](#2-thread-pool)
3. [spawn et Future<T>](#3-spawn-et-futuret)
4. [.then() / .catch() callbacks](#4-then--catch-callbacks)
5. [.await(timeout)](#5-awaittimeout)
6. [Channel<T>](#6-channelt)
7. [Mutex / RWLock / Semaphore](#7-mutex--rwlock--semaphore)
8. [Interface C (ABI exports)](#8-interface-c-abi-exports)
9. [Critères de validation](#9-critères-de-validation)

---

## 1. Architecture du Runtime

Le runtime Nexus est **minimal** — pas d'event loop, pas de scheduler complexe. C'est un wrapper autour des primitives OS (pthreads/Windows threads).

```
Programme Nexus compilé
    │
    ├── Code utilisateur (généré par nexus_codegen)
    │
    └── nexus_runtime (linké statiquement)
        ├── Thread Pool (N workers = nombre de CPU cores)
        ├── Future<T> (handle + état + résultat)
        ├── Channel<T> (queue thread-safe)
        └── Mutex/RWLock (wrappers OS)
```

### Implémentation en Rust avec ABI C

Le runtime est écrit en Rust mais expose une ABI C pour être appelé par le code LLVM IR généré.

```rust
// Chaque fonction publique du runtime a #[no_mangle] et extern "C"
#[no_mangle]
pub extern "C" fn __nexus_spawn(task_fn: extern "C" fn() -> *mut u8) -> *mut NexusFuture {
    // ...
}
```

---

## 2. Thread Pool

```rust
use std::sync::{Arc, Mutex, Condvar};
use std::collections::VecDeque;
use std::thread;

pub struct ThreadPool {
    workers: Vec<thread::JoinHandle<()>>,
    task_queue: Arc<(Mutex<VecDeque<Task>>, Condvar)>,
    shutdown: Arc<Mutex<bool>>,
}

type Task = Box<dyn FnOnce() + Send + 'static>;

impl ThreadPool {
    pub fn new(num_workers: usize) -> Self {
        let task_queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let shutdown = Arc::new(Mutex::new(false));
        let mut workers = Vec::with_capacity(num_workers);

        for _ in 0..num_workers {
            let queue = Arc::clone(&task_queue);
            let shutdown = Arc::clone(&shutdown);

            let handle = thread::spawn(move || {
                loop {
                    let task = {
                        let (lock, cvar) = &*queue;
                        let mut queue = lock.lock().unwrap();

                        while queue.is_empty() {
                            if *shutdown.lock().unwrap() {
                                return;
                            }
                            queue = cvar.wait(queue).unwrap();
                        }
                        queue.pop_front()
                    };

                    if let Some(task) = task {
                        task();
                    }
                }
            });
            workers.push(handle);
        }

        ThreadPool { workers, task_queue, shutdown }
    }

    pub fn submit(&self, task: Task) {
        let (lock, cvar) = &*self.task_queue;
        let mut queue = lock.lock().unwrap();
        queue.push_back(task);
        cvar.notify_one();
    }
}

// Singleton global du thread pool
lazy_static! {
    static ref GLOBAL_POOL: ThreadPool = ThreadPool::new(num_cpus::get());
}
```

---

## 3. spawn et Future<T>

```rust
use std::sync::{Arc, Mutex, Condvar};

#[repr(C)]
pub struct NexusFuture {
    state: Arc<FutureState>,
}

struct FutureState {
    result: Mutex<Option<*mut u8>>,  // Résultat brut (pointeur vers la valeur)
    error: Mutex<Option<*mut u8>>,   // Exception si erreur
    completed: Mutex<bool>,
    condvar: Condvar,
    // Callbacks
    then_callback: Mutex<Option<extern "C" fn(*mut u8)>>,
    catch_callback: Mutex<Option<extern "C" fn(*mut u8)>>,
}

/// Appelé par le code généré : `spawn fetchUser(123)`
/// Le codegen transforme `spawn expr` en :
/// 1. Créer une closure qui exécute expr
/// 2. Appeler __nexus_spawn(closure)
#[no_mangle]
pub extern "C" fn __nexus_spawn(
    task_fn: extern "C" fn() -> *mut u8,
) -> *mut NexusFuture {
    let state = Arc::new(FutureState {
        result: Mutex::new(None),
        error: Mutex::new(None),
        completed: Mutex::new(false),
        condvar: Condvar::new(),
        then_callback: Mutex::new(None),
        catch_callback: Mutex::new(None),
    });

    let state_clone = Arc::clone(&state);

    GLOBAL_POOL.submit(Box::new(move || {
        // Exécuter la tâche
        let result = std::panic::catch_unwind(|| {
            task_fn()
        });

        match result {
            Ok(value) => {
                *state_clone.result.lock().unwrap() = Some(value);
                // Appeler then callback si défini
                if let Some(cb) = state_clone.then_callback.lock().unwrap().take() {
                    cb(value);
                }
            }
            Err(_) => {
                // Erreur / exception
                // TODO: propager l'exception
                *state_clone.error.lock().unwrap() = Some(std::ptr::null_mut());
            }
        }

        *state_clone.completed.lock().unwrap() = true;
        state_clone.condvar.notify_all();
    }));

    Box::into_raw(Box::new(NexusFuture { state }))
}

/// future.await() — bloque jusqu'au résultat
#[no_mangle]
pub extern "C" fn __nexus_future_await(future: *mut NexusFuture) -> *mut u8 {
    let future = unsafe { &*future };
    let state = &future.state;

    let mut completed = state.completed.lock().unwrap();
    while !*completed {
        completed = state.condvar.wait(completed).unwrap();
    }

    state.result.lock().unwrap()
        .unwrap_or(std::ptr::null_mut())
}

/// future.await(timeout_ms) — bloque avec timeout
#[no_mangle]
pub extern "C" fn __nexus_future_await_timeout(
    future: *mut NexusFuture,
    timeout_ms: u64,
) -> *mut u8 {
    let future = unsafe { &*future };
    let state = &future.state;

    let mut completed = state.completed.lock().unwrap();
    if !*completed {
        let (new_completed, timeout_result) = state.condvar
            .wait_timeout(completed, std::time::Duration::from_millis(timeout_ms))
            .unwrap();
        completed = new_completed;
        if timeout_result.timed_out() && !*completed {
            // TODO: throw TimeoutException
            return std::ptr::null_mut();
        }
    }

    state.result.lock().unwrap()
        .unwrap_or(std::ptr::null_mut())
}

/// Libérer un Future
#[no_mangle]
pub extern "C" fn __nexus_future_free(future: *mut NexusFuture) {
    unsafe { drop(Box::from_raw(future)); }
}
```

---

## 4. .then() / .catch() Callbacks

```rust
#[no_mangle]
pub extern "C" fn __nexus_future_then(
    future: *mut NexusFuture,
    callback: extern "C" fn(*mut u8),
) -> *mut NexusFuture {
    let future = unsafe { &*future };
    let state = &future.state;

    // Si déjà complété, appeler immédiatement
    if *state.completed.lock().unwrap() {
        if let Some(result) = *state.result.lock().unwrap() {
            callback(result);
        }
    } else {
        *state.then_callback.lock().unwrap() = Some(callback);
    }

    // Retourner le même future pour le chaînage
    future as *const _ as *mut _
}

#[no_mangle]
pub extern "C" fn __nexus_future_catch(
    future: *mut NexusFuture,
    callback: extern "C" fn(*mut u8),
) -> *mut NexusFuture {
    let future = unsafe { &*future };
    *future.state.catch_callback.lock().unwrap() = Some(callback);
    future as *const _ as *mut _
}
```

---

## 5. await(timeout)

Déjà implémenté dans `__nexus_future_await_timeout` ci-dessus. Le codegen transforme :

```nexus
var user = result.await(timeout: 2000);
```

En :

```llvm
%result = call ptr @__nexus_future_await_timeout(ptr %future, i64 2000)
```

---

## 6. Channel<T>

```rust
use std::sync::{Arc, Mutex, Condvar};
use std::collections::VecDeque;

#[repr(C)]
pub struct NexusChannel {
    inner: Arc<ChannelInner>,
}

struct ChannelInner {
    buffer: Mutex<VecDeque<*mut u8>>,
    capacity: usize,
    closed: Mutex<bool>,
    not_empty: Condvar,
    not_full: Condvar,
}

#[no_mangle]
pub extern "C" fn __nexus_channel_new(capacity: u64) -> *mut NexusChannel {
    let inner = Arc::new(ChannelInner {
        buffer: Mutex::new(VecDeque::with_capacity(capacity as usize)),
        capacity: capacity as usize,
        closed: Mutex::new(false),
        not_empty: Condvar::new(),
        not_full: Condvar::new(),
    });
    Box::into_raw(Box::new(NexusChannel { inner }))
}

#[no_mangle]
pub extern "C" fn __nexus_channel_send(ch: *mut NexusChannel, value: *mut u8) -> i32 {
    let ch = unsafe { &*ch };
    let inner = &ch.inner;

    let mut buf = inner.buffer.lock().unwrap();

    // Attendre si le buffer est plein
    while buf.len() >= inner.capacity {
        if *inner.closed.lock().unwrap() { return -1; } // Channel fermé
        buf = inner.not_full.wait(buf).unwrap();
    }

    buf.push_back(value);
    inner.not_empty.notify_one();
    0 // Success
}

#[no_mangle]
pub extern "C" fn __nexus_channel_receive(ch: *mut NexusChannel) -> *mut u8 {
    let ch = unsafe { &*ch };
    let inner = &ch.inner;

    let mut buf = inner.buffer.lock().unwrap();

    while buf.is_empty() {
        if *inner.closed.lock().unwrap() {
            return std::ptr::null_mut(); // Channel fermé, rien à recevoir
        }
        buf = inner.not_empty.wait(buf).unwrap();
    }

    let value = buf.pop_front().unwrap();
    inner.not_full.notify_one();
    value
}

#[no_mangle]
pub extern "C" fn __nexus_channel_close(ch: *mut NexusChannel) {
    let ch = unsafe { &*ch };
    *ch.inner.closed.lock().unwrap() = true;
    ch.inner.not_empty.notify_all();
    ch.inner.not_full.notify_all();
}

#[no_mangle]
pub extern "C" fn __nexus_channel_free(ch: *mut NexusChannel) {
    unsafe { drop(Box::from_raw(ch)); }
}
```

---

## 7. Mutex / RWLock / Semaphore

Wrappers simples autour de `std::sync` :

```rust
#[no_mangle]
pub extern "C" fn __nexus_mutex_new() -> *mut std::sync::Mutex<()> {
    Box::into_raw(Box::new(std::sync::Mutex::new(())))
}

#[no_mangle]
pub extern "C" fn __nexus_mutex_lock(m: *mut std::sync::Mutex<()>) {
    let m = unsafe { &*m };
    let _guard = m.lock().unwrap();
    std::mem::forget(_guard); // Ne pas drop le guard — unlock explicite
}

#[no_mangle]
pub extern "C" fn __nexus_mutex_unlock(m: *mut std::sync::Mutex<()>) {
    // Note: cette implémentation est simplifiée
    // En pratique, il faut stocker le MutexGuard et le drop ici
    // → utiliser une structure custom
}

// Même pattern pour RWLock et Semaphore
```

---

## 8. Interface C (ABI exports)

Toutes les fonctions du runtime sont exposées avec `extern "C"` et `#[no_mangle]` :

| Fonction | Signature C | Usage |
|----------|------------|-------|
| `__nexus_spawn` | `void* (void* (*fn)())` | spawn expr |
| `__nexus_future_await` | `void* (void* future)` | future.await() |
| `__nexus_future_await_timeout` | `void* (void*, u64)` | future.await(timeout) |
| `__nexus_future_then` | `void* (void*, void (*cb)(void*))` | .then(cb) |
| `__nexus_future_catch` | `void* (void*, void (*cb)(void*))` | .catch(cb) |
| `__nexus_future_free` | `void (void*)` | Libérer un future |
| `__nexus_channel_new` | `void* (u64)` | Channel(capacity) |
| `__nexus_channel_send` | `i32 (void*, void*)` | ch.send(val) |
| `__nexus_channel_receive` | `void* (void*)` | ch.receive() |
| `__nexus_channel_close` | `void (void*)` | ch.close() |
| `__nexus_mutex_new` | `void* ()` | Mutex() |
| `__nexus_mutex_lock` | `void (void*)` | lock.lock() |
| `__nexus_mutex_unlock` | `void (void*)` | lock.unlock() |
| `__nexus_print` | `void (void*)` | print(string) |

Le runtime est compilé en `libnexus_runtime.a` et linké à chaque programme Nexus.

```bash
cargo build --release -p nexus_runtime
# Produit target/release/libnexus_runtime.a
```

---

## 9. Critères de Validation

### Cette phase est terminée quand :

- [ ] Un programme Nexus avec `spawn` + `.await()` fonctionne
- [ ] Le thread pool utilise tous les cores CPU
- [ ] Les Channels send/receive fonctionnent entre threads
- [ ] `.await(timeout: X)` timeout correctement
- [ ] `.then()` / `.catch()` exécutent les callbacks
- [ ] Mutex lock/unlock protège les sections critiques
- [ ] Pas de memory leaks dans le runtime (valgrind clean)
- [ ] Test de stress : 10,000 spawn concurrents sans crash

### Prochaine étape → `08-STDLIB.md`
