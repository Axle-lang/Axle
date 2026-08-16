# Axle — user language spec

Consolidated spec of what the user writes. Source of truth for syntax and observable semantics. For the coherent **target** surface and what is shipped vs design-only, see [`north-star.md`](north-star.md).

## Philosophy

- **Strict static typing.** All types explicit on signatures and fields. No inference at the declaration site.
- **Manual memory with help.** Two ownership prefixes (`own`, `mut`, default = borrow) on params, plus the `Shared<T>` type for refcounted pointers + automatic escape analysis. No GC.
- **Hybrid error model.** Error sets in the return type (`: R ! E1, E2`) with `?` propagation and inline `catch`. Every thrown / propagated exception — checked *or* unchecked — must be declared in the enclosing `!` set or caught (E0005); there is no unchecked exemption. `Option` is `T | null` and `Result` is `T ! E` — surface spellings over the existing exception machinery, not first-class value types (no `Result<T, E>` / `Option<T>` types are synthesised by sema).

## Identity

| Property | Value |
|---|---|
| Extension | `.axle` |
| Paradigm | Imperative + OOP (classes, traits, single inheritance) + optional low-level |
| Inspirations | TypeScript (syntax), Kotlin (OOP, exceptions, generics) |
| Memory | Stack/RAII by default, arena, refcount (`Shared<T>`), manual `malloc`/`free` |
| Concurrency | `spawn` → `Task<T>` (OS thread, `.join()`) + `async fn` → `Future<T>` (coroutine state machine, `await`) |
| Typing | Strict static, types explicit on signatures and fields |

## Canonical declaration order

```
[visibility] [static] [readonly] [volatile] [async] name : Type [= value]
```

Example:
```axle
pub static readonly MAX_SIZE : i32 = 1024;
counter : i64 = 0;              // no marker = private
```

## Types

### Primitives
- `i8`, `i16`, `i32`, `i64`
- `f32`, `f64`
- `bool`, `char`, `string`

A primitive is non-null *by itself*; nullability is opt-in through the
distinct union type `T | null` (see below), which works over every
primitive — a value primitive (`i32`, `f64`, …) wrapped in `T | null`
carries a present flag so a stored `0` is never confused with `null`.

### String literals

A `string` literal has two interchangeable spellings that lex to the **same**
token and feed the same machinery — the classic double-quote form and the
TS-style backtick form:

```axle
let a : string = "hello";
let b : string = `hello`;             // identical token to "hello"
```

Both support `${…}` **interpolation** — the embedded expression is evaluated
and rendered inline (resolved by the parser, not the lexer):

```axle
let n : i32 = 42;
Console::println("the answer is ${n}");
Console::println(`the answer is ${n}`);   // same result
```

The only difference: a backtick literal additionally **spans newlines**, so a
multi-line template keeps its line breaks verbatim.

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

A `i64 ↔ ptr<T>` cast, a `ptr<A> → ptr<B>` reinterpret, and a dynamic
`array → ptr` decay are **raw-pointer** operations: they are rejected
outside an `unsafe { … }` block with **E0707** (as is dereferencing a
`ptr<T>`). Managed pointers (`T*`, `Shared<T>`) and class up/downcasts
carry no raw `ptr` and need no `unsafe`. See "C interop" below and
[`memory/philosophy.md`](memory/philosophy.md) §"Raw pointers are
confined".

### Opt-in nullable
- `T | null` (with flow-sensitive narrowing — see [`sema/typing/nullable-narrowing.md`](sema/typing/nullable-narrowing.md)). `| null` is the sole nullable marker; `T?` is **not** a type form. Works over any `T` — pointer-shaped inners (`string`, classes) lower to an opaque pointer (`null` = the null pointer); value primitives lower to a tagged `{ present, value }` so the value space keeps its full range.
- **Comparison is direct.** `x == v` / `x != v` / `x < v` … on a `T | null` need no `??`: `null` is never equal to a concrete value (`null != v` is `true`) and satisfies no ordering (`null > v` is `false`). String `| null` compares by content, like bare `string`.
- **`x ?? fallback`** yields `fallback` when `x` is `null`, else the unwrapped value.
- **`x?.field` / `x?.method(args)`** short-circuit to `null` when `x` is `null`, else read the field / call the method; the result is `R | null`.

### Composite
- `T[N]` — fixed-size array. Indexing is **runtime bounds-checked** when sema cannot prove the index in range: codegen emits one unsigned compare (`icmp uge idx, N`) that traps on an out-of-bounds access. When sema proves the index is always in range, the guard is elided and the access costs nothing. `T[]` dynamic / heap arrays are also bounds-checked: the buffer carries a `[ capacity | length ]` header and an unprovable index traps via a runtime length-compare (`axle_panic_oob`); a constant-count buffer checks against its compile-time size.
- `T[]` — dynamic array
- `(T, U)` — tuples (with `tuple.0` / `tuple.1` access)
- `a..b` / `a..=b` — ranges (gated as first-class type)
- `Task<T>` — OS-thread work unit minted by `spawn`; consumed with `.join()`, probed with `.isAlive()`
- `Future<T>` — async state-machine promise (minted by calling an `async fn`); consumed with `await`

### Generic
- `class Box<T> { … }` / `fn id<T>(v : T) : T` — **fully monomorphised**: each
  distinct type argument produces its own instance, cached per concrete-arg
  tuple. Any argument works (primitives, strings, user classes, nested
  generics); user classes do **not** collapse to a shared dimension. A generic
  free function infers its type arguments from the call (`id(42)` → `T = i32`;
  no explicit `id<i32>(…)` syntax); a parameter inferable from no argument
  (return-type-only) is `E0603`.
- Stdlib collections (`HashMap` / `HashSet` / `ArrayList`) instantiate in your
  compilation from method bodies carried in the metadata — see
  [`stdlib/collections.md`](stdlib/collections.md). Any `K`/`V` is allowed
  (no fixed type matrix).
- Bounds: `<T : Trait>` (see Traits below) are verified at the instantiation
  site (E0601).

### SIMD (PARTIAL)
- `f32x4`, `f32x8`, `i32x4`, etc. — see [`simd/`](simd/)

### Type aliases
- `type Name = Target;` declares a named alias. Shipped end-to-end:
  lexed (`Token::TypeAlias`), parsed (`TypeAliasDecl`), and lowered to
  `HirTypeDef::Alias { target }` with `Target` resolved at sema time, so
  the alias name is usable in type annotations.
- It is **not a transparent typedef**: the alias gets its own `TypeId`
  and codegen materialises it as a single-field struct wrapping the
  target's layout (rather than substituting the target outright). Treat
  it as a documented convenience name, not a zero-cost synonym.

## Visibility / modifiers

| Modifier | Effect |
|---|---|
| `pub` | **The sole visibility keyword.** On a top-level item (`fn` / `struct` / `class` / `enum` / `const`) it exports the item **across the crate boundary**; without it an item is crate-private (visible only within its own crate). On a field it is the public marker; the absence of `pub` is private. The Java-style `public` / `private` / `protected` spellings are not keywords. See [Crates & workspaces](#crates--workspaces). |
| `static` | Class-level (not instance) |
| `readonly` | Read-only field — assignable only inside the owning class's constructor (on `self`); any other write is **E0004**. |
| `const` | Immutable binding — sema rejects every write through it (E0004). See [Variable declarations](#variable-declarations). |
| `volatile` | (PARTIAL — not observed by codegen) |
| `Shared<T>` | refcount + cross-thread (type, not a modifier — see [`memory/tiers/shared-refcount.md`](memory/tiers/shared-refcount.md)) |
| `async` | `async fn` only — the body is rewritten into a coroutine state machine (`hir_passes/async_lowering`); calling it mints `Future<T>` and `await` drives the cooperative event loop of the awaiting thread (N machines interleave there; another thread runs its own loop over its own task table and reactor). Gates, each scoped to an `async fn` **body** — the same shapes are legal in an ordinary function: E0721 (no awaits in loops), E0722 (no awaits in `defer` / `synchronized` / `try`-with-`finally` / `try`-with-resources — a **bare `try`/`catch` around an `await` is allowed**, the NodeJS model), E0723 (no async main), E0725 (no arena), E0726 (a body must contain a suspension point). E0724 (spawn-of-async) is **retired** — `spawn` of an `async fn` runs the coroutine on the worker thread's own loop, and an `async fn` may `spawn` a `Task<T>` and `.join()` it across a suspension. Error handling is single-channel — a `throw` re-raises at the awaiting site and is caught by an in-body `try`/`catch`. `Async::sleep(ms) : Future<void>` is the base awaitable; `fut.timeout(ms)` resolves with a deadline or throws `TimeoutException` (caught by the same `try`/`catch`). `Async::all(futures)` / `await all futures` joins a `Future<T>[]` into one storable `Future<T[]>` (E0738 operand shape, E0739 arity). The awaitable stdlib IO surface: `Socket.connectAsync/readAsync/writeAsync`, `ServerSocket.acceptAsync` (reactor: the OS event queue behind `io_poller` — epoll / kqueue / event ports / IOCP), `dnsResolveAsync` / `HttpClient::getAsync/postAsync` (a 4-worker blocking-offload pool). File IO has no async verbs yet — `readFileAsync` / `writeFileAsync` are not implemented. |

These modifiers span **three orthogonal channels** — keep them distinct:

1. **Ownership of a parameter** — the prefixes `own` (consume) and `mut`
   (mutable borrow), default = immutable borrow. They govern *who owns the
   argument*, only at a parameter position.
2. **Sharing of a heap value** — the `Shared<T>` *type* (refcounted,
   cross-thread). It governs *aliasing/lifetime*, and is a type, not a prefix.
3. **Writability of a binding/field** — `const` (binding) and `readonly`
   (field) reject post-init writes (E0004); `volatile` marks a field's reads
   ordered. They govern *mutation*, not ownership or sharing.

## Statement termination

Every statement ends with a mandatory `;` — variable declarations,
expression statements, `return` / `break` / `continue` / `throw`, and
`super(...)`. There is **no** automatic semicolon insertion and no
newline-based termination; a missing `;` is a parse error. Block-bodied
forms (`if` / `while` / `for` / `match` / a function or class body) are
terminated by their closing `}` and take no trailing `;`. The `;` inside
a `for (init; cond; step)` header separates clauses, not statements.

## Variable declarations

Two forms — `let` for mutable bindings, `const` for immutable ones.
The type annotation is optional; it is inferred from the initialiser
when absent.

```axle
let x : i32 = 0;          // mutable; reassignment allowed
let y = "hello";          // type inferred → string

const MAX : i32 = 1024;   // immutable; reassignment is E0004
const pi = 3.14159;       // type inferred → f64
```

`let` always declares a mutable binding, so `let mut x = …` is **rejected** —
`mut` is only a parameter-ownership prefix (mutable borrow), never a `let`
modifier. `const` is the only way to opt into immutability.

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
    const limit : i32 = 10;
    for (i of 0..limit) {
        print(i);
    }
    // limit = 20      // ❌ E0004 — Cannot assign to immutable variable 'limit'
}
```

## Function declarations

```axle
fn name(p1 : T1, p2 : T2 = default) : R ! Exc1, Exc2 {
    // body
}
```

- Default args supported
- `! Exc1, Exc2` error set in the return type — see [§Exceptions](#exceptions)
- Ownership prefixes on params: `mut name: T` (mutable borrow), `own name: T` (move/consume), nothing (read-only borrow)
- Refcounted handles use the `Shared<T>` type (not a prefix): `fn f(x: Shared<Cell>)`
- `inline fn name() : T { … }` requests inlining — a hint codegen honours for small hot functions

## Classes

```axle
class MyClass : Parent, Iface1, Iface2 {
    field : i32,

    constructor(x : i32) {
        super(0);
        self.field = x;
    }

    drop() {
        // destructor
    }

    fn method(self, p : T) : R { ... }
    fn mutate(mut self, p : T) { ... }
    static fn factory() : MyClass { ... }
}
```

- Single inheritance + multiple traits
- Constructors are declared with the `constructor` keyword (`new` is
  only the instantiation expression). A class with no explicit
  constructor gets a synthesised zero-argument default: `new Box()`
  works out of the box, with every field zero-initialised.
- Destructors are declared with the reserved `drop()` member (no
  parameters). The compiler still synthesises per-field cleanup; the
  `drop()` body runs first. A class with no `drop()` relies entirely on
  the synthesised destructor.
- **Instance methods name their receiver as the first parameter** —
  `self` (a read-only borrow of the instance), `mut self` (writes to
  fields are visible on the caller's binding), or `own self` (consumes
  the instance). The body refers to the instance through `self`; `self`
  is read-only unless the method declares `mut self`. Constructors and
  `drop()` keep an implicit mutable receiver (their bodies use `self`
  and may write fields). A method with **no** `self` receiver is a
  **static** (class-level) member, called on the type with `::`.
- Static members with one-time init guard. **Static access uses `::`**, not
  `.`: `Console::println(…)`, `Math::sqrt(x)`, `MyClass::staticMethod(…)`.
  A static member reached with `.` is **E0027** (the `.` operator is for
  instance members). SIMD vector builtins (`f32x8.splat(…)`) keep the dot
  form — they are type-constructor builtins, not class statics.
- In a class/struct body, **fields** are comma-separated; **methods**,
  **constructors** and **destructors** are juxtaposed (no separator). The
  comma is a field-list separator, not a member separator.

### Method overriding & static dispatch

A subclass method with the same name as a base method overrides it. There
is **no virtual table** — a call is resolved on the receiver's *static*
type at compile time. So `dirt.surface()` on a `Dirt` binding runs
`Dirt.surface`, while the same call through a `Biome`-typed binding runs
`Biome.surface`. To dispatch on a base-typed receiver at runtime, model
the capability as a `trait` (RTTI-backed dispatch) or narrow the concrete
type with an `is` test (below). For a base that supplies shared state and
a default body that subclasses override, a plain `class` suffices.

### Runtime type tests: `is` / `!is` and `as`-downcast

`x is T` / `x !is T` test a class value's runtime type against `T` (and
its subclasses). Each class instance carries a hidden type tag stamped at
allocation, so the test is a real runtime comparison.

A successful `is` test **narrows** the binding (smart-cast): inside the
proven scope a base-typed `Local` / `Param` is seen as the subclass, so
its subclass members resolve and a call lands on the subclass override.

```axle
fn measure(s : Shape) : i32 {
    if (s is Square) {
        return s.area();          // s seen as Square here → Square.area()
    }
    return 0;
}
```

The narrowing is flow-scoped (it holds only inside the then-branch / the
guarded loop body) and is dropped if the binding is reassigned. The
else-branch of `if (x !is T)` narrows symmetrically.

A **downcast** `x as Sub` (base → subclass) is allowed **only** where an
`is` has already proven the type; the `is` is the runtime check, so the
`as` is then a zero-cost reinterpret. A downcast without a covering `is`
is rejected — there is no unchecked downcast. An **upcast** (subclass →
ancestor) is always a safe reinterpret and needs no `is`.

## Structs

A `struct` is a **value type**: an aggregate of named fields with no
identity and no inheritance. It may declare **inherent methods** and
associated functions in its body; dispatch is always static (a direct
call — no vtable, no RTTI tag).

```axle
struct Point {
    x: i32,
    y: i32,

    fn new(x : i32, y : i32) : Point { return Point { x: x, y: y }; } // associated fn
    fn sum(self) : i32 { return self.x + self.y; }                    // read receiver
    fn shift(mut self, dx : i32) { self.x = self.x + dx; }            // mutating receiver
}

let p : Point = Point::new(3, 4);       // associated fn, called on the type
let s : i32   = p.sum();                // instance method, value receiver
p.shift(10);                            // `mut self` — the write is visible on `p`
```

- **Value semantics.** Assigning a struct, passing it to a function, or
  reading it into a derived literal **copies** every field. Mutating one
  binding never affects another (`tests/samples/compile_pass/structs/value_copy_independence.axle`).
- **Field writes** through a local persist (`p.x = 7;`) and may reach into
  nested struct fields (`outer.inner.x = 1;` —
  `nested_field_write.axle`). The write mutates that local's copy only.
- **Partial literals** are rejected — every field must be supplied in the
  `Struct { … }` literal.
- A struct is laid out inline (no heap allocation, no refcount); it is the
  right shape for small POD bundles. Reach for a `class` when you need a
  constructor, identity, or inheritance.
- **Methods.** An **instance method** names its receiver as the first
  parameter — `self` (read borrow), `mut self` (writes visible to the
  caller), or `own self` (consume) — and refers to the struct through
  `self` in the body. `self` is read-only unless the method declares
  `mut self`. Because a struct is a value type, the receiver is
  passed by pointer to the caller's storage, which is what makes a
  `mut self` write visible on the caller's binding. A method with **no**
  `self` receiver is an **associated function**, called on the type
  (`Point::new(…)`); it typically builds and returns a struct literal.
  Calling a method the struct does not declare is E0015 (method not
  found), the same code the class path emits. A struct also **implements a
  trait** with a `: Trait` clause: it satisfies the contract through its
  inherent methods (or a grafted trait default) and reaches a trait-typed
  slot by being boxed into a tagged class-box whose `__type_id` drives
  dispatch (see the *Traits* section).

The behaviour is pinned by the samples under
`tests/samples/compile_pass/structs/` (value semantics, copy
independence, nested field writes, whole-field replacement) plus
`struct_method_value.axle`, `struct_method_mut.axle`, and
`struct_assoc_fn.axle` for the method forms.

## Traits

A `trait` is the sole named capability contract. A class satisfies it with
a `: Trait` clause and a trait-typed receiver dispatches at
runtime off the RTTI header. A trait also carries **default method bodies**
(grafted onto an implementer that omits the method) and an `impl Self` table
that equips types it owns (primitives, stdlib) with the capability without a
`: Trait` clause.

```axle
trait Reader {
    fn read(self) : i32;
}
class Mem : Reader {                 // class Mem : Reader, Other for more supertypes
    v : i32,
    constructor(v : i32) {
        self.v = v;
    }
    fn read(self) : i32 {
        return self.v;
    }
}
// dynamic dispatch
fn use_reader(r : Reader) : i32 {
    return r.read();
}
```

- **`<T : Trait>` bounds** on a generic *class* are verified at the
  instantiation site (E0601) by three paths: an explicit `: Trait` clause, the
  trait's `impl Self` table, or structural conformance (the class has all the
  trait's methods). The bound's methods are **callable through the type
  parameter** — `item.mark()` where `item : T` resolves against the bound
  contract and dispatches to the type argument's method (a class argument via
  its RTTI header; a *primitive* argument to its `impl Self` body, retargeted
  by `hir_passes::prim_bound_dispatch`). A generic **free function** infers its
  type arguments from the call (`id(42)`); a type parameter inferable from no
  argument is `E0603`.
- **`dyn Trait`** is the explicit, Rust/TS-familiar spelling of a trait-object
  receiver — it resolves to the same trait type and reuses the same dynamic
  dispatch (`fn f(r : dyn Reader)`). The real fat-pointer representation is a
  later phase; today it is a clarity marker over the RTTI path.
- **`when T : Bound { … }`** gates a method group on a generic so the methods
  exist on an instantiation only when the bound holds. The gated methods are
  lowered as templates (`type_def::when_methods` → `HirProgram::class_when_methods`)
  and materialised onto each satisfying instantiation
  (`instantiate::when_materialise`); a non-satisfying instantiation leaves them
  out (a call is `E0015`).

See [`sema/typing/traits-and-generics.md`](sema/typing/traits-and-generics.md).

## `match type` — compile-time type switch

`match type T { Pattern => value, _ => … }` selects a value by the static
identity of a type (the compile-time counterpart of the value `match`). It is
resolved entirely at compile time: folded to the chosen arm when the scrutinee
is concrete, or carried into a generic body and resolved per instantiation. An
arm body may be `unsupported "msg"` for a deliberate compile-time failure.
The switch lives inside a generic body — a generic class method or a generic
free function — switching on a type parameter in scope:

```axle
class Tag<T> {
    v : T,
    constructor(v : T) {
        self.v = v;
    }
    fn tag(self) : i32 {
        return match type T { i32 => 1, f64 => 2, _ => 0 };
    }
}
```

## `@derive(...)` — generated boilerplate

`@derive(Trait, …)` on a class synthesises the standard implementation of each
listed trait at parse time — field-by-field, so the methods stay correct as
fields change. Derivable today: **`Eq`** (`equals`), **`Ord`** (`compareTo`),
**`Hashable`** (`hashCode`), **`ToString`** (`toString`), **`Clone`**
(`clone`). A collision with a hand-written method of the same name is rejected.

```axle
@derive(Eq, Ord, Hashable)
class Point {
    x : i32,
    y : i32,
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}
```

## Enums

```axle
enum Color : i32 {
    Red,
    Green = 5,
    Blue,
}
```

An enum is a value type — a named integer tag, never heap-allocated. The
optional `: T` annotation sets the **backing** integer type (`i8` / `i16` /
`i32` / `i64`, default `i32`); the tag is stored at that width.

Each variant carries a **discriminant** (its runtime tag): an explicit
`= <const int>` (a literal or a constant fold of literals, e.g. `1 << 4`),
otherwise one more than the previous variant (`Red` → 0, `Green` → 5,
`Blue` → 6). Two variants may not share a discriminant, and each must fit
the backing type.

A variant is referenced as `Color::Green` and compared with `==` / `!=`.
`match` dispatches on the tag and supports per-variant patterns:

```axle
match c {
    Color::Red => 0,
    Color::Green => 1,
    Color::Blue => 2,
}
```

A `match` that names every variant is **exhaustive** — no `_` arm is
required, and a missing variant is a compile error that names the gap.

A variant may **carry data** (`Circle(i32)`, `Rect(i32, i32)`):

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

let s : Shape = Shape::Rect(4, 5);
match s {
    Shape::Circle(r) => r * r,
    Shape::Rect(w, h) => w * h,   // binds the payload fields
    Shape::Empty => 0,
}
```

A payload enum is still a **value type** — an inline tagged union
(`{ tag, storage }`) sized to the largest variant, never heap-allocated.
Payload fields may be scalar (`i*` / `f*` / `bool` / `char`), `string`, or an
owning object (a class type). A resource-owning field is owned by the enum
value: it is freed exactly once by a tag-keyed teardown at scope exit — a
`string` via the string free, an object via its destructor then free — and a
`let`-alias, a by-value pass, or a move of a local into the payload never
double-frees. Shared/weak references and dynamic arrays are not yet accepted
as payloads.

An enum may declare **inherent methods** and associated functions in its
body, mirroring the struct-body method path; dispatch is always static (a
direct call — no vtable, no RTTI tag):

```axle
enum Shape {
    Circle(i32),
    Rect(i32, i32),

    fn area(self) : i32 {
        return match self {           // `self` is the enum value
            Shape::Circle(r) => r * r,
            Shape::Rect(w, h) => w * h,
        };
    }

    fn unit() : Shape { return Shape::Circle(1); }   // associated fn
}

let s : Shape = Shape::Rect(4, 6);
let a : i32   = s.area();             // instance method, value receiver
```

- **Methods.** An **instance method** names its receiver as the first
  parameter — `self`, `mut self`, or `own self` — and refers to the enum
  through `self`; `self` is read-only unless the method declares `mut self`.
  Because an enum is a value type, the receiver is passed
  **by value**: `self` is the enum value itself, so `match self` dispatches
  on the receiver's variant with no pointer to dereference. A `mut self`
  body therefore mutates the callee's local copy only (reassigning `self`
  is not an lvalue); a transforming method returns a new value instead.
- A method with **no** `self` receiver is an **associated function**, called
  on the type (`Shape::unit()`); it typically builds and returns a variant.
- Calling a method the enum does not declare is E0015 (method not found),
  the same code the struct / class paths emit.
- **Trait conformance.** An enum also **implements a trait** with a `: Trait`
  clause. It satisfies the contract through its inherent methods (or a
  grafted trait default, lowered with the same by-value receiver); flowing
  into a trait-typed slot boxes the enum into a tagged class-box whose
  `__type_id` drives dynamic dispatch (see the *Traits* section).

The method forms are pinned by `enum_method_match_self.axle`,
`enum_assoc_fn.axle`, and `enum_method_mut.axle`; trait conformance by
`enum_implements_trait.axle` and `enum_trait_default_inherited.axle`, all
under `tests/samples/compile_pass/enums/`.

## Operators

| Group | Operators |
|---|---|
| Arithmetic | `+` `-` `*` `/` `%` (unary `-`) |
| Comparison | `==` `!=` `<` `<=` `>` `>=` (on `string`, `==` / `!=` compare content) |
| Logical | `&&` `\|\|` `!` |
| Bitwise | `&` `\|` `^` `~` `<<` `>>` `>>>` (integer operands) |
| Assignment | `=` and the compound forms `+=` `-=` `*=` `/=` `%=` `&=` `\|=` `^=` `<<=` `>>=` `>>>=` `&&=` `\|\|=` `??=` |
| Increment | `++` `--` (prefix / postfix) |
| Type / range / null | `as` · `is` / `!is` · `..` / `..=` · `??` |

`>>` is the arithmetic right shift: it replicates the sign bit, so
`-16 >> 2 == -4`. `>>>` is the logical (zero-fill) right shift: the
vacated high bits become zero regardless of sign, so `(1 << 63) >>> 4`
is positive. `>>>` makes the canonical rotate `(x << n) | (x >>> (w - n))`
expressible without a defensive sign-bit mask, which the backend folds
to a single rotate instruction.

Integer literals accept hex (`0xFF`), binary (`0b1010`) and octal (`0o17`)
forms with `_` digit separators. A compound assignment `x op= e` applies
`op` to `x` and `e` and stores the result back into `x`; the bitwise
compound forms desugar through the same path as the arithmetic ones.

**A compound assignment evaluates its target exactly once.** In
`a[f()] += 1` the index expression `f()` runs one time: the target is read
and written through the same address. This is the defining property of the
operator, not an optimisation — the arithmetic and bitwise families ride a
single read-modify-write form all the way to the backend.

The long-hand spelling `a[e] = a[e] + v` is a *plain* assignment, so it
evaluates `e` twice — `a[f()] = a[f()] + 1` calls `f` twice, and the write
lands on the first call's index while the read came from the second's. When
`e` cannot observe being evaluated twice (bindings, literals, field and
element reads, and the eager operators over them — no call, no store, no
allocation), the compiler collapses the two evaluations into the
read-modify-write form, which computes the same value, traps on the same
inputs, and is indistinguishable from the outside. A `e` that *can* be
observed keeps both evaluations.

The short-circuit compounds `&&=` / `\|\|=` / `??=` keep their binary
op's laziness — `e` runs only when the assignment can change the
target (`&&=`: target true; `\|\|=`: target false; `??=`: target
null). Because they desugar to `x = x op e`, the target must be a
plain variable or a field chain; an indexed target (whose receiver or
index could re-run user code) is rejected with a hint to stage the
receiver in a local first.

### Safe navigation `?.`

`receiver?.field` reads a field through a possibly-null receiver: when
`receiver` is null the whole expression short-circuits to `null` instead
of dereferencing, so the result type is the field's type made nullable.
This is the sanctioned way to reach into a `T | null` without first narrowing
it — a plain `nullable.field` is **E0001** (the hint points here).

**Shipped surface: field access only.** `obj?.field` is lexed, parsed,
and lowered (the null guard is materialised by a desugar pass). The
call and index forms — `obj?.method()` and `obj?.[i]` — are **not** yet
implemented; chain through an intermediate non-null binding for those.

## Pattern matching

`=>` is the only arm arrow (for `match`, `match type`, a trait
`impl Self` table, and a lambda).

```axle
match x {
    0 => "zero",
    1..=10 => "small",
    n if n > 100 => "huge",
    _ => "unknown",
}
```

Supported patterns: integer / bool / char / null literals, ranges
(`1..10`, `1..=10`), wildcard `_`, variable bindings, guards
(`n if n > 100`), or-patterns (`a | b`), enum variant patterns including
payload destructuring (`Shape::Rect(w, h)`), and struct destructuring
(`Point { x: 0, y: _ }`).

A pattern identifier that **resolves to a `const`** (a local / parameter /
top-level constant of an integer, `bool`, or `char` type) is a
*constant-equality* pattern — `match c { SPACE => … }` matches when
`c == SPACE`, not a catch-all binding. Any other identifier introduces a
binding, as before. So a name that happens to shadow a `const` resolves as a
comparison; to bind, choose a different name.

Not yet implemented (sema rejects with a diagnostic): tuple patterns,
string / float literal patterns, and a binding inside an or-pattern
branch.

## Control flow

`if` / `else`, `while`, `do { } while`, `for (i of iter)`, `break`, `continue`, `return`, `match`, `try`/`catch`/`finally`/`throw`, `defer`, `synchronized`.

`for (x of iter)` iterates **ranges only** (`0..n`, `0..=n`); an array
or arbitrary iterable as the iterand is rejected (E0517) — index over
`0..arr.length` instead.

### `defer` is function-scoped

`defer stmt;` registers `stmt` to run when the **enclosing function** exits — return, throw, or end-of-body. A `defer` written inside a nested block (`if`, `for`, `{ … }`, …) still fires at function exit, not at the inner block's end. This matches Go's defer semantics and the codegen implementation (`emit_state::defer_stack` is per-function, not per-block).

```axle
fn read(path : string) : string ! IOException {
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

Exception types are declared with the `exception` keyword, using the **same
grammar as a class** — fields, a `constructor`, and methods in the body. An
exception implicitly derives `Exception`, so it inherits `message : string`;
declare only the fields it adds. An optional `:` supertype targets another
exception type:

```axle
exception NotFound {
    path : string,                       // own field; `message` is inherited
    constructor(path : string) {
        super("not found: " + path);     // forward the message to Exception
        self.path = path;
    }
}
exception BadInput : RuntimeException {         // subclass another exception
    constructor(message : string) {
        super(message);
    }
}
exception Timeout {
    ms : i64,
    constructor(message : string, ms : i64) {
        super(message);
        self.ms = ms;
    }
    fn seconds(self) : i64 {
        return self.ms / 1000;
    }
}
```

`exception X` desugars to a class deriving `Exception` (or the explicit
`:` supertype). A plain `class` may **not** subclass `Exception` or any of its
subclasses — sema rejects it (E0001) and points at the `exception` form. A
derived constructor forwards to its base with a `super(...)` statement.

**Throwing.** In throw position, a call on an exception type constructs and
throws it — there is no `new` (`throw new X()` is rejected, E0001):

```axle
fn lookup(path : string) : i32 ! NotFound {
    if (path == "") {
        throw NotFound(path);          // construct + throw, no `new`
    }
    return 0;
}
```

`throw e` also rethrows an existing exception value. A body that throws (or
calls something that throws) an exception must list it in the enclosing `!`
error set or catch it — **every** family, including `RuntimeException` /
`Error`, otherwise E0005. A constructor declares its error set the same way:
`constructor(...) ! E { … }`, and constructing it (`throw X(...)`) propagates
`E` to its caller like any call. For unrecoverable bugs you don't want to
declare, hard-abort with `std::ffi::runtime::panicMsg` (outside the `!`
contract — there is no `panic` keyword).

**Catching.** The binding is name-first (`catch e : Type`, like `let x : T`),
never the C-style `catch (Type e)`. A clause may union several types with `|`,
and a `finally` block runs on every exit path (normal, caught, rethrown, or an
early `return` / `break` / `continue`):

```axle
try {
    risky();
} catch e : FileNotFoundException {
    recover();
} catch e : IOException | ParseException {   // multi-catch — bound var typed as the common base
    log(e.message);
} finally {
    cleanup();                               // always runs
}
```

`catch e : Base` matches `Base` **and every transitive subclass** — so
`catch e : Exception` catches everything, and `catch e : IOException` catches
`FileNotFoundException` / `EOFException`. A throw inside a called function
propagates up and is caught by an enclosing `try` in the caller. Every member
of a multi-catch union must derive from `Exception` (E0001).

**`finally`.** The clause is optional and a `try { } finally { }` with no
`catch` is valid. Semantics pinned by the sample corpus
(`tests/samples/compile_pass/control_flow/`):

- A `return` inside the `try` computes its value **before** the `finally`
  runs; the `finally` cannot change the returned value.
- Nested `finally` blocks fire innermost-first (LIFO) on a shared exit.
- When a `catch` clause does not match, the `finally` still runs on the
  rethrow path, and a non-throwing `finally` preserves the in-flight
  exception (message included) for the next handler up.
- `finally` is **per-construct**; `defer` is **per-function**. On a shared
  exit path the `finally` blocks run first, then the function's deferred
  statements.
- A checked `throw` *inside* a `finally` sits outside the protected region:
  it must be listed in the enclosing `!` error set or caught by an
  enclosing handler (E0005 otherwise).

**Error sets (`!`), propagation (`?`), inline `catch`.** The failure component
of a function is part of its return type, written `: R ! E1, E2` — `! E` reads
"returns `R`, or fails with `E`". It is the sole spelling — `throws` is not
a keyword (it lexes as a plain identifier) — and feeds the exception machinery:

```axle
fn read(path : string) : string ! IOException { … }          // fails with IOException
fn parse(src : string) : Config ! IOException, ParseException { … }
```

A fallible call propagates with a postfix `?` — `expr?` returns early with the
same failure if `expr` fails. `?` binds as propagation only when it cannot be
the ternary `? … :` (it is followed by `;`, `)`, `]`, `}`, `,`, `.`, `?.`, or
end of input); chain it into an operator with parentheses (`(read()?) + 1`):

```axle
fn load(p : string) : Config ! IOException, ParseException {
    let raw : string = read(p)?;     // propagate IOException
    return parse(raw)?;              // propagate either error
}
```

An inline `expr catch e { … }` handles a single fallible expression in value
position: it yields `expr`'s value on success, or binds the exception and runs
the handler, which supplies a value of the expected type or exits
(`return` / `throw`). `catch _ { … }` discards the binding. It desugars to a
block wrapping a `try`/`catch`, reusing the exception machinery unchanged:

```axle
let cfg : Config = load("app.toml") catch e {
    defaultConfig()                  // fallback value
};
```

`!`/`?`/`catch` are surface spellings over the existing polling-based exception
machinery (the binary is unchanged); `Option` is `T | null`, `Result` is `T ! E`.
**Non-silence is total**: every thrown or propagated exception — *any* family,
`RuntimeException` and `Error` included — must be declared in the enclosing `!`
set or caught, else E0005. There is no unchecked exemption in user code; a
constructor witnesses its throws with `constructor(...) ! E { … }` and a
failing `new X(...)` unwinds the half-built object and the frame's owned locals
exactly once before propagating `E`. (The stdlib is compiled on a lenient
variant — only the checked families need declaring — while its surface still
uses `!`; this is an internal transition seam, set in `pipeline::orchestrate`
via `HirProgram::strict_error_model`.) For an unrecoverable bug you don't want
to surface, hard-abort with `std::ffi::runtime::panicMsg` instead of `throw`.

Hierarchy: `Exception` is the root and derives nothing. `Exception` →
`RuntimeException` / `IOException` / `ParseException` / `InterruptedException` /
`TimeoutException`. The `RuntimeException` family is *conceptually* bugs
(panic-like) but, when thrown, is still witnessed in user code. See
[`runtime/lang.md`](runtime/lang.md) + [`stdlib/lang.md`](stdlib/lang.md) for
the full cascade, and [`memory/ownership/keywords.md`](memory/ownership/keywords.md)
for ownership rules around throw paths.

## Concurrency

Two typed worlds; the execution stack is read in the verb:

```axle
// Thread world — spawn = task on a fresh OS thread
let t1 : Task<i32> = spawn computeFn(42);
let t2 : Task<i32> = spawn anotherFn(13);
if (t1.isAlive()) { /* non-consuming peek */ }
let r1 = t1.join();          // block + take the result (one-shot)
let r2 = t2.join();

// Async world — coroutine state machine
async fn fetch(x : i32) : i32 {
    let r : i32 = await partA(x);   // genuine suspension point
    return r + 1;
}
let f : Future<i32> = fetch(1);     // lazy — registers the machine
let v = await f;                    // pumps it on this thread
```

A `Task<T>` is **joined**, never awaited (`await t` → E0719 with a
`.join()` hint); a `Future<T>` is **awaited**, never joined. Both
handles are one-shot (E0510 covers `join` and `await`); `.isAlive()`
does not consume. See
[`codegen/lowering/concurrency.md`](codegen/lowering/concurrency.md).

## Closures

`(params) => expr` (or `(params) => { stmts }`) is a first-class function
value:

```axle
let add = (x : i32, y : i32) => x + y;   // non-capturing
let r : i32 = add(2, 3);                 // 5
```

A **non-capturing** lambda (reads nothing from its enclosing scope) hoists
to a plain top-level function — `add` above is exactly a named `fn` in
disguise, with no closure environment at all.

A lambda that reads an outer binding **captures** it, by value:

```axle
fn make_adder(n : i32) : (i32) => i32 {
    return (x : i32) => x + n;   // captures `n` by value
}
```

Captures are restricted to **by-value scalars** (Stage 1) and `Shared<T>`
handles (Stage 2 — co-owned into the closure's environment, its refcount
balanced like any other alias). Each restriction below has its own
diagnostic:

| Rejected shape | Error |
|---|---|
| Capturing an owning / non-scalar value by value | E0731 |
| Writing to a captured binding (captures are by value; the write would not be visible outside the lambda) | E0733 |
| A capturing closure flowing into `spawn`, or held live across `await` (its environment could outlive the creating frame) | E0734 |
| An untyped parameter with no inferable type (no expected function-type context) | E0730 |
| `async (params) => body`, a lambda referencing `self`, or a nested capturing closure | E0700 |

## Parsed but not implemented

Several constructs parse and type-check, then sema rejects them with a
spanned error because codegen has no lowering for them yet:

| Construct | Example | Error |
|---|---|---|
| `async (params) => body` lambda, `self`-referencing or nested-capturing lambda | — | E0700 |
| `async { … }` expression block | `let f = async { compute() };` | E0701 |
| Try-with-resources | `try (let f = open(p)) { … }` | E0703 |
| Nested type declaration (`class` / `struct` in a fn body) | — | E0705 |

### Top-level constants

A `const` / `let` written at file scope is a **top-level constant**:

```axle
const SCREEN_W : i32 = 960;
const GRAVITY  : f64 = -9.81;
const TITLE          = "axle";   // type inferred → string
```

The initialiser must be a compile-time constant — a literal, optionally
negated (`-7`, `-9.81`). A missing or non-constant initialiser is **E0720
"must be initialised by a constant expression"**, and an initialiser whose
type contradicts the annotation is **E0001**. Sema evaluates the value and
codegen materialises it inline at each read (constants carry no runtime
storage). A top-level constant is visible to any module that imports it
(`use crate::config::SCREEN_W;`), so it is the idiomatic way to **export**
shared tunables across a project.

### Module-alias imports

A `use` whose whole path names a module file (rather than a symbol inside
one) binds that module as a **namespace alias**, so its members are then
written qualified — `module::name` — instead of importing each symbol on
its own line:

```axle
use crate::config;          // bind the `config` module

fn main() : i32 {
    return config::SCREEN_W; // qualified access, no per-symbol `use`
}
```

`use crate::config::SCREEN_W;` (symbol import, bare `SCREEN_W`) and
`use crate::config;` (module alias, `config::SCREEN_W`) are both valid; the
alias keeps a busy file's imports to a single line. `as` renames the alias
(`use crate::config as cfg;` → `cfg::SCREEN_W`). Several symbols from one
module collapse into braces — `use std::io::{FileInputStream,
FileOutputStream};` is shorthand for one `use` per name.

### Stdlib short module paths

Nested stdlib modules also answer to a flat short spelling. The on-disk
layout keeps thematic folders (`std/numeric/math`); the surface accepts
both the full path and the alias — they resolve to the same module
(`MODULE_PATH_ALIASES` in `axle_hir::stdlib_metadata`; mangling keys on
the module stem, so the alias never changes a symbol):

| Short spelling | Canonical module |
|---|---|
| `std::math` | `std/numeric/math` |
| `std::random` | `std/numeric/random` |
| `std::process` | `std/system/process` |
| `std::env` | `std/system/env` |
| `std::sysinfo` | `std/system/sysinfo` |
| `std::cli` | `std/system/cli` |
| `std::log` | `std/system/log` |
| `std::regex` | `std/text/regex` |
| `std::boxing` | `std/text/boxing` |
| `std::util` | `std/core/util` |
| `std::path` | `std/io/path` |

```axle
use std::math;               // same module as use std::numeric::math;

fn main() : i32 {
    let r : f64 = math::sqrt(2.0);
    return 0;
}
```

Non-async lambdas ship (see §Closures); an `async { … }` expression
*block* (unlike `async fn`, which is shipped) needs the same closure
capture as an `async` lambda, so both stay E0700/E0701-gated. See
[`.claude/roadmap/README.md`](../roadmap/README.md).

## Resources that must be released

`Closeable` is a **reserved trait name**, and `close` the reserved name of its
release — the way `AutoCloseable` is in Java. A class that implements it owns
something the compiler insists is released:

```axle
// Declared once, in the runtime:
trait Closeable {
    fn close(self) : void ! IOException;
}

class Pipe : Closeable {
    fd : i64;
    fn close(self) : void ! IOException { }
}
```

A local of such a type that reaches the end of its scope without a `close()` —
and without being returned, or handed to a function that consumes it — is
**E0511**. Standard-library handle classes get their scope-exit teardown from
the same pair.

Reserved means the compiler holds both names: they are part of the language, not
of the library that declares them. Implement the trait to opt a type in; there
is no way to nominate a different one.

## Checked exceptions

An exception root declares its own contract:

```axle
@checked
exception IOException {}

exception FileNotFoundException : IOException {}   // checked, through its base
```

`@checked` says every function that may throw this exception must declare it in
its error set. Only **roots** carry the marker: a subclass is checked because an
ancestor is, which the base chain answers, so nothing restates it. An exception
without the marker anywhere in its ancestry propagates undeclared.

The rule binds the lenient path — the standard library's own compilation. User
code is strict regardless: every throwable is declared or caught.

## Telling the compiler what a container's methods do

A keyed container written the ordinary way is asked for the same key twice:

```axle
let c = counts.getOrDefault(word, 0);
counts.put(word, c + 1);
```

hashes `word` twice, walks the probe chain twice, compares the key twice. A
container can say which of its methods do what, and the compiler then spends one
probe where the source spent two:

```axle
@upsert("probe")      fn find(self, key : K) : i64
@upsert("slot_read")  fn at(self, slot : i64, fallback : V) : V
@upsert("slot_write") fn store(mut self, slot : i64, value : V) : void
@upsert("lookup")     fn read(self, key : K, fallback : V) : V
@upsert("insert")     fn write(mut self, key : K, value : V) : void
```

Each role is a **claim about behaviour**, and the fusion is only sound because
the claim holds: `"lookup"` and `"probe"` mutate nothing, `"probe"` names the
slot `"lookup"` would have read, `"slot_read"` and `"slot_write"` do not probe,
and `"slot_write"` does not insert — so it never grows the container and never
invalidates a slot. Declare all five and the pair fuses; declare none and nothing
changes. The names are yours: the compiler reads the roles.

`std::collections::HashMap` carries them already, so the idiom above costs one
probe with no change to your code — and, because the copy of a stored key is now
emitted on the insert branch alone, one copy per *distinct* key rather than one
per update.

The two calls need not be adjacent. A statement may sit between them as long as
it calls nothing and mentions neither the container nor the key — a branch on the
looked-up value, typically. Anything else is left exactly as written.

## C interop

```axle
@link_name("strlen")
native fn libc_strlen(s : ptr<i8>) : i64;
```

`native fn` declares a foreign function resolved at link time;
`@link_name` pins the exact foreign symbol when it differs from the
Axle-side name.

`ptr<T>` is the FFI bridge and is **unchecked**: dereferencing it or casting `i64 ↔ ptr<T>` is only allowed inside an `unsafe { … }` block (E0707 otherwise), so the raw-pointer surface stays confined and grep-exhaustive. ABI names come from `axle_common::abi`.

## Crates & workspaces

A **crate** is one `axle.toml` package. It builds to a binary (`bin` —
has `main`, the default) or a library (`lib` — exports `pub` items, entry
`src/lib.axle`). The kind is `[package] kind = "bin"|"lib"` (inferred from
whether `src/main.axle` or `src/lib.axle` exists when omitted).

```toml
# app/axle.toml
[package]
name = "app"

[dependencies]
mathx = { path = "../mathx" }   # a path dependency on a sibling lib crate
```

A crate's `pub` top-level items are visible to crates that depend on it;
everything else is crate-private. A dependent reaches them Rust-style —
either bring a name into scope with `use`, or call it by its qualified
path:

```axle
// mathx/src/lib.axle
pub fn triple(x : i32) : i32 {
    return x * 3;
}
// crate-private
fn helper() : i32 {
    return 9;
}

// app/src/main.axle
use mathx::triple;
fn main() : i32 {
    let a : i32 = triple(7);             // via `use`
    let b : i32 = mathx::triple(7);      // qualified, no `use`
    return a + b;
}
```

Each crate keeps its **own namespace**: two crates may each declare a
bare `add` / `Point` without colliding — a dependent disambiguates by the
crate it imports from. Diagnostics: **E0036** when a dependency has no
such item, **E0028** when the item exists but isn't `pub`.

`[workspace] members = ["app", "mathx"]` in a root manifest ties a set of
member crates into one build. `axle build <dir>` compiles the whole crate
graph (dependency-first, cycles rejected) into one binary; each
dependency crate's symbols are mangled (`__axle_crate_<crate>_<item>`) so
nothing clashes at link, while the entry bin's `main` stays `main`.
Scaffold with `axle new <name>` (bin) or `axle new <name> --lib` (lib).

## See also

- [`memory/`](memory/) — memory model
- [`sema/`](sema/) — how each feature is checked
- [`codegen/`](codegen/) — how lowering works
- [`errors/catalogue.md`](errors/catalogue.md) — error codes
- [`simd/`](simd/) + [`gpu/`](gpu/) — low-level features
