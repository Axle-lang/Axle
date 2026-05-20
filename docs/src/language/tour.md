# Language tour

A whirlwind tour of the surface syntax. The
[stdlib reference](../stdlib/reference/README.md) covers the
library types; this page is just the language proper.

## Top-level declarations

```axle
use std::collections::ArrayList;     // module import

fn add(a : i32, b : i32) : i32 {     // free function
    return a + b;
}

class Counter {
    value : i32,                     // field
    constructor(initial : i32) {
        this.value = initial
    }
    fn bump(delta : i32) : i32 {     // method
        return this.value + delta;
    }
}

interface Iterator<T> {              // interface
    hasNext() : boolean;
    next() : T;
}
```

## Primitive types

```text
i8 / i16 / i32 / i64                 signed integers (i64 wraps on overflow)
f32 / f64                            IEEE-754 floats
boolean                              true / false
char                                 a single UTF-32 code point
string                               immutable UTF-8
void                                 statement-position only
```

Plus pointer-like types: `T` for class instances, `T[N]` for
fixed arrays, `Future<T>` for spawned tasks.

## Variables

```axle
let count : i32 = 0;                 // immutable by default
count = 1;                           // mutation allowed because there's no `let`-bound mut keyword today
let name : string = "Alice";
let pi   : f64    = 3.14159;
```

## Control flow

```axle
if (x > 0) { … } else if (x == 0) { … } else { … }

while (i < n) { … i = i + 1; }
for (idx of 0..n) { … }              // exclusive upper bound

match value {
    0     => "zero",
    1 | 2 => "small",
    _     => "other",
}
```

## Ownership keywords on parameters

A parameter name can carry an optional prefix keyword that
declares the calling-convention contract. Borrowed (no keyword)
is the default.

```axle
fn read(p : Point) : i64 { … }            // borrowed (read-only)
fn modify(mut p : Point) : void { … }     // mutable (still no consume)
fn consume(own p : Point) : void { free(p); }
fn share(p : Shared<Point>) : void { … }  // refcounted handle
```

`mut` and `own` are prefix qualifiers — they don't change the
runtime representation, only the contract. `Shared<T>` is a real
type wrapper (refcounted, 16-byte header) — written in the type
position, not as a prefix.

See the [Memory model](./memory.md) for the escape-analysis rules
and storage tiers, and [`Shared<T>` reference counting](./shared.md)
for the refcount lifecycle in detail.

## Exceptions

```axle
fn divide(a : i32, b : i32) : i32 throws ArithmeticException {
    if (b == 0) { throw new ArithmeticException("division by zero"); }
    return a / b;
}

fn safe() : i32 {
    try {
        return divide(10, 0);
    } catch (ArithmeticException e) {
        return -1;
    }
}
```

The throws set is part of the signature — the compiler tracks it
across calls. See [`std/lang`](../stdlib/reference/lang_lang.md)
for the built-in exception hierarchy.

## Deferred cleanup

```axle
fn read(path : string) : string throws IOException {
    let f = openFile(path);
    defer f.close();              // runs at every exit of `read`
    return f.readAll();
}
```

`defer` registers a statement to run when the **enclosing function**
exits — whether through a normal return, an uncaught throw, or
fall-through at the end of the body. Multiple defers fire in
LIFO order. A `defer` written inside a nested block (`if`, `for`,
`{ … }`) still runs at function exit, not at the inner block's
end. Conditional cleanup needs an explicit `if` around the
resource acquisition, not around the `defer` itself.

## Concurrency

```axle
fn main() : i32 {
    let f : Future<i32> = spawn heavy_work(42);
    let other : i32 = quick_work();
    let result : i32 = await f;          // blocks until the task finishes
    return result + other;
}
```

`spawn` runs the expression on a worker thread; `await` blocks
the current thread until the future resolves.

## Modules

The compiler resolves `use std::collections::ArrayList` against
the `.axle` files under `crates/axle_stdlib/axle/` (built into
the runtime). User modules follow the same pattern relative to
the source directory.

---

That's the surface. For the precise grammar and the internals
behind it (HIR shape, sema checks, codegen lowering), the source
of truth lives in the compiler's contributor-side documentation
inside the repository — written for contributors, not language
users, and intentionally not surfaced in this book.
