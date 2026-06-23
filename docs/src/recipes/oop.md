---
title: "Object-oriented programming"
description: "Axle's class system: single inheritance, constructors and drop() destructors, abstract classes and interface contracts, with method resolution."
tags: ["oop", "classes", "inheritance", "interfaces"]
---

# Object-oriented programming

Axle's class system is class-based : single inheritance, explicit
constructors and an optional `drop()` destructor, `abstract` classes and
methods, and `interface` contracts. Class-method calls resolve
statically on the receiver's declared type; an `interface`-typed receiver
dispatches dynamically through a runtime type tag (see below). Generics
are monomorphised at compile time over four representations — `i32`,
`i64`, `f64`, `string` — but feel like generic types in source.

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
        return Math::sqrt(dx * dx + dy * dy);
    }
}

fn main() : i32 {
    let a : Point = new Point(0.0, 0.0);
    let b : Point = new Point(3.0, 4.0);
    let d : f64   = a.distanceTo(b);            // 5.0
    return Math::truncToInt(d) as i32;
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
        return Math::pi() * this.radius * this.radius;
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
  There is no virtual dispatch through a base-typed *class* variable —
  to reach an override, narrow the binding with an `is` test (see
  *Runtime type tests* below) or model the contract as an `interface`,
  which dispatches dynamically.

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

An `interface` is a contract that classes opt into with `implements` —
and, unlike class inheritance, it **is** a dispatch mechanism: a value
can be held or passed **as** the interface type, and the call is resolved
at runtime from the receiver's concrete type.

```axle
interface Reader {
    read() : i32;
}

class Mem implements Reader {
    v : i32,
    constructor(v : i32) { this.v = v; }
    fn read() : i32 { return this.v; }
}

class Const implements Reader {
    constructor() {}
    fn read() : i32 { return 12; }
}

fn use_reader(r : Reader) : i32 {   // receiver held *as* the interface
    return r.read();                // dispatched at runtime from r's type
}

fn main() : i32 {
    let m : Mem   = new Mem(30);
    let c : Const = new Const();
    return use_reader(m) + use_reader(c);   // 30 + 12 = 42
}
```

- `interface` lists method signatures, no bodies.
- `implements Interface1, Interface2` on a class — several interfaces may
  be named.
- The compiler **verifies conformance**: a class that names an interface
  but omits one of its methods is **E0026**, and a provided method whose
  signature doesn't match the contract is **E0029**.
- Dispatch is dynamic: each instance carries a hidden type tag (a leading
  RTTI header), and a call through an interface-typed receiver selects the
  concrete class's body from it — `Mem` and `Const` flowing into the same
  `Reader` slot run different `read` bodies. Calling, through an
  interface, a method its contract doesn't declare is **E0030**.

Interfaces are the runtime-polymorphism path; class-inheritance method
calls stay static (resolved on the declared type). Take an interface
parameter when one routine must run different bodies per concrete type.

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

## Runtime type tests — `is` / `!is` and `as`-downcast

Each class instance carries a hidden type tag stamped at allocation, so
runtime type tests are real comparisons.

- `x is T` / `x !is T` test a value's runtime type against `T` **and its
  subclasses**.
- A successful `is` **narrows** the binding (smart-cast): inside the
  proven scope a base-typed `Local` / `Param` is seen as the subclass, so
  its members resolve. The narrowing is flow-scoped (only inside the
  then-branch / guarded body) and is dropped if the binding is
  reassigned; `if (x !is T)` narrows the else-branch symmetrically.

```axle
fn measure(s : Shape) : i32 {
    if (s is Square) {
        return s.area();          // s seen as Square here → Square.area()
    }
    return 0;
}
```

- An **upcast** (subclass → ancestor) is always a free reinterpret and
  needs no check.
- A **downcast** `x as Sub` is allowed **only** where an `is` has already
  proven the type — the `is` is the runtime check, so the `as` collapses
  to a zero-cost reinterpret. An unproven downcast is rejected; there is
  no unchecked downcast.

```axle
let b : Animal = new Dog(5);
if (b is Dog) {
    let d : Dog = b as Dog;       // proven → identity reinterpret
    return d.barks;
}
```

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

### Multiple type parameters

A user generic class may take several type parameters, each monomorphised
independently:

```axle
class Pair<K, V> {
    key   : K,
    value : V,
    constructor(k : K, v : V) { this.key = k; this.value = v; }
    fn getKey()   : K { return this.key; }
    fn getValue() : V { return this.value; }
}

let p : Pair<i32, i64> = new Pair<i32, i64>(7, 100);
```

Fields use a type parameter directly (`key : K`, `value : T`). For
ready-made multi-parameter containers the stdlib offers `ArrayList<T>`,
`HashMap<K, V>`, etc. A class can also just hold a concrete
instantiation as a field :

```axle
use std::collections::HashMap;

class Cache {
    map : HashMap<string, i32>,
    constructor() { this.map = new HashMap<string, i32>(); }

    fn put(key : string, value : i32) : void { this.map.put(key, value); }
    fn get(key : string) : i32 | null {
        return this.map.get(key);          // null on a miss
    }
}
```

## Abstract classes and methods

`abstract` marks a class as non-instantiable and a method as a bodyless
contract every concrete subclass must supply:

```axle
abstract class Block {
    abstract fn surface() : i32;        // no body — `abstract fn … ;`
    fn rank() : i32 { return 10; }      // concrete, inherited unchanged
}

class Dirt extends Block {
    depth : i32,
    constructor(depth : i32) { this.depth = depth; }
    fn surface() : i32 { return 1; }
}
```

- `new Block()` on an abstract class is **E0022** — a contract has no body
  to run.
- An `abstract fn` is written with a `;` and no block, and is legal only
  inside an `abstract class` (**E0023** otherwise).
- A concrete subclass that fails to override an inherited abstract method
  is **E0024**.
- Because class methods resolve on the *declared* type, calling an
  abstract method through a base-typed binding (`let b : Block = dirt;
  b.surface()`) would land on the bodyless base — that's **E0025**.
  Recover the concrete type with an `is` narrowing (`if (b is Dirt) {
  b.surface(); }`), or model the contract as an `interface` when you want
  polymorphism through the base.

## Comparing classes and interfaces

| Want to … | Use |
|---|---|
| share fields + method bodies | base class with `extends` |
| document a contract several classes satisfy | interface with `implements` |
| runtime polymorphism (different body per concrete type) | an `interface` parameter (dynamically dispatched), or `is`-narrowing a base binding |
| layered specialisation (Shape → Circle → ColoredCircle) | inheritance chain |

Class-method calls resolve against the declared type; for runtime
polymorphism, take an `interface` parameter (dynamically dispatched) or
narrow a base binding with `is`.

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

## Cleanup — `drop()`, `defer`, and `close()`

A class may declare a destructor named `drop()` — the compiler runs it
deterministically when the instance's lifetime ends (scope exit for an
owned stack/heap instance, refcount-zero for a `Shared<T>`). Memory
itself never needs a hand-written hook: a class that owns heap fields,
owned objects, or `Shared<T>` / `Weak<T>` handles gets a compiler-
synthesised destructor that frees them. Reach for an explicit `drop()`
only to release a *non-memory* resource the compiler can't see.

For a resource you'd rather release at a precise point — or on a borrowed
handle the callee doesn't own — the `close()`-method convention every
stdlib I/O class follows, paired with `defer`, stays the explicit tool :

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
