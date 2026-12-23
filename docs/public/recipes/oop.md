---
title: "Object-oriented programming"
description: "Axle's classes: single inheritance, the class header, constructors and super, fields, overriding, generics, drop() destructors and the common pitfalls. Traits and the is / as type tests have their own pages."
tags: ["oop", "classes", "inheritance", "traits"]
---

# Object-oriented programming

Axle is class-based. A class has one base class, an explicit constructor and an
optional `drop()` destructor. Behaviour that several unrelated types share is
written as a `trait`, a contract a class opts into.

Two rules decide how a call is resolved, and they are the thing to hold in
your head:

| Receiver's declared type | How a method call is resolved |
|---|---|
| a class (`Point`, `Circle`) | **statically**, at compile time, on the declared type |
| a `trait` or `Trait` | **dynamically**, at run time, from the instance's concrete type |

The class header is `class Foo extends Base : Trait`: `extends` names the one
base class, `:` lists the traits the class declares.
Generics are monomorphised, so each instantiation is compiled for its own
element types, though you write them like ordinary generic types.

## A class

```axle
class Point {
    x : f64;
    y : f64;

    constructor(x : f64, y : f64) {
        self.x = x;
        self.y = y;
    }

    pub fn distanceTo(self, other : Point) : f64 {
        let dx : f64 = self.x - other.x;
        let dy : f64 = self.y - other.y;
        return (dx * dx + dy * dy).sqrt();
    }
}

fn main() : i32 {
    let a : Point = new Point(0.0, 0.0);
    let b : Point = new Point(3.0, 4.0);
    let d : f64   = a.distanceTo(b);            // 5.0
    return d.truncToInt() as i32;
}
```

Notes:

- Fields are listed first, separated by semicolons.
- `constructor(...)` is the one initialiser name. A class may declare several;
  `new C(args)` picks one by argument count, then by argument type, and two
  candidates that accept the same argument are refused as **E0774**.
- An instance method names its receiver as its first parameter: `self`,
  `mut self` or `own self`. Constructors receive it implicitly. The body refers
  to the instance through `self`.
- Methods are called with `.`. There is no `obj->method` form.

## Inheritance

```axle
use std::numeric::math;

class Shape {
    name : string;
    constructor(name : string) {
        self.name = name;
    }

    pub fn describe(self) : string {
        return self.name;
    }
}

class Circle extends Shape {
    radius : f64;

    constructor(radius : f64) {
        super("Circle");
        self.radius = radius;
    }

    pub fn area(self) : f64 {
        return math::pi() * self.radius * self.radius;
    }
}

class Square extends Shape {
    side : f64;

    constructor(side : f64) {
        super("Square");
        self.side = side;
    }

    pub fn area(self) : f64 {
        return self.side * self.side;
    }
}
```

The hierarchy reads like this. Each arrow points from a subclass to its base:

```text
            Shape
          (name, describe)
           ▲          ▲
           │          │
        Circle      Square
      (radius,      (side,
        area)        area)
```

- The base is the first entry of the `:` list.
- `super(...)` calls the base constructor. Call it first in a derived
  constructor. Skipping it runs the base's zero-argument constructor; a base
  with none to name makes the omission E0777.
- A derived method with the same signature replaces the base's, **for receivers
  of the derived type**: `circle.area()` finds `Circle.area`.
- A value held as `Shape` sees only `Shape`'s methods. A base method that calls
  `self.area()` runs the base version.

There is no virtual dispatch through a base-typed **class** variable. To reach
an override, narrow the binding with an `is` test (see
[Runtime type tests](./runtime-type-tests.md)), or model the
contract as a `trait`, which dispatches dynamically.

### Single inheritance only

A class has **one** base. Multiple inheritance is not supported. Use traits
for capabilities that cut across hierarchies.

### Inherited fields come first

```axle
class A {
    pub x : i32;
    constructor(x : i32) {
        self.x = x;
    }
}
class B extends A {
    pub y : i32;
    constructor(x : i32, y : i32) {
        super(x);
        self.y = y;
    }
}
class C extends B {
    pub z : i32;
    constructor(x : i32, y : i32, z : i32) {
        super(x, y);
        self.z = z;
    }
}

fn main() : i32 {
    let c : C = new C(1, 2, 3);
    return c.x + c.y + c.z;                     // 6
}
```

The layout of `C` is `[x, y, z]`: base fields come first, in declaration
order. Each field sits at a fixed offset, so an upcast (viewing a `C` as a `B`
or an `A`) costs nothing.

Traits are on their own page: [Traits in classes](./traits-in-classes.md)
covers the contract, the `: Trait` clause, default bodies, `impl` blocks and
`when T is Bound`.

## Constructors and `super`

```axle
class Base {
    id : i32;
    constructor(id : i32) {
        self.id = id;
    }
}

class Derived extends Base {
    extra : string;
    constructor(id : i32, extra : string) {
        super(id);                              // MUST be first
        self.extra = extra;
    }
}
```

Rules:

- Call `super(...)` as the first statement of a derived constructor.
- Suppose the nearest ancestor that declares constructors has no zero-argument
  entry. Then a derived constructor that never reaches a `super(...)` is
  **E0777**. The object is allocated zeroed, so the inherited fields would read
  as `0` or `null`.
- A class with no base in its `:` list needs no `super()` call. A base with no
  constructor at all needs none either.
- A derived constructor that does not start with `super(...)` runs the nearest
  ancestor's zero-argument constructor first, as if `super()` were written.
  Write `super(...)` yourself to pick another constructor or its arguments.

## Field access and `self`

```axle
class Counter {
    value : i32;
    constructor() {
        self.value = 0;
    }
    pub fn bump(mut self) : void {
        self.value = self.value + 1;
    }
    pub fn reset(mut self, value : i32) : void {
        self.value = value;                     // disambiguates from the parameter
    }
}
```

`self` is required for field access inside methods. There is no implicit field
shadowing: `value` alone refers to the parameter, and `self.value` to the field.

Asking a value for its class at run time, and narrowing it, is on
[Runtime type tests](./runtime-type-tests.md).

## Generics

```axle
class Box<T> {
    value : T;
    constructor(value : T) {
        self.value = value;
    }
    pub fn get(self) : T {
        return self.value;
    }
}

fn main() : i32 {
    let intBox  : Box<i32>    = new Box<i32>(42);
    let strBox  : Box<string> = new Box<string>("hi");

    return intBox.get();
}
```

The compiler **monomorphises**: it compiles one independent copy of the class
for each distinct tuple of concrete type arguments. `Box<i32>`, `Box<string>`,
`Box<Point>` and `Box<Circle>` are four separate instances, each with its own
methods and its own exact field types, so a `Box<Point>` and a `Box<Circle>`
never mix.

Because every instance is compiled for what its elements really are, an
`ArrayList<u32>` sorts `[4000000000, 1]` to `[1, 4000000000]`, while an
`ArrayList<i32>` over the same bits sorts them the other way.

> **Note**
> A coarser "ABI dimension" (`i32`, `u32`, `i64`, `u64`, `f64`, `string`)
> exists, but only to spell the symbol names of stdlib native shims. It never
> merges two instances. See [Generics and traits](../language/generics-and-traits.md#ffi-dimensions).

Storing a class-typed `T` in a field takes an `own` constructor parameter, which
moves ownership into the field. The synthesised destructor of the instance then
frees that field exactly once, at scope exit.

### Multiple type parameters

A user generic class may take several type parameters, each monomorphised
independently:

```axle
class Pair<K, V> {
    key   : K;
    value : V;
    constructor(k : K, v : V) {
        self.key = k;
        self.value = v;
    }
    pub fn getKey(self)   : K {
        return self.key;
    }
    pub fn getValue(self) : V {
        return self.value;
    }
}

fn main() : i32 {
    let p : Pair<i32, i64> = new Pair<i32, i64>(7, 100);
    println(p.getKey().toString() + " " + p.getValue().toString());
    return 0;
}
```

Fields use a type parameter directly, as in `key : K` and `value : V`. The
stdlib ships ready-made containers, `ArrayList<T>` and `HashMap<K, V>`, so you
rarely need to write one. A class can also hold a concrete instantiation as a
field:

```axle
use std::collections::HashMap;

class Cache {
    map : HashMap<string, i32>,
    constructor() {
        self.map = new HashMap<string, i32>();
    }

    pub fn put(self, own key : string, value : i32) : void {
        self.map.put(key, value);          // `own`: the map takes the key
    }
    pub fn get(self, key : string) : i32 | null {
        return self.map.get(key);          // null on a miss
    }
}
```

## `@derive(...)`: synthesised boilerplate

Decorate a class with `@derive(Trait, …)` to have the compiler synthesise the
standard implementation of each listed trait. The expansion is field by field,
so it stays correct as the class gains fields.

```axle
@derive(Eq, ToString)
class Vector2 {
    x : f64;
    y : f64;
    constructor(x : f64, y : f64) {
        self.x = x;
        self.y = y;
    }
}

fn main() : i32 {
    let a : Vector2 = new Vector2(1.0, 2.0);
    let b : Vector2 = new Vector2(1.0, 2.0);
    if (a.equals(b)) {
        println(a.toString());
    }
    return 0;
}
```

| Derivable trait | Synthesises |
|---|---|
| `Eq` | `equals`, field by field |
| `Ord` | `compareTo` |
| `Hashable` | `hashCode` |
| `ToString` | `toString` |
| `Clone` | `clone` |

`clone` is also what `copy` calls: a struct holding an object is duplicated
through the `clone()` its class declares, derived or written by hand. See
[Structs: `copy` and `own`](../memory/structs-copy-and-own.md#a-class-says-how-it-is-copied).

A name collision with a hand-written method of the same name is rejected at
parse time. See [Generics and traits](../language/generics-and-traits.md) for
the full derivable-trait table and the generic bounds.

## Method overriding and static dispatch

A subclass method with the same name overrides the base method, but **there is no
virtual table**. A call resolves on the receiver's *declared* type at compile
time. A base class may supply a default body that subclasses override:

```axle
class Block {
    // default body
    pub fn surface(self) : i32 {
        return 0;
    }
    // inherited unchanged
    pub fn rank(self) : i32 {
        return 10;
    }
}

class Dirt extends Block {
    depth : i32;
    constructor(depth : i32) {
        self.depth = depth;
    }
    // override
    pub fn surface(self) : i32 {
        return 1;
    }
}
```

`dirt.surface()` on a `Dirt` binding runs `Dirt.surface`. The same call through
a `Block`-typed binding runs `Block.surface`. To dispatch on the concrete type
behind a base-typed binding, narrow it with an `is` test
(`if (b is Dirt) { b.surface(); }`), or model the capability as a
[trait](./traits-in-classes.md), whose receiver dispatches at run time.

## Comparing classes and traits

| You want to | Use |
|---|---|
| Share fields and method bodies | a base class (`class Child : Base`) |
| Document a contract several classes satisfy | a `trait`, satisfied with `: Trait` in the class header |
| Runtime polymorphism (a different body per concrete type) | a `trait`-typed or `Trait` parameter, or `is`-narrowing of a base binding |
| A trait of your crate for a primitive or a type of another crate | an `impl Trait for Type` block |
| Layered specialisation (Shape, then Circle, then ColoredCircle) | an inheritance chain |
| Synthesise `equals`, `compareTo`, `hashCode`, `toString` or `clone` | `@derive(Eq, Ord, Hashable, ToString, Clone)` |

## Lifetime patterns

Most classes are heap-allocated (`new Foo(...)`). Reach for `Shared<T>` only
when ownership really must be shared:

```axle
// Stack or heap, the compiler picks: single owner, escapes via return.
fn makePoint(x : f64, y : f64) : Point {
    return new Point(x, y);
}

// Shared: one logical instance, several holders.
class HitCounter {
    pub hits : i32,
    constructor() { self.hits = 0; }
}

fn recordHit(counter : Shared<HitCounter>) : void {
    counter.hits = counter.hits + 1;   // fields are reached through the handle
}

fn buildCounter() : Shared<HitCounter> {
    let counter : Shared<HitCounter> = share new HitCounter();
    recordHit(counter);
    return counter;
}
```

See [Memory model](../memory/memory.md) for how the tier is chosen.

## Cleanup: `drop()`, `defer` and `close()`

A class may declare a destructor named `drop()`. The compiler runs it
deterministically when the instance's lifetime ends: at scope exit for an owned
stack or heap instance, and at refcount zero for a `Shared<T>`. Memory itself
never needs a hand-written hook. A class that owns heap fields, owned objects,
or `Shared<T>` and `Weak<T>` handles gets a compiler-synthesised destructor that
frees them. Write an explicit `drop()` only to release a *non-memory* resource
the compiler cannot see.

For a resource you want released at a precise point, or on a borrowed handle
that the callee does not own, use the `close()` method convention. Every stdlib
I/O class follows it, and it pairs with `defer`:

```axle
class FileHandle {
    pub fd : i32;
    constructor(fd : i32) {
        self.fd = fd;
    }
    pub fn close(mut self) : void {
        // release self.fd here
        self.fd = 0;
    }
}

fn runWith(h : FileHandle) : i32 {
    defer h.close();
    return h.fd;            // computed before the deferred close runs
}
```

`defer` statements run when the block that registered them exits. At the top
level of a function body, that is function exit. They run in LIFO order, on
every exit path: a normal return, an early return, or a propagating exception.
Memory needs no hand-written hook: the compiler inserts the drop when a heap
instance leaves scope, and a `Shared<T>` is freed when its refcount reaches
zero.

## Common pitfalls

### Forgetting `super(…)` in a derived constructor

```axle
class Derived extends Base {
    extra : string;
    constructor(extra : string) {
        self.extra = extra;        // E0777: the base constructor never runs
    }
}
```

The base constructor never runs, so `id` would read as `0`. The compiler refuses
the program: when no `super(…)` can be written without arguments, one must be
called on every path that completes the constructor. Call `super(id)`
explicitly.

### Reading a field before the constructor sets it

```axle
class A {
    x : i32;
    constructor() {
        // bug: the initialiser reads x before anything has set it
        self.x = self.x + 1;
    }
}
```

Fields are zero-initialised before the constructor body runs, so `x` reads as
`0` here. The clean version takes the value as a parameter:

```axle
class A {
    x : i32;
    constructor(start : i32) {
        self.x = start + 1;
    }
}
```

### Comparing class instances

```axle
@derive(Eq)
class Point {
    x : f64;
    y : f64;
    constructor(x : f64, y : f64) {
        self.x = x;
        self.y = y;
    }
}

fn main() : i32 {
    let a : Point = new Point(1.0, 2.0);
    let b : Point = new Point(1.0, 2.0);
    if (a === b) {                               // identity: two objects
        return 1;
    }
    if (a == b) {                                // content, through `equals`
        return 0;
    }
    return 2;
}
```

`==` on class types compares content through `equals`, which `@derive(Eq)` (or a
hand-written `equals(other : Point) : bool`) provides; a class without one has no
`==` (**E0761**). `===` and `!==` ask whether two names hold the same object.

## Limits / Uncabled

| Feature | State | Workaround |
|---|---|---|
| Multiple base classes | Not supported: a class has one base | Put shared capabilities in traits |
| Virtual dispatch through a base-typed class variable | Not provided: class calls resolve on the declared type | Narrow with `is`, or model the capability as a `trait` |
| `for (x of collection)` over a user collection without a protocol | Rejected with **E0517** | Declare `hasNext()` / `next()` or `nextSlot()` / `elementAt()` ([Iterating your own types](../language/generics-and-traits.md#iterating-your-own-types)), or write an index loop |
| Heap `T[]` literal of owning objects | Not offered: an array of classes with destructors, `Shared<U>`, or owned strings stays inline | Use `ArrayList<Shared<T>>` for a growable collection of owned objects |

## See also

- [Traits in classes](./traits-in-classes.md): the trait contract, default bodies, `impl` blocks and `when T is Bound`
- [Runtime type tests](./runtime-type-tests.md): `is`, `!is` and the `as` downcast
- [Language tour: classes](../language/tour.md)
- [Generics and traits](../language/generics-and-traits.md): bounds `<T : A + B>`, `match type`, the full `@derive` table, `when T is Bound`
- [`std/collections` reference](../stdlib/reference/collections.md): generic class examples
- [Error handling](../errors/error-handling.md): exception subclasses
- [Memory model](../memory/memory.md): heap or shared storage
- [`Shared<T>` reference counting](../memory/shared.md): when to opt in
- [Concept index](../language/concept-index.md): every class-related concept on one page
