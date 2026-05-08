# 08 — BIBLIOTHÈQUE STANDARD (axle_stdlib)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter la stdlib Axle — modules fournis avec le langage.
> **Prérequis** : Compilateur fonctionnel (phases 01-07)
> **Crates** : `crates/axle_runtime/` (Rust runtime ABI),
> `crates/axle_stdlib/` (bitcode embedded + FFI native bindings),
> `crates/axle_stdlib_macros/` (`#[axle_native]` proc-macro),
> `crates/axle_stdlib/axle/` (modules `.axle` source).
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
  → Compilé en libaxle_runtime.a
  → Linké statiquement dans chaque binaire Axle
  → Thread pool, allocateur, Future, Channel, Mutex, I/O OS

Couche 2 : Code Axle (stdlib/std/*.axle)
  → Écrits en Axle, compilés par le compilateur lui-même
  → Collections, HTTP, JSON, DateTime, etc.
  → Pré-parsés et injectés par axle_cli avant axle_sema
```

### Builtins (intrinsèques du codegen)

Ces fonctions sont hardcodées dans `axle_codegen`. Elles n'ont pas de fichier `.axle`.

```
print(msg: string): void        → llvm printf / write(stdout)
sizeof<T>(): i64                → constante LLVM sizeof
memcpy(dst, src, n): void       → llvm.memcpy intrinsic
memset(dst, val, n): void       → llvm.memset intrinsic
```

---

## 2. Convention d'Import

```axle
import { ArrayList, HashMap }         from "std/collections";
import { Thread, Mutex, Channel }     from "std/thread";
import { HttpServer, Request, Response } from "std/http";
import { JSON, JsonValue }            from "std/json";
import { DateTime }                   from "std/datetime";
import { Hash, Random }               from "std/crypto";
import { Database, Connection }       from "std/database";
import { assert, assertEqual }        from "std/testing";

// Fichier local
import { User, Role }                 from "./models";

// Avec alias
import { ArrayList as List }          from "std/collections";
```

Le compilateur résout `"std/collections"` → `stdlib/std/collections.axle`.

---

## 3. std/memory

**Priorité : P0 — Indispensable**

```axle
// stdlib/std/memory.axle
// Builtin : mappés directement sur __axle_malloc / __axle_free du runtime
// (constantes ABI_MALLOC / ABI_FREE dans axle_common::abi).

public malloc<T>(count: i64): ptr<T> | null { }
public free<T>(p: ptr<T>): void { }
public memcpy(dst: ptr<byte>, src: ptr<byte>, n: i64): void { }
public memset(dst: ptr<byte>, val: byte, n: i64): void { }
```

### Runtime Rust

```rust
// crates/axle_runtime/src/allocator.rs

#[no_mangle]
pub extern "C" fn __axle_malloc(size: i64) -> *mut u8 {
    if size <= 0 { return std::ptr::null_mut(); }
    let layout = std::alloc::Layout::from_size_align(size as usize, 8).unwrap();
    unsafe { std::alloc::alloc(layout) }
}

#[no_mangle]
pub extern "C" fn __axle_free(ptr: *mut u8) {
    if ptr.is_null() { return; }
    unsafe { libc::free(ptr as *mut libc::c_void); }
}
```

---

## 4. std/collections

**Priorité : P0**

### ArrayList<T>

```axle
public class ArrayList<T> {
    private final data: ptr<T> | null
    private size: i64
    private capacity: i64

    public constructor()) {
        this.capacity = 16
        this.data = malloc<T>(this.capacity)
        this.size = 0
    }

    public add(item: T): void {
        if (this.size >= this.capacity) { this.grow() }
        // *this.data + this.size = item  (pointer arithmetic)
        this.size++
    }

    public get(index: i64): T throws IndexOutOfBoundsException {
        if (index < 0 || index >= this.size) {
            throw new IndexOutOfBoundsException { index: index, size: this.size }
        }
        // return *(this.data + index)
    }

    public remove(index: i64) throws IndexOutOfBoundsException {
        if (index < 0 || index >= this.size) {
            throw new IndexOutOfBoundsException { index: index, size: this.size }
        }
        for (const i of [index..(this.size - 1)]) {
            // *(this.data + i) = *(this.data + i + 1)
        }
        this.size--
    }

    public size(): i64 { return this.size }
    public isEmpty(): boolean { return this.size == 0 }
    public clear(): void { this.size = 0 }

    public contains(item: T): boolean {
        for (const i of [0..this.size]) {
            // if (*(this.data + i) == item) { return true }
        }
        return false
    }

    private grow(): void {
        this.capacity = this.capacity * 2
        const newData: ptr<T> | null = malloc<T>(this.capacity)
        memcpy(newData as ptr<byte>, this.data as ptr<byte>, this.size * sizeof<T>())
        free<T>(this.data)
        this.data = newData
    }

    destructor {
        if (this.data != null) { free<T>(this.data) }
    }
}
```

### HashMap<K, V>

```axle
public class HashMap<K, V> {
    private final keys: ptr<K> | null
    private final values: ptr<V> | null
    private final occupied: ptr<boolean> | null
    private capacity: i64
    private size: i64
    private loadFactorThreshold: f64

    public constructor()) {
        this.capacity = 16
        this.size = 0
        this.loadFactorThreshold = 0.75
        this.keys = malloc<K>(this.capacity)
        this.values = malloc<V>(this.capacity)
        this.occupied = malloc<boolean>(this.capacity)
        memset(this.occupied as ptr<byte>, 0, this.capacity)
    }

    public put(key: K, value: V): void { /* hash + linear probe + resize si load > threshold */ }
    public get(key: K): V | null { /* hash + probe, retourne null si absent */ }
    public containsKey(key: K): boolean { /* hash + probe */ }
    public remove(key: K): void { /* hash + probe + tombstone */ }
    public size(): i64 { return this.size }

    destructor {
        free<K>(this.keys)
        free<V>(this.values)
        free<boolean>(this.occupied)
    }
}
```

Hash : FNV-1a pour les strings, identity pour les entiers.

---

## 5. std/io

**Priorité : P0**

```axle
public openFile(string path, string mode) : FileHandle throws IOException;

public class FileHandle implements Closable {
    private final i32    fd;
    private final string path;

    string      read()                          throws IOException;
    ptr<byte>?  readBytes(i64 n)               throws IOException;
    string?     readLine()                      throws IOException;
    void        write(string data)              throws IOException;
    void        writeBytes(ptr<byte> data, i64 n) throws IOException;
    void        close();
    i64        size();

    destructor { this.close(); }
}

public readFile(string path)                       : string  throws IOException;
public writeFile(string path, string content)      : void    throws IOException;
public fileExists(string path)                     : boolean;
public listDir(string path)  : ArrayList<string>   throws IOException;
public deleteFile(string path)                     : void    throws IOException;
public createDir(string path)                      : void    throws IOException;
```

---

## 6. std/thread

**Priorité : P0**

```axle
// Thread dédié (hors thread pool) — pour boucles longues durée
public class Thread {
    constructor()fn() : void task);
    void start();
    void join();
    boolean isAlive();
    static void sleep(i64 ms);
    static i64 currentId();
}

public class Mutex {
    void    lock();
    void    unlock();
    boolean tryLock();
    destructor { this.unlock(); }
}

public class RWLock {
    void readLock();
    void readUnlock();
    void writeLock();
    void writeUnlock();
}

public class Semaphore {
    constructor()i32 permits);
    void wait();    // Acquiert un permit (bloque si 0)
    void signal();  // Relâche un permit
}

public class Channel<T> {
    constructor()i64 bufferSize);
    void send(T value);
    T    receive()  throws ChannelClosedException;
    void close();
    boolean isClosed();
    boolean isEmpty();
}
```

### Runtime Rust — Thread Pool

```rust
// crates/axle_runtime/src/thread_pool.rs

type Task = Box<dyn FnOnce() + Send + 'static>;

pub struct ThreadPool {
    workers: Vec<std::thread::JoinHandle<()>>,
    sender:  std::sync::mpsc::Sender<Task>,
}

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        let (sender, receiver)     = std::sync::mpsc::channel::<Task>();
        let receiver = std::sync::Arc::new(std::sync::Mutex::new(receiver));
        let workers  = (0..size).map(|_| {
            let rx = std::sync::Arc::clone(&receiver);
            std::thread::spawn(move || {
                loop {
                    match rx.lock().unwrap().recv() {
                        Ok(task) => task(),
                        Err(_)   => break,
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

static THREAD_POOL: std::sync::OnceLock<ThreadPool> =
    std::sync::OnceLock::new();

fn pool() -> &'static ThreadPool {
    THREAD_POOL.get_or_init(|| {
        let n = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        ThreadPool::new(n)
    })
}

#[no_mangle]
pub extern "C" fn axle_spawn(fn_ptr: *const u8) -> *mut u8 {
    // Créer un AxleFuture et soumettre fn_ptr au thread pool
    std::ptr::null_mut() // placeholder
}
```

---

## 7. std/http

**Priorité : P0 — Cas d'usage principal d'Axle**

```axle
public class HttpServer {
    constructor()i32 port);
    void get(string path,    fn(Request, Response) : void handler);
    void post(string path,   fn(Request, Response) : void handler);
    void put(string path,    fn(Request, Response) : void handler);
    void delete(string path, fn(Request, Response) : void handler);
    void start();   // Bloquant
    void stop();
}

export struct Request {
    method:  string,
    path:    string,
    headers: HashMap<string, string>,
    body:    string,
    params:  HashMap<string, string>,
    query:   HashMap<string, string>,
}

public class Response {
    Response status(i32 code);
    Response header(string key, string value);
    void json(i32 code, string jsonBody);
    void text(i32 code, string body);
    void send(i32 code, ptr<byte>? body, i64 length);
}

public class HttpClient {
    static async string get(string url)               throws HttpException;
    static async string post(string url, string body) throws HttpException;
    static async string put(string url, string body)  throws HttpException;
    static async string delete(string url)            throws HttpException;
}
```

**Exemple d'usage :**

```axle
import { HttpServer, Request, Response } from "std/http";

public void main() {
    HttpServer server = new HttpServer(8080);

    server.get("/users/:id", (Request req, Response res) => {
        string id = req.params.get("id");
        res.json(200, "{ \"id\": \"${id}\" }");
    });

    server.post("/users", (Request req, Response res) => {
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
public class JSON {
    static JsonValue parse(string input)            throws JsonParseException;
    static string    stringify(JsonValue value);
    static string    stringify(JsonValue value, i32 indent);
}

export enum JsonValue {
    Null,
    Bool(value: boolean),
    Number(value: double),
    Str(value: string),
    Array(items: ArrayList<JsonValue>),
    Object(fields: HashMap<string, JsonValue>)
}

// Méthodes sur JsonValue
public class JsonValueHelper {
    static JsonValue? get(JsonValue v, string key);
    static JsonValue? getAt(JsonValue v, i64 index);
    static string?    asString(JsonValue v);
    static double?    asNumber(JsonValue v);
    static boolean?   asBool(JsonValue v);
    static boolean    isNull(JsonValue v);
}
```

---

## 9. std/crypto

**Priorité : P1**

```axle
public class Hash {
    static string sha256(string data);
    static string sha512(string data);
    static string md5(string data);
    static string hmacSha256(string key, string data);
}

public class Random {
    static i64   nextInt(i64 min, i64 max);
    static f64 nextDouble();
    static string uuid();
}

public class Base64 {
    static string encode(string data);
    static string decode(string data) throws Base64Exception;
}

public class AES {
    static string encrypt(string data, string key) throws CryptoException;
    static string decrypt(string data, string key) throws CryptoException;
}
```

---

## 10. std/datetime

**Priorité : P1**

```axle
public class DateTime {
    private final i32 year;
    private final i32 month;        // 1-12
    private final i32 day;          // 1-31
    private final i32 hour;         // 0-23
    private final i32 minute;       // 0-59
    private final i32 second;       // 0-59
    private final i32 millisecond;  // 0-999

    static DateTime now();
    static DateTime fromTimestamp(i64 ms);
    static DateTime parse(string s, string format) throws ParseException;

    i64    toTimestamp();
    string  format(string pattern);
    DateTime add(i64 ms);
    i64    diff(DateTime other);
    boolean isBefore(DateTime other);
    boolean isAfter(DateTime other);
}

public sleep(i64 ms) : void;
```

---

## 11. std/database

**Priorité : P1**

```axle
public class Database {
    static Connection connect(string connectionString) throws DatabaseException;
}

public class Connection implements Closable {
    ResultSet query(string sql, ArrayList<string> params)  throws DatabaseException;
    i64 execute(string sql, ArrayList<string> params)     throws DatabaseException;
    void close();
    Transaction beginTransaction() throws DatabaseException;
}

public class ResultSet {
    boolean  next();
    string?  getString(string column);
    long?    getLong(string column);
    double?  getDouble(string column);
    boolean? getBoolean(string column);
    void     close();
}

public class Transaction {
    void commit()   throws DatabaseException;
    void rollback();
}
```

Driver initial : PostgreSQL via `libpq` (FFI C).

---

## 12. std/ffi

**Priorité : P1**

```axle
public loadLibrary(string path) : DynamicLibrary throws FFIException;

public class DynamicLibrary {
    ptr<void>? getFunction(string name);
    void close();
    destructor { this.close(); }
}
```

---

## 13. std/testing

**Priorité : P1**

```axle
public assert(boolean condition)                    : void throws AssertionException;
public assert(boolean condition, string message)    : void throws AssertionException;
public assertEqual<T>(T expected, T actual)         : void throws AssertionException;
public assertNotNull<T>(T? value)                   : void throws AssertionException;
public assertNull<T>(T? value)                      : void throws AssertionException;
public assertThrows(fn() : void func)               : void throws AssertionException;

public class TestSuite {
    void addTest(string name, fn() : void test);
    void run();
    void printResults();
}
```

---

## 14. Ordre d'Implémentation

```
Sem. 1-2  : std/memory       (malloc/free builtins)
Sem. 2-3  : std/collections  (ArrayList, HashMap)
Sem. 3-4  : std/io           (FileHandle, read/write)
Sem. 4-5  : std/thread       (Thread, Mutex, Channel + runtime thread pool)
Sem. 5-6  : std/http         (HttpServer, HttpClient)
Sem. 6-7  : std/json         (~300 lignes Axle)
Sem. 7-8  : std/testing, std/crypto, std/datetime, std/ffi, std/database
```

---

## 15. Critères de Validation

- [ ] `import { ArrayList } from "std/collections";` fonctionne
- [ ] ArrayList : add, get, remove, size, contains, for-each
- [ ] HashMap : put, get, remove, containsKey, size
- [ ] FileHandle : open, read, write, close — RAII via `destructor`
- [ ] HttpServer : routes GET/POST, sert des requêtes HTTP réelles
- [ ] JSON : parse et stringify avec nested objects
- [ ] `spawn` intégré avec le thread pool du runtime
- [ ] Channel : producer-consumer sans deadlock
- [ ] Chaque module a au moins 20 tests unitaires
- [ ] Un programme "API REST + DB" compile et tourne

**Prochaine étape** → [09-MEMORY.md](09-MEMORY.md)
(le sujet concurrence vit dans [`specs/10-ASYNC-AWAIT.md`](specs/10-ASYNC-AWAIT.md))

