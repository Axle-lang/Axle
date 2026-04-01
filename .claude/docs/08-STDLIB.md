# 08 — BIBLIOTHÈQUE STANDARD (nexus_stdlib)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter la stdlib de Nexus — les modules fournis avec le langage.
> **Prérequis** : Compilateur fonctionnel (phases 01-07 complétées)
> **Crate** : `crates/nexus_stdlib/` + fichiers `.nx` dans `stdlib/`
> **Estimation** : 1.5-2 mois

---

## SOMMAIRE

1. [Architecture de la stdlib](#1-architecture)
2. [std/memory](#2-stdmemory)
3. [std/collections](#3-stdcollections)
4. [std/io](#4-stdio)
5. [std/thread](#5-stdthread)
6. [std/http](#6-stdhttp)
7. [std/json](#7-stdjson)
8. [std/crypto](#8-stdcrypto)
9. [std/datetime](#9-stddatetime)
10. [std/database](#10-stddatabase)
11. [std/ffi](#11-stdffi)
12. [std/testing](#12-stdtesting)
13. [Ordre d'implémentation](#13-ordre)
14. [Critères de validation](#14-validation)

---

## 1. Architecture

### Deux couches

```
Couche 1 : Runtime Rust (crates/nexus_runtime/)
  → Code Rust compilé et linké au binaire Nexus
  → Thread pool, allocateur, FFI bridge, OS wrappers

Couche 2 : Code Nexus (stdlib/std/*.nx)
  → Écrit en Nexus, utilise les builtins de la couche 1
  → Collections, HTTP, JSON, etc.
  → Compilé et distribué avec le compilateur
```

### Builtins (fonctions intrinsèques)

Ces fonctions sont codées en dur dans le codegen LLVM. Elles n'existent pas en source Nexus.

```
print(msg: string) : void          → appel printf / write(stdout)
sizeof<T>() : i64                  → constante LLVM
memcpy(dst, src, n) : void         → llvm.memcpy
memset(dst, val, n) : void         → llvm.memset
memcmp(a, b, n) : i32              → llvm.memcmp
```

### Convention d'import

```nexus
import { ArrayList, HashMap } from "std/collections";
import { Thread, Mutex, Channel } from "std/thread";
import { malloc, free } from "std/memory";
```

Le compilateur résout `"std/collections"` vers `stdlib/std/collections.nx` (ou le builtin correspondant).

---

## 2. std/memory

**Priorité : P0 (indispensable)**

### API publique

```nexus
/// Alloue sizeof(T) * count bytes sur le heap.
/// Retourne ptr<T> ou null si échec.
export function malloc<T>(count: i64) : ptr<T> | null;

/// Libère la mémoire pointée par ptr.
export function free<T>(ptr: ptr<T>) : void;

/// Copie n bytes de src vers dst.
export function memcpy(dst: ptr<u8>, src: ptr<u8>, n: i64) : void;

/// Initialise n bytes à la valeur val.
export function memset(dst: ptr<u8>, val: u8, n: i64) : void;

/// Compare n bytes. Retourne 0 si identiques.
export function memcmp(a: ptr<u8>, b: ptr<u8>, n: i64) : i32;
```

### Implémentation Rust (runtime)

```rust
// crates/nexus_runtime/src/allocator.rs
use std::alloc::{alloc, dealloc, Layout};

#[no_mangle]
pub extern "C" fn nexus_malloc(size: i64, align: i64) -> *mut u8 {
    if size <= 0 { return std::ptr::null_mut(); }
    unsafe {
        let layout = Layout::from_size_align(size as usize, align as usize).unwrap();
        let ptr = alloc(layout);
        if ptr.is_null() { return std::ptr::null_mut(); }
        ptr
    }
}

#[no_mangle]
pub extern "C" fn nexus_free(ptr: *mut u8, size: i64, align: i64) {
    if ptr.is_null() { return; }
    unsafe {
        let layout = Layout::from_size_align(size as usize, align as usize).unwrap();
        dealloc(ptr, layout);
    }
}
```

### Mapping LLVM

Dans le codegen, `malloc<T>(n)` est traduit en :

```llvm
%size = mul i64 %n, sizeof(T)
%ptr = call ptr @nexus_malloc(i64 %size, i64 alignof(T))
```

---

## 3. std/collections

**Priorité : P0**

### ArrayList<T>

```nexus
export class ArrayList<T> {
    data: ptr<T>;
    size: i64;
    capacity: i64;

    constructor() {
        this.capacity = 16;
        this.data = malloc<T>(this.capacity);
        this.size = 0;
    }

    /// Ajoute un élément à la fin. O(1) amorti.
    add(item: T) : void {
        if (this.size >= this.capacity) {
            this.grow();
        }
        *(this.data + this.size) = item;
        this.size++;
    }

    /// Retourne l'élément à l'index. O(1).
    get(index: i64) : T {
        if (index < 0 || index >= this.size) {
            throw IndexOutOfBoundsException { index: index, size: this.size };
        }
        return *(this.data + index);
    }

    /// Supprime l'élément à l'index. O(n).
    remove(index: i64) : void {
        if (index < 0 || index >= this.size) {
            throw IndexOutOfBoundsException { index: index, size: this.size };
        }
        // Shift left
        for (mut i = index; i < this.size - 1; i++) {
            *(this.data + i) = *(this.data + i + 1);
        }
        this.size--;
    }

    size() : i64 { return this.size; }
    isEmpty() : bool { return this.size == 0; }
    clear() : void { this.size = 0; }

    contains(item: T) : bool {
        for (mut i: i64 = 0; i < this.size; i++) {
            if (*(this.data + i) == item) { return true; }
        }
        return false;
    }

    /// Double la capacité.
    grow() : void {
        this.capacity = this.capacity * 2;
        var newData = malloc<T>(this.capacity);
        memcpy(newData as ptr<u8>, this.data as ptr<u8>, this.size * sizeof<T>());
        free(this.data);
        this.data = newData;
    }

    ~destructor() {
        if (this.data != null) { free(this.data); }
    }
}
```

### HashMap<K, V>

Implémentation : open addressing avec linear probing (simple, cache-friendly).

```nexus
export class HashMap<K, V> {
    keys: ptr<K>;
    values: ptr<V>;
    occupied: ptr<bool>;        // Slot occupé ?
    capacity: i64;
    size: i64;
    loadFactorThreshold: f64;   // Default 0.75

    constructor() {
        this.capacity = 16;
        this.size = 0;
        this.loadFactorThreshold = 0.75;
        this.keys = malloc<K>(this.capacity);
        this.values = malloc<V>(this.capacity);
        this.occupied = malloc<bool>(this.capacity);
        memset(this.occupied as ptr<u8>, 0, this.capacity);
    }

    put(key: K, value: V) : void { /* hash, probe, insert, resize if needed */ }
    get(key: K) : V | null { /* hash, probe, return */ }
    containsKey(key: K) : bool { /* hash, probe */ }
    remove(key: K) : void { /* hash, probe, mark deleted */ }
    size() : i64 { return this.size; }
    entries() : ArrayList<(K, V)> { /* iterate occupied slots */ }

    ~destructor() {
        free(this.keys); free(this.values); free(this.occupied);
    }
}
```

**Hash function** : FNV-1a pour les strings, identity hash pour les entiers.

---

## 4. std/io

**Priorité : P0**

```nexus
/// Ouvre un fichier. Retourne un FileHandle.
export function openFile(path: string, mode: string) : FileHandle throws IOException;

export class FileHandle implements Closable {
    fd: i32;
    path: string;

    read() : string throws IOException;
    readBytes(n: i64) : ptr<u8> throws IOException;
    readLine() : string | null throws IOException;
    write(data: string) : void throws IOException;
    writeBytes(data: ptr<u8>, n: i64) : void throws IOException;
    close() : void;
    size() : i64;
    
    ~destructor() { this.close(); }
}

/// Lecture complète d'un fichier.
export function readFile(path: string) : string throws IOException;

/// Écriture complète dans un fichier.
export function writeFile(path: string, content: string) : void throws IOException;

/// Vérifie si un fichier existe.
export function fileExists(path: string) : bool;

/// Liste les fichiers d'un répertoire.
export function listDir(path: string) : ArrayList<string> throws IOException;
```

### Implémentation Rust (wrappers OS)

```rust
// crates/nexus_runtime/src/io.rs
#[no_mangle]
pub extern "C" fn nexus_open_file(path: *const u8, path_len: i64, mode: *const u8, mode_len: i64) -> i32 {
    // Convertir les pointeurs en &str Rust, puis std::fs::File::open()
    // Retourner un file descriptor (i32)
}

#[no_mangle]
pub extern "C" fn nexus_read_file(fd: i32, buffer: *mut u8, n: i64) -> i64 {
    // std::io::Read, retourner le nombre de bytes lus
}

#[no_mangle]
pub extern "C" fn nexus_write_file(fd: i32, data: *const u8, n: i64) -> i64 { }

#[no_mangle]
pub extern "C" fn nexus_close_file(fd: i32) { }
```

---

## 5. std/thread

**Priorité : P0 (lié à la phase concurrence)**

```nexus
export class Thread {
    /// Lance une fonction dans un nouveau thread OS.
    static spawn(func: fn() : void) : Thread;
    join() : void;
    static sleep(ms: i64) : void;
    static yield() : void;
}

export class Mutex {
    lock() : void;
    unlock() : void;
    tryLock() : bool;
}

export class RWLock {
    readLock() : void;
    readUnlock() : void;
    writeLock() : void;
    writeUnlock() : void;
}

export class Semaphore {
    constructor(permits: i32);
    wait() : void;      // Acquiert un permit (bloque si 0)
    signal() : void;    // Relâche un permit
}

export class Channel<T> {
    constructor(bufferSize: i64);
    send(value: T) : void;                   // Bloquant si plein
    receive() : T throws ChannelClosedException;  // Bloquant si vide
    close() : void;
    isClosed() : bool;
}
```

### Runtime Rust

```rust
// Thread pool pour spawn
// crates/nexus_runtime/src/thread_pool.rs
use std::sync::{Arc, Mutex};
use std::collections::VecDeque;

pub struct ThreadPool {
    workers: Vec<std::thread::JoinHandle<()>>,
    task_queue: Arc<Mutex<VecDeque<Box<dyn FnOnce() + Send>>>>,
}

impl ThreadPool {
    pub fn new(size: usize) -> Self { /* Crée size threads qui attendent des tâches */ }
    pub fn submit(&self, task: Box<dyn FnOnce() + Send>) { /* Ajoute à la queue */ }
}

// Future<T> implementation
// crates/nexus_runtime/src/future.rs
pub struct NexusFuture<T> {
    result: Arc<Mutex<Option<Result<T, String>>>>,
    completed: Arc<std::sync::atomic::AtomicBool>,
    condvar: Arc<std::sync::Condvar>,
}

impl<T> NexusFuture<T> {
    pub fn await_result(&self, timeout_ms: Option<i64>) -> Result<T, String> { }
    pub fn then<U>(&self, callback: impl FnOnce(T) -> U) -> NexusFuture<U> { }
}
```

---

## 6. std/http

**Priorité : P0 (cas d'usage principal)**

```nexus
export class HttpServer {
    constructor(port: i32);

    get(path: string, handler: fn(Request, Response) : void) : void;
    post(path: string, handler: fn(Request, Response) : void) : void;
    put(path: string, handler: fn(Request, Response) : void) : void;
    delete(path: string, handler: fn(Request, Response) : void) : void;

    start() : void;   // Bloquant, lance le serveur
    stop() : void;
}

export struct Request {
    method: string,
    path: string,
    headers: HashMap<string, string>,
    body: string,
    params: HashMap<string, string>,    // Route params (:id)
    query: HashMap<string, string>,     // Query params (?key=val)
}

export class Response {
    status(code: i32) : Response;
    header(key: string, value: string) : Response;
    json(code: i32, data: any) : void;
    text(code: i32, body: string) : void;
    send(code: i32, body: ptr<u8>, length: i64) : void;
}
```

### Implémentation Runtime

Le serveur HTTP est implémenté en Rust (epoll/kqueue pour l'I/O multiplexing) et exposé via FFI.

```rust
// crates/nexus_runtime/src/http.rs
// Utilise soit un serveur custom minimal, soit hyper
// Chaque requête est dispatchée dans le thread pool
// Le handler Nexus est un pointeur de fonction appelé via FFI
```

### Routing

Pattern matching simple sur les paths :

```
"/users"      → exact match
"/users/:id"  → capture :id dans params
"/files/*"    → wildcard
```

---

## 7. std/json

**Priorité : P1**

```nexus
export class JSON {
    /// Parse un string JSON en valeur dynamique.
    static parse(input: string) : JsonValue throws JsonParseException;

    /// Sérialise une valeur en string JSON.
    static stringify(value: JsonValue) : string;
    static stringify(value: JsonValue, indent: i32) : string;  // Pretty print
}

export enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(string),
    Array(ArrayList<JsonValue>),
    Object(HashMap<string, JsonValue>),
}

// Accès facile
export function JsonValue.get(key: string) : JsonValue | null;   // Pour Object
export function JsonValue.getAt(index: i64) : JsonValue | null;  // Pour Array
export function JsonValue.asString() : string | null;
export function JsonValue.asInt() : i64 | null;
export function JsonValue.asBool() : bool | null;
```

### Implémentation

Parser JSON recursive descent (simple, ~300 lignes Nexus). Pas besoin de dépendance externe.

---

## 8. std/crypto

**Priorité : P1**

```nexus
export class Hash {
    static sha256(data: string) : string;      // Retourne hex
    static sha256(data: ptr<u8>, n: i64) : string;
    static md5(data: string) : string;
}

export class Random {
    static int(min: i64, max: i64) : i64;
    static float() : f64;                       // [0.0, 1.0)
    static bytes(n: i64) : ptr<u8>;            // n bytes aléatoires
    static uuid() : string;                     // UUID v4
}

export class Base64 {
    static encode(data: string) : string;
    static decode(data: string) : string throws Base64Exception;
}
```

---

## 9. std/datetime

**Priorité : P1**

```nexus
export class DateTime {
    year: i32;
    month: i32;
    day: i32;
    hour: i32;
    minute: i32;
    second: i32;
    millisecond: i32;

    static now() : DateTime;
    static fromTimestamp(ms: i64) : DateTime;
    toTimestamp() : i64;
    format(pattern: string) : string;           // "YYYY-MM-DD HH:mm:ss"
    add(ms: i64) : DateTime;
    diff(other: DateTime) : i64;               // Différence en ms
}

export function sleep(ms: i64) : void;          // Déjà dans std/thread mais re-exporté
```

---

## 10. std/database

**Priorité : P1**

```nexus
export class Database {
    static connect(connectionString: string) : Connection throws DatabaseException;
}

export class Connection implements Closable {
    query(sql: string, params: ArrayList<any>) : ResultSet throws DatabaseException;
    execute(sql: string, params: ArrayList<any>) : i64 throws DatabaseException;  // Rows affected
    close() : void;
    beginTransaction() : Transaction throws DatabaseException;
}

export class ResultSet {
    next() : bool;
    getString(column: string) : string | null;
    getInt(column: string) : i64 | null;
    getFloat(column: string) : f64 | null;
    getBool(column: string) : bool | null;
}

export class Transaction {
    commit() : void throws DatabaseException;
    rollback() : void;
}
```

Driver initial : PostgreSQL via libpq (FFI C).

---

## 11. std/ffi

**Priorité : P1**

```nexus
export function loadLibrary(path: string) : DynamicLibrary throws FFIException;

export class DynamicLibrary {
    getFunction(name: string) : ptr<void>;
    close() : void;
}
```

Implémentation via `dlopen`/`LoadLibrary` en Rust.

---

## 12. std/testing

**Priorité : P1**

```nexus
export function assert(condition: bool) : void throws AssertionException;
export function assert(condition: bool, message: string) : void throws AssertionException;
export function assertEqual<T>(expected: T, actual: T) : void throws AssertionException;
export function assertNotNull<T>(value: T | null) : void throws AssertionException;
export function assertThrows<E>(func: fn() : void) : void throws AssertionException;
```

---

## 13. Ordre d'Implémentation

```
Semaine 1-2 : std/memory (builtins, déjà fait dans le codegen)
Semaine 2-3 : std/collections (ArrayList, HashMap)
Semaine 3-4 : std/io (FileHandle, readFile, writeFile)
Semaine 4-5 : std/thread (Thread, Mutex, Channel — lié phase 07)
Semaine 5-6 : std/http (HttpServer, Request, Response)
Semaine 6-7 : std/json (parser, stringify)
Semaine 7-8 : std/testing, std/crypto, std/datetime, std/ffi, std/database
```

---

## 14. Critères de Validation

- [ ] `import { ArrayList } from "std/collections";` fonctionne
- [ ] ArrayList : add, get, remove, size, contains, for-each
- [ ] HashMap : put, get, remove, containsKey, entries
- [ ] FileHandle : open, read, write, close — avec RAII (destructor close)
- [ ] HttpServer : routes GET/POST, sert des requêtes HTTP réelles
- [ ] JSON : parse et stringify un document complexe
- [ ] spawn intégré avec le thread pool du runtime
- [ ] Channel : producer-consumer fonctionne sans deadlock
- [ ] Tests : chaque module a au moins 20 tests unitaires
- [ ] Un programme complet "API REST avec DB" compile et tourne

### Prochaine étape → `09-TOOLING-LSP.md` (quand prêt)
