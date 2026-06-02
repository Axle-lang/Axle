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
        this.value = initial;
    }
    fn bump(delta : i32) : i32 {     // method
        return this.value + delta;
    }
}

interface Iterator<T> {              // interface — `interface` is the
    hasNext() : boolean;             // shape contract ; classes opt in
    next() : T;                      // via `implements`
}
```

Free functions, classes, interfaces, and `enum` declarations all
live at the top level of a `.axle` file. Inside classes : fields
first (each terminated by `,`), then `constructor` / `destructor`,
then methods.

## Primitive types

```text
i8 / i16 / i32 / i64            signed integers (wrap on overflow)
f32 / f64                       IEEE-754 floats
boolean                         true / false
char                            a single UTF-32 code point
string                          immutable, UTF-8, refcounted
void                            statement-position only — never a value
```

Composite shapes :

```text
T[N]            fixed-size array, count known at compile time
T[]             dynamic array (`malloc<T>(n)`), header carries length
Shared<T>       refcounted handle — see the dedicated chapter
Future<T>       result of `spawn expr`
ptr<T>          unsafe raw pointer for FFI (gated behind `unsafe { }`)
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

## Control flow

```axle
if (x > 0) { … } else if (x == 0) { … } else { … }

while (i < n) { … i = i + 1; }
do { … } while (cond);

for (idx of 0..n) { … }              // exclusive upper bound
for (idx of 0..=n) { … }             // inclusive upper bound
for (idx in 0..n) { … }              // `in` is an accepted synonym for `of`

match value {
    0     => "zero",
    1 | 2 => "small",
    _     => "other",
}
```

`break` and `continue` work in any loop ; nested loops are
swallowed by the inner-most.

The `for … of` / `for … in` head iterates a **range** (`0..n`,
`0..=n`). Iterating a collection or string directly is not yet
supported — index over a range instead:
`for (i of 0..items.size()) { … }`.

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
fn divide(a : i32, b : i32) : i32 throws ArithmeticException {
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

`throws` is part of the signature — every callee whose throws set
isn't a subset of the caller's must be wrapped in `try` / `catch`.
The compiler enforces it statically ; no silently-propagated
exceptions.

See [`std/lang`](../stdlib/reference/lang.md) for the built-in
exception hierarchy.

## Deferred cleanup

```axle
fn read(path : string) : string throws IOException {
    let f = openFile(path);
    defer f.close();              // runs at every exit of `read`
    return f.readAll();
}
```

`defer` registers a statement to run when the **enclosing function**
exits — through a normal return, an uncaught throw, or fall-through
at the end of the body. Multiple defers fire in LIFO order.

A `defer` written inside a nested block (`if`, `for`, `{ … }`)
still runs at function exit, not at the inner block's end.
Conditional cleanup needs an explicit `if` around the resource
acquisition, not around the `defer` itself.

`defer` is the cleanup mechanism today. A `try (resource = open())`
with-resources form is planned but not yet available; until it
lands, pair each acquisition with a `defer` for its release.

## Concurrency

```axle
fn main() : i32 {
    let f : Future<i32> = spawn heavyWork(42);
    let other : i32 = quickWork();
    let result : i32 = await f;          // blocks until the task finishes
    return result + other;
}
```

`spawn` runs the expression on a worker thread ; `await` blocks
the current thread until the future resolves. The synchronisation
primitives (`Mutex`, `AtomicInteger`, `BoundedChannel`, …) live in
`std::concurrent` — see the
[concurrency primitives](../concurrency/concurrency-primitives.md).

## Modules and imports

`use std::collections::ArrayList` pulls a public symbol from the
standard library (shipped with every Axle binary). User modules
follow the same pattern relative to the source directory passed
on the CLI.

Aliasing (`use std::collections::ArrayList as List`) is accepted.
Glob imports (`use std::collections::*`) are not yet supported —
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
[FFI page](../interop/ffi.md). `static fn` (class method without `this`)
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
