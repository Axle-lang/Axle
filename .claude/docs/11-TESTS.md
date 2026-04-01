# 11 — TESTS & VALIDATION (end-to-end)

> **Destinataire** : Agent Claude Code
> **Objectif** : Définir la stratégie de test complète du compilateur, les programmes de référence, et les benchmarks de validation.
> **Prérequis** : Tous les modules implémentés
> **Estimation** : En continu (chaque module a ses tests, ce fichier couvre l'intégration)

---

## SOMMAIRE

1. [Stratégie de test](#1-stratégie)
2. [Tests compile_pass](#2-compile-pass)
3. [Tests compile_fail](#3-compile-fail)
4. [Tests run_pass](#4-run-pass)
5. [Programmes de référence](#5-programmes-de-référence)
6. [Benchmarks](#6-benchmarks)
7. [Fuzzing](#7-fuzzing)
8. [CI pipeline](#8-ci-pipeline)
9. [Critères de release v0.1](#9-release)

---

## 1. Stratégie

### Trois niveaux

```
Niveau 1 : Tests unitaires (par crate)
  → cargo test -p nexus_lexer
  → cargo test -p nexus_parser
  → etc.
  → Exécutés à chaque commit

Niveau 2 : Tests d'intégration (fichiers .nx)
  → tests/compile_pass/*.nx    → Doivent compiler sans erreur
  → tests/compile_fail/*.nx    → Doivent produire une erreur spécifique
  → tests/run_pass/*.nx        → Doivent compiler ET s'exécuter correctement
  → Exécutés à chaque PR

Niveau 3 : Tests de stress / benchmarks
  → tests/benchmarks/*.nx      → Doivent compiler et performer
  → Exécutés avant chaque release
```

### Framework de test intégration

```rust
// tests/integration/mod.rs
use std::process::Command;

/// Compile un fichier et vérifie le succès
fn compile_pass(source_path: &str) {
    let output = Command::new("target/debug/nexus")
        .args(["build", source_path, "-o", "/tmp/nexus_test_out"])
        .output()
        .expect("Failed to execute nexus");
    
    assert!(output.status.success(),
        "Expected compilation success for {}\nStderr: {}",
        source_path, String::from_utf8_lossy(&output.stderr));
}

/// Compile un fichier et vérifie l'échec avec un message spécifique
fn compile_fail(source_path: &str, expected_error: &str) {
    let output = Command::new("target/debug/nexus")
        .args(["build", source_path, "-o", "/tmp/nexus_test_out"])
        .output()
        .expect("Failed to execute nexus");
    
    assert!(!output.status.success(),
        "Expected compilation failure for {}", source_path);
    
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(expected_error),
        "Expected error '{}' for {}\nGot: {}", expected_error, source_path, stderr);
}

/// Compile et exécute, vérifie la sortie stdout
fn run_pass(source_path: &str, expected_output: &str) {
    // Build
    let build = Command::new("target/debug/nexus")
        .args(["build", source_path, "-o", "/tmp/nexus_test_out"])
        .output().expect("Build failed");
    assert!(build.status.success(), "Build failed for {}", source_path);

    // Run
    let run = Command::new("/tmp/nexus_test_out")
        .output().expect("Run failed");
    assert!(run.status.success(), "Execution failed for {}", source_path);

    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(stdout.trim(), expected_output.trim(),
        "Output mismatch for {}", source_path);
}
```

---

## 2. Tests compile_pass

Chaque fichier doit **compiler sans erreur**. Organisés par feature.

### Variables et types

```nexus
// tests/compile_pass/variables_basic.nx
function main() : void {
    var x: i32 = 42;
    var y: f64 = 3.14;
    var name: string = "hello";
    var flag: bool = true;
    var c: char = 'a';
    immut PI: f64 = 3.14159;
    mut counter: i64 = 0;
    counter = counter + 1;
}
```

```nexus
// tests/compile_pass/type_inference.nx
function main() : void {
    var x = 42;            // i32
    var y = 3.14;          // f64
    var name = "Alice";    // string
    var flag = true;       // bool
}
```

```nexus
// tests/compile_pass/arrays.nx
function main() : void {
    var numbers: i32[5] = [1, 2, 3, 4, 5];
    var matrix: i32[2][2] = [[1, 2], [3, 4]];
    var value = numbers[0];
}
```

```nexus
// tests/compile_pass/nullable.nx
function main() : void {
    var x: i32 | null = null;
    if (x != null) {
        var y = x + 1;
    }
    var z: i32 | null = 42;
}
```

### Fonctions

```nexus
// tests/compile_pass/functions.nx
function add(a: i32, b: i32) : i32 {
    return a + b;
}
function main() : void {
    var result = add(1, 2);
}
```

```nexus
// tests/compile_pass/function_pointers.nx
function apply(f: fn(i32) : i32, x: i32) : i32 {
    return f(x);
}
function double(x: i32) : i32 { return x * 2; }
function main() : void {
    var result = apply(double, 21);
}
```

### Structures et classes

```nexus
// tests/compile_pass/struct_basic.nx
struct Point { x: f64, y: f64, }
function main() : void {
    var p = Point { x: 1.0, y: 2.0 };
    var d = p.x + p.y;
}
```

```nexus
// tests/compile_pass/class_raii.nx
class Buffer {
    data: ptr<u8>;
    size: i64;
    constructor(size: i64) {
        this.data = malloc<u8>(size);
        this.size = size;
    }
    ~destructor() {
        if (this.data != null) { free(this.data); }
    }
}
function main() : void {
    var buf = Buffer(1024);
}
```

```nexus
// tests/compile_pass/inheritance.nx
class Animal {
    name: string;
    constructor(name: string) { this.name = name; }
    speak() : void { print("..."); }
}
class Dog extends Animal {
    constructor(name: string) { super(name); }
    speak() : void { print("Woof!"); }
}
function main() : void {
    var dog = Dog("Rex");
    dog.speak();
}
```

### Mémoire

```nexus
// tests/compile_pass/malloc_free.nx
import { malloc, free } from "std/memory";
function main() : void {
    var p = malloc<i32>(10);
    if (p != null) {
        *p = 42;
        free(p);
    }
}
```

```nexus
// tests/compile_pass/defer_basic.nx
import { malloc, free } from "std/memory";
function main() : void {
    var buf = malloc<u8>(1024);
    defer free(buf);
    // Use buf...
}
```

```nexus
// tests/compile_pass/auto_defer.nx
import { malloc } from "std/memory";
function process() : void {
    var buf = malloc<u8>(1024);
    // Auto-defer : buf is local, not returned, not shared
    // Compiler should insert defer free(buf)
}
function main() : void { process(); }
```

### Concurrence

```nexus
// tests/compile_pass/spawn_basic.nx
function compute(x: i32) : i32 { return x * x; }
function main() : void {
    var future = spawn compute(42);
    var result = future.await();
}
```

```nexus
// tests/compile_pass/spawn_then.nx
function fetchData(id: i64) : string { return "data"; }
function main() : void {
    spawn fetchData(123)
        .then(data => print("Got: " + data))
        .catch(err => print("Error"));
}
```

### Exceptions

```nexus
// tests/compile_pass/exceptions.nx
function divide(a: i32, b: i32) : f64 throws DivisionByZeroException {
    if (b == 0) { throw DivisionByZeroException {}; }
    return a as f64 / b as f64;
}
function main() : void {
    try {
        var result = divide(10, 0);
    } catch (DivisionByZeroException e) {
        print("Cannot divide by zero");
    }
}
```

---

## 3. Tests compile_fail

Chaque fichier doit **échouer à la compilation** avec une erreur spécifique.

```nexus
// tests/compile_fail/type_mismatch.nx
// EXPECTED_ERROR: Type mismatch
function main() : void {
    var x: i32 = "hello";
}
```

```nexus
// tests/compile_fail/undefined_variable.nx
// EXPECTED_ERROR: Undefined variable
function main() : void {
    print(undefined_var);
}
```

```nexus
// tests/compile_fail/unhandled_exception.nx
// EXPECTED_ERROR: Unhandled exception
function risky() : void throws IOException { }
function main() : void {
    risky();  // Neither caught nor declared throws
}
```

```nexus
// tests/compile_fail/use_after_free.nx
// EXPECTED_ERROR: Use after free
import { malloc, free } from "std/memory";
function main() : void {
    var p = malloc<i32>(1);
    free(p);
    *p = 42;
}
```

```nexus
// tests/compile_fail/double_free.nx
// EXPECTED_ERROR: Double free
import { malloc, free } from "std/memory";
function main() : void {
    var p = malloc<i32>(1);
    free(p);
    free(p);
}
```

```nexus
// tests/compile_fail/null_deref.nx
// EXPECTED_ERROR: Possible null
function main() : void {
    var x: i32 | null = null;
    var y = x + 1;
}
```

```nexus
// tests/compile_fail/data_race.nx
// EXPECTED_ERROR: Shared variable accessed without lock
shared var counter: i64 = 0;
function increment() : void {
    counter++;
}
```

```nexus
// tests/compile_fail/immut_assign.nx
// EXPECTED_ERROR: Cannot assign to immutable
function main() : void {
    immut x: i32 = 42;
    x = 43;
}
```

```nexus
// tests/compile_fail/bounds_check.nx
// EXPECTED_ERROR: Index out of bounds
function main() : void {
    var arr: i32[5] = [1, 2, 3, 4, 5];
    var x = arr[10];
}
```

---

## 4. Tests run_pass

Chaque fichier doit compiler ET produire la sortie attendue.

```nexus
// tests/run_pass/hello.nx
// EXPECTED_OUTPUT: Hello, Nexus!
function main() : void {
    print("Hello, Nexus!");
}
```

```nexus
// tests/run_pass/fibonacci.nx
// EXPECTED_OUTPUT: 55
function fib(n: i32) : i32 {
    if (n <= 1) { return n; }
    return fib(n - 1) + fib(n - 2);
}
function main() : void {
    print(fib(10).toString());
}
```

```nexus
// tests/run_pass/string_interpolation.nx
// EXPECTED_OUTPUT: Hello Alice, age 25!
function main() : void {
    var name = "Alice";
    var age = 25;
    print("Hello ${name}, age ${age}!");
}
```

```nexus
// tests/run_pass/struct_usage.nx
// EXPECTED_OUTPUT: Point(3.0, 7.0)
struct Point { x: f64, y: f64, }
function addPoints(a: Point, b: Point) : Point {
    return Point { x: a.x + b.x, y: a.y + b.y };
}
function main() : void {
    var a = Point { x: 1.0, y: 2.0 };
    var b = Point { x: 2.0, y: 5.0 };
    var c = addPoints(a, b);
    print("Point(${c.x}, ${c.y})");
}
```

```nexus
// tests/run_pass/class_raii.nx
// EXPECTED_OUTPUT: Created\nDestroyed
class Tracker {
    constructor() { print("Created"); }
    ~destructor() { print("Destroyed"); }
}
function main() : void {
    var t = Tracker();
}
```

```nexus
// tests/run_pass/defer_order.nx
// EXPECTED_OUTPUT: 3\n2\n1
function main() : void {
    defer print("1");
    defer print("2");
    defer print("3");
}
```

```nexus
// tests/run_pass/spawn_parallel.nx
// EXPECTED_OUTPUT: 42
function compute(x: i32) : i32 { return x; }
function main() : void {
    var f = spawn compute(42);
    var result = f.await();
    print(result.toString());
}
```

```nexus
// tests/run_pass/exception_catch.nx
// EXPECTED_OUTPUT: caught
function fail() : void throws IOException {
    throw IOException { message: "test" };
}
function main() : void {
    try { fail(); }
    catch (IOException e) { print("caught"); }
}
```

```nexus
// tests/run_pass/arraylist.nx
// EXPECTED_OUTPUT: 3
import { ArrayList } from "std/collections";
function main() : void {
    var list = ArrayList<i32>();
    list.add(10);
    list.add(20);
    list.add(30);
    print(list.size().toString());
}
```

---

## 5. Programmes de Référence

Programmes plus complexes qui testent l'intégration de multiples features.

### API REST minimal

```nexus
// tests/reference/api_server.nx
import { HttpServer, Request, Response } from "std/http";
import { ArrayList } from "std/collections";

struct User { id: i64, name: string, }

var users = ArrayList<User>();

function main() : void {
    var server = HttpServer(8080);

    server.get("/users", (req: Request, res: Response) => {
        res.json(200, users);
    });

    server.post("/users", (req: Request, res: Response) => {
        var user = User { id: users.size() + 1, name: req.body };
        users.add(user);
        res.json(201, user);
    });

    server.start();
}
```

### Producer-Consumer avec Channels

```nexus
// tests/reference/producer_consumer.nx
import { Channel, Thread } from "std/thread";

function producer(ch: Channel<i32>, count: i32) : void {
    for (mut i = 0; i < count; i++) {
        ch.send(i);
    }
}

function consumer(ch: Channel<i32>) : i64 {
    mut total: i64 = 0;
    for (mut i = 0; i < 100; i++) {
        try {
            var val = ch.receive();
            total = total + val as i64;
        } catch (ChannelClosedException e) {
            break;
        }
    }
    return total;
}

function main() : void {
    var ch = Channel<i32>(10);
    var prod = spawn producer(ch, 100);
    var cons = spawn consumer(ch);
    prod.await();
    ch.close();
    var total = cons.await();
    print("Sum: ${total}");
}
```

### File processing avec RAII et defer

```nexus
// tests/reference/file_processor.nx
import { readFile, writeFile } from "std/io";
import { ArrayList } from "std/collections";

function processLines(content: string) : ArrayList<string> {
    var lines = content.split("\n");
    var result = ArrayList<string>();
    for (var line of lines) {
        if (line.length() > 0) {
            result.add(line.toUpperCase());
        }
    }
    return result;
}

function main() : void {
    try {
        var content = readFile("input.txt");
        var processed = processLines(content);
        mut output = "";
        for (var line of processed) {
            output = output + line + "\n";
        }
        writeFile("output.txt", output);
        print("Processed ${processed.size()} lines");
    } catch (IOException e) {
        print("Error: ${e.message}");
    }
}
```

---

## 6. Benchmarks

### Fibonacci CPU

```nexus
// tests/benchmarks/fib45.nx
function fib(n: i64) : i64 {
    if (n <= 1) { return n; }
    return fib(n - 1) + fib(n - 2);
}
function main() : void {
    var start = DateTime.now().toTimestamp();
    var result = fib(45);
    var elapsed = DateTime.now().toTimestamp() - start;
    print("fib(45) = ${result} in ${elapsed}ms");
}
// TARGET: < 6 secondes (comparable à C++)
```

### Allocation stress

```nexus
// tests/benchmarks/alloc_stress.nx
import { malloc, free } from "std/memory";
function main() : void {
    for (mut i: i64 = 0; i < 1000000; i++) {
        var p = malloc<u8>(1024);
        *(p) = 42;
        free(p);
    }
    print("Done: 1M allocations");
}
// TARGET: < 2 secondes, 0 memory leaks (valgrind clean)
```

### Spawn stress

```nexus
// tests/benchmarks/spawn_stress.nx
function noop() : i32 { return 42; }
function main() : void {
    var futures = ArrayList<Future<i32>>();
    for (mut i = 0; i < 10000; i++) {
        futures.add(spawn noop());
    }
    for (var f of futures) {
        f.await();
    }
    print("Done: 10k spawns");
}
// TARGET: < 1 seconde, pas de crash
```

---

## 7. Fuzzing

### Fuzzing du parser

```rust
// fuzz/fuzz_parser.rs
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(source) = std::str::from_utf8(data) {
        // Le parser ne doit JAMAIS panic, même avec du garbage
        if let Ok(tokens) = nexus_lexer::tokenize(source) {
            let _ = nexus_parser::parse(tokens, source);
        }
    }
});
```

### Fuzzing du type checker

```rust
fuzz_target!(|data: &[u8]| {
    if let Ok(source) = std::str::from_utf8(data) {
        if let Ok(tokens) = nexus_lexer::tokenize(source) {
            if let Ok(ast) = nexus_parser::parse(tokens, source) {
                // Le type checker ne doit JAMAIS panic
                let _ = nexus_sema::analyze(&ast);
            }
        }
    }
});
```

Setup : `cargo install cargo-fuzz` puis `cargo fuzz run fuzz_parser`.

---

## 8. CI Pipeline

```yaml
# .github/workflows/test.yml
name: Tests
on: [push, pull_request]
jobs:
  unit-tests:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - name: Install LLVM 18
        run: sudo ./scripts/install-llvm.sh
      - run: cargo test --workspace

  integration-tests:
    runs-on: ubuntu-latest
    needs: unit-tests
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - name: Install LLVM 18
        run: sudo ./scripts/install-llvm.sh
      - run: cargo build --release
      - name: compile_pass tests
        run: |
          for f in tests/compile_pass/*.nx; do
            echo "Testing $f..."
            ./target/release/nexus build "$f" -o /tmp/test_out
          done
      - name: compile_fail tests
        run: python3 scripts/run_compile_fail_tests.py
      - name: run_pass tests
        run: python3 scripts/run_run_pass_tests.py

  clippy:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo clippy --workspace -- -D warnings
```

---

## 9. Critères de Release v0.1

### Fonctionnalités minimales

- [ ] Variables (var, immut, mut) avec tous les types primitifs
- [ ] Fonctions avec paramètres et retour
- [ ] Structures avec initialisation
- [ ] Classes avec constructeur, destructeur, héritage simple
- [ ] Interfaces
- [ ] if/else, for, for-each, while, do-while
- [ ] Expressions avec précédence correcte
- [ ] String interpolation
- [ ] malloc/free/defer
- [ ] Auto-defer pour les allocations locales
- [ ] Exceptions checked (throw/catch/throws)
- [ ] spawn + Future.await()
- [ ] import/export basique
- [ ] std/collections (ArrayList, HashMap)
- [ ] std/io (readFile, writeFile)
- [ ] print() builtin

### Qualité

- [ ] 0 crash du compilateur sur les tests compile_fail (erreur gracieuse)
- [ ] 100% des tests compile_pass passent
- [ ] 100% des tests compile_fail détectent la bonne erreur
- [ ] 100% des tests run_pass produisent la sortie attendue
- [ ] Programmes de référence compilent et tournent
- [ ] Messages d'erreur clairs avec contexte source
- [ ] Pas de memory leaks dans les programmes compilés (valgrind)
- [ ] fib(45) < 6 secondes
- [ ] Hello world compile en < 500ms

### Documentation

- [ ] README avec installation et getting started
- [ ] 5+ exemples dans examples/
- [ ] Commande `nexus --help` complète
