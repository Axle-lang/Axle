---
title: "Language tour"
description: "A whirlwind tour of Axle's surface syntax — types, functions, control flow, classes and error sets — the language proper in a single read."
tags: ["language", "syntax", "tour", "overview"]
---

# Language tour

A whirlwind tour of the surface syntax. The
[stdlib reference](../stdlib/reference/README.md) covers the
library types ; this page is just the language proper.

## Top-level declarations

```axle
use std::collections::ArrayList;     // module import

fn add(a : i32, b : i32) : i32 {     // free function
    return a + b;
}

class Counter {
    value : i32,                     // field
    constructor(initial : i32) {
        self.value = initial;
    }
    fn bump(self, delta : i32) : i32 {     // method
        return self.value + delta;
    }
}

trait Greeter {                  // trait — the capability contract
    fn greet(self, name : string) : string;   // classes opt in via `: Greeter`
}

@derive(Eq, ToString)                // synthesises `equals` + `toString`
class Point {
    x : i32,
    y : i32,
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

enum Shape {                         // value-type enums — access a variant
    Circle(i32),                     // as `Shape::Circle(5)`, compare with
    Rect(i32, i32),                  // `==`, and `match` on it (destructuring
    Empty,                           // the payload). `match` is exhaustive.
}
```

Free functions, classes, [structs](#structs--value-semantics),
traits, and `enum` declarations all live at the top level of a
`.axle` file. Inside classes: fields first (each terminated by
`,`), then `constructor` / `destructor`, then methods.

The class header places the base class and any traits in one
`:` list — `class Sprite : Shape, Renderable, Serialisable { … }`.
The `:` list is the only supertype syntax. A trait may
carry **default method bodies** (inherited by an implementer that omits
the method) and an `impl Self` table that equips primitives with the trait
without a `: Trait` clause. Pass a trait parameter as `dyn Trait` to
make the dynamic dispatch explicit:
`fn process(r : dyn Reader) : i32 { return r.read(); }`.

`@derive(Eq, Ord, Hashable, ToString, Clone)` on a class synthesises
standard implementations field-by-field. See
[Generics and traits](./generics-and-traits.md) for bounds
(`<T : A + B>`), the `match type` compile-time type switch, and the
full `@derive` table.

An `enum` is a value type (a named integer tag, never heap-allocated). The
optional `: T` annotation picks the backing integer type (`i8`–`i64`,
default `i32`); a variant may take an explicit discriminant (`Green = 5`,
auto-incremented otherwise). Variants may also **carry data** — scalar or
`string` payloads, stored inline (no allocation):

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

let s : Shape = Shape::Rect(4, 5);
match s {
    Shape::Circle(r) => r * r,
    Shape::Rect(w, h) => w * h,      // binds the payload fields
    Shape::Empty => 0,
}
```

A `match` that names every variant needs no `_` arm; a missing variant is a
compile error. An arm may name a variant **bare** — `Circle(r)` or `Empty`
without the `Shape::` prefix — and it resolves against the scrutinee's enum
as that variant, not as a fresh catch-all binding.

An **or-pattern** arm (`A | B`) may match several tags at once but may **not**
bind a value on any branch — `Some(x) | None` is rejected, because the `None`
branch would leave `x` uninitialised. Match the tag alone (`Some(_) | None`)
or split the binding into its own arm.

## Primitive types

```text
i8 / i16 / i32 / i64            signed integers (wrap on overflow)
f32 / f64                       IEEE-754 floats
bool                            true / false
char                            a single UTF-32 code point
string                          immutable, UTF-8, refcounted
void                            statement-position only — never a value
```

Composite shapes :

```text
T[N]            fixed-size array, count known at compile time
T[]             dynamic array (`malloc<T>(n)`), header carries length
Shared<T>       refcounted handle — see the dedicated chapter
Task<T>         result of `spawn expr` — consumed with `.join()`
ptr<T>          unsafe raw pointer for FFI (gated behind `unsafe { }`)
```

A `string` literal has two interchangeable spellings — the classic
double-quote and the TS-style backtick — that lex to the same token and
both support `${…}` interpolation:

```axle
let name = "Ada";
Console::println("hi ${name}");      // hi Ada
Console::println(`hi ${name}`);      // identical; backticks also span newlines
```

## Variables

Two declaration forms:

- `let` — mutable binding. Reassignment is allowed.
- `const` — immutable binding. Reassignment is rejected at compile
  time with **E0004 "Cannot assign to immutable variable"**, whether
  the write is direct (`x = …`), through a field (`x.f = …`), an
  index (`x[0] = …`), or a deref (`*x = …`).

```axle
let count : i32 = 0;                 // mutable
count = 1;                           // ✓ allowed

const MAX_LINES : i32 = 1000;        // immutable
// MAX_LINES = 0;                    // ✗ E0004

let name = "Alice";                  // type inferred → string
const pi  = 3.14159;                 // type inferred → f64
```

`let` declares a reassignable binding; there is no separate `mut`
qualifier on locals — every `let` binding is mutable. The ownership
keywords described below (`own` / `mut` on parameters) are about
calling-convention contracts, not local-binding mutability.

Prefer `const` for any binding you don't intend to mutate — the
compiler then propagates its value/range across the scope and
refuses accidental writes through the binding. When the right-hand
side is a constant expression, the `const` also participates in
compile-time slots like `T[N]` array sizes.

## Nullable types

A class or struct reference is non-null by default. Opt into
nullability with `T | null`; the compiler then forces a null check
before any member access:

```axle
class Box {
    pub value : i32,
}

fn firstValue(b : Box | null) : i32 {
    if (b != null) {
        return b.value;       // narrowed to `Box` inside the check
    }
    return 0;                 // here `b` is still `Box | null`
}
```

The narrowing is flow-sensitive: an `if (x != null)` guard, a
`while (x != null)` guard, or the else-branch of an `x == null`
test proves the binding non-null for the guarded body only. For
the null-handling operators (`??`, `??=`), see
[Operators](#operators).

## Control flow

```axle
if (x > 0) { … } else if (x == 0) { … } else { … }

while (i < n) { … i = i + 1; }
do { … } while (cond);

for (idx of 0..n) { … }              // exclusive upper bound
for (idx of 0..=n) { … }             // inclusive upper bound

match value {
    0       => "zero",
    1 | 2   => "small",
    3..=10  => "medium",             // range pattern (inclusive)
    _       => "other",              // `_` catches everything else
}
```

`break` and `continue` work in any loop ; nested loops are
swallowed by the inner-most.

The `for … of` head iterates a **range** (`0..n`, `0..=n`).
Iterating a collection or string directly is not supported —
index over a range instead: `for (i of 0..items.size()) { … }`.

`match` is an **expression** — its value can be returned, bound or
passed directly. The arm arrow is `=>`:

```axle
fn classify(x : i32) : string {
    return match x {
        0       => "zero",
        1..=10  => "small",
        _       => "large",
    };
}
```

`match type T` is the compile-time counterpart — inside a generic
**class** method it selects an arm by the static identity of the class's
type parameter, folded to the matching branch per instantiation:

```axle
class Tag<T> {
    v : T,
    constructor(v : T) {
        self.v = v;
    }
    fn name(self) : string {
        return match type T {
            i32    => "integer",
            f64    => "float",
            string => "text",
            _      => "other",
        };
    }
}
```

See [Generics and traits](./generics-and-traits.md#match-type-t----compile-time-type-switch)
for the complete rules. A free function can also be generic
(`fn id<T>(v : T) : T`), with its type argument inferred from the call.

## Operators

The usual arithmetic (`+ - * / %`), comparison
(`== != < <= > >=`), logical (`&& || !`) and bitwise
(`& | ^ ~ << >>`, integer operands) sets, plus:

```axle
let x : i32 = 12;
x += 5;            // every binary op has a compound form:
x <<= 2;           // += -= *= /= %=  &= |= ^= <<= >>=
x++;               // increment / decrement (prefix or postfix)

let s : Box | null = lookup();
let v = s ?? fallback();   // null-coalesce: `s` when non-null, else `fallback()`
s ??= fallback();          // assign only when `s` is null

let ok : bool = true;
ok &&= check();            // assign only when `ok` is true
ok ||= retry();            // assign only when `ok` is false
```

The three short-circuit compounds (`&&=` `||=` `??=`) keep their
binary op's laziness — the right-hand side runs **only when the
assignment can change the target**. Their target must be a plain
variable or field chain (an indexed target is rejected with a hint,
since its receiver would be evaluated twice).

Ranges (`0..n` exclusive, `0..=n` inclusive) are first-class values;
`as` converts between numeric types (with one exception below),
`is` / `!is` tests a runtime type. Integer literals accept hex /
binary / octal forms with `_` separators: `0xFF`, `0b1010_0011`,
`0o17`, `1_000_000`.

Static and namespace access uses **`::`**, never `.`. A `static fn`,
a stdlib utility method, an `enum` variant, and a module-qualified
name are all reached through `::` — `Math::sqrt(2.0)`,
`Account::open("alice")`, `Color::Red`, `math::sqrt(x)`. The `.`
operator is for **instance** members only (`account.deposit(5)`);
spelling a static member with `.` is rejected (E0027).

Two guard rails on the numeric operators:

- A float→int conversion via `as` is **rejected at compile time** —
  it is lossy, so its rounding must be named. Use `Math::round(x)`
  (nearest), `Math::truncToInt(x)` (toward zero), `Math::floorToInt(x)`
  or `Math::ceilToInt(x)` instead; each returns an `i64` and saturates
  an out-of-range value (`NaN` maps to `0`).
- Division by zero is an **error**, never an `Inf` / `NaN` producer.
  A literal zero divisor — integer `x / 0` or float `x / 0.0` alike —
  is rejected at compile time (**E0019**); float division does not
  yield IEEE `±Inf`. A runtime zero divisor traps instead of diverging.

## Structs — value semantics

A `struct` groups plain data and is **copied on assignment** — two
bindings never alias:

```axle
struct Point {
    x : i32,
    y : i32,
}

fn main() : i32 {
    let a = Point { x: 1, y: 2 };    // literal initialisation
    let b = a;                       // a full copy
    b.x = 99;                        // … so `a.x` is still 1
    return a.x;
}
```

Use a `struct` for small plain-data shapes; use a `class` when you
want identity, methods, constructors and inheritance.

## Visibility and field modifiers

A member is exported with the single visibility marker `pub`
(visible to other files / modules); a member with no marker is
private to its own module. There is no Java-style
`public` / `private` / `protected` ladder — just `pub` or
nothing. Two more modifiers attach to members: `static` for
class-level members and `readonly` for write-once fields:

```axle
class Account {
    pub owner    : string,       // exported
    balance      : i64,          // no marker = module-private
    readonly id  : i64,          // assignable only in the constructor

    constructor(owner : string, id : i64) {
        self.owner = owner;
        self.balance = 0;
        self.id = id;            // ✓ readonly write — inside the ctor
    }

    fn deposit(mut self, amount : i64) : void {
        self.balance = self.balance + amount;
    }

    static fn open(owner : string) : Account {
        return new Account(owner, 0);
    }
}
```

A write to a `readonly` field outside the owning class's constructor
is rejected at compile time (E0004 — the same error as a write
through a `const` binding). `static fn` members are called on the
class itself through `::`: `Account::open("alice")`. Reaching a
static member with a `.` (`Account.open(…)`) is an error (E0027) —
use `::`.

## Ownership keywords on parameters

A parameter name can carry an optional prefix keyword that
declares the calling-convention contract. Borrowed (no keyword)
is the default and the most common.

```axle
fn read   (p : Point)        : i64  { … }    // borrowed — read-only
fn modify (mut p : Point)    : void { … }    // mutable in place
fn consume(own p : Point)    : void { … }    // takes ownership
fn share  (p : Shared<Point>): void { … }    // refcounted handle
```

`mut` and `own` are prefix qualifiers — they don't change the
runtime representation, only the contract. `Shared<T>` is a real
type wrapper (refcounted, 16-byte header) — written in the type
position, not as a prefix.

See the [Memory model](../memory/memory.md) for the escape-analysis rules
and storage tiers, and [`Shared<T>` reference counting](../memory/shared.md)
for the refcount lifecycle in detail.

## Exceptions

```axle
fn divide(a : i32, b : i32) : i32 ! ArithmeticException {
    if (b == 0) { throw ArithmeticException("division by zero"); }
    return a / b;
}

fn safe() : i32 {
    try {
        return divide(10, 0);
    } catch e : ArithmeticException {
        return -1;
    }
}
```

The failure component lives **in the return type**: `: i32 ! ArithmeticException`
reads "returns `i32`, or fails with `ArithmeticException`". A call that
fails with an error already in the enclosing `!` set propagates
automatically; mark the site explicitly with a postfix `?`
(`divide(a, b)?`) or handle it inline with `expr catch e { … }`. Any
failure a function doesn't list in its `!` set must be caught — the
compiler enforces it statically (E0005), and that holds for **every**
family (`RuntimeException` and `Error` included): there is no unchecked
exemption. There is no `panic` keyword; for a bug you never want to
surface, hard-abort with `std::ffi::runtime::panicMsg`.

Declare your own exception types with the `exception` keyword — the
body uses the same grammar as a class. An exception implicitly
derives `Exception`, so `message : string` is inherited; in throw
position a call on the exception type constructs **and** throws it
(no `new`):

```axle
exception NotFound {
    path : string,                       // `message` is inherited
    constructor(path : string) {
        super("not found: " + path);     // forward the message
        self.path = path;
    }
}

fn lookup(path : string) : i32 ! NotFound {
    if (path.isEmpty()) { throw NotFound(path); }
    return 0;
}
```

A `catch e : Base` clause matches `Base` and every subclass, a
clause can union several types with `|`, and an optional `finally`
block runs on every exit path — normal, caught, rethrown, or an
early `return`:

```axle
try {
    risky();
} catch e : FileNotFoundException {
    recover();
} catch e : IOException | ParseException {   // bound as the common base
    Console::println(e.message);
} finally {
    cleanup();                               // always runs
}
```

The fine print — return-value timing, nested `finally` ordering,
how `finally` interacts with `defer` — lives in
[Error handling → finally](../errors/error-handling.md#finally).

See [`std/lang`](../stdlib/reference/lang.md) for the built-in
exception hierarchy.

## Deferred cleanup

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn firstLine(path : string) : string ! IOException, FileNotFoundException {
    let r = new BufferedReader(new FileInputStream(path));
    defer r.close();              // runs at every exit of `firstLine`
    return r.readLine();
}
```

`defer` registers a statement to run when the **enclosing function**
exits — through a normal return, an uncaught throw, or fall-through
at the end of the body. Multiple defers fire in LIFO order.

A `defer` written inside a nested block (`if`, `for`, `{ … }`)
still runs at function exit, not at the inner block's end.
Conditional cleanup needs an explicit `if` around the resource
acquisition, not around the `defer` itself.

`defer` is the cleanup mechanism. The language has no
`try (resource = open())` with-resources form — pair each
acquisition with a `defer` for its release.

## Concurrency

```axle
fn main() : i32 {
    let t : Task<i32> = spawn heavyWork(42);   // runs on a new OS thread
    let other : i32 = quickWork();
    if (t.isAlive()) { /* still running */ }   // non-consuming peek
    let result : i32 = t.join();               // block + take the result
    return result + other;
}
```

`spawn f(args)` runs the call on a worker thread and returns a
`Task<T>`. The execution model is read in the verb: a **Task is
joined** (`.join()` blocks and takes the result, one-shot), a
**Future is awaited**. The second world is `async fn` — its body
compiles to a coroutine state machine, lazy until awaited:

```axle
async fn fetch(x : i32) : i32 {
    let r : i32 = await partA(x);    // suspension point
    return r + 1;
}

fn main() : i32 {
    let f : Future<i32> = fetch(1);  // nothing runs yet
    return await f;                  // pumps the machine
}
```

The synchronisation primitives (`ReentrantLock`, `AtomicI32`,
`BoundedChannel`, …) live in `std::concurrent` — see
[Multithreading](../concurrency/multithreading.md) for the patterns
and the async restrictions.

## Modules and imports

`use` imports a single **symbol** (bare name), several symbols from one
module in **braces**, or binds a whole **module** as a namespace:

```axle
use std::collections::ArrayList;                  // one symbol — bare `ArrayList`
use std::io::{FileInputStream, FileOutputStream}; // several from one module
use std::numeric::math;                           // module alias — qualified access

fn main() : i32 {
    let r : f64 = math::sqrt(2.0);                // module::name
    return 0;
}
```

Nested stdlib modules also answer to a **flat short spelling**:
`use std::math;` is the same module as `use std::numeric::math;`.
The full alias set: `std::math`, `std::random`, `std::process`,
`std::env`, `std::sysinfo`, `std::cli`, `std::log`, `std::regex`,
`std::boxing`, `std::util`, `std::path`.

User modules follow the same pattern with the `crate::` root
(`use crate::config::SCREEN_W;` → `<src>/config.axle`) — see
[Projects and dependencies](../getting-started/projects.md).

Renaming (`use std::collections::ArrayList as List`) is accepted.
Glob imports (`use std::collections::*`) are not supported —
list each imported name explicitly.

## FFI

For talking to libc / OS APIs that the stdlib doesn't already
wrap :

```axle
@link_name("write")
native fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;

fn writeRaw(fd : i32, buf : ptr<i8>, n : i64) : i64 {
    unsafe {
        return libc_write(fd, buf, n);
    }
}
```

The four building blocks — `native fn`, `@link_name`, `ptr<T>` /
`ptr`, and `unsafe { }` — are covered in the dedicated
[FFI page](../interop/ffi.md). `static fn` (class method with no `self` receiver)
is the recommended home for FFI wrappers that conceptually belong
to a class.

## Performance hints

Two annotations attach to loops :

```axle
@vectorize         for (i of 0..n) { out[i] = a[i] + b[i]; }
@vectorize(width: 8)
                   for (i of 0..n) { out[i] = a[i] * b[i]; }
@vectorize(disable)
                   for (i of 0..n) { state = mix(state, table[i]); }
@unroll(4)         for (i of 0..count) { accum = accum + xs[i]; }
```

See [SIMD and auto-vectorisation](../vectorisation/simd.md) for what each one
maps to and how target-feature detection caps the permitted
widths.

---

That's the surface. The chapters below take each piece further:

## See also

- [Conventions](./conventions.md) — idiomatic Axle: naming, file
  layout, when to reach for which ownership mode.
- [Memory model](../memory/memory.md) — what `new T(...)` actually does,
  the four storage tiers, and `defer`.
- [`Shared<T>` reference counting](../memory/shared.md) — the one opt-in
  memory model and its lifecycle rules.
- [SIMD and auto-vectorisation](../vectorisation/simd.md) — vector types,
  `@vectorize`, `@unroll`.
- [FFI — calling C from Axle](../interop/ffi.md) — `native fn`,
  `@link_name`, `ptr<T>`, `unsafe { … }`.
- [Annotations reference](../vectorisation/annotations.md) — every `@…` form.
- [Reading compiler errors](../errors/errors.md) — the diagnostic format
  and error-code catalogue.
- [Recipes](../recipes/README.md) — patterns by task.
- [Compiler internals](../internals/README.md) — what the compiler
  does behind the scenes.
- [Concept index](./concept-index.md) — every concept on one
  page.
