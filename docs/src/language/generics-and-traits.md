---
title: "Generics and traits"
description: "Generic classes and bounds, monomorphisation, compile-time type switches, and @derive — the type-system surface, with the current limits called out."
tags: ["generics", "traits", "bounds", "derive", "match type", "dyn", "when"]
---

# Generics and traits

This page covers the type-system surface that goes beyond a basic
class declaration: generic **classes** with bounds, the `match type`
compile-time type switch, and `@derive` boilerplate synthesis. For trait
declaration basics and dynamic dispatch see
[Object-oriented programming](../recipes/oop.md).

> **Generic free functions infer their type arguments — or take them
> explicitly.** A free function may be generic — `fn id<T>(v : T) : T` — and the
> type argument is **inferred from the call** (`id(42)` instantiates `T = i32`).
> When a type parameter can't be inferred — it appears only in the return type
> or only in the body (`fn make<T>() : T`, `fn pick<T>() { match type T { … } }`)
> — pass it explicitly with a **turbofish** call: `make<i32>()`. Inference with
> no usable position and no turbofish is rejected with `E0603`; a turbofish on a
> non-generic function is `E0608`. Each distinct instantiation is monomorphised,
> exactly like a generic class.

## Generic classes

A class may take one or more type parameters in `<…>`. Fields, the
constructor, and methods use them directly, and each distinct
instantiation is compiled on demand:

```axle
class Box<T> {
    value : T,
    constructor(value : T) {
        self.value = value;
    }
    fn get(self) : T {
        return self.value;
    }
}

fn main() : i32 {
    let intBox : Box<i32>    = new Box<i32>(42);
    let strBox : Box<string> = new Box<string>("hi");
    return intBox.get();                 // 42
}
```

Several type parameters are monomorphised independently:

```axle
class Pair<K, V> {
    key   : K,
    value : V,
    constructor(k : K, v : V) {
        self.key = k;
        self.value = v;
    }
    fn getKey(self)   : K {
        return self.key;
    }
    fn getValue(self) : V {
        return self.value;
    }
}

let p : Pair<i32, i64> = new Pair<i32, i64>(7, 100);
```

## Generic bounds — `<T : A + B>`

A type parameter may carry one or more **bounds**: constraints that
any type argument must satisfy before the class can be instantiated.
Bounds are written after a `:`, with `+` separating several. A bound is
an **acceptance gate** checked at the instantiation site:

```axle
trait Marker {
    fn mark(self) : i32;
    impl Self {
        i32 => markI32,          // i32 satisfies Marker (delegates to markI32)
    }
}

// A delegate target receives the value-self first (`i32 => markI32` desugars
// to `markI32(self)`), so it takes an `i32` self.
fn markI32(self : i32) : i32 {
    return 1;
}

class Tagged<K : Marker> {
    v : K,
    constructor(v : K) {
        self.v = v;
    }
}

fn main() : i32 {
    let ok : Tagged<i32> = new Tagged<i32>(7);   // accepted: i32 is Marker
    return 0;
}
```

`new Tagged<f64>(…)` is rejected with **E0601** — `f64` does not satisfy
`Marker`. The diagnostic points at the instantiation and names the
missing bound.

### Three ways to satisfy a bound

A type argument satisfies a bound by any of three paths; the compiler
accepts the first match:

1. **Explicit `: TraitName`** in the class header —
   the class declares the trait.
2. **`impl Self` table** inside the trait — a primitive or named type
   listed there satisfies the trait without a `: Trait` clause (how
   `i32` satisfies `Marker` above).
3. **Structural conformance** — the class already has every method the
   trait declares, even without naming the trait; the compiler checks
   the signatures and accepts the match. A class accepted this way gets a
   real dispatch table built for it at the instantiation site, so a call
   through the type parameter dispatches correctly — a structural match is
   not second-class.

A bound also makes the trait's methods **callable through the type
parameter**: inside the class body `item.mark()` (where `item : K` and
`K : Marker`) resolves against `Marker`'s contract and, at each
instantiation, dispatches to the type argument's own method — a class
argument dispatches dynamically off its RTTI header, and a primitive
argument dispatches to its `impl Self` body. A primitive can satisfy a
bound through `impl Self` only for a **single-method** trait (the table
holds one body per type); a primitive offered for a multi-method trait's
bound is rejected with **E0601**.

## Monomorphisation and the four representations

Axle generics are **fully monomorphised**: each distinct type argument
produces a standalone compiled version of the class. The compiler groups
every possible type argument into four concrete runtime representations:

| Representation | Covers |
|---|---|
| `i32` | `i32` and user-defined class arguments (pointer-sized values) |
| `i64` | `i64` |
| `f64` | `f64` |
| `string` | `string` |

User class arguments — `Box<Point>`, `Box<Task>` — share the `i32`
representation at runtime while remaining distinct types at the source
level, so a `Box<Point>` and a `Box<Task>` never mix even though they
reuse the same compiled bodies. Storing a **class**-typed `T` in a field
takes an `own` constructor parameter to move ownership into the field; the
instance's synthesised destructor then frees that concrete field exactly
once at scope exit.

Stdlib generic classes (`HashMap<K, V>`, `ArrayList<T>`, `HashSet<T>`)
work the same way: their method bodies travel in the stdlib metadata and
are instantiated locally in your compilation, so any type argument works
without a fixed precompiled matrix.

## `match type T` — compile-time type switch

`match type T { Pattern => arm, … }` (a bare type, **no angle brackets**)
selects a value by the **static identity of a type**, resolved entirely
at compile time. It is the type-level counterpart of a value `match`,
and is written inside a generic **class** method, switching on the
class's own type parameter. The arm arrow is `=>`.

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

fn main() : i32 {
    let a : Tag<i32> = new Tag<i32>(5);
    let b : Tag<f64> = new Tag<f64>(2.0);
    Console::println(a.name());          // "integer"
    Console::println(b.name());          // "float"
    return 0;
}
```

Rules:

- **Concrete scrutinee** — when `T` is known at the instantiation, the
  compiler folds the match to the matching arm; no runtime code is
  emitted (exact type first, then `_`).
- **Abstract scrutinee** — in the un-instantiated template the switch is
  carried as an HIR node and resolved per instantiation.
- An arm body may be `unsupported "message"` to produce a deliberate
  compile-time error for an unsupported type.
- A `match type` with no matching arm and no `_` wildcard is a compile
  error (non-exhaustive).

An `unsupported "msg"` arm turns an unwanted type argument into a
compile-time error at the instantiation that selects it:

```axle
class Width<T> {
    constructor() {}
    fn bytes(self) : i32 {
        return match type T {
            i32 => 4,
            i64 => 8,
            f64 => 8,
            _   => unsupported "Width: unsupported element type",
        };
    }
}
```

## `impl Self` — equipping a primitive with a trait

A trait's `impl Self` table lets concrete types (primitives, stdlib
types) carry a trait method without a `: Trait` clause. A method call
on a concrete primitive resolves statically to the matching branch:

```axle
trait Doubler {
    fn double(self) : i32;
    impl Self {
        i32 => self * 2,         // `self` is the receiver value
    }
}

fn main() : i32 {
    let x : i32 = 21;
    return x.double();           // 42 — dispatched to the i32 branch
}
```

See [OOP → impl Self](../recipes/oop.md#impl-self----equipping-types-without-declaring-a-trait)
for the branch forms. An inline expression, a `{ block }`, and a bare-name
delegation (`i32 => someFn`, desugaring to `someFn(self, …)`) all produce a
callable method; `unsupported "msg"` satisfies a bound but is not callable.

## Conditional methods — `when T : Bound`

A `when` block gates a group of methods on a generic so they exist on an
instantiation **only when the bound holds**, letting a generic class expose
richer behaviour for capable type arguments without making the bound
mandatory for every use. The gated methods are materialised onto each
satisfying instantiation during monomorphisation; on a non-satisfying one
the method is absent (a call is `E0015`).

```axle
class Wrapper<T> {
    value : T,
    constructor(v : T) {
        self.value = v;
    }

    fn get(self) : T {
        return self.value;
    }

    when T : Printable {
        // present only when T : Printable
        fn tag(self) : i32 {
            return 1;
        }
    }
}
```

## `@derive(...)` — synthesised boilerplate

`@derive(Trait, …)` on a class asks the compiler to synthesise the
standard implementation of each listed trait. The expansion is
field-by-field and happens at parse time, so the methods stay correct as
the class evolves:

```axle
@derive(Eq, Ord, Hashable, ToString)
class Point {
    x : i32,
    y : i32,
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

fn main() : i32 {
    let a : Point = new Point(1, 2);
    let b : Point = new Point(1, 2);
    let c : Point = new Point(3, 4);

    if (a.equals(b)) { Console::println("equal"); }
    if (a.compareTo(c) < 0) { Console::println("a < c"); }
    Console::println(a.toString());
    return 0;
}
```

Derivable traits:

| Trait | Synthesises | Behaviour |
|---|---|---|
| `Eq` | `equals(other : Class) : bool` | Field-by-field `==`, ANDed; `true` for a field-less class |
| `Ord` | `compareTo(other : Class) : i32` | Lexicographic on fields; negative / zero / positive |
| `Hashable` | `hashCode() : i64` | Field-by-field polynomial hash combination |
| `ToString` | `toString() : string` | Field-by-field string concatenation |
| `Clone` | `clone() : Class` | Field-by-field copy through the constructor |

Restrictions, all rejected at parse time: a collision between a derived
method and a hand-written method of the same name (`cannot derive Eq:
equals is already defined`), an unknown derivable name, and a
non-identifier argument (`@derive("Eq")`). Derivation on a generic class
is not yet supported.

## See also

- [OOP recipe](../recipes/oop.md) — trait declaration, default bodies, `impl Self`, `dyn Trait`, `class : Base, Trait`
- [Collections recipe](../recipes/collections.md) — using generic stdlib containers
- [Concept index](./concept-index.md) — quick lookup for every keyword
