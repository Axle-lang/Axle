# Object-oriented programming

Axle's class system is class-based : single inheritance, multiple
interface implementation, virtual dispatch on instance methods,
explicit constructors. Generics are specialised at compile time over
four representations — `i32`, `i64`, `f64`, `string` — but feel like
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

    fn area() : f64 { return 0.0; }              // overridable
    fn describe() : string {
        return this.name + " with area " + this.area().toString();
    }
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
- `super(...)` invokes the base constructor — required as the first
  statement in a derived constructor.
- Method overriding is implicit : a derived method with the same
  signature replaces the base's. `describe()` calls `this.area()`
  which dispatches to the actual subclass.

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

fn describe(s : Shape) : string {
    return "area=" + s.area().toString() +
           " perim=" + s.perimeter().toString();
}
```

- `interface` lists method signatures, no bodies.
- `implements Interface1, Interface2` on a class.
- Methods are dispatched virtually when called through the
  interface type.

### Multiple interfaces

```axle
interface Drawable { draw() : void; }
interface Saveable { save(path : string) : void throws IOException; }

class Diagram implements Drawable, Saveable {
    fn draw() : void { /* … */ }
    fn save(path : string) : void throws IOException { /* … */ }
}
```

### Interface inheritance

```axle
interface Readable { read() : string throws IOException; }
interface Closeable { close() : void; }

interface Channel extends Readable, Closeable { }

class FileChannel implements Channel {
    fn read() : string throws IOException { /* … */ }
    fn close() : void { /* … */ }
}
```

A class that implements `Channel` also satisfies `Readable` and
`Closeable` — assignable to either interface type.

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
- `super(...)` is the **first** statement of a derived constructor.
- Forgetting it on a class with a non-empty base constructor is a
  compile error.
- A class with no `extends` clause has an implicit empty `super()`.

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

## Method dispatch — `is` checks and downcasts

```axle
fn describe(s : Shape) : string {
    if (s is Circle) {
        let c : Circle = s as Circle;
        return "circle radius=" + c.radius.toString();
    }
    if (s is Square) {
        let sq : Square = s as Square;
        return "square side=" + sq.side.toString();
    }
    return "unknown shape";
}
```

- `s is Circle` — runtime type test, returns `boolean`.
- `s as Circle` — runtime-checked downcast, throws
  `ClassCastException` if the actual type isn't a `Circle` (or
  subtype).

Use sparingly — virtual methods on the base class are the
idiomatic way to dispatch on type.

## Generics

```axle
class Box<T> {
    value : T,
    constructor(value : T) { this.value = value; }
    fn get() : T { return this.value; }
}

fn main() : i32 throws IndexOutOfBoundsException {
    let intBox  : Box<i32>    = new Box<i32>(42);
    let strBox  : Box<string> = new Box<string>("hi");
    let listBox : Box<ArrayList<i64>> = new Box<ArrayList<i64>>(new ArrayList<i64>());

    return intBox.get();
}
```

The compiler instantiates one specialised version per
representation : `i32`, `i64`, `f64`, `string`. User-class type
arguments (`Box<Point>`, `ArrayList<Task>`) all share the `i32`
representation at run time — they reuse the same compiled methods,
while the compiler still enforces the source-level types so a
`Box<Point>` and a `Box<Task>` never mix.

### Generic methods

```axle
class Cache<K, V> {
    map : HashMap<K, V>,
    constructor() { this.map = new HashMap<K, V>(); }

    fn put(key : K, value : V) : void { this.map.put(key, value); }
    fn get(key : K) : V throws NoSuchElementException {
        return this.map.get(key);
    }
}
```

`HashMap<K, V>` is itself generic ; the type parameters propagate
through.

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
at compile time. For compile-time enforcement, prefer an
interface :

```axle
interface Animal {
    sound() : string;
    name() : string;
}
```

## Comparing classes and interfaces

| Want to … | Use |
|---|---|
| share fields + default method bodies | base class with `extends` |
| share method **signatures** only, multi-inherit | interface with `implements` |
| dispatch dynamically on a feature | interface |
| layered specialisation (Shape → Circle → ColoredCircle) | inheritance chain |
| mixin-like capabilities (Saveable + Printable) | multiple interfaces |

Default to interfaces unless you need shared state in the base.

## Lifetime patterns

Most classes are heap-allocated (`new Foo(...)`). Reach for
`Shared<T>` only when ownership genuinely needs to be shared :

```axle
// Stack/heap (compiler picks) — single owner, escapes via return.
fn makePoint(x : f64, y : f64) : Point {
    return new Point(x, y);
}

// Shared — one logical instance, multiple holders.
fn buildIndex() : Shared<Cache<string, i32>> {
    let cache : Shared<Cache<string, i32>> = new shared Cache<string, i32>();
    cache.put("alpha", 1);
    return cache;
}
```

See [Memory model](../memory/memory.md) for tier selection.

## Destructors

User classes can declare a destructor for cleanup logic :

```axle
class FileHandle {
    fd : i32,
    constructor(path : string) throws FileNotFoundException {
        this.fd = openFd(path);
    }
    destructor() {
        closeFd(this.fd);
    }
}
```

The destructor runs when :
- a heap-allocated instance reaches scope exit and the compiler
  inserts the drop ;
- a `Shared<T>` instance's refcount hits zero.

Avoid making destructors throw — they fire on cleanup paths where
catching is awkward.

## Common pitfalls

### Forgetting `super(…)` in a derived constructor

```axle
class Derived extends Base {
    extra : string,
    constructor(extra : string) {
        this.extra = extra;                     // compile error : missing super()
    }
}
```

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
equality, add an `equals(other : Point) : boolean` method.

## See also

- [Language tour § Classes](../language/tour.md)
- [`std/collections` reference](../stdlib/reference/collections.md) — generic class examples
- [Error handling](../errors/error-handling.md) — exception subclasses
- [Memory model](../memory/memory.md) — heap vs shared decisions
- [`Shared<T>` reference counting](../memory/shared.md) — when to opt in
- [Concept index](../language/concept-index.md) — every class-related concept on one page
