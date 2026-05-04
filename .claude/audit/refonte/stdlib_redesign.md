# Axle stdlib — refonte complète

> **Périmètre** : tout `crates/axle_stdlib/` (axle/* + native/*).
> **Style cible** : Java-like (classes, streams, exceptions hiérarchisées, builders explicites) avec emprunts pragmatiques à TypeScript / Rust quand ça simplifie l'ergonomie.
> **Statut** : proposition d'architecture. Le détail d'implémentation (FFI marshalling, gestion des handles) est secondaire — on fixe d'abord la forme de l'API, puis on la lie au runtime.

---

## 1. État actuel (avant refonte)

Six fichiers `.axle` côté front-end + six fichiers `.rs` côté FFI :

```
crates/axle_stdlib/
├── axle/
│   ├── lang.axle          (31 L)   class Exception { code, message }
│   ├── system.axle        (25 L)   class System { exit / sleep / now }   ← static-style
│   ├── io.axle            (77 L)   File / BufferedReader / BufferedWriter / PrintWriter
│   ├── net.axle           (66 L)   Socket / ServerSocket / HttpClient
│   ├── collections.axle  (430 L)   Iterator / Collection / List / ArrayList / LinkedList /
│   │                                Map / HashMap / Set / HashSet (+ stub bodies)
│   ├── concurrent.axle   (180 L)   Thread / ReentrantLock / Channel / UnboundedChannel /
│   │                                BoundedChannel / Executor / ThreadPoolExecutor /
│   │                                AtomicInteger
│   └── prelude.toml                free_functions + types + internal symbols
└── native/
    ├── system.rs          (57 L)   3 natives
    ├── io.rs             (612 L)   ~25 natives (File, BR/BW/PW)
    ├── net.rs            (472 L)   ~20 natives
    ├── collections.rs    (278 L)   pure-Rust (jamais linké côté user)
    ├── concurrent.rs     (611 L)   ~30 natives (Thread, Lock, Channel, Atomic, Executor)
    ├── handles.rs        (113 L)   registre i32 → Box<dyn Any>
    ├── marshal.rs        (150 L)   AxleString / AxleException FFI shapes
    └── errors.rs          (25 L)
```

### 1.1 Ce qui ne va pas

| # | Symptôme | Détail |
|---|---|---|
| **1** | `lang.axle` quasi-vide | Pas de hiérarchie d'exceptions (`RuntimeException`, `IOException`, `IllegalArgumentException`, …). Tout hérite directement de `Exception`. |
| **2** | `system.axle` mélange API et hack parser | Le commentaire « parser accepts native fn only inside class bodies » trahit un compromis temporaire. `System` est une class à champ bidon `placeholder : i32`. |
| **3** | Pas de `cwd` / `argv` / `env` du tout | Pas de moyen pour un programme Axle de connaître ses arguments, son répertoire de travail, ses variables d'environnement. Trou critique. |
| **4** | Factory functions au lieu de constructeurs | `fileNew(path)`, `bufferedReaderNew(stream)`, `socketNew(h, p)`, `atomicIntegerNew(n)` — le sucre `new File("x")` existe pourtant. |
| **5** | `BufferedReader.inner : i32` exposé public | Détail d'implémentation (handle registry id) qui devrait être privé/opaque. |
| **6** | `collections.axle` stubs migrés ⚠️ partiel | Les `return null` ont été remplacés par `throw new UnsupportedOperationException(...)` (commit strict-null 43e65c1). Le côté Rust expose maintenant deux familles : `List<T>` / `Map<K,V>` / `Set<T>` (single-thread) et `ConcurrentList<T>` / `ConcurrentMap<K,V>` / `ConcurrentSet<T>` (mutex-protected) — split `native/collections.rs` shipped. Reste : raccorder les `.axle` definitions à ces impls via `#[axle_native]` pour ne plus throw. |
| **7** | Pas de Stream API | `BufferedReader.readLine()` boucle utilisateur — pas de `lines()` / `flatMap` / `filter` / `forEach` à la Java 8. |
| **8** | Pas de classe `String` exposée | `string` est un type primitif sans méthodes (`.length`, `.split`, `.trim`, `.toLowerCase`, `.startsWith`, …). |
| **9** | Pas de `Math` ni de `Random` | Pas de `Math.sqrt`, `Math.pow`, `Math.PI`, `Math.abs`, `Random.nextInt(n)`. |
| **10** | Pas de `Optional<T>` ni de `Result<T, E>` | Forcé d'utiliser `null` ou exceptions partout. |
| **11** | Pas de `Date` / `Instant` / `Duration` | `System.now() : i64` est un timestamp brut sans wrapper. |
| **12** | Pas de logger / formatage / Scanner stdin | `println` est tout, pas de lecture interactive ni de `printf`-style structuré. |
| **13** | `IOException` / `InterruptedException` mentionnés dans `throws` mais jamais déclarés | Le sema les laisse passer comme noms libres ; pas de classe à instancier. |
| **14** | `collections.axle::Iterator` côté Axle vs Rust `Vec<T>` côté FFI | Aucun pont — itérer un `ArrayList` côté user retourne `null` du stub. |

---

## 2. Choix de design — lignes directrices

### 2.1 Style général : Java first, emprunts pragmatiques

- **Classes + interfaces** comme citoyens de premier rang. `interface Iterable<T>` / `interface Closeable`.
- **Hiérarchie d'exceptions** profonde : `Throwable` → `Exception` → `RuntimeException` / `IOException` / `IllegalArgumentException` / etc.
- **AutoCloseable** style try-with-resources (Axle a déjà `try-resources` dans la grammar).
- **Streams** Java 8 : `Stream<T>` avec `map` / `filter` / `forEach` / `collect`. Mais on commence sans lambdas (le codegen ne les supporte pas) — on ship d'abord les itérateurs, les streams arrivent quand le lambda lowering est prêt.
- **`Optional<T>` + nullable explicite**. Axle a déjà `T?` en sema, on ajoute `Optional<T>` pour les pipelines fonctionnels.
- **Builder pattern** pour les constructions complexes : `HttpClient.Builder()`, `ProcessBuilder`.

### 2.2 Conventions de nommage

- **Classes** : `PascalCase` — `BufferedReader`, `HttpClient`, `ConcurrentHashMap`.
- **Méthodes** : `camelCase` — `readLine()`, `getInputStream()`, `setDaemon(b)`.
- **Constantes statiques** : `SCREAMING_SNAKE_CASE` — `Math.PI`, `Integer.MAX_VALUE`.
- **Modules** : `std/io`, `std/net`, `std/collections`, etc. (déjà en place).
- **Méthodes statiques** : marker `static` (à ajouter au parser si pas déjà supporté). Ex: `Math.abs(x)`, `File.exists(path)`.
- **Méthodes natives** : marker `native fn` (déjà en place).

### 2.3 Constructeurs vs factory functions

**Décision** : éliminer les factory functions globales (`fileNew`, `socketNew`, `atomicIntegerNew`, …). Tout passe par des constructeurs explicites :

```axle
// AVANT
let f : File = fileNew("hello.txt");
let pool : ThreadPoolExecutor = threadPoolExecutorNew(4, 8);

// APRÈS
let f : File = new File("hello.txt");
let pool : ThreadPoolExecutor = new ThreadPoolExecutor(4, 8);
```

Le codegen connaît déjà `HirCallTarget::Constructor` ; aucune feature manquante.

### 2.4 Champs privés

Les `inner : i32` (handle registry id) qui fuitaient en API publique deviennent des champs privés (`private inner : i32`). Le sema audit P5 a déjà branché la visibility check (E0004). Reste à activer le mot-clé `private` côté parser si pas déjà.

---

## 3. Question centrale : `cwd` / `argv` / `env` — où les exposer ?

Trois écoles de pensée :

### 3.1 Option A — Java : tout dans `System`

```axle
let argv : String[] = System.args();         // équivalent JVM main(String[] args)
let cwd  : String   = System.getProperty("user.dir");
let home : String   = System.getProperty("user.home");
let path : String   = System.getenv("PATH");
let lang : String?  = System.getenv("LANG"); // null si absent
System.setProperty("k", "v");                // mutable in-process
```

**Pros** :
- Cohérence avec le reste (déjà `System.exit`, `System.now`).
- Une seule classe à connaître.
- Nommage très stable (Java l'a depuis 1995).

**Cons** :
- `getProperty` mélange env système, propriétés JVM, et settings Axle dans un seul namespace flat.
- `argv` côté Java passe par `main(String[] args)` dans la signature de la fonction, pas via `System` — ce qui ne marche pas pour Axle où `fn main()` n'a pas d'arg.

### 3.2 Option B — TypeScript / Node : `process` global

```axle
let argv : String[] = Process.argv();        // ["axle.exe", "myapp.exe", "--flag", "input.txt"]
let cwd  : String   = Process.cwd();
let pid  : i64      = Process.pid();
let path : String?  = Process.env("PATH");   // env() = lookup, plat
Process.chdir("/tmp");                        // mutable
Process.exit(0);                              // doublon avec System.exit
```

**Pros** :
- Lisible et discoverable — `Process.*` colle au modèle mental du process Unix.
- `argv` est là où on l'attend.
- Le projet TS/JS le fait depuis 15 ans, le pattern est familier.

**Cons** :
- Double avec `System.exit` (les deux conventions coexistent en Node).
- `process.env` est un objet en TS, pas trivial à porter dans Axle (besoin d'une `Map`).

### 3.3 Option C — Hybride : `System` pour le runtime, `Process` pour le lifecycle

```axle
// std/system.axle — runtime constants & primitives
class System {
    static fn now() : i64;             // wall-clock millis
    static fn nanoTime() : i64;        // monotonic ns
    static fn lineSeparator() : String;
    static fn osName() : String;       // "Linux" / "Windows" / "macOS"
    static fn arch() : String;         // "x86_64" / "aarch64"
    static stdout : PrintWriter;       // singletons
    static stderr : PrintWriter;
    static stdin  : BufferedReader;
}

// std/process.axle — process state (mutable)
class Process {
    static fn args() : String[];       // CLI argv (sans le binary name à [0] — convention Java)
    static fn argv() : String[];       // alias TS-style (binary à [0])
    static fn cwd() : String;
    static fn chdir(path : String) : void throws IOException;
    static fn pid() : i64;
    static fn parentPid() : i64;
    static fn env(key : String) : String?;          // lookup
    static fn envAll() : Map<String, String>;       // snapshot
    static fn setEnv(key : String, value : String) : void;
    static fn exit(code : i32) : void;              // alias de System.exit
    static fn sleep(ms : i64) : void;               // déplacer ici depuis System
}
```

**Pros** :
- `System` reste « ce qui est inhérent au runtime » (clock, OS info, streams standard).
- `Process` reste « ce que cet exécutable particulier connaît de son lancement » (argv, cwd, env, pid).
- Séparation claire — l'utilisateur Java reconnaît `System.now()` ; l'utilisateur TS reconnaît `Process.argv()`.
- Pas de namespace fourre-tout `System.getProperty("user.dir")`.

**Cons** :
- Deux classes au lieu d'une.
- Un doublon délibéré (`Process.exit` ⇆ `System.exit`) — le doublon est explicite, pas magique.

### 3.4 Recommandation

**Option C — Hybride.** Le critère qui tranche : `argv` n'a rien à faire dans `System`. Il dépend du lancement particulier de cet exécutable, pas de la JVM/runtime. Java le passe en argument de `main` parce que sa machine virtuelle est multi-tenant ; nous compilons un binaire natif, l'argv est *une* propriété du process.

`Process.exit(code)` est gardé comme alias pour les habitudes Node ; `System.exit` reste la forme canonique. Le sema résout les deux vers le même `__axle_stdlib_system_exit` natif.

---

## 4. Architecture proposée — vue par module

### 4.1 `std/lang` — base types & exceptions

```
std/lang
├── interface Comparable<T>
│   └── compareTo(other : T) : i32
│
├── interface Iterable<T>
│   └── iterator() : Iterator<T>
│
├── interface Iterator<T>
│   ├── hasNext() : boolean
│   ├── next() : T
│   └── remove() : void throws UnsupportedOperationException     [default-throw]
│
├── interface Closeable
│   └── close() : void throws IOException
│
├── interface AutoCloseable extends Closeable
│   (try-with-resources hooks)
│
├── class Object
│   ├── equals(other : Object) : boolean                          [native, default ptr-eq]
│   ├── hashCode() : i32                                          [native]
│   ├── toString() : String                                       [native, "Class@addr"]
│   └── getClass() : String                                       [native]
│
├── class Throwable
│   ├── private message : String
│   ├── private cause : Throwable?
│   ├── private stackTrace : String[]
│   ├── constructor(message : String)
│   ├── constructor(message : String, cause : Throwable)
│   ├── getMessage() : String
│   ├── getCause() : Throwable?
│   ├── getStackTrace() : String[]
│   └── printStackTrace() : void
│
├── class Exception extends Throwable                             ┐
│   ├── (inherits Throwable's API)                                │
│   └── code : i32                                                │  hiérarchie
│                                                                 │  d'exceptions
├── class RuntimeException extends Exception                      │
├── class IllegalArgumentException extends RuntimeException       │
├── class IllegalStateException extends RuntimeException          │
├── class NullPointerException extends RuntimeException           │
├── class IndexOutOfBoundsException extends RuntimeException      │
├── class ArithmeticException extends RuntimeException            │
├── class ClassCastException extends RuntimeException             │
├── class UnsupportedOperationException extends RuntimeException  │
├── class NoSuchElementException extends RuntimeException         │
├── class ConcurrentModificationException extends RuntimeException│
└── class IOException extends Exception                           ┘
    ├── class FileNotFoundException extends IOException
    ├── class EOFException extends IOException
    ├── class InterruptedException extends Exception
    ├── class TimeoutException extends Exception
    └── class ParseException extends Exception
```

### 4.2 `std/text` — String + StringBuilder + parsing

> **Note** : `String` est aujourd'hui un type primitif côté HIR. La proposition est d'avoir une classe `String` *en plus* du primitif (les deux types convergent — `string` = `std/text::String` après prelude). Les méthodes statiques de `String` deviennent des extensions du primitif.

```
std/text
├── class String                                              [prelude — bare `string` keyword]
│   ├── length() : i32                                        [native]
│   ├── charAt(i : i32) : char throws IndexOutOfBoundsException [native]
│   ├── isEmpty() : boolean
│   ├── isBlank() : boolean
│   ├── trim() : String                                       [native]
│   ├── trimStart() : String
│   ├── trimEnd() : String
│   ├── toLowerCase() : String                                [native]
│   ├── toUpperCase() : String                                [native]
│   ├── startsWith(prefix : String) : boolean                 [native]
│   ├── endsWith(suffix : String) : boolean                   [native]
│   ├── contains(sub : String) : boolean
│   ├── indexOf(sub : String) : i32                           [native]
│   ├── lastIndexOf(sub : String) : i32                       [native]
│   ├── substring(start : i32) : String throws ...            [native]
│   ├── substring(start : i32, end : i32) : String            [native]
│   ├── split(separator : String) : String[]                  [native]
│   ├── replace(from : String, to : String) : String          [native]
│   ├── repeat(n : i32) : String
│   ├── concat(other : String) : String                       [== `+` operator]
│   ├── chars() : Iterator<char>
│   ├── lines() : Iterator<String>
│   ├── toBytes() : i8[]
│   ├── equals(other : String) : boolean
│   ├── equalsIgnoreCase(other : String) : boolean
│   ├── hashCode() : i32
│   ├── compareTo(other : String) : i32
│   │
│   ├── static fn valueOf(i : i32) : String                   [overloaded by primitive]
│   ├── static fn valueOf(l : i64) : String
│   ├── static fn valueOf(f : f32) : String
│   ├── static fn valueOf(d : f64) : String
│   ├── static fn valueOf(b : boolean) : String
│   ├── static fn valueOf(c : char) : String
│   ├── static fn fromBytes(bytes : i8[]) : String
│   ├── static fn join(sep : String, parts : String[]) : String
│   └── static fn format(fmt : String, args : Object[]) : String
│
├── class StringBuilder
│   ├── private buffer : i32                                  [opaque handle]
│   ├── constructor()
│   ├── constructor(initial : String)
│   ├── append(s : String) : StringBuilder                    [returns self for chaining]
│   ├── appendInt(i : i32) : StringBuilder
│   ├── appendLong(l : i64) : StringBuilder
│   ├── appendFloat(f : f32) : StringBuilder
│   ├── appendDouble(d : f64) : StringBuilder
│   ├── appendChar(c : char) : StringBuilder
│   ├── insert(offset : i32, s : String) : StringBuilder
│   ├── delete(start : i32, end : i32) : StringBuilder
│   ├── reverse() : StringBuilder
│   ├── length() : i32
│   ├── charAt(i : i32) : char
│   ├── clear() : void
│   └── toString() : String
│
└── class Integer / Long / Float / Double / Boolean / Char    [boxing wrappers]
    ├── static fn parseInt(s : String) : i32 throws ParseException
    ├── static fn parseLong(s : String) : i64 throws ParseException
    ├── static fn parseFloat(s : String) : f32 throws ParseException
    ├── static fn parseDouble(s : String) : f64 throws ParseException
    ├── static fn parseBool(s : String) : boolean throws ParseException
    │
    ├── static MIN_VALUE : i32     (for Integer)
    ├── static MAX_VALUE : i32
    └── ...
```

### 4.3 `std/io` — fichiers, streams, console

```
std/io
├── class File
│   ├── private path : String
│   ├── constructor(path : String)
│   │
│   ├── // Path queries
│   ├── exists() : boolean                                    [native]
│   ├── isFile() : boolean                                    [native]
│   ├── isDirectory() : boolean                               [native]
│   ├── canRead() : boolean                                   [native]
│   ├── canWrite() : boolean                                  [native]
│   ├── length() : i64 throws IOException                     [native]
│   ├── lastModified() : i64 throws IOException               [native]
│   ├── getName() : String                                    [basename]
│   ├── getParent() : String?                                 [dirname or null]
│   ├── getAbsolutePath() : String throws IOException         [native]
│   ├── getCanonicalPath() : String throws IOException        [native, resolves symlinks]
│   │
│   ├── // Mutation
│   ├── delete() : void throws IOException                    [native]
│   ├── renameTo(dest : File) : void throws IOException       [native]
│   ├── mkdir() : void throws IOException                     [native, single dir]
│   ├── mkdirs() : void throws IOException                    [native, recursive]
│   ├── createNewFile() : boolean throws IOException          [native, true if created]
│   │
│   ├── // Whole-file shortcuts (delegate to streams under the hood)
│   ├── readAllText() : String throws IOException             [== readAll today]
│   ├── readAllBytes() : i8[] throws IOException
│   ├── readAllLines() : String[] throws IOException
│   ├── writeAllText(content : String) : void throws IOException
│   ├── writeAllBytes(content : i8[]) : void throws IOException
│   ├── writeAllLines(lines : String[]) : void throws IOException
│   ├── appendText(content : String) : void throws IOException
│   │
│   ├── // Stream builders
│   ├── openReader() : BufferedReader throws IOException
│   ├── openWriter() : BufferedWriter throws IOException
│   ├── openWriter(append : boolean) : BufferedWriter throws IOException
│   ├── openInputStream() : InputStream throws IOException
│   ├── openOutputStream() : OutputStream throws IOException
│   │
│   ├── // Listing
│   ├── list() : String[] throws IOException                  [filenames in this dir]
│   ├── listFiles() : File[] throws IOException
│   │
│   ├── static fn createTemp(prefix : String, suffix : String) : File throws IOException
│   ├── static fn separator() : String                        ["/" or "\"]
│   └── static fn pathSeparator() : String                    [":" or ";"]
│
├── class Path                                                [Java 7 NIO style — optional layer]
│   ├── static fn of(parts : String[]) : Path
│   ├── resolve(other : String) : Path
│   ├── normalize() : Path
│   ├── toFile() : File
│   └── toString() : String
│
├── // ─── Stream hierarchy (raw bytes) ───
├── interface InputStream extends Closeable
│   ├── read() : i32 throws IOException                       [-1 at EOF]
│   ├── read(buf : i8[]) : i32 throws IOException
│   ├── read(buf : i8[], off : i32, len : i32) : i32 throws IOException
│   ├── readAllBytes() : i8[] throws IOException
│   ├── skip(n : i64) : i64 throws IOException
│   ├── available() : i32 throws IOException
│   └── close() : void throws IOException
│
├── interface OutputStream extends Closeable
│   ├── write(b : i32) : void throws IOException
│   ├── write(buf : i8[]) : void throws IOException
│   ├── write(buf : i8[], off : i32, len : i32) : void throws IOException
│   ├── flush() : void throws IOException
│   └── close() : void throws IOException
│
├── class FileInputStream implements InputStream
├── class FileOutputStream implements OutputStream
├── class ByteArrayInputStream implements InputStream
├── class ByteArrayOutputStream implements OutputStream
│
├── // ─── Reader / Writer hierarchy (chars) ───
├── interface Reader extends Closeable
│   ├── read() : i32 throws IOException                       [-1 EOF, else codepoint]
│   ├── readChar() : char throws IOException
│   ├── readBytes(buf : char[], off : i32, len : i32) : i32 throws IOException
│   └── close() : void throws IOException
│
├── interface Writer extends Closeable
│   ├── write(c : char) : void throws IOException
│   ├── writeString(s : String) : void throws IOException
│   ├── flush() : void throws IOException
│   └── close() : void throws IOException
│
├── class BufferedReader implements Reader
│   ├── private inner : i32                                   [private — handle]
│   ├── constructor(reader : Reader)
│   ├── constructor(stream : InputStream)
│   ├── readLine() : String? throws IOException               [native, null at EOF]
│   ├── readAllText() : String throws IOException             [native]
│   ├── readAllLines() : String[] throws IOException
│   ├── lines() : Iterator<String>                            [stream API]
│   └── close() : void throws IOException                     [native]
│
├── class BufferedWriter implements Writer
│   ├── private inner : i32
│   ├── constructor(writer : Writer)
│   ├── constructor(stream : OutputStream)
│   ├── writeString(s : String) : void throws IOException
│   ├── newLine() : void throws IOException                   [platform line.separator]
│   ├── flush() : void throws IOException
│   └── close() : void throws IOException
│
├── class PrintWriter implements Writer
│   ├── private inner : i32
│   ├── constructor(writer : Writer)
│   ├── constructor(stream : OutputStream)
│   ├── constructor(file : File) throws IOException
│   ├── print(o : Object) : void
│   ├── println(o : Object) : void
│   ├── println() : void                                      [empty line]
│   ├── printf(fmt : String, args : Object[]) : PrintWriter
│   ├── flush() : void throws IOException
│   └── close() : void throws IOException
│
├── class Scanner                                             [Java's stdin reader]
│   ├── constructor(stream : InputStream)
│   ├── constructor(file : File) throws IOException
│   ├── hasNext() : boolean
│   ├── hasNextLine() : boolean
│   ├── hasNextInt() : boolean
│   ├── next() : String
│   ├── nextLine() : String
│   ├── nextInt() : i32
│   ├── nextLong() : i64
│   ├── nextDouble() : f64
│   ├── nextBool() : boolean
│   └── close() : void
│
└── class Console                                             [convenience facade]
    ├── static fn print(o : Object) : void
    ├── static fn println(o : Object) : void
    ├── static fn println() : void
    ├── static fn printf(fmt : String, args : Object[]) : void
    ├── static fn readLine() : String?                        [stdin readline, null EOF]
    ├── static fn readInt() : i32 throws ParseException
    └── static fn readLine(prompt : String) : String?
```

> Les `print` / `println` libres du prélude actuel restent — ils délèguent à `Console.print` / `Console.println`.

### 4.4 `std/net` — TCP, HTTP

```
std/net
├── class InetAddress
│   ├── private host : String
│   ├── private addr : i32                                    [registry handle]
│   ├── constructor(host : String) throws IOException
│   ├── getHostName() : String
│   ├── getHostAddress() : String                             ["127.0.0.1"]
│   ├── isLoopback() : boolean
│   ├── isReachable(timeoutMs : i32) : boolean throws IOException
│   ├── static fn getByName(host : String) : InetAddress throws IOException
│   ├── static fn getLocalHost() : InetAddress throws IOException
│   └── static fn getLoopback() : InetAddress
│
├── class Socket implements Closeable
│   ├── private inner : i32
│   ├── constructor()                                         [unconnected]
│   ├── constructor(host : String, port : i32) throws IOException [connects]
│   ├── connect(host : String, port : i32) : void throws IOException
│   ├── connect(host : String, port : i32, timeoutMs : i32) : void throws IOException
│   ├── isConnected() : boolean
│   ├── isClosed() : boolean
│   ├── getInputStream() : InputStream throws IOException
│   ├── getOutputStream() : OutputStream throws IOException
│   ├── getInetAddress() : InetAddress
│   ├── getRemoteAddress() : String
│   ├── getRemotePort() : i32
│   ├── getLocalAddress() : String
│   ├── getLocalPort() : i32
│   ├── setReadTimeout(ms : i32) : void throws IOException
│   ├── setTcpNoDelay(b : boolean) : void throws IOException
│   ├── shutdownInput() : void throws IOException
│   ├── shutdownOutput() : void throws IOException
│   └── close() : void throws IOException
│
├── class ServerSocket implements Closeable
│   ├── private inner : i32
│   ├── constructor(port : i32) throws IOException            [bind + listen]
│   ├── constructor(port : i32, backlog : i32) throws IOException
│   ├── accept() : Socket throws IOException
│   ├── isBound() : boolean
│   ├── isClosed() : boolean
│   ├── getLocalPort() : i32
│   ├── setSoTimeout(ms : i32) : void throws IOException
│   └── close() : void throws IOException
│
├── // ─── HTTP layer ───
├── enum HttpMethod { GET, POST, PUT, DELETE, HEAD, PATCH, OPTIONS }
│
├── class HttpRequest
│   ├── private url : String
│   ├── private method : HttpMethod
│   ├── private headers : Map<String, String>
│   ├── private body : String?
│   ├── constructor(url : String, method : HttpMethod)
│   ├── header(name : String, value : String) : HttpRequest    [chaining]
│   ├── body(content : String) : HttpRequest
│   ├── getUrl() : String
│   ├── getMethod() : HttpMethod
│   ├── getHeaders() : Map<String, String>
│   └── getBody() : String?
│
├── class HttpResponse
│   ├── private status : i32
│   ├── private headers : Map<String, String>
│   ├── private body : String
│   ├── getStatus() : i32                                     [200, 404, …]
│   ├── isSuccess() : boolean                                 [200..=299]
│   ├── getHeader(name : String) : String?
│   ├── getHeaders() : Map<String, String>
│   └── getBody() : String
│
└── class HttpClient
    ├── private timeoutMs : i32
    ├── constructor()
    ├── constructor(timeoutMs : i32)
    ├── send(req : HttpRequest) : HttpResponse throws IOException [native]
    ├── // shortcuts
    ├── get(url : String) : HttpResponse throws IOException
    ├── post(url : String, body : String) : HttpResponse throws IOException
    ├── put(url : String, body : String) : HttpResponse throws IOException
    └── delete(url : String) : HttpResponse throws IOException
```

### 4.5 `std/collections` — vraies implémentations + Stream

```
std/collections
├── (interfaces déjà décrites dans std/lang : Iterable, Iterator, Collection)
│
├── interface List<T> extends Collection<T>
│   ├── get(i : i32) : T throws IndexOutOfBoundsException
│   ├── set(i : i32, v : T) : T
│   ├── addAt(i : i32, v : T) : void
│   ├── removeAt(i : i32) : T
│   ├── indexOf(v : T) : i32                                  [-1 si absent]
│   ├── lastIndexOf(v : T) : i32
│   └── subList(start : i32, end : i32) : List<T>
│
├── interface Set<T> extends Collection<T>
├── interface Map<K, V>
│   ├── put(k : K, v : V) : V?
│   ├── get(k : K) : V?
│   ├── getOrDefault(k : K, default : V) : V
│   ├── remove(k : K) : V?
│   ├── containsKey(k : K) : boolean
│   ├── containsValue(v : V) : boolean
│   ├── keySet() : Set<K>
│   ├── values() : Collection<V>
│   ├── entrySet() : Set<MapEntry<K, V>>
│   ├── putIfAbsent(k : K, v : V) : V?
│   ├── computeIfAbsent(k : K, supplier : ...) : V            [stream / lambda → tâche future]
│   ├── size() : i32
│   ├── isEmpty() : boolean
│   └── clear() : void
│
├── class MapEntry<K, V>
│   ├── private key : K
│   ├── private value : V
│   ├── getKey() : K
│   ├── getValue() : V
│   └── setValue(v : V) : V
│
├── // ─── Concrete impls (TOUTES délégant à axle_stdlib_collections natif) ───
├── class ArrayList<T> implements List<T>
│   ├── private inner : i32
│   ├── constructor()
│   ├── constructor(initialCapacity : i32)
│   ├── (méthodes List<T> — chacune routée vers axle_stdlib_collections_ArrayList_*)
│   └── trimToSize() : void
│
├── class LinkedList<T> implements List<T>, Deque<T>
├── class ArrayDeque<T> implements Deque<T>                   [stack + queue ops]
├── class HashMap<K, V> implements Map<K, V>
├── class TreeMap<K, V> implements Map<K, V>                  [sorted, requires Comparable]
├── class LinkedHashMap<K, V> implements Map<K, V>            [insertion order]
├── class HashSet<T> implements Set<T>
├── class TreeSet<T> implements Set<T>
├── class LinkedHashSet<T> implements Set<T>
│
├── interface Deque<T> extends List<T>
│   ├── push(v : T) : void                                    [front]
│   ├── pop() : T throws NoSuchElementException
│   ├── peek() : T?
│   ├── enqueue(v : T) : void                                 [back]
│   ├── dequeue() : T throws NoSuchElementException
│   └── peekLast() : T?
│
├── class Stream<T>                                           [Java 8 style — gated on lambda support]
│   ├── filter(pred : Predicate<T>) : Stream<T>
│   ├── map<R>(fn : Function<T, R>) : Stream<R>
│   ├── flatMap<R>(fn : Function<T, Stream<R>>) : Stream<R>
│   ├── forEach(fn : Consumer<T>) : void
│   ├── reduce(zero : T, fn : BiFunction<T, T, T>) : T
│   ├── collect(into : List<T>) : List<T>
│   ├── count() : i64
│   ├── findFirst() : T?
│   ├── anyMatch(pred : Predicate<T>) : boolean
│   ├── allMatch(pred : Predicate<T>) : boolean
│   ├── sorted() : Stream<T>
│   ├── distinct() : Stream<T>
│   ├── limit(n : i64) : Stream<T>
│   ├── skip(n : i64) : Stream<T>
│   ├── static fn of<T>(elements : T[]) : Stream<T>
│   ├── static fn empty<T>() : Stream<T>
│   └── static fn iterate<T>(seed : T, fn : Function<T, T>) : Stream<T>
│
└── class Collections                                         [static utilities]
    ├── static fn sort<T extends Comparable<T>>(list : List<T>) : void
    ├── static fn reverse<T>(list : List<T>) : void
    ├── static fn shuffle<T>(list : List<T>) : void
    ├── static fn min<T extends Comparable<T>>(list : List<T>) : T
    ├── static fn max<T extends Comparable<T>>(list : List<T>) : T
    ├── static fn frequency<T>(list : List<T>, target : T) : i32
    ├── static fn unmodifiable<T>(list : List<T>) : List<T>
    └── static fn emptyList<T>() : List<T>
```

### 4.6 `std/concurrent` — threads, locks, channels, atomics

```
std/concurrent
├── interface Runnable                                         [déjà existant]
│   └── run() : void
│
├── interface Callable<T>
│   └── call() : T throws Exception
│
├── class Thread
│   ├── private inner : i32
│   ├── constructor(task : Runnable)
│   ├── constructor(task : Runnable, name : String)
│   ├── start() : void                                        [native]
│   ├── join() : void throws InterruptedException             [native]
│   ├── join(timeoutMs : i64) : void throws InterruptedException
│   ├── interrupt() : void
│   ├── isInterrupted() : boolean
│   ├── isAlive() : boolean
│   ├── getName() : String
│   ├── setName(name : String) : void
│   ├── getId() : i64
│   ├── isDaemon() : boolean
│   ├── setDaemon(b : boolean) : void
│   ├── getPriority() : i32
│   ├── setPriority(p : i32) : void
│   │
│   ├── static fn currentThread() : Thread
│   ├── static fn sleep(ms : i64) : void throws InterruptedException
│   ├── static fn yield() : void
│   └── static fn activeCount() : i32
│
├── interface Lock
│   ├── lock() : void
│   ├── tryLock() : boolean
│   ├── tryLock(timeoutMs : i64) : boolean throws InterruptedException
│   ├── unlock() : void
│   └── newCondition() : Condition
│
├── class ReentrantLock implements Lock
│   ├── private inner : i32
│   ├── constructor()
│   ├── constructor(fair : boolean)
│   ├── lock() : void
│   ├── tryLock() : boolean
│   ├── unlock() : void
│   ├── isLocked() : boolean
│   ├── isHeldByCurrentThread() : boolean
│   ├── getHoldCount() : i32
│   └── newCondition() : Condition
│
├── class ReadWriteLock
│   ├── readLock() : Lock
│   └── writeLock() : Lock
│
├── interface Condition
│   ├── awaitFor() : void throws InterruptedException
│   ├── awaitForMillis(ms : i64) : boolean throws InterruptedException
│   ├── signal() : void
│   └── signalAll() : void
│
├── // ─── Channel hierarchy ───
├── interface Channel<T>
│   ├── send(value : T) : void throws InterruptedException
│   ├── trySend(value : T) : boolean
│   ├── receive() : T throws InterruptedException
│   ├── tryReceive() : T?
│   ├── isClosed() : boolean
│   └── close() : void
│
├── class UnboundedChannel<T> implements Channel<T>
├── class BoundedChannel<T> implements Channel<T>
│   └── constructor(capacity : i32)
│
├── // ─── Atomics ───
├── class AtomicInteger
│   ├── private inner : i32
│   ├── constructor()
│   ├── constructor(initial : i32)
│   ├── get() : i32
│   ├── set(v : i32) : void
│   ├── getAndSet(v : i32) : i32
│   ├── incrementAndGet() : i32                                [== `addAndGet(1)`]
│   ├── decrementAndGet() : i32
│   ├── addAndGet(delta : i32) : i32
│   ├── compareAndSet(expected : i32, update : i32) : boolean
│   └── compareAndExchange(expected : i32, update : i32) : i32
│
├── class AtomicLong (mêmes méthodes sur i64)
├── class AtomicBoolean
├── class AtomicReference<T>
│
├── // ─── Executors ───
├── interface Executor
│   └── execute(task : Runnable) : void
│
├── interface ExecutorService extends Executor
│   ├── submit(task : Runnable) : Future<Unit>
│   ├── submit<T>(task : Callable<T>) : Future<T>
│   ├── shutdown() : void                                     [graceful]
│   ├── shutdownNow() : List<Runnable>                         [forceful, returns pending]
│   ├── isShutdown() : boolean
│   ├── isTerminated() : boolean
│   └── awaitTermination(ms : i64) : boolean throws InterruptedException
│
├── class ThreadPoolExecutor implements ExecutorService
│   ├── private inner : i32
│   ├── constructor(coreThreads : i32, maxThreads : i32)
│   ├── (méthodes ExecutorService)
│   ├── getActiveCount() : i32
│   └── getCompletedTaskCount() : i64
│
└── class Executors                                           [factory class à la Java]
    ├── static fn newFixedThreadPool(n : i32) : ExecutorService
    ├── static fn newCachedThreadPool() : ExecutorService
    ├── static fn newSingleThreadExecutor() : ExecutorService
    └── static fn newScheduledThreadPool(n : i32) : ScheduledExecutorService
```

### 4.7 `std/system` — runtime info & standard streams

```
std/system
└── class System
    ├── // ─── Time ───
    ├── static fn now() : i64                                 [millis since epoch — déjà existe]
    ├── static fn nanoTime() : i64                            [monotonic, for benchmarks]
    │
    ├── // ─── OS / runtime info ───
    ├── static fn osName() : String                           ["Windows" / "Linux" / "macOS"]
    ├── static fn osVersion() : String
    ├── static fn arch() : String                             ["x86_64" / "aarch64"]
    ├── static fn lineSeparator() : String                    ["\n" / "\r\n"]
    ├── static fn fileSeparator() : String                    ["/" / "\"]
    ├── static fn pathSeparator() : String                    [":" / ";"]
    ├── static fn javaVersion() : String                      [-> axleVersion(), runtime tag]
    │
    ├── // ─── Standard streams (singletons exposed as static fields) ───
    ├── static stdin  : BufferedReader
    ├── static stdout : PrintWriter
    ├── static stderr : PrintWriter
    │
    ├── // ─── Process lifecycle (alias confort ; canonical lives in std/process) ───
    ├── static fn exit(code : i32) : void                     [native — déjà existe]
    ├── static fn gc() : void                                 [no-op for now, hint hook]
    │
    └── // ─── In-process settings (key/value, NOT env) ───
        static fn getProperty(key : String) : String?
        static fn setProperty(key : String, value : String) : void
```

### 4.8 `std/process` — argv / cwd / env / pid

```
std/process
└── class Process
    ├── // ─── CLI arguments ───
    ├── static fn args() : String[]                           [Java-style: SANS le binary name]
    ├── static fn argv() : String[]                           [TS-style: AVEC le binary name [0]]
    ├── static fn programName() : String                      [argv[0]]
    │
    ├── // ─── Working directory ───
    ├── static fn cwd() : String                              [absolute path]
    ├── static fn chdir(path : String) : void throws IOException
    │
    ├── // ─── Environment variables ───
    ├── static fn env(key : String) : String?                 [lookup, null si absent]
    ├── static fn envOrDefault(key : String, default : String) : String
    ├── static fn envAll() : Map<String, String>              [snapshot]
    ├── static fn setEnv(key : String, value : String) : void
    ├── static fn unsetEnv(key : String) : void
    │
    ├── // ─── Process identity ───
    ├── static fn pid() : i64
    ├── static fn parentPid() : i64
    │
    ├── // ─── Lifecycle ───
    ├── static fn exit(code : i32) : void                     [alias of System.exit]
    ├── static fn abort() : void                              [SIGABRT]
    ├── static fn sleep(ms : i64) : void
    │
    └── // ─── Spawning child processes (long-term, behind ProcessBuilder) ───
        // class ProcessBuilder { ... } — feature future
```

### 4.9 `std/math` — numeric utilities

```
std/math
└── class Math
    ├── // Constants
    ├── static PI    : f64                                    [3.141592653589793]
    ├── static E     : f64                                    [2.718281828459045]
    ├── static TAU   : f64                                    [2 * PI]
    │
    ├── // Absolute value (overloaded)
    ├── static fn abs(x : i32) : i32
    ├── static fn abs(x : i64) : i64
    ├── static fn abs(x : f32) : f32
    ├── static fn abs(x : f64) : f64
    │
    ├── // Min/max (overloaded)
    ├── static fn min(a : i32, b : i32) : i32
    ├── static fn min(a : i64, b : i64) : i64
    ├── static fn min(a : f64, b : f64) : f64
    ├── static fn max(a : i32, b : i32) : i32
    ├── static fn max(a : i64, b : i64) : i64
    ├── static fn max(a : f64, b : f64) : f64
    │
    ├── // Power / roots / logs
    ├── static fn pow(base : f64, exp : f64) : f64
    ├── static fn sqrt(x : f64) : f64
    ├── static fn cbrt(x : f64) : f64
    ├── static fn exp(x : f64) : f64
    ├── static fn log(x : f64) : f64                          [natural]
    ├── static fn log2(x : f64) : f64
    ├── static fn log10(x : f64) : f64
    │
    ├── // Trig
    ├── static fn sin(x : f64) : f64
    ├── static fn cos(x : f64) : f64
    ├── static fn tan(x : f64) : f64
    ├── static fn asin(x : f64) : f64
    ├── static fn acos(x : f64) : f64
    ├── static fn atan(x : f64) : f64
    ├── static fn atan2(y : f64, x : f64) : f64
    │
    ├── // Rounding
    ├── static fn floor(x : f64) : f64
    ├── static fn ceil(x : f64) : f64
    ├── static fn round(x : f64) : i64
    ├── static fn trunc(x : f64) : f64
    │
    └── // Misc
        static fn sign(x : f64) : f64                         [-1, 0, 1]
        static fn hypot(x : f64, y : f64) : f64
        static fn random() : f64                              [shortcut to Random.global().nextDouble()]
```

### 4.10 `std/random` — RNG

```
std/random
└── class Random
    ├── private inner : i32
    ├── constructor()                                         [seeded from System.nanoTime()]
    ├── constructor(seed : i64)
    ├── nextInt() : i32
    ├── nextInt(bound : i32) : i32                            [0..bound)]
    ├── nextInt(min : i32, max : i32) : i32                   [min..max)]
    ├── nextLong() : i64
    ├── nextFloat() : f32                                     [0.0..1.0)]
    ├── nextDouble() : f64
    ├── nextBool() : boolean
    ├── nextBytes(buf : i8[]) : void
    ├── nextGaussian() : f64                                  [N(0,1)]
    ├── shuffle<T>(arr : T[]) : void
    └── static fn global() : Random                           [shared, seeded once]
```

### 4.11 `std/time` — Date / Instant / Duration

```
std/time
├── class Instant                                             [moment in time, ns precision]
│   ├── private epochMillis : i64
│   ├── constructor(epochMillis : i64)
│   ├── toEpochMillis() : i64
│   ├── toEpochSeconds() : i64
│   ├── plusMillis(ms : i64) : Instant
│   ├── plusSeconds(s : i64) : Instant
│   ├── minusMillis(ms : i64) : Instant
│   ├── isAfter(other : Instant) : boolean
│   ├── isBefore(other : Instant) : boolean
│   ├── until(other : Instant) : Duration
│   ├── toString() : String                                   [ISO-8601]
│   ├── static fn now() : Instant                             [== System.now() wrapped]
│   ├── static fn ofEpochMillis(ms : i64) : Instant
│   └── static fn parse(s : String) : Instant throws ParseException
│
├── class Duration                                            [span of time]
│   ├── private millis : i64
│   ├── toMillis() : i64
│   ├── toSeconds() : i64
│   ├── toMinutes() : i64
│   ├── toHours() : i64
│   ├── plus(d : Duration) : Duration
│   ├── minus(d : Duration) : Duration
│   ├── multipliedBy(n : i64) : Duration
│   ├── isNegative() : boolean
│   ├── isZero() : boolean
│   ├── toString() : String                                   ["PT5M30S"]
│   ├── static fn ofMillis(ms : i64) : Duration
│   ├── static fn ofSeconds(s : i64) : Duration
│   ├── static fn ofMinutes(m : i64) : Duration
│   ├── static fn ofHours(h : i64) : Duration
│   └── static fn between(start : Instant, end : Instant) : Duration
│
└── class LocalDateTime                                       [calendar-aware, optional layer]
    ├── private year, month, day, hour, minute, second, nano : i32
    ├── getYear() : i32
    ├── getMonth() : i32
    ├── getDay() : i32
    ├── getHour() : i32
    ├── getMinute() : i32
    ├── getSecond() : i32
    ├── plusDays(d : i32) : LocalDateTime
    ├── plusHours(h : i32) : LocalDateTime
    ├── format(fmt : String) : String
    ├── toInstant() : Instant
    ├── static fn now() : LocalDateTime
    └── static fn parse(s : String, fmt : String) : LocalDateTime throws ParseException
```

### 4.12 `std/util` — Optional / Result + petits utilitaires

```
std/util
├── class Optional<T>
│   ├── private value : T?
│   ├── isPresent() : boolean
│   ├── isEmpty() : boolean
│   ├── get() : T throws NoSuchElementException
│   ├── orElse(default : T) : T
│   ├── orElseThrow(supplier : ...) : T throws Exception
│   ├── ifPresent(consumer : ...) : void                      [lambda — futur]
│   ├── map<R>(fn : ...) : Optional<R>
│   ├── filter(pred : ...) : Optional<T>
│   ├── static fn of<T>(value : T) : Optional<T>              [throws if null]
│   ├── static fn ofNullable<T>(value : T?) : Optional<T>
│   └── static fn empty<T>() : Optional<T>
│
├── class Result<T, E>                                        [Rust-like; complement to throws]
│   ├── isOk() : boolean
│   ├── isErr() : boolean
│   ├── unwrap() : T throws RuntimeException
│   ├── unwrapErr() : E
│   ├── unwrapOr(default : T) : T
│   ├── map<R>(fn : ...) : Result<R, E>
│   ├── mapErr<F>(fn : ...) : Result<T, F>
│   ├── static fn ok<T, E>(value : T) : Result<T, E>
│   └── static fn err<T, E>(error : E) : Result<T, E>
│
└── class Pair<A, B>
    ├── private first : A
    ├── private second : B
    ├── constructor(first : A, second : B)
    ├── getFirst() : A
    ├── getSecond() : B
    ├── toString() : String
    └── equals(other : Object) : boolean
```

### 4.13 Modules à laisser pour plus tard (mention seulement)

- `std/json` — `Json.parse` / `Json.stringify` + `JsonValue` ADT.
- `std/regex` — `Pattern.compile(re)` / `Matcher`.
- `std/encoding` — Base64, hex.
- `std/crypto` — SHA-256, HMAC (wrappers RustCrypto).
- `std/log` — Slf4j-style logger avec niveaux.
- `std/db` — JDBC-style PreparedStatement / ResultSet (gros chantier).

---

## 5. Hiérarchie d'exceptions — vue dédiée

Récap centralisé (déjà éparpillé dans 4.1) :

```
Throwable
├── Error                            (jamais à catcher — OOM, stack overflow)
│   ├── OutOfMemoryError
│   └── StackOverflowError
│
└── Exception
    ├── RuntimeException             (unchecked — pas obligé de throws)
    │   ├── NullPointerException
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    │
    ├── IOException                  (checked — throws obligatoire)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    │
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```

**Rule** : audit P5 sema vérifie déjà que tout `throw e` a un type qui dérive de `Exception`. Étendre la règle pour distinguer `RuntimeException` (unchecked, throws-clause optionnelle) vs `Exception` non-Runtime (checked, throws-clause obligatoire) — comme Java. C'est une feature sema (E0005 actuellement) à raffiner.

---

## 6. Plan de migration

### Phase 1 — Fondations (1-2 jours)

1. Activer `private` côté parser+sema si pas déjà supporté (les `field_layouts` + visibility sont là, manque juste le mot-clé devant les champs).
2. Activer `static fn` côté parser pour les méthodes de classe (existe déjà partiellement via prelude pour `exit`/`sleep`/`now` — formaliser).
3. Ajouter la hiérarchie d'exceptions complète dans `std/lang` (15 classes vides — héritent toutes de `Throwable`/`Exception`).
4. Migrer `Exception` actuel (`code`, `message`) vers `Throwable.message` + sous-classe `Exception { code }`.

### Phase 2 — `std/system` + `std/process` (1 jour)

5. Refactor `std/system.axle` → `class System` propre (pas de `placeholder`).
6. Créer `std/process.axle` + `native/process.rs` :
   - `args()` / `argv()` via `std::env::args()` Rust.
   - `cwd()` / `chdir()` via `std::env::current_dir()` / `set_current_dir`.
   - `env()` / `setEnv()` via `std::env::var` / `set_var`.
   - `pid()` via `std::process::id`.
7. Remplacer le prelude `exit` / `sleep` / `now` par des fns libres qui délèguent à `System.exit` / `Process.sleep` / `System.now`.

### Phase 3 — Strings (1-2 jours)

8. Créer `std/text/String.axle` + `native/text.rs` (les méthodes natives `length`, `trim`, `split`, etc.). Le prelude alias `string` → `std/text::String` (le primitif HIR `HirType::String` reste, mais ses méthodes deviennent celles de la classe).
9. `StringBuilder` + Integer/Long/Float/Double `parseX`.

### Phase 4 — IO refait (2-3 jours)

10. Hiérarchie `InputStream` / `OutputStream` / `Reader` / `Writer`.
11. `File` enrichi (mkdir, listFiles, getAbsolutePath, …).
12. `Scanner`, `PrintWriter` complet, `Console` facade.
13. Migration des samples utilisant `BufferedReader`/`BufferedWriter` actuels.

### Phase 5 — Collections vraies impls (3-4 jours)

14. Brancher `ArrayList` / `HashMap` / `HashSet` côté Axle aux impls Rust de `native/collections.rs` (qui existent déjà mais ne sont pas linkées). Implique de générer les `axle_native` symbols par méthode.
15. `LinkedList`, `ArrayDeque`, `TreeMap`, `TreeSet`, `LinkedHashMap`, `LinkedHashSet` — quand le générique côté codegen est prêt.
16. `Iterator` réel (les stubs `return null` doivent disparaître — déclencher `cargo test` sur des programmes Axle qui itèrent).

### Phase 6 — Concurrent enrichi (2 jours)

17. `AtomicLong`, `AtomicBoolean`, `AtomicReference<T>`.
18. `ReadWriteLock`, `Condition`, `CountDownLatch`, `Semaphore`.
19. `Executors` factory + `Future<T>` (bridge avec `Future` natif de l'audit P5).

### Phase 7 — Math / Random / Time (1-2 jours)

20. `Math` complet (constants + 30+ fns).
21. `Random` + global instance.
22. `Instant`, `Duration`, `LocalDateTime` (parsing ISO-8601 via la crate `chrono` ou similaire côté FFI).

### Phase 8 — Optional / Result / Stream (gated on lambdas)

23. `Optional<T>` / `Result<T, E>` — implémentables sans lambdas (les `map`/`filter`/`ifPresent` peuvent ship plus tard).
24. `Stream<T>` complet — attendre le lowering des lambdas / function pointers côté codegen.

### Phase 9 — Documentation & tests

25. Doc-comments Markdown sur chaque méthode publique.
26. Ajouter des samples par classe dans `tests/samples/compile_pass/stdlib/` qui exercent l'API end-to-end.
27. Mettre à jour `prelude.toml` avec les nouveaux types auto-importés (probablement : `String`, `Array`, `ArrayList`, `HashMap`, `HashSet`, `Optional`, `Math`, `System`, `Process`, `Console`, `Exception`).
28. README dédié `crates/axle_stdlib/README.md` listant toute l'API publique.

---

## 7. Points ouverts pour décision

| # | Question | Recommandation |
|---|---|---|
| 1 | `Process.argv` inclut-il le binary name à `[0]` ? | **Oui** pour la convention TS / Node ; `Process.args()` en parallèle pour la convention Java (sans le name). |
| 2 | `String` primitif vs classe ? | **Les deux** — alias prelude. Le primitif `string` reste pour `let s : string = "x"`, les méthodes viennent de la classe. |
| 3 | `Optional<T>` vs `T?` ? | **Les deux coexistent.** `T?` est natif et zero-cost ; `Optional<T>` est pour les pipelines fonctionnels (`.map().orElse()`). |
| 4 | `gc()` et `finalize()` ? | **Skip pour MVP.** Axle n'a pas de GC ; mettre des stubs no-op pour la compatibilité Java. |
| 5 | `null` vs `T?` partout ? | **`T?` strict.** `null` lit-comme `T?::None`. Sema rejette `null` dans une signature non-nullable. |
| 6 | Bigger numbers (`BigInteger`, `BigDecimal`) ? | **Phase 8+** — implique Rust `num` crate côté FFI. |
| 7 | I18n (`Locale`, `MessageFormat`) ? | **Hors scope** pour l'instant. |
| 8 | `Iterable<T>::forEach(consumer)` sans lambdas ? | **Oui** via `interface Consumer<T> { accept(t : T) : void; }` que l'utilisateur instancie comme une classe explicite (pattern Java pré-8). Stream / collect viennent plus tard. |

---

## 8. Critères de succès

À la fin de la refonte :

- [ ] Tous les fichiers `.axle` sous `axle/` sans stubs `// Stub` ni `return null` non-justifiés.
- [ ] Hiérarchie d'exceptions complète, `throw new IOException("msg")` valide partout.
- [ ] `Process.argv()` / `Process.cwd()` / `Process.env("HOME")` fonctionnent dans un `compile_pass` sample.
- [ ] `cargo test --workspace` ≥ baseline actuelle + 30-50 nouveaux samples par module stdlib.
- [ ] `bash tools/check_no_dummy_span.sh` + autres guards passent.
- [ ] `axle build hello.axle && ./hello.exe` reste ≤ 5s pour un fichier < 100 L.
- [ ] Le code des samples Euler n'utilise PLUS de factory `xxxNew(...)` — uniquement `new Xxx(...)`.

Le doc final `crates/axle_stdlib/README.md` (à écrire en Phase 9) reproduit l'arborescence ASCII de cette section §4 avec liens vers chaque fichier source.
