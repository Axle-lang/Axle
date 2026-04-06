# 08 — BIBLIOTHÈQUE STANDARD (axle_stdlib)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter la stdlib Axle — modules fournis avec le langage.
> **Prérequis** : Compilateur fonctionnel (phases 01-07)
> **Crate** : `crates/axle_runtime/` (code Rust) + fichiers `.axle` dans `stdlib/std/`
> **Estimation** : 1.5-2 mois

---

## SOMMAIRE

1. [Architecture deux couches](#1-architecture)
2. [Convention d'import](#2-convention-dimport)
3. [std/memory](#3-stdmemory)
4. [std/collections](#4-stdcollections)
5. [std/io](#5-stdio)
6. [std/thread](#6-stdthread)
7. [std/http](#7-stdhttp)
8. [std/json](#8-stdjson)
9. [std/crypto](#9-stdcrypto)
10. [std/datetime](#10-stddatetime)
11. [std/database](#11-stddatabase)
12. [std/ffi](#12-stdffi)
13. [std/testing](#13-stdtesting)
14. [Ordre d'implémentation](#14-ordre)
15. [Critères de validation](#15-validation)

---

## 1. Architecture

### Deux couches

```
Couche 1 : Runtime Rust (crates/axle_runtime/)
  → Code Rust compilé en libaxle_runtime.a
  → Linké statiquement dans chaque binaire Axle
  → Thread pool, allocateur, FFI OS, Future, Channel, Mutex

Couche 2 : Code Axle (stdlib/std/*.axle)
  → Écrits en Axle, compilés par le compilateur lui-même
  → Collections, HTTP, JSON, DateTime, etc.
  → Pré-parsés et injectés par axle_cli avant axle_sema
```

### Builtins (intrinsèques du codegen)

Ces fonctions sont hardcodées dans `axle_codegen`. Elles n'ont pas de fichier `.axle`.

```
print(msg: string) : void      → llvm printf / write(stdout)
sizeof<T>() : long             → constante LLVM sizeof
memcpy(dst, src, n) : void     → llvm.memcpy intrinsic
memset(dst, val, n) : void     → llvm.memset intrinsic
memcmp(a, b, n) : int          → llvm.memcmp intrinsic
```

---

## 2. Convention d'Import

Syntaxe JavaScript/Java :

```axle
// Depuis la stdlib standard
import { ArrayList, HashMap } from "std/collections";
import { Thread, Mutex, Channel } from "std/thread";
import { HttpServer, Request, Response } from "std/http";
import { JSON, JsonValue } from "std/json";
import { DateTime } from "std/datetime";
import { Hash, Random } from "std/crypto";
import { Database, Connection } from "std/database";
import { assert, assertEqual } from "std/testing";

// Depuis un fichier local
import { User, Role } from "./models";

// Avec alias
import { ArrayList as List } from "std/collections";
```

Le compilateur résout `"std/collections"` vers `stdlib/std/collections.axle`.

---

## 3. std/memory

**Priorité : P0 — Indispensable**

```axle
// stdlib/std/memory.axle

/// Alloue sizeof(T) * count bytes sur le heap.
/// Retourne ptr<T>? (null si allocation échoue).
export function malloc<T>(long count) : ptr<T>? {
    // Builtin : mappé directement sur axle_malloc() du runtime
}

/// Libère la mémoire pointée par p.
export function free<T>(ptr<T> p) : void {
    // Builtin : mappé directement sur axle_free() du runtime
}

/// Copie n bytes de src vers dst.
export function memcpy(ptr<byte> dst, ptr<byte> src, long n) : void { }

/// Initialise n bytes à la valeur val.
export function memset(ptr<byte> dst, byte val, long n) : void { }
```

### Implémentation Runtime Rust

```rust
// crates/axle_runtime/src/allocator.rs

#[no_mangle]
pub extern "C" fn axle_malloc(size: i64) -> *mut u8 {
    if size <= 0 { return std::ptr::null_mut(); }
    let layout = std::alloc::Layout::from_size_align(size as usize, 8).unwrap();
    unsafe { std::alloc::alloc(layout) }
}

#[no_mangle]
pub extern "C" fn axle_free(ptr: *mut u8) {
    // Note : sans la taille, on utilise un allocateur qui gère ça
    // (jemalloc ou tcmalloc recommandé pour la production)
    if ptr.is_null() { return; }
    // La taille est gérée par l'allocateur sous-jacent
    unsafe { libc::free(ptr as *mut libc::c_void); }
}
```

---

## 4. std/collections

**Priorité : P0**

### ArrayList<T>

```axle
// stdlib/std/collections.axle

export class ArrayList<T> {
    ptr<T>? data;
    long size;
    long capacity;

    constructor() {
        this.capacity = 16;
        this.data = malloc<T>(this.capacity);
        this.size = 0;
    }

    /// Ajoute un élément à la fin. O(1) amorti.
    void add(T item) {
        if (this.size >= this.capacity) {
            this.grow();
        }
        *(this.data + this.size) = item;
        this.size++;
    }

    /// Retourne l'élément à l'index. O(1).
    T get(long index) throws IndexOutOfBoundsException {
        if (index < 0 || index >= this.size) {
            throw IndexOutOfBoundsException { index: index, size: this.size };
        }
        return *(this.data + index);
    }

    /// Supprime l'élément à l'index. O(n).
    void remove(long index) throws IndexOutOfBoundsException {
        if (index < 0 || index >= this.size) {
            throw IndexOutOfBoundsException { index: index, size: this.size };
        }
        for (long i in index..this.size - 1) {
            *(this.data + i) = *(this.data + i + 1);
        }
        this.size--;
    }

    long size() { return this.size; }
    boolean isEmpty() { return this.size == 0; }
    void clear() { this.size = 0; }

    boolean contains(T item) {
        for (long i in 0..this.size) {
            if (*(this.data + i) == item) { return true; }
        }
        return false;
    }

    void grow() {
        this.capacity = this.capacity * 2;
        ptr<T>? newData = malloc<T>(this.capacity);
        memcpy(newData as ptr<byte>, this.data as ptr<byte>, this.size * sizeof<T>());
        free(this.data);
        this.data = newData;
    }

    ~destructor() {
        if (this.data != null) { free(this.data); }
    }
}
```

### HashMap<K, V>

```axle
export class HashMap<K, V> {
    ptr<K>? keys;
    ptr<V>? values;
    ptr<boolean>? occupied;
    long capacity;
    long size;
    double loadFactorThreshold;   // 0.75 par défaut

    constructor() {
        this.capacity = 16;
        this.size = 0;
        this.loadFactorThreshold = 0.75;
        this.keys     = malloc<K>(this.capacity);
        this.values   = malloc<V>(this.capacity);
        this.occupied = malloc<boolean>(this.capacity);
        memset(this.occupied as ptr<byte>, 0, this.capacity);
    }

    void put(K key, V value) { /* hash, linear probe, insérer, resize si nécessaire */ }
    V? get(K key) { /* hash, linear probe, retourner ou null */ }
    boolean containsKey(K key) { /* hash, probe */ }
    void remove(K key) { /* hash, probe, marquer tombstone */ }
    long size() { return this.size; }

    ~destructor() {
        free(this.keys);
        free(this.values);
        free(this.occupied);
    }
}
```

**Fonction de hash** : FNV-1a pour les strings, identity hash pour les entiers.

---

## 5. std/io

**Priorité : P0**

```axle
// stdlib/std/io.axle

/// Ouvre un fichier. Mode : "r", "w", "a", "rb", "wb"
export function openFile(string path, string mode) : FileHandle throws IOException;

export class FileHandle implements Closable {
    int fd;
    string path;

    string read()                   throws IOException;
    ptr<byte>? readBytes(long n)    throws IOException;
    string? readLine()              throws IOException;
    void write(string data)         throws IOException;
    void writeBytes(ptr<byte> data, long n) throws IOException;
    void close();
    long size();

    ~destructor() { this.close(); }
}

export function readFile(string path) : string throws IOException;
export function writeFile(string path, string content) : void throws IOException;
export function fileExists(string path) : boolean;
export function listDir(string path) : ArrayList<string> throws IOException;
export function deleteFile(string path) : void throws IOException;
export function createDir(string path) : void throws IOException;
```

### Runtime Rust

```rust
// crates/axle_runtime/src/io.rs

#[no_mangle]
pub extern "C" fn axle_open_file(path: *const u8, path_len: i64, mode: *const u8, mode_len: i64) -> i32 {
    let path_str = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(path, path_len as usize)) };
    let mode_str = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(mode, mode_len as usize)) };
    // std::fs::OpenOptions, retourner fd via into_raw_fd()
    // Retourner -1 si erreur
    -1 // placeholder
}
```

---

## 6. std/thread

**Priorité : P0**

```axle
// stdlib/std/thread.axle

/// Thread natif (OS thread), distinct de spawn.
/// spawn utilise le thread pool interne, Thread crée un thread dédié.
export class Thread {
    constructor(fn() : void task);
    void start();
    void join();
    boolean isAlive();
    static void sleep(long ms);
    static long currentId();
}

export class Mutex {
    void lock();
    void unlock();
    boolean tryLock();

    ~destructor() { this.unlock(); }
}

export class RWLock {
    void readLock();
    void readUnlock();
    void writeLock();
    void writeUnlock();
}

export class Semaphore {
    constructor(int permits);
    void wait();      // Acquiert un permit (bloque si 0)
    void signal();    // Relâche un permit
}

export class Channel<T> {
    constructor(long bufferSize);
    void send(T value);
    T receive() throws ChannelClosedException;
    void close();
    boolean isClosed();
    boolean isEmpty();
}
```

### Runtime Rust — Thread Pool

```rust
// crates/axle_runtime/src/thread_pool.rs

use std::sync::{Arc, Mutex};
use std::collections::VecDeque;

pub struct ThreadPool {
    workers: Vec<std::thread::JoinHandle<()>>,
    sender: std::sync::mpsc::Sender<Task>,
}

type Task = Box<dyn FnOnce() + Send + 'static>;

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel::<Task>();
        let receiver = Arc::new(Mutex::new(receiver));
        let workers = (0..size).map(|_| {
            let rx = Arc::clone(&receiver);
            std::thread::spawn(move || {
                loop {
                    let task = rx.lock().unwrap().recv();
                    match task {
                        Ok(t) => t(),
                        Err(_) => break, // Channel fermé
                    }
                }
            })
        }).collect();
        Self { workers, sender }
    }

    pub fn submit(&self, task: Task) {
        self.sender.send(task).expect("Thread pool channel closed");
    }
}

// Singleton global (initialisé au démarrage du programme)
static THREAD_POOL: once_cell::sync::Lazy<ThreadPool> =
    once_cell::sync::Lazy::new(|| ThreadPool::new(num_cpus::get()));

#[no_mangle]
pub extern "C" fn axle_spawn(fn_ptr: *const u8) -> *mut u8 {
    // Créer un AxleFuture et soumettre fn_ptr au thread pool
    // Retourner un pointeur opaque vers le AxleFuture
    std::ptr::null_mut() // placeholder
}
```

---

## 7. std/http

**Priorité : P0 — Cas d'usage principal d'Axle**

```axle
// stdlib/std/http.axle

export class HttpServer {
    constructor(int port);

    void get(string path, fn(Request, Response) : void handler);
    void post(string path, fn(Request, Response) : void handler);
    void put(string path, fn(Request, Response) : void handler);
    void delete(string path, fn(Request, Response) : void handler);

    void start();   // Bloquant — lance le serveur sur le port
    void stop();
}

export struct Request {
    method: string,
    path: string,
    headers: HashMap<string, string>,
    body: string,
    params: HashMap<string, string>,    // Paramètres de route (:id)
    query: HashMap<string, string>,     // Paramètres query (?key=val)
}

export class Response {
    Response status(int code);
    Response header(string key, string value);
    void json(int code, string jsonBody);
    void text(int code, string body);
    void send(int code, ptr<byte>? body, long length);
}

export class HttpClient {
    static async string get(string url)              throws HttpException;
    static async string post(string url, string body) throws HttpException;
    static async string put(string url, string body)  throws HttpException;
    static async string delete(string url)            throws HttpException;
}
```

**Exemple d'usage :**

```axle
import { HttpServer, Request, Response } from "std/http";
import { JSON } from "std/json";

public void main() {
    HttpServer server = new HttpServer(8080);

    server.get("/users/:id", (Request req, Response res) => {
        string id = req.params.get("id");
        res.json(200, "{ \"id\": \"${id}\" }");
    });

    server.post("/users", (Request req, Response res) => {
        // req.body contient le JSON de la requête
        res.json(201, req.body);
    });

    print("Server started on port 8080");
    server.start();
}
```

---

## 8. std/json

**Priorité : P1**

```axle
// stdlib/std/json.axle

export class JSON {
    static JsonValue parse(string input) throws JsonParseException;
    static string stringify(JsonValue value);
    static string stringify(JsonValue value, int indent);  // Pretty print
}

export enum JsonValue {
    Null,
    Bool(boolean),
    Number(double),
    Str(string),
    Array(ArrayList<JsonValue>),
    Object(HashMap<string, JsonValue>),
}

// Méthodes d'accès sur JsonValue
export class JsonValue {
    JsonValue? get(string key);        // Pour Object
    JsonValue? getAt(long index);      // Pour Array
    string? asString();
    double? asNumber();
    boolean? asBool();
    boolean isNull();
}
```

---

## 9. std/crypto

**Priorité : P1**

```axle
// stdlib/std/crypto.axle

export class Hash {
    static string sha256(string data);
    static string sha256(ptr<byte> data, long n);
    static string sha512(string data);
    static string md5(string data);
    static string hmacSha256(string key, string data);
}

export class Random {
    static long   nextInt(long min, long max);
    static double nextDouble();            // [0.0, 1.0)
    static ptr<byte>? nextBytes(long n);
    static string uuid();                  // UUID v4
}

export class Base64 {
    static string encode(string data);
    static string decode(string data) throws Base64Exception;
}

export class AES {
    static string encrypt(string data, string key) throws CryptoException;
    static string decrypt(string data, string key) throws CryptoException;
}
```

---

## 10. std/datetime

**Priorité : P1**

```axle
// stdlib/std/datetime.axle

export class DateTime {
    int year;
    int month;        // 1-12
    int day;          // 1-31
    int hour;         // 0-23
    int minute;       // 0-59
    int second;       // 0-59
    int millisecond;  // 0-999

    static DateTime now();
    static DateTime fromTimestamp(long ms);   // Depuis epoch Unix en ms
    static DateTime parse(string s, string format) throws ParseException;

    long toTimestamp();                       // Vers epoch Unix en ms
    string format(string pattern);           // "YYYY-MM-DD HH:mm:ss"
    DateTime add(long ms);
    long diff(DateTime other);               // Différence en ms
    boolean isBefore(DateTime other);
    boolean isAfter(DateTime other);
}

export function sleep(long ms) : void;       // Pause du thread courant
```

---

## 11. std/database

**Priorité : P1**

```axle
// stdlib/std/database.axle

export class Database {
    static Connection connect(string connectionString) throws DatabaseException;
}

export class Connection implements Closable {
    ResultSet query(string sql, ArrayList<string> params) throws DatabaseException;
    long execute(string sql, ArrayList<string> params) throws DatabaseException;  // Retourne rows affected
    void close();
    Transaction beginTransaction() throws DatabaseException;
}

export class ResultSet {
    boolean next();
    string?  getString(string column);
    long?    getLong(string column);
    double?  getDouble(string column);
    boolean? getBoolean(string column);
    void     close();
}

export class Transaction {
    void commit()   throws DatabaseException;
    void rollback();
}
```

Driver initial : PostgreSQL via `libpq` (FFI C).

---

## 12. std/ffi

**Priorité : P1**

```axle
// stdlib/std/ffi.axle

export function loadLibrary(string path) : DynamicLibrary throws FFIException;

export class DynamicLibrary {
    ptr<void>? getFunction(string name);
    void close();

    ~destructor() { this.close(); }
}
```

Implémentation via `dlopen`/`LoadLibrary` en Rust.

---

## 13. std/testing

**Priorité : P1**

```axle
// stdlib/std/testing.axle

export function assert(boolean condition) : void throws AssertionException;
export function assert(boolean condition, string message) : void throws AssertionException;
export function assertEqual<T>(T expected, T actual) : void throws AssertionException;
export function assertNotNull<T>(T? value) : void throws AssertionException;
export function assertNull<T>(T? value) : void throws AssertionException;
export function assertThrows(fn() : void func) : void throws AssertionException;

export class TestSuite {
    void addTest(string name, fn() : void test);
    void run();
    void printResults();
}
```

---

## 14. Ordre d'Implémentation

```
Semaine 1-2  : std/memory       (builtins malloc/free, déjà partiellement dans codegen)
Semaine 2-3  : std/collections  (ArrayList, HashMap — nécessaires pour le reste)
Semaine 3-4  : std/io           (FileHandle, readFile, writeFile)
Semaine 4-5  : std/thread       (Thread, Mutex, Channel — nécessite le runtime)
Semaine 5-6  : std/http         (HttpServer, HttpClient — utilise le thread pool)
Semaine 6-7  : std/json         (parser/stringify, ~300 lignes Axle)
Semaine 7-8  : std/testing, std/crypto, std/datetime, std/ffi, std/database
```

---

## 15. Critères de Validation

- [ ] `import { ArrayList } from "std/collections";` fonctionne
- [ ] ArrayList : add, get, remove, size, contains, for-each
- [ ] HashMap : put, get, remove, containsKey, size
- [ ] FileHandle : open, read, write, close — RAII via destructeur
- [ ] HttpServer : routes GET/POST, sert des requêtes HTTP réelles
- [ ] JSON : parse et stringify un document avec nested objects
- [ ] `spawn` intégré avec le thread pool du runtime
- [ ] Channel : producer-consumer sans deadlock
- [ ] Tests : chaque module a au moins 20 tests unitaires
- [ ] Un programme "API REST + DB" compile et tourne

**Prochaine étape** → [specs/09-CONCURRENCY.md](09-CONCURRENCY.md)
