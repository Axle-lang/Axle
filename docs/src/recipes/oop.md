# Object-oriented programming

Axle's class system is class-based : single inheritance, explicit
constructors, and methods resolved against the receiver's declared
type. Generics are specialised at compile time over four
representations — `i32`, `i64`, `f64`, `string` — but feel like
generic types in source.

## A class

```axle
class Point {
    x : f64,
    y : f64,

    constructor(x : f64, y : f64) {
        this.x = x;
        this.y = y;
    }

    fn distanceTo(other : Point) : f64 {
        let dx : f64 = this.x - other.x;
        let dy : f64 = this.y - other.y;
        return Math.sqrt(dx * dx + dy * dy);
    }
}

fn main() : i32 {
    let a : Point = new Point(0.0, 0.0);
    let b : Point = new Point(3.0, 4.0);
    let d : f64   = a.distanceTo(b);            // 5.0
    return Math.truncToInt(d) as i32;
}
```

Notes :
- Fields are listed first, separated by commas.
- `constructor(...)` is the canonical name for an initialiser ; one
  per class today (no overloading).
- `this` is the implicit receiver inside methods and constructors.
- Method calls use `.` ; there's no `obj->method` syntax.

## Inheritance

```axle
class Shape {
    name : string,
    constructor(name : string) { this.name = name; }

    fn describe() : string { return this.name; }
}

class Circle extends Shape {
    radius : f64,

    constructor(radius : f64) {
        super("Circle");
        this.radius = radius;
    }

    fn area() : f64 {
        return Math.pi() * this.radius * this.radius;
    }
}

class Square extends Shape {
    side : f64,

    constructor(side : f64) {
        super("Square");
        this.side = side;
    }

    fn area() : f64 {
        return this.side * this.side;
    }
}
```

- `extends` declares the immediate base class.
- `super(...)` invokes the base constructor — call it first in a
  derived constructor (skipping it leaves the base fields
  zero-initialised).
- A derived method with the same signature replaces the base's
  **for receivers of the derived type** : `circle.area()` finds
  `Circle.area`. Calls resolve against the receiver's declared
  type — a value held as `Shape` sees only `Shape`'s methods, and
  a base method calling `this.area()` runs the base version.
  There is no virtual dispatch through a base-typed variable.

### Single inheritance only

A class extends **one** base. Multiple inheritance is not
supported — use interfaces for cross-cutting capabilities.

### Inheritance walks the field layout

```axle
class A { x : i32, constructor(x : i32) { this.x = x; } }
class B extends A {
    y : i32,
    constructor(x : i32, y : i32) {
        super(x);
        this.y = y;
    }
}
class C extends B {
    z : i32,
    constructor(x : i32, y : i32, z : i32) {
        super(x, y);
        this.z = z;
    }
}

fn main() : i32 {
    let c : C = new C(1, 2, 3);
    return c.x + c.y + c.z;                     // 6
}
```

The runtime layout of `C` is `[x, y, z]` — base fields come first,
in declaration order. Field accesses go through stable offsets, so
upcasts are free.

## Interfaces

```axle
interface Shape {
    area() : f64;
    perimeter() : f64;
}

class Rectangle implements Shape {
    width  : f64,
    height : f64,

    constructor(w : f64, h : f64) {
        this.width  = w;
        this.height = h;
    }

    fn area() : f64 { return this.width * this.height; }
    fn perimeter() : f64 { return 2.0 * (this.width + this.height); }
}
```

- `interface` lists method signatures, no bodies.
- `implements Interface1, Interface2` on a class — several
  interfaces may be named.

An `interface` is a declared contract, not a dispatch mechanism :
the compiler accepts the declaration and the `implements` clause,
but it does not verify that the class provides every listed
method, and a value cannot be held or passed **as** the interface
type — `fn describe(s : Shape)` rejects a `Rectangle` argument.
Write call sites against the concrete class ; use the interface to
document the contract a family of classes is meant to satisfy.

## Constructors and `super`

```axle
class Base {
    id : i32,
    constructor(id : i32) {
        this.id = id;
    }
}

class Derived extends Base {
    extra : string,
    constructor(id : i32, extra : string) {
        super(id);                              // MUST be first
        this.extra = extra;
    }
}
```

Rules :
- Call `super(...)` as the first statement of a derived
  constructor.
- A derived constructor that never calls `super(...)` still
  compiles — the base's fields stay zero-initialised, which is
  rarely what you want.
- A class with no `extends` clause needs no `super()` call.

## Field access and `this`

```axle
class Counter {
    value : i32,
    constructor() { this.value = 0; }
    fn bump() : void { this.value = this.value + 1; }
    fn reset(value : i32) : void {
        this.value = value;                     // disambiguates from the parameter
    }
}
```

`this` is required for field access inside methods — there's no
implicit field shadowing rule. `value` alone refers to the
parameter ; `this.value` refers to the field.

## Downcasts and runtime type tests — not available

Compiled programs carry no runtime type information : a downcast
(`s as Circle` on a `Shape`-typed value) is rejected at compile
time, and `is` cannot recover a subclass from a base-typed value
either. Hold the value as the more specific type from the start :

```axle
fn describeCircle(c : Circle) : string {
    return "circle radius=" + c.radius.toString();
}

fn describeSquare(sq : Square) : string {
    return "square side=" + sq.side.toString();
}
```

When one routine must handle several variants, give each class its
own method and call it through the concrete type, or model the
variants as an `enum` and `match` on it.

## Generics

```axle
class Box<T> {
    value : T,
    constructor(value : T) { this.value = value; }
    fn get() : T { return this.value; }
}

fn main() : i32 {
    let intBox  : Box<i32>    = new Box<i32>(42);
    let strBox  : Box<string> = new Box<string>("hi");

    return intBox.get();
}
```

The compiler instantiates one specialised version per
representation : `i32`, `i64`, `f64`, `string`. User-class type
arguments (`Box<Point>`, `ArrayList<Task>`) all share the `i32`
representation at run time — they reuse the same compiled methods,
while the compiler still enforces the source-level types so a
`Box<Point>` and a `Box<Task>` never mix.

### Limits

A user generic class takes a **single** type parameter, and its
fields must use the parameter directly (`value : T`).
Multi-parameter user generics (`Cache<K, V>`) and fields that nest
the parameter inside another generic type (`items : ArrayList<T>`)
are rejected — the stdlib containers (`ArrayList<T>`,
`HashMap<K, V>`) are the multi-parameter surface. Hold a concrete
instantiation instead :

```axle
use std::collections::HashMap;

class Cache {
    map : HashMap<string, i32>,
    constructor() { this.map = new HashMap<string, i32>(); }

    fn put(key : string, value : i32) : void { this.map.put(key, value); }
    fn get(key : string) : i32 throws NoSuchElementException {
        return this.map.get(key);
    }
}
```

## Abstract-like base classes — no `abstract` keyword

Axle has no `abstract` keyword. Convention : throw
`UnsupportedOperationException` from a placeholder body :

```axle
class AnimalBase {
    name : string,
    constructor(name : string) { this.name = name; }

    fn sound() : string throws UnsupportedOperationException {
        throw UnsupportedOperationException("subclass must override sound()");
    }
}

class Dog extends AnimalBase {
    constructor() { super("Dog"); }
    fn sound() : string { return "woof"; }
}
```

Forgetting to override surfaces at runtime via the exception, not
at compile time — and since calls resolve against the declared
type, the override is only reached through a `Dog`-typed receiver.
Treat the placeholder as a guard against calling the base class
directly, not as a dispatch mechanism.

## Comparing classes and interfaces

| Want to … | Use |
|---|---|
| share fields + method bodies | base class with `extends` |
| document a contract several classes satisfy | interface with `implements` |
| different behaviour per variant | one method per class, called through the concrete type |
| layered specialisation (Shape → Circle → ColoredCircle) | inheritance chain |

Method calls resolve against the declared type, so design APIs
around concrete classes ; the interface records intent.

## Lifetime patterns

Most classes are heap-allocated (`new Foo(...)`). Reach for
`Shared<T>` only when ownership genuinely needs to be shared :

```axle
// Stack/heap (compiler picks) — single owner, escapes via return.
fn makePoint(x : f64, y : f64) : Point {
    return new Point(x, y);
}

// Shared — one logical instance, multiple holders.
fn buildIndex() : Shared<Cache> {
    let cache : Shared<Cache> = new shared Cache();
    cache.put("alpha", 1);
    return cache;
}
```

See [Memory model](../memory/memory.md) for tier selection.

## Cleanup — `defer` + `close()`

Classes do not declare destructors. Cleanup is explicit : give the
class a `close()` method (the convention every stdlib I/O class
follows) and pair each acquisition with a `defer` :

```axle
class FileHandle {
    fd : i32,
    constructor(fd : i32) {
        this.fd = fd;
    }
    fn close() : void {
        // release this.fd here
        this.fd = 0;
    }
}

fn runWith(h : FileHandle) : i32 {
    defer h.close();
    return h.fd;            // computed before the deferred close runs
}
```

`defer` statements run at function exit in LIFO order, on every
exit path — normal return, early return, or a propagating
exception. Memory itself needs no hand-written hook : the compiler
inserts the drop when a heap instance leaves scope, and a
`Shared<T>` frees when its refcount hits zero.

## Common pitfalls

### Forgetting `super(…)` in a derived constructor

```axle
class Derived extends Base {
    extra : string,
    constructor(extra : string) {
        this.extra = extra;                     // base fields stay zero-initialised !
    }
}
```

This compiles — the base constructor simply never runs, so `id`
silently reads as `0`. Call `super(id)` explicitly.

### Mutating a field through `this` in the wrong constructor

```axle
class A {
    x : i32,
    constructor() {
        // bug — initialiser depends on `x` before init
        this.x = this.x + 1;
    }
}
```

The field is zero-initialised before the constructor body, so `x`
reads as `0` here. Cleaner :

```axle
constructor(start : i32) { this.x = start + 1; }
```

### Comparing class instances with `==`

```axle
let a : Point = new Point(1.0, 2.0);
let b : Point = new Point(1.0, 2.0);
if (a == b) { … }                                // identity check, not value
```

`==` on class types compares pointer identity. For value
equality, add an `equals(other : Point) : bool` method.

## See also

- [Language tour § Classes](../language/tour.md)
- [`std/collections` reference](../stdlib/reference/collections.md) — generic class examples
- [Error handling](../errors/error-handling.md) — exception subclasses
- [Memory model](../memory/memory.md) — heap vs shared decisions
- [`Shared<T>` reference counting](../memory/shared.md) — when to opt in
- [Concept index](../language/concept-index.md) — every class-related concept on one page
