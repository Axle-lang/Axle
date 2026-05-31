# Axle — user language spec

Consolidated spec of what the user writes. Source of truth for syntax and observable semantics.

## Philosophy

- **Strict static typing.** All types explicit on signatures and fields. No inference at the declaration site.
- **Manual memory with help.** Two ownership prefixes (`own`, `mut`, default = borrow) on params, plus the `Shared<T>` type for refcounted pointers + automatic escape analysis. No GC.
- **Hybrid error model.** `throws` for expected errors (Java-style checked + unchecked), `panic` for bugs, future `Result<T, E>` for composability.

## Identity

| Property | Value |
|---|---|
| Extension | `.axle` |
| Paradigm | Imperative + OOP (classes, interfaces, single inheritance) + optional low-level |
| Inspirations | TypeScript (syntax), Java (OOP, exceptions, generics) |
| Memory | Stack/RAII by default, arena, refcount (`Shared<T>`), manual `malloc`/`free` |
| Concurrency | `spawn` (OS thread) + `async/await` (state machine — SPEC) |
| Typing | Strict static, types explicit on signatures and fields |

## Canonical declaration order

```
[visibility] [static] [final] [volatile] [async] name : Type [= value]
```

Example:
```axle
public static final MAX_SIZE : i32 = 1024;
private counter : i64 = 0;
```

## Types

### Primitives (non-nullable)
- `i8`, `i16`, `i32`, `i64`
- `f32`, `f64`
- `bool`, `char`, `string`

### Numeric conversions (`as`)
`x as T` converts between numeric types: integer widen / narrow,
int→float, and float widen / narrow. **A float→int conversion via `as`
is rejected** (E0001) — it is lossy and its rounding / out-of-range
behaviour must be named. Use an explicit conversion instead:
`Math::round(x)` (nearest), `Math::truncToInt(x)` (toward zero),
`Math::floorToInt(x)`, or `Math::ceilToInt(x)`. These return `i64` and
are **total**: an out-of-range value saturates to the `i64` bound and
`NaN` maps to `0` (the conversion lowers through the saturating
`llvm.fptosi.sat` intrinsic — the single sanctioned float→int site).

Division by zero is an **error**, never an `±Inf` / `NaN` producer:
a literal `x / 0` / `x / 0.0` is rejected at compile time (E0019), and
a non-literal divisor that turns out to be zero traps at runtime (both
integer and float) instead of diverging.

### Opt-in nullable (non-primitive)
- `T?` (with flow-sensitive narrowing — see [`sema/typing/nullable-narrowing.md`](sema/typing/nullable-narrowing.md))

### Composite
- `T[N]` — fixed-size array. Indexing is **runtime bounds-checked** when sema cannot prove the index in range: codegen emits one unsigned compare (`icmp uge idx, N`) that traps on an out-of-bounds access. When sema proves the index is always in range, the guard is elided and the access costs nothing. `T[]` dynamic / heap arrays are also bounds-checked: the buffer carries a `[ capacity | length ]` header and an unprovable index traps via a runtime length-compare (`axle_panic_oob`); a constant-count buffer checks against its compile-time size.
- `T[]` — dynamic array
- `(T, U)` — tuples (with `tuple.0` / `tuple.1` access)
- `a..b` / `a..=b` — ranges (gated as first-class type)
- `Future<T>` — thread handle
- `fn(T) -> R` — fn pointer type

### Generic (PARTIAL — Phase 3 mono shipped for collections)
- `T<U>` instantiation
- Mono dims i32 / i64 / f64 / string (user classes collapse to i32)

### SIMD (PARTIAL)
- `f32x4`, `f32x8`, `i32x4`, etc. — see [`simd/`](simd/)

## Visibility / modifiers

| Modifier | Effect |
|---|---|
| `public` | Cross-file visible |
| `private` | File-private |
| `protected` | Subclass-visible |
| `static` | Class-level (not instance) |
| `readonly` | Read-only field — assignable only inside the owning class's constructor (on `this`); any other write is **E0004**. |
| `const` | Immutable binding — sema rejects every write through it (E0004). See [Variable declarations](#variable-declarations). |
| `volatile` | (PARTIAL — not observed by codegen) |
| `atomic` | (SPEC) |
| `Shared<T>` | refcount + cross-thread (type, not a modifier — see [`memory/tiers/shared-refcount.md`](memory/tiers/shared-refcount.md)) |
| `async` | (PARTIAL — returns AsyncFuture<T>, body lowering not shipped) |

## Variable declarations

Two forms — `let` for mutable bindings, `const` for immutable ones.
The type annotation is optional; it is inferred from the initialiser
when absent.

```axle
let x : i32 = 0           // mutable; reassignment allowed
let y = "hello"           // type inferred → string

const MAX : i32 = 1024    // immutable; reassignment is E0004
const pi = 3.14159        // type inferred → f64
```

`let mut x = …` is accepted as a redundant-but-legal form of `let x = …`
(both produce a mutable binding); `const` is the only way to opt into
immutability.

### `const` semantics

- **Immutable root.** Sema rejects every write that bottoms out on a
  `const` binding — direct (`MAX = 7`), through a field
  (`MAX.field = 7`), through an index (`MAX[0] = 7`), or through a
  deref (`*MAX = 7`). All four surface as **E0004
  "Cannot assign to immutable variable"**.
- **Range tracking.** Because the value cannot change after init, sema
  carries the inferred `[lo, hi]` range of the initialiser across the
  whole scope and uses it for bounds analysis on later reads. Mutable
  bindings would need invalidation on every write, so the analysis is
  intentionally limited to `const`.
- **Compile-time `const`.** When the initialiser is a constant
  integer expression, the value participates in `T[N]` array sizes
  and other compile-time slots — see
  [`sema/lowering/int-eval.md`](sema/lowering/int-eval.md).
- **Function parameters.** Parameters without `mut` are also
  immutable; the same E0004 fires on parameter reassignment.

```axle
fn main() : void {
    const limit : i32 = 10
    for (i of 0..limit) {
        print(i)
    }
    // limit = 20      // ❌ E0004 — Cannot assign to immutable variable 'limit'
}
```

## Function declarations

```axle
fn name(p1 : T1, p2 : T2 = default) : R throws Exc1, Exc2 {
    // body
}
```

- Default args supported
- `throws` clause for checked exceptions
- Ownership prefixes on params: `mut name: T` (mutable borrow), `own name: T` (move/consume), nothing (read-only borrow)
- Refcounted handles use the `Shared<T>` type (not a prefix): `fn f(x: Shared<Cell>)`

## Classes

```axle
class MyClass extends Parent implements Iface1, Iface2 {
    field : i32,

    constructor(x : i32) {
        super(0);
        this.field = x;
    }

    ~MyClass() {
        // destructor
    }

    fn method(p : T) : R { ... }
    static fn factory() : MyClass { ... }
}
```

- Single inheritance + multiple interfaces
- Constructors named `new`/`constructor`
- Destructors named `~ClassName`
- Static members with one-time init guard

## Interfaces & enums

```axle
interface Drawable {
    fn draw() : void;
}

enum Color : i32 {
    Red,
    Green = 5,
    Blue,
}
```

Exhaustive match on enum bodies supported.

## Pattern matching

```axle
match x {
    0 => "zero",
    1..=10 => "small",
    n when n > 100 => "huge",
    _ => "unknown",
}
```

- Literals, ranges, wildcards, guards
- Not yet: destructuring (struct patterns, tuple patterns) — gated on enums-with-data

## Control flow

`if` / `else`, `while`, `do { } while`, `for (i of iter)`, `break`, `continue`, `return`, `match`, `try`/`catch`/`throw`, `defer`, `synchronized`.

### `defer` is function-scoped

`defer stmt;` registers `stmt` to run when the **enclosing function** exits — return, throw, or end-of-body. A `defer` written inside a nested block (`if`, `for`, `{ … }`, …) still fires at function exit, not at the inner block's end. This matches Go's defer semantics and the codegen implementation (`emit_state::defer_stack` is per-function, not per-block).

```axle
fn read(path : string) : string throws IOException {
    let f = openFile(path);
    if (someGuard) {
        defer f.close();         // fires when `read` returns or throws
        return f.readAll();       // close() runs after readAll, before the return value escapes
    }
    return "";                    // f.close() did NOT register on this path
}
```

Multiple defers in the same function fire in LIFO order (last registered → first to run).

## Exceptions

```axle
fn process(path : string) : void throws IOException {
    let f = openFile(path);          // throws IOException
    defer f.close();
    let content = f.readAll();
    process(content);
}
```

Hierarchy: `Throwable` → `Exception` / `Error`. `Exception` → `RuntimeException` (unchecked) / `IOException` / `ParseException` / `InterruptedException` / `TimeoutException` (checked).

See [`memory/ownership/keywords.md`](memory/ownership/keywords.md) for ownership rules around throw paths.

## Concurrency

```axle
let f1 : Future<i32> = spawn computeFn(42);
let f2 : Future<i32> = spawn anotherFn(13);
let r1 = await f1;
let r2 = await f2;
```

Real OS threads (not async state-machine). See [`codegen/lowering/concurrency.md`](codegen/lowering/concurrency.md).

## Lambdas — SPEC ONLY

```axle
let add = (x : i32, y : i32) => x + y;  // STATUS: E0700 rejected today
```

Gated on closure conversion + dispatch ABI. See [`.claude/roadmap/remaining.md`](../roadmap/remaining.md).

## C interop

```axle
extern "C" fn libc_strlen(s : ptr<u8>) : i64;
```

`ptr<T>` is the FFI bridge. ABI names come from `axle_common::abi`.

## See also

- [`memory/`](memory/) — memory model
- [`sema/`](sema/) — how each feature is checked
- [`codegen/`](codegen/) — how lowering works
- [`errors/catalogue.md`](errors/catalogue.md) — error codes
- [`simd/`](simd/) + [`gpu/`](gpu/) — low-level features
