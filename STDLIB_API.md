# Axle Standard Library & Built-in API

## Design Philosophy

**Hybrid approach:**
- **Simple I/O**: C-style builtins (`print()`, `println()`)
- **Complex operations**: Java-style objects and classes (`File`, `HttpClient`, `Thread`)
- **No system prefix**: Direct access (not `System.out.println()`)

---

## Built-ins (Always Available)

### I/O Functions

```axle
// Print to stdout (no newline)
function print(value: object): void;

// Print to stdout with newline
function println(value: object): void;

// Print formatted string (future)
function printf(format: string, args: object...): void;
```

**Examples:**
```axle
print("Hello");           // → "Hello"
println("World");         // → "World\n"
println(42);              // → "42\n"
println(true);            // → "true\n"
```

---

## Standard Library Modules

### std/io — File & Stream I/O

```axle
import { File, FileWriter, FileReader } from "std/io";

class File {
    // Static factory
    static function create(path: string): File;
    
    // Instance methods
    function read_all(): string throws IOException;
    function write_all(content: string): void throws IOException;
    function exists(): bool;
    function delete(): void throws IOException;
    function length(): long;
    function rename(new_path: string): void throws IOException;
}

class FileReader {
    static function open(path: string): FileReader throws IOException;
    function read_line(): string throws IOException;
    function read_all(): string throws IOException;
    function close(): void;
}

class FileWriter {
    static function open(path: string): FileWriter throws IOException;
    function write_line(line: string): void throws IOException;
    function write(content: string): void throws IOException;
    function close(): void;
}

interface InputStream {
    function read(): int throws IOException;
    function read_bytes(buffer: byte[], offset: int, length: int): int throws IOException;
    function close(): void;
}

interface OutputStream {
    function write(byte: int): void throws IOException;
    function write_bytes(buffer: byte[], offset: int, length: int): void throws IOException;
    function flush(): void throws IOException;
    function close(): void;
}
```

**Examples:**
```axle
import { File } from "std/io";

function main(): void {
    // Read file
    File file = File.create("data.txt");
    string content = file.read_all();
    println(content);
    
    // Write file
    File output = File.create("output.txt");
    output.write_all("Hello, Axle!");
}
```

---

### std/net — Networking

```axle
import { HttpClient, HttpResponse } from "std/net";

class HttpClient {
    // Static factory
    static function create(): HttpClient;
    
    // Instance methods
    function get(url: string): HttpResponse throws IOException;
    function post(url: string, body: string): HttpResponse throws IOException;
    function put(url: string, body: string): HttpResponse throws IOException;
    function delete(url: string): HttpResponse throws IOException;
    function set_timeout(millis: long): void;
    function set_header(key: string, value: string): void;
}

class HttpResponse {
    function status_code(): int;
    function body(): string;
    function headers(): object;  // Map<String, String>
    function is_success(): bool;
}
```

**Examples:**
```axle
import { HttpClient } from "std/net";

function main(): void {
    HttpClient client = HttpClient.create();
    HttpResponse response = client.get("https://api.example.com/data");
    
    if (response.is_success()) {
        println(response.body());
    }
}
```

---

### std/concurrent — Threading & Synchronization

```axle
import { Thread, AtomicInteger, ReentrantLock, Channel } from "std/concurrent";

interface Runnable {
    function run(): void;
}

class Thread {
    static function create(task: Runnable): Thread;
    static function create_with_name(task: Runnable, name: string): Thread;
    
    function start(): void;
    function join(): void throws InterruptedException;
    function join_with_timeout(millis: long): void throws InterruptedException;
    function is_alive(): bool;
    function set_daemon(daemon: bool): void;
}

class AtomicInteger {
    function get(): int;
    function set(value: int): void;
    function increment(): int;
    function decrement(): int;
    function add_and_get(delta: int): int;
}

class ReentrantLock {
    function lock(): void;
    function try_lock(): bool;
    function unlock(): void;
    function is_locked(): bool;
}

interface Channel<T> {
    function send(value: T): void throws InterruptedException;
    function receive(): T throws InterruptedException;
    function try_send(value: T): bool;
    function try_receive(): T;
    function close(): void;
}

class UnboundedChannel<T> implements Channel<T> {
    static function create(): UnboundedChannel<T>;
}

class BoundedChannel<T> implements Channel<T> {
    static function create(capacity: int): BoundedChannel<T>;
}

class ThreadPoolExecutor {
    static function create(core_threads: int, max_threads: int): ThreadPoolExecutor;
    
    function execute(task: Runnable): void;
    function shutdown(): void;
    function await_termination(): void throws InterruptedException;
}
```

**Examples:**
```axle
import { Thread, AtomicInteger } from "std/concurrent";

class Counter implements Runnable {
    AtomicInteger value;
    
    function Counter(initial: int) {
        value = AtomicInteger.create(initial);
    }
    
    function run(): void {
        value.increment();
        println(value.get());
    }
}

function main(): void {
    Thread t = Thread.create_with_name(new Counter(0), "Worker");
    t.start();
    t.join();
}
```

---

### std/collections — Collections

```axle
import { List, Map, Set } from "std/collections";

interface List<T> {
    function add(value: T): void;
    function remove(index: int): T;
    function get(index: int): T;
    function size(): int;
    function is_empty(): bool;
    function contains(value: T): bool;
    function clear(): void;
}

interface Map<K, V> {
    function put(key: K, value: V): V;
    function get(key: K): V;
    function remove(key: K): V;
    function contains_key(key: K): bool;
    function size(): int;
    function is_empty(): bool;
    function clear(): void;
}

interface Set<T> {
    function add(value: T): bool;
    function remove(value: T): bool;
    function contains(value: T): bool;
    function size(): int;
    function is_empty(): bool;
    function clear(): void;
}

class ArrayList<T> implements List<T> {
    static function create(): ArrayList<T>;
}

class HashMap<K, V> implements Map<K, V> {
    static function create(): HashMap<K, V>;
}

class HashSet<T> implements Set<T> {
    static function create(): HashSet<T>;
}
```

**Examples:**
```axle
import { List, ArrayList } from "std/collections";

function main(): void {
    List<int> numbers = ArrayList<int>.create();
    numbers.add(1);
    numbers.add(2);
    numbers.add(3);
    
    println(numbers.size());  // → 3
}
```

---

## Exception Hierarchy

```
Exception (root)
├── IOException
│   ├── FileNotFoundException
│   └── PermissionDeniedException
├── InterruptedException
├── TimeoutException
└── RuntimeException
    ├── NullPointerException
    ├── IndexOutOfBoundsException
    └── ArithmeticException
```

**Usage:**
```axle
import { File } from "std/io";

function main(): void {
    try {
        File file = File.create("missing.txt");
        string content = file.read_all();
    } catch (IOException e) {
        println("Error: file not found");
    }
}
```

---

## Type System

### Primitive Types
- `int` — 32-bit signed integer
- `long` — 64-bit signed integer
- `float` — 32-bit floating point
- `double` — 64-bit floating point
- `bool` — boolean
- `char` — Unicode character
- `byte` — 8-bit unsigned integer

### Reference Types
- `string` — immutable text
- `object` — any object type
- Classes, interfaces, arrays

### Type Inference
```axle
auto x = 42;           // int
auto y = "hello";      // string
auto z = true;         // bool
```

---

## Generics

```axle
// Class declaration
class Box<T> {
    T value;
    
    function Box(v: T) {
        value = v;
    }
    
    function get(): T {
        return value;
    }
}

// Usage
function main(): void {
    Box<int> intBox = new Box<int>(42);
    Box<string> strBox = new Box<string>("hello");
    
    println(intBox.get());   // → 42
    println(strBox.get());   // → "hello"
}
```

---

## Control Flow & Error Handling

### Try-Catch
```axle
try {
    File file = File.create("data.txt");
    string content = file.read_all();
} catch (IOException e) {
    println("IO error");
} catch (Exception e) {
    println("Unknown error");
}
```

### Try-With-Resources
```axle
try (FileReader reader = FileReader.open("data.txt")) {
    string line = reader.read_line();
    println(line);
}
```

### Throws Declaration
```axle
function load_config(path: string): object throws IOException {
    File file = File.create(path);
    return parse_json(file.read_all());
}
```

---

## Interfaces & Implementation

```axle
interface Logger {
    function log(message: string): void;
    function error(message: string): void;
}

class ConsoleLogger implements Logger {
    function log(message: string): void {
        println("[INFO] " + message);
    }
    
    function error(message: string): void {
        println("[ERROR] " + message);
    }
}

class FileLogger implements Logger {
    File file;
    
    function FileLogger(path: string) throws IOException {
        file = File.create(path);
    }
    
    function log(message: string): void throws IOException {
        file.write_all("[INFO] " + message + "\n");
    }
    
    function error(message: string): void throws IOException {
        file.write_all("[ERROR] " + message + "\n");
    }
}
```

---

## Memory Management

### Automatic Deallocation
```axle
function process_file(): void {
    File file = File.create("data.txt");
    string content = file.read_all();
    // file automatically cleaned up at end of scope
}
```

### Manual Deallocation
```axle
function main(): void {
    File file = File.create("data.txt");
    string content = file.read_all();
    delete file;  // explicit cleanup
}
```

---

## Future Extensions

- [ ] `std/json` — JSON parsing and serialization
- [ ] `std/sql` — Database access
- [ ] `std/time` — Date and time utilities
- [ ] `std/util` — Utility functions (UUID, random, etc.)
- [ ] `std/crypto` — Cryptography and hashing

---

## API Design Rationale

### Why C-style `print()` instead of Java's `System.out.println()`?
- **Simplicity**: No need for static field access
- **Efficiency**: No indirection through System class
- **Readability**: `print()` is more concise
- **Common**: Matches Python, JavaScript, etc.

### Why `File.create()` instead of `new File()`?
- **Flexibility**: Can return different file implementations
- **Error handling**: Fails at creation time (not later)
- **Resource management**: Pairs with cleanup
- **Java precedent**: `Files.newInputStream()`, etc.

### Why generic types `List<T>` instead of raw types?
- **Type safety**: Caught at compile time
- **Clarity**: Intent is explicit
- **Performance**: No boxing overhead
- **Modern**: Expected by developers

---

## Standards & Conventions

1. **Naming**: `snake_case` for functions, `PascalCase` for types
2. **Errors**: Return `Exception` types, never use error codes
3. **Null Safety**: Types are non-null by default (future)
4. **Immutability**: Strings and collections are immutable-by-default (future)
5. **Variance**: Generics are invariant (future: add `in`/`out`)

---

## Implementation Status

| Module | Status | Notes |
|--------|--------|-------|
| `print()` / `println()` | ❌ TODO | Need codegen support |
| `std/io` | ✅ Partially | File class defined, needs FFI calls |
| `std/net` | ✅ Partially | HttpClient defined, needs FFI calls |
| `std/concurrent` | ✅ Partially | Thread/Atomic defined, needs FFI calls |
| `std/collections` | 🟡 Stub | Interfaces only, no impl |
| Exception handling | 🟡 Partial | Try-catch works, throw needs work |
| Generics | ✅ Works | Full monomorphization |

---

## Quick Reference

```axle
// I/O
print("Hello");
println("World");

// File operations
File f = File.create("test.txt");
string content = f.read_all();
f.write_all("data");

// Networking
HttpClient client = HttpClient.create();
HttpResponse resp = client.get("https://api.example.com");

// Threading
Thread t = Thread.create(new MyTask());
t.start();
t.join();

// Collections
List<int> nums = ArrayList<int>.create();
nums.add(42);
println(nums.get(0));
```
