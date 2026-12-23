---
title: "Traits in classes"
description: "How a class opts into a trait, how a trait-typed receiver dispatches at run time, default method bodies, impl blocks for types declared elsewhere, and the when T is Bound method groups."
tags: ["oop", "traits", "dispatch", "impl", "when"]
---

# Traits in classes

**What.** A trait is a named contract of methods. A class opts in with a `: Trait` clause, and a value typed by the trait is called through the contract. This page covers the trait side of object-oriented code: the contract, the class header, default bodies, `impl` blocks and conditional method groups.

**Why.** A trait is how unrelated types share behaviour, since a class has only one base. Reading a trait-typed call needs one fact that a class call does not: it is resolved from the instance's concrete type at run time.

**How.** A class is named in its header with `extends` for its one base and `:` for its traits. A trait-typed receiver reads a type tag from the instance and selects the body of the concrete class. Asking a trait-typed value what its class is, and narrowing it, is on [Runtime type tests](./runtime-type-tests.md).

A `trait` is the named capability contract. A class opts in with a `: Trait`
clause. A receiver typed as a trait dispatches at run time from the instance's
concrete type, through a type tag stored in each instance.

## Basic contract

```axle
trait Reader {
    fn read(self) : i32;
}

class Mem : Reader {
    v : i32;
    constructor(v : i32) {
        self.v = v;
    }
    pub fn read(self) : i32 {
        return self.v;
    }
}

class Const : Reader {
    constructor() {}
    pub fn read(self) : i32 {
        return 12;
    }
}

fn use_reader(r : Reader) : i32 {   // receiver held *as* the trait
    return r.read();                // dispatched at run time from r's type
}

fn main() : i32 {
    let m : Mem   = new Mem(30);
    let c : Const = new Const();
    return use_reader(m) + use_reader(c);   // 30 + 12 = 42
}
```

```text
   use_reader(r : Reader)
           │  r.read()
           ▼
   ┌───────────────┐
   │ type tag      │──── Mem   ──▶ Mem.read   (returns v)
   │ (in instance) │──── Const ──▶ Const.read (returns 12)
   └───────────────┘
```

- The compiler **checks conformance**. A class that names a trait but omits one
  of its methods is **E0026**. A method whose signature does not match the
  contract is **E0029**; the check walks the base chain, so a drifting override
  is caught too. A `static` method never satisfies an instance contract, since
  it has no receiver, so the contract method reads as missing (E0026).
- Calling a method through a trait-typed receiver when the trait does not
  declare it is **E0030**.
- A trait may name **super-traits**, as in `trait Reader : Closeable`. A
  sub-trait value flows into a super-trait slot: a `Reader` is accepted where a
  `Closeable` is expected.
- Each instance carries a hidden type tag, placed in a leading run-time type
  header. A call through a trait-typed receiver reads the tag and selects the
  concrete class's body. `Mem` and `Const` flowing into the same `Reader` slot
  therefore run different `read` bodies.
- A trait method's declared error set is part of its contract. A checked
  exception that can escape a trait-typed call must be handled, or declared in
  the caller's `!` set, exactly like a direct call. Otherwise it is **E0005**.

## Class header: `class Foo extends Base : Trait`

`extends` names the base class — there is one at most — and `:` lists the
traits the class declares, separated by commas. `:` lists traits on
every declaration, so a class named in that list is **E0033**, whose message
gives the `extends` spelling.

```axle
class Shape {
    pub name : string;
    constructor(name : string) {
        self.name = name;
    }
    pub fn describe(self) : string {
        return self.name;
    }
}

trait Renderable {
    fn render(self) : string;
}

trait Serialisable {
    fn toJson(self) : string;
}

// Shape is the base class; Renderable and Serialisable are traits.
class Sprite extends Shape : Renderable, Serialisable {
    x : i32;
    y : i32;

    constructor(name : string, x : i32, y : i32) {
        super(name);
        self.x = x;
        self.y = y;
    }

    pub fn render(self) : string {
        return self.name + " at " + self.x + "," + self.y;
    }

    pub fn toJson(self) : string {
        return "{\"name\":\"" + self.name + "\"}";
    }
}
```

Only the first entry may be a base class. Every entry after it is a trait.

## Default method bodies

A trait method may carry a **default body**: an implementation a class inherits
when it does not supply its own.

```axle
trait Printable {
    fn show(self) : string;

    fn print(self) : void {                   // default body
        println(self.show());
    }
}

class Label : Printable {
    text : string;
    constructor(text : string) {
        self.text = text;
    }
    pub fn show(self) : string {
        return self.text;
    }
    // print() is inherited from the trait default
}

fn main() : i32 {
    let lbl : Label = new Label("hello");
    lbl.print();          // prints "hello"
    return 0;
}
```

A class that omits a defaulted method still satisfies the contract: the
compiler grafts the trait body onto the class. A class may override the default
by providing its own method of the same name and signature.

The inherited default is callable on a **concrete** binding (`lbl.print()`
above) and through a **trait-typed** receiver (`fn run(p : Printable) { p.print(); }`).
It resolves regardless of declaration order: a defaulted method may be called
before its class is declared in the file. The graft also crosses a crate
boundary. A default body on a trait imported from another crate, including the
stdlib's `Rankable`, travels in the package metadata and is grafted onto the
declarer the same way.

A default body on a trait from a **dependency crate of your workspace** is
grafted onto your class, struct or enum when it names only literals, `self`, its
own parameters and the methods and fields reached through them. A default that
calls a free function of the trait's crate, writes a type by name, or declares a
local is refused with **E0026** at the declarer; write the method there, or
reduce the default. A class that declares a trait but ends up with no body
for a method is always a compile error, never a failure when the call runs.

## `impl` blocks: a trait for a type declared elsewhere

A type you declare names its traits in its header. A primitive such as `i32`,
a `string`, or a type of another crate has no header you can write, so an
`impl Trait for Type { … }` block at module level gives it a trait your crate
declares. Its methods are ordinary methods, with the trait's signatures:

```axle
trait Describable {
    fn describe(self) : string;
    fn size(self) : i32;
}

impl Describable for i32 {
    fn describe(self) : string { return "an integer"; }
    fn size(self) : i32 { return 4; }
}

impl Describable for f64 {
    fn describe(self) : string { return "a float"; }
    fn size(self) : i32 { return 8; }
}

fn take(x : Describable) : string {
    return x.describe();
}

fn main() : i32 {
    let n : i32 = 42;
    println(n.describe());   // "an integer"
    println(take(n));        // the same body, reached through a trait slot
    return 0;
}
```

The rules of a block:

| Rule | Refusal |
|---|---|
| The trait is one this crate declares (the orphan rule) | **E0800** |
| The type is declared elsewhere: a type of this crate writes `: Trait` in its header | **E0784** |
| A class or an exception is never a target | **E0784**, **E0609** |
| Each method has the trait's signature; the parameter names are yours | **E0029** |
| Every method without a default is written | **E0782** |
| A type gets a trait from one block | **E0783** |
| The trait declares no type parameters | **E0780** |

A method with a default may be omitted; the default runs for that type. A
method the type cannot offer is written `fn size(self) : i32 { unsupported
"why" }`: the type satisfies a bound, but a direct or bound call is **E0015**.

A type given a trait by a block can also flow where a trait-typed value is expected: as an
argument (`take(42)`), as a variable (`let x : Describable = 42;`), or as a
return value. At each such boundary the compiler boxes the value in a small
synthesised wrapper that carries the type tag, so trait dispatch works
unchanged.

The box is a plain field copy, so it is offered only for a type whose copy
owns nothing: a numeric, `bool` or `char` primitive, or a `struct` or `enum`
whose fields and payloads are all such primitives. Everything else in the
block keeps its statically dispatched method and still satisfies a bound, but
it cannot flow into a trait-typed slot. `take(s)` with `s : string` is
**E0001**, because a box holding a `string` would own a buffer that the
box's copy does not release.

> **Note**
> An escaping boxed value held through a trait-typed binding (returned, or
> stored in a trait-typed field) is kept alive rather than freed once. The cost
> is a small, bounded leak. There is no dangling read and no double free.

## A trait name is a type

A parameter, a field or an array element typed by a trait holds any value
that declares it, and a call dispatches at run time:

```axle
fn process(r : Reader) : i32 {
    return r.read();
}
```

## Value types implementing traits: `struct` and `enum`

A `struct` and an `enum` are value types. They have no type header and are not
heap-allocated on their own. Each may declare **inherent methods**, and each may
declare a trait with the same `: Trait` clause a class uses. Conformance is
checked the same way: E0026 for a missing contract method, E0029 for a
signature mismatch.

When the value type comes from another crate, your crate gives it your trait
with an [`impl` block](#impl-blocks-a-trait-for-a-type-declared-elsewhere)
instead.

```axle
trait Area {
    fn area(self) : i32;
}

struct Rect : Area {
    w : i32;
    h : i32;

    pub fn area(self) : i32 {                 // inherent method, self receiver
        return self.w * self.h;
    }
}

enum Shape : Area {
    Circle(i32),
    Square(i32),

    pub fn area(self) : i32 {
        return match self {               // the enum receiver is the value itself
            Shape::Circle(r) => r * r,
            Shape::Square(s) => s * s,
        };
    }
}

fn total(a : Area) : i32 {                // trait-typed slot: dynamic dispatch
    return a.area();
}
```

When a value type flows into a trait-typed slot, the compiler wraps it in a
small tagged box whose leading `__type_id` names the concrete type. The same
run-time dispatch a class uses then works unchanged. A struct receiver crosses
by pointer and an enum by value, matching how its inherent methods take `self`.

**Trait defaults are grafted onto value types too.** A struct or enum that
omits a defaulted trait method inherits the trait's body, lowered against the
declarer. In that body, a struct's receiver is its pointer and an enum's is
its value, so `match self` in the default reads the variant tag.

> **Note**
> Only value types whose fields or payloads are trivially copyable are boxed.
> A value that owns a resource, such as a heap string or an owning pointer,
> would risk a double free on the box copy, so it is refused at the trait
> boundary rather than boxed.

## `when T is Bound`: conditional method groups

A `when` block makes a group of methods exist only on instantiations where the
named bound holds. A generic class can then expose richer behaviour for capable
type arguments, without making the bound mandatory for every use.

```axle
class Holder<T> {
    item  : T;
    count : i32;
    constructor(own it : T, c : i32) {   // `own` moves a class-typed T into the field
        self.item = it;
        self.count = c;
    }

    when T is Printable {
        pub fn describeCount(self) : i32 {
            return self.count;   // only present when T is Printable
        }
    }
}
```

`Holder<Label>` exposes `describeCount`, because `Label : Printable`.
`Holder<i32>` does not. Calling the method on an instantiation that does not
satisfy the bound is **E0015** (method not found). The gated methods are added to
each satisfying instantiation during monomorphisation.

## Limits / Uncabled

| Feature | State | Workaround |
|---|---|---|
| A generic trait carrying an impl block | Refused (**E0780**): a generic bound does not bind its arguments yet | Apply the trait at the type site, or drop the type parameter |
| A class as an impl-block target | Refused (**E0784**): a class carries its own `:` clause | Declare `: Trait` on the class |
| A boxed primitive escaping through a trait-typed binding | Kept alive once, not freed (a bounded leak) | Return the primitive by value where the trait boundary is not needed |

## See also

- [Object-oriented programming](./oop.md): the class header, inheritance and constructors the traits attach to
- [Runtime type tests](./runtime-type-tests.md): asking a trait-typed value for its class, and narrowing it
- [Generics and traits](../language/generics-and-traits.md): trait bounds `<T : A + B>` and the monomorphisation they rest on
- [Concept index](../language/concept-index.md): every trait-related concept, cross-linked
