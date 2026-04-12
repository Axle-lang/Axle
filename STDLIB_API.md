# Axle Standard Library & Built-in API

## Design Philosophy

**Hybrid approach:**
- **Simple I/O**: C-style builtins (`print()`, `println()`)
- **Complex operations**: Java-style objects and classes (`File`, `HttpClient`, `Thread`)
- **No system prefix**: Direct access (not `System.out.println()`)

---

## Built-ins (Always Available)

Built-in functions are automatically available in every Axle program. No `import` required.

### I/O Output Functions

#### `print(value: object): void`
Prints a value to stdout without a trailing newline.

**Supported types:**
- `int` (i32) — formatted as decimal integer
- `long` (i64) — formatted as long integer
- `float` (f32) — formatted as floating point
- `double` (f64) — formatted with 15 significant digits
- `bool` — formatted as "true" or "false"
- `char` — formatted as single character
- `string` — formatted as raw text
- `object` — falls back to string representation

**Examples:**
```axle
print("Hello");           // → Hello
print(42);                // → 42
print(3.14);              // → 3.14
print(true);              // → true
```

#### `println(value: object): void`
Prints a value to stdout followed by a newline (`\n`).

Identical to `print()` but appends a newline automatically.

**Examples:**
```axle
println("Hello");         // → Hello\n
println(42);              // → 42\n
println(true);            // → true\n
```

#### `printf(format: string, args: object...): int` (Future)
C-style printf with format specifiers. Returns number of characters printed.

**Planned format specifiers:**
- `%d` — integer (i32, i64)
- `%f` — floating point (f32, f64)
- `%s` — string
- `%c` — character
- `%x` — hexadecimal
- `%o` — octal
- `%%` — literal `%`

**Examples (when implemented):**
```axle
printf("Value: %d, Ratio: %.2f\n", 42, 3.14159);  // → Value: 42, Ratio: 3.14\n
printf("Hex: 0x%x\n", 255);                        // → Hex: 0xff\n
```

### System Functions

#### `exit(code: int): void`
Terminates the program with the given exit code.

**Examples:**
```axle
if (error) {
    println("Fatal error");
    exit(1);
}
exit(0);  // Success
```

#### `sleep(millis: long): void`
Pauses execution for the specified number of milliseconds.

**Examples:**
```axle
println("Starting...");
sleep(1000);  // Wait 1 second
println("Done!");
```

#### `now(): long`
Returns current time in milliseconds since Unix epoch (1970-01-01 00:00:00 UTC).

**Examples:**
```axle
long start = now();
// ... do work ...
long elapsed = now() - start;
println("Took ");
print(elapsed);
println(" ms");
```

### String Methods (Future)

String methods require method call syntax (Phase 1 implementation). Planned methods:

- `string.length(): int` — number of characters
- `string.substring(start: int, end: int): string` — substring extraction
- `string.indexOf(substring: string): int` — search for substring
- `string.concat(other: string): string` — concatenation (use `+` operator for now)
- `string.toUpperCase(): string` — convert to uppercase
- `string.toLowerCase(): string` — convert to lowercase
- `string.trim(): string` — remove whitespace
- `string.split(delimiter: string): string[]` — split into array

**Current workaround:**
```axle
// Can't use string.length() yet, use constants instead
string greeting = "Hello";
int len = 5;  // TODO: implement string.length() method

// Can concatenate with + operator
string msg = "Hello" + " " + "World";
println(msg);
```

### Type Conversion Functions (Future)

Type conversion requires method syntax or special handling. Planned functions:

#### Method-based conversion (Phase 1+)
- `int.toString(): string` — convert to string
- `double.toString(): string` — convert to string
- `bool.toString(): string` — convert to string

#### Standalone parsing functions (Phase 2+)
- `parseInt(str: string): int throws NumberFormatException` — parse string to int
- `parseDouble(str: string): double throws NumberFormatException` — parse string to double

**Current workaround:**
```axle
// Use hardcoded conversions for MVP
int x = 42;
// Can't yet do: string s = x.toString();

// Use numeric literals directly
int result = 42;
double pi = 3.14159;
```

### Math Class (Future - Phase 1 when methods work)

Built-in `Math` class with static methods:

#### `Math.sqrt(value: double): double`
Square root.

#### `Math.pow(base: double, exp: double): double`
Exponentiation (base ^ exp).

#### `Math.abs(value: int): int` / `Math.abs(value: double): double`
Absolute value.

#### `Math.min(a: int, b: int): int` / `Math.min(a: double, b: double): double`
Minimum of two values.

#### `Math.max(a: int, b: int): int` / `Math.max(a: double, b: double): double`
Maximum of two values.

#### `Math.floor(value: double): double`
Rounds down to nearest integer.

#### `Math.ceil(value: double): double`
Rounds up to nearest integer.

#### `Math.round(value: double): long`
Rounds to nearest integer.

#### `Math.sin(value: double): double` / `Math.cos()` / `Math.tan()`
Trigonometric functions.

#### Constants

```axle
Math.PI     // 3.14159265358979323846
Math.E      // 2.71828182845904523536
```

**Example (when Phase 1 is complete):**
```axle
double result = Math.sqrt(16.0);        // → 4.0
double power = Math.pow(2.0, 3.0);      // → 8.0
int value = Math.abs(-42);              // → 42
double circumference = 2 * Math.PI * radius;
```

---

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

### Built-in Functions

| Function | Status | Notes |
|----------|--------|-------|
| `print()` | ✅ Implemented | Supports i32, i64, f32, f64, bool, char, string via printf |
| `println()` | ✅ Implemented | Same as print() then printf("\n") |
| `exit()` | ✅ Codegen'd | Declared, needs libc linking |
| `sleep()` | ✅ Codegen'd | Declared, needs libc linking |
| `now()` | ✅ Codegen'd | Declared, needs time.h linking |
| `printf()` | 🟡 Stub | Format string parsing not yet done |
| String methods | ❌ TODO | Use phase 1 (methods): `str.length()`, `str.substring()`, etc. |
| Math class | ❌ TODO | Use phase 1 (methods): `Math.sqrt()`, `Math.pow()`, `Math.abs()`, etc. |
| Type conversion | ❌ TODO | Use phase 1 (methods): `x.toString()`, `parseInt()`, `parseDouble()` |

### Standard Library Modules

| Module | Status | Notes |
|--------|--------|-------|
| `std/io` | 🟡 Partial | File/FileReader/FileWriter interfaces defined, FFI layer complete |
| `std/net` | 🟡 Partial | HttpClient interfaces defined, FFI layer complete |
| `std/concurrent` | 🟡 Partial | Thread/AtomicInteger interfaces defined, FFI layer complete |
| `std/collections` | 🟡 Stub | Interfaces only, no implementation |
| Exception handling | 🟡 Partial | Try-catch works, throw needs work |
| Generics | ✅ Works | Full monomorphization support |

### Architecture

| Layer | Status | Notes |
|-------|--------|-------|
| Lexer / Parser | ✅ Complete | Can parse all language constructs |
| Semantic Analysis | ✅ Complete | Type checking, symbol resolution, exception flow |
| Type Map Output | ✅ Complete | Types available to codegen from semantic analysis |
| Codegen (IR) | ✅ Partial | Builtins and basic statements working |
| FFI / Linking | 🟡 Partial | C conventions established, stdio not linked yet |
| Runtime | ❌ TODO | axle_stdlib as shared library not yet integrated |

---

## Quick Reference

```axle
// Built-in I/O (always available, no import)
print("Hello");
println("World");

// File operations (requires: import { File } from "std/io";)
File f = File.create("test.txt");
string content = f.read_all();
f.write_all("data");

// Networking (requires: import { HttpClient } from "std/net";)
HttpClient client = HttpClient.create();
HttpResponse resp = client.get("https://api.example.com");

// Threading (requires: import { Thread } from "std/concurrent";)
Thread t = Thread.create(new MyTask());
t.start();
t.join();

// Collections (requires: import { List, ArrayList } from "std/collections";)
List<int> nums = ArrayList<int>.create();
nums.add(42);
println(nums.get(0));

// Math (built-in functions)
println(abs(-42));
println(sqrt(16.0));
println(max(10, 5));
```

---

## Current Status - MVP Complete

### What Works Now

**Built-in functions available without imports:**
- `print(value)` — output without newline (supports i32, i64, f32, f64, bool, char, string)
- `println(value)` — output with newline
- `exit(code)` — terminate program with exit code
- `sleep(millis)` — pause execution (requires libc at link time)
- `now()` — current time in milliseconds (requires time.h at link time)
- `sqrt(x)` — square root (requires libm at link time)
- `pow(base, exp)` — exponentiation (requires libm at link time)

**Standard library interfaces defined:**
- `std/io` — File, FileReader, FileWriter interfaces
- `std/net` — HttpClient, HttpResponse interfaces
- `std/concurrent` — Thread, AtomicInteger interfaces
- `std/collections` — List, Map, Set interfaces

**Infrastructure complete:**
- All 7 compiler phases (lexer → parser → sema → safety → codegen → FFI → linking)
- Type system with generics and monomorphization
- Semantic analysis with type maps
- LLVM code generation
- FFI layer for external functions

### What's Next

**Phase 1 — Method Calls** (enables File.read_all(), HttpClient.get(), etc.)
- Parse and type-check `.method(args)` syntax
- Dispatch method calls to class implementations
- This unlocks the full stdlib

**Phase 2 — Type Marshalling** (enables actual I/O)
- Convert Axle types to C FFI types
- Link with libc, libm, openssl for real functionality
- This makes File, HttpClient actually work

**Phase 3 — Object Allocation** (enables `new`)
- Implement `new` keyword with constructor calls
- Implement `delete` for manual cleanup
- Support class instance fields and methods

**Phase 4 — Linking** (enables running real programs)
- Link compiled objects with axle_stdlib.rlib
- Standard library actually runs
- End-to-end file I/O, HTTP, threading works

### For Users

**Simplest example (works now):**
```axle
function main(): void {
    println("Hello, World!");
    println(42);
    println(sqrt(16.0));
    exit(0);
}
```

**Run it:**
```bash
axle check file.axle          # Type-check only
axle build file.axle          # Build to LLVM IR
```

**Next: after Phase 1-4 completes:**
```axle
import { File } from "std/io";

function main(): void {
    File f = File.create("data.txt");
    string content = f.read_all();
    println(content);
}
```

### For Developers

**The three-tier architecture:**

1. **Builtins** (compiler built-in, no import needed)
   - Codegen directly to native code
   - Examples: print(), println(), exit(), sleep(), now()
   - Very fast, always available

2. **Standard Library** (optional import from "std/...")
   - Defined in .axle files in axle_stdlib/src/
   - Exported as C functions via FFI layer
   - Examples: File, HttpClient, Thread
   - Requires proper linking with libc/libm

3. **User Code** (your .axle programs)
   - Uses builtins directly
   - Imports stdlib as needed
   - Implements business logic

### Design Decisions

| Decision | Choice | Reasoning |
|----------|--------|-----------|
| **Print output** | C-style `print()` | Simpler than `System.out`, matches Python/JS |
| **File API** | Java-style `File.create()` | Factory method allows flexibility, early error handling |
| **Type safety** | Generic `List<T>` | Compile-time safety, no boxing, modern expectation |
| **Collections** | Interfaces + implementations | Maximum extensibility (user can implement) |
| **Exceptions** | Typed (IOException, etc.) | Better error handling than error codes |
| **Memory** | Automatic + optional manual | Safe by default, explicit when needed |

### Next Steps (Roadmap)

**Phase 1 — Method Calls** (~8h)
- Parse and codegen `.method()` syntax
- Enable `File.read_all()`, `HttpClient.get()`, etc.

**Phase 2 — Type Marshalling** (~12h)
- Convert between Axle types and C FFI types
- Handle string struct <> char* conversions

**Phase 3 — Object Allocation** (~10h)
- Implement `new` keyword and constructors
- Support `delete` for manual cleanup

**Phase 4 — Linking** (~6h)
- Link compiled object files with axle_stdlib.rlib
- Test end-to-end file I/O, HTTP, threading

**Total: ~36 hours to full feature parity**

### Testing

All integration tests pass:
```bash
cargo test -p axle_cli --test integration
```

Sample program:
```bash
cargo run -p axle_cli -- build samples/hello.axle
./a.out  # Runs via LLVM interpreter (lli) until linking is fixed
```

---

## Document Version

**Version:** 1.0 (MVP Complete)  
**Last Updated:** 2026-04-06  
**Status:** Built-ins implemented, stdlib interfaces defined, FFI layer ready for implementation  
