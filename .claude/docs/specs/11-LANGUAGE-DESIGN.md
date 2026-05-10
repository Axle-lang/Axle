# 11 — LANGUAGE DESIGN REFERENCE

> **Audience**: Claude Code agents implementing or reviewing language-level features.
> **Scope**: Decisions about Axle's surface language — types, modifiers, OOP, control flow, FFI. Cross-cutting reference. Ground truth for syntax lives in `02-AST.md` / `03-PARSER.md`; semantics in `04-SEMA.md`; memory in `09-MEMORY.md`. This document explains the *why* and gives the canonical examples; it does not redefine grammar.
> **Status legend**: every section is marked **IMPLEMENTED**, **PARTIAL**, or **SPEC ONLY**.

---

## 1. Philosophy

Axle is "TypeScript syntax + manual memory control + a hybrid error model". Three non-negotiable design decisions:

1. **No type inference at declaration sites.** `let x: i32 = 42` — never `let x = 42`. The parser does not accept `var` or `auto`. This is a deliberate tradeoff against ergonomics in favor of readable diffs and grep-friendliness.
2. **Manual memory with help.** Ownership keywords (`own`, `shared`, `arena`, `mut`) decide who frees what; the compiler enforces it. RAII via `defer` and destructor mangling fills the gaps.
3. **Hybrid error story.** Three orthogonal mechanisms, each with a defined niche (see §11).

Axle does not aspire to be a research language. It aspires to be the language a working engineer reaches for when C++ is too sharp and Rust is too steep.

---

## 2. Declaration order

The canonical token order at a declaration site:

```
[visibility] [static] [final/const] [volatile/atomic/shared] [async] Type name = value
```

**IMPLEMENTED.** The parser enforces this order — out-of-order modifiers are a parse error with a positional hint. There is no `let` keyword shadowing this; `let` and `const` introduce *bindings*, the modifier list above describes the binding's properties.

---

## 3. Type system

### 3.1 Primitives **IMPLEMENTED**

`i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`, `bool`, `char`, `string`, `void`. Sizes are fixed regardless of target. There is no `int` / `uint` alias — pick the width.

### 3.2 Composite **IMPLEMENTED**

- `T[]` — fixed-length array, length carried in the type.
- `ptr<T>` — raw pointer, used for FFI and manual allocation.
- `T?` — nullable wrapper, only valid for non-primitive `T` (see §4).
- Struct, class, enum (§7, §9).

### 3.3 Generics **PARTIAL**

Generic class declarations parse (`class List<T> { … }`) and stdlib types use them. Generic *function* declarations parse but monomorphization is gated — sema accepts the syntax, codegen rejects unmonomorphized residue. Open work item: see `.claude/roadmap/remaining.md`.

### 3.4 Type aliases **IMPLEMENTED**

`type UserId = i64`. Newtype-style — distinct in the type system, identical in the runtime representation.

---

## 4. Null safety

Two rules:

1. **Primitives are never nullable.** `i32?` is a parse-time error. The reasoning is that primitive nullability forces a tagged union (`{has_value, value}`) which doubles the storage and obscures the ABI. If you genuinely need a nullable primitive, wrap it in a class.
2. **Non-primitive nullability is opt-in.** A `User?` may be `null`; a `User` may not. Sema enforces flow-sensitive non-null narrowing through `if (x != null)` guards.

**IMPLEMENTED.** The parser rejects `i32?` (and other primitive-nullable types) at parse time; no dedicated diagnostic code exists in sema for this — see `crates/axle_diagnostics/src/code.rs` for the active code catalogue.

---

## 5. Modifiers

| Modifier        | Status         | Purpose                                                       |
|-----------------|----------------|---------------------------------------------------------------|
| `public`        | IMPLEMENTED    | Visible across modules.                                       |
| `private`       | IMPLEMENTED    | Module-local.                                                 |
| `protected`     | IMPLEMENTED    | Subclass-visible.                                             |
| `static`        | IMPLEMENTED    | Type-associated, not instance-associated.                     |
| `final`         | IMPLEMENTED    | Class: not subclassable. Method: not overridable.             |
| `const`         | IMPLEMENTED    | Compile-time-constant binding.                                |
| `volatile`      | PARTIAL        | Parses; codegen treats as hint, not as memory-order guarantee.|
| `atomic`        | SPEC ONLY      | Parses; no runtime backing.                                   |
| `shared`        | IMPLEMENTED    | Refcounted ownership. See `09-MEMORY.md`.                     |
| `async`         | PARTIAL        | Parses; sema rejects `async { … }` blocks (`E0701`).          |

---

## 6. Functions

### 6.1 Declaration **IMPLEMENTED**

```axle
fn add(x: i32, y: i32): i32 { return x + y }
```

The colon-then-return-type form is mandatory. There is no `void` shorthand — write `: void` explicitly. The maximum parameter count is `MAX_FUNCTION_PARAMS = 255` (see `axle_common`).

### 6.2 Lambdas **SPEC ONLY**

`(x) => x + 1` parses. Sema rejects with `E0700` ("lambda / closure not yet implemented"). The HIR variant `Lambda(LambdaId)` exists but codegen does not lower it. Closure capture rules will follow the standard ownership keywords once the conversion phase ships.

### 6.3 Default arguments **IMPLEMENTED**

```axle
fn greet(name: string, greeting: string = "Hello"): void { … }
```

### 6.4 Throws clauses **IMPLEMENTED**

```axle
fn readFile(path: string): string throws IOException { … }
```

A function that throws a checked exception must declare it. Callers must `try` / `catch` or re-`throws`. This is the "expected error" leg of the hybrid model (§11).

---

## 7. Classes & inheritance

### 7.1 Single inheritance **IMPLEMENTED**

```axle
class Animal { fn speak(): string { return "" } }
class Dog : Animal { fn speak(): string { return "woof" } }
```

Single base class. Multiple interfaces (§8). `final class` opts out of subclassability.

### 7.2 Constructors **IMPLEMENTED**

```axle
class Point {
    x: i32
    y: i32
    fn new(x: i32, y: i32) {
        this.x = x
        this.y = y
    }
}
```

Constructors are named `new`. There is no implicit base-class call — write `super(…)` explicitly when subclassing.

### 7.3 Destructors **IMPLEMENTED**

`fn delete(): void { … }` runs at end-of-scope for `own<T>` instances and at refcount-zero for `shared<T>` instances. Mangling is centralized in `axle_hir::naming`.

### 7.4 Static members **IMPLEMENTED**

`static x: i32 = 0` and `static fn factory(): Self { … }`. One-time init at first access; codegen emits an init-once guard.

### 7.5 Nested type declarations **SPEC ONLY**

`class` / `struct` / `interface` declared inside a function body — sema rejects with `E0705`. Only nested `fn` is lifted to a top-level item today.

---

## 8. Interfaces **IMPLEMENTED**

```axle
interface Greeter {
    fn greet(): string
}

class English : Greeter {
    fn greet(): string { return "hi" }
}
```

Interfaces are virtual-dispatch contracts. A class declares conformance positionally after its base class. Interface methods are implicitly `public`.

---

## 9. Enums **IMPLEMENTED**

```axle
enum Status { Active, Pending, Archived }
```

Backed by `i32` unless explicitly widened. Pattern matching on enums is exhaustive: a missing arm is `E0001` (sema's catch-all type-mismatch slot).

Tagged-union enums (`Result<T> { Ok(T), Err(string) }`) are parsed and used in stdlib but the codegen path uses an explicit class hierarchy under the hood; sugar for the surface form is **PARTIAL**.

---

## 10. Pattern matching **PARTIAL**

`match` expressions:

```axle
match status {
    Status.Active => doActive(),
    Status.Pending => doPending(),
    _ => fallback(),
}
```

What works: literal patterns, enum patterns, wildcard, guard clauses (`Status.Active if x > 0 =>`). What does not: destructuring class fields by name, range patterns, or-patterns. See `crates/axle_sema/src/error/msg/pattern.rs` for the diagnostics already wired.

---

## 11. Memory & ownership **IMPLEMENTED**

The full reference is `09-MEMORY.md`. The one-paragraph summary: every binding has an ownership keyword (`own`, `shared`, `arena`, or none — meaning stack / borrow). The compiler enforces single-use of `own<T>`, refcount discipline on `shared<T>`, and bulk-free of `arena<T>`. Diagnostics `E0501` / `E0504` / `E0505` / `E0506` / `E0508` cover the flow-sensitive lattice; `E0509` / `E0510` cover the spawn / await edges.

---

### 11.5 Error model — the hybrid

Three mechanisms, three niches:

| Mechanism            | When                                                     | Status         |
|----------------------|----------------------------------------------------------|----------------|
| `throws` + `try/catch` | Expected, recoverable errors the compiler must enforce. | IMPLEMENTED    |
| `Result<T, E>`       | Business-logic results, composable without try-nesting.  | IMPLEMENTED (stdlib type) |
| `panic!()`           | Unrecoverable bugs — assertion failures, invariant breaks. | IMPLEMENTED  |

`throws` is checked: a function that throws must declare it, and callers must handle. `Result<T, E>` is a stdlib class with `.unwrap()` / `.isOk()`. `panic!()` aborts with a stack trace (debug) or a terse message (release).

The intentional asymmetry: `throws` for I/O and external calls (where ignoring the error is a real bug), `Result` for composability (where chaining matters), `panic!` for "this should never happen". There is no pressure to unify them — each mechanism is cheaper at its niche than a unified solution would be.

---

## 12. Control flow **IMPLEMENTED**

`if` / `else`, `while`, `do…while`, `for (binding in iterable)` (range or array), `break`, `continue`, `return`, `match`, `try` / `catch` / `finally`, `defer`. No `goto`. No labeled break/continue (open design question — kept out for now).

---

## 13. C interop **IMPLEMENTED**

```axle
extern "C" fn malloc(size: i64): ptr<u8>
```

`extern "C"` declarations are not type-checked beyond their signature; the user is responsible for ABI correctness. `ptr<T>` is the FFI bridge type and is the only way to express a raw C pointer in Axle. `unsafe` is not a keyword — using `ptr<T>` is itself the unsafe surface.

The stdlib uses `extern "C"` to bridge to `libaxle_runtime.a` and to libc (`malloc`, `free`, `printf`, …). All ABI symbol names are centralized in `axle_common::abi`.

---

## 14. Compile-time optimizations **PARTIAL**

The codegen pipeline applies a fixed set of peephole patterns post-HIR-lowering: constant folding, dead-code elimination after sema's reachability pass, strength reduction on multiplications by powers of two, the `srem` absolute-value peephole moved to sema (commit `16283e1`), `memset` / `memcpy` idiom recognition (commit `006aa54`). The full ledger of intended optimizations and the current gap list lives in `.claude/audit/maintenance/AXLE_OPT_GAPS_INTENSIVE_PASS2.md`.

There is no `@inline`, `@cold`, `@hot` attribute syntax yet — the LLVM backend's heuristics decide. Adding annotation hooks is tracked as a follow-up.

---

## 15. Worked examples

The historical "complete examples" section has been moved to sample tests under `tests/samples/compile_pass/`. Browse those `.axle` files for canonical syntax in context — they double as the language's regression suite. Useful starting points for a tour:

- `tests/samples/compile_pass/oop/` — classes, inheritance, virtual dispatch (`inheritance.axle`, `method_dispatch.axle`, `class_methods.axle`).
- `tests/samples/compile_pass/ownership/` — `own` / `shared` / `arena` interaction (`new.axle`, `own_in_if_else.axle`, `loop_rebind_consume.axle`).

Reference documents take precedence over examples when they disagree; examples take precedence over older revisions of this document.

---

## 16. Where this document is *not* the source of truth

Use this as the entry point. Drill into the spec when implementing:

| Topic                      | Source                                       |
|----------------------------|----------------------------------------------|
| Token grammar              | `01-LEXER.md`                                |
| AST node shapes            | `02-AST.md`                                  |
| Parser productions         | `03-PARSER.md`                               |
| HIR & sema rules           | `04-SEMA.md`                                 |
| Memory model in detail     | `09-MEMORY.md`                               |
| Codegen lowering           | `06-CODEGEN.md`                              |
| Error codes & UX           | `13-ERROR-MESSAGES.md`                       |
| Concurrency                | `10-ASYNC-AWAIT.md`                          |
