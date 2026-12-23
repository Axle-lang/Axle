---
title: "Language tour"
description: "A whirlwind tour of Axle's surface syntax — types, functions, control flow, classes and error sets — the language proper in a single read."
tags: ["language", "syntax", "tour", "overview"]
---

# Language tour

A single-pass tour of the surface syntax — the language proper. The
[stdlib reference](../stdlib/reference/README.md) covers the library
types; here we stay on the syntax you write yourself.

Most of this will feel familiar. Axle's own flavour is in three places, flagged as you reach
them:

- **Error sets** live in the return type: `: i32 ! IOException`.
- **Memory** is inferred: there is no garbage collector and no manual `free`.
- **Ownership keywords** annotate how a call treats its arguments.

**Reading path.** The sections build on each other:

1. **[Primitive types](#primitive-types)** and **[Variables](#variables)** — the values you start from.
2. **[Control flow](#control-flow)** and **[Operators](#operators)** — how you compute with them.
3. **[Structs](#structs--value-semantics)**, classes, traits, **[enums](#top-level-declarations)** — how you model data and behaviour.
4. **[Exceptions](#exceptions)** and **[Deferred cleanup](#deferred-cleanup)** — how you handle failure.
5. **[Lambdas](#lambdas)**, **[ownership keywords](#ownership-keywords-on-parameters)**, **[concurrency](#concurrency)**, **[modules](#modules-and-imports)**, **[FFI](#ffi)** — the rest of the surface.

> **Note** — every code block below is real Axle. The self-contained
> ones (those with a `fn main`) compile as-is; the shorter fragments
> show one form in isolation. The first section is a map of the shapes
> that live at a file's top level — skim it, then read on; each shape is
> expanded in its own section further down.

## Top-level declarations

```axle
use std::collections::ArrayList;     // module import

fn add(a : i32, b : i32) : i32 {     // free function
    return a + b;
}

class Counter {
    value : i32;                     // field
    constructor(initial : i32) {
        self.value = initial;
    }
    pub fn bump(self, delta : i32) : i32 {     // method
        return self.value + delta;
    }
}

trait Greeter {                      // trait — the capability contract
    fn greet(self, name : string) : string;   // classes opt in via `: Greeter`
}

@derive(Eq, ToString)                // synthesises `equals` + `toString`
class Point {
    x : i32;
    y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

enum Shape {                         // value-type enum — a variant is reached
    Circle(i32),                     // as `Shape::Circle(5)`, compared with
    Rect(i32, i32),                  // `==`, and destructured by `match`.
    Empty,                           // `match` over it is exhaustive.
}
```

| Shape | Keyword | Notes |
|---|---|---|
| Free function | `fn` | Lives at file scope |
| Class | `class` | Fields, `constructor`, optional `drop()` destructor, methods |
| Struct | `struct` | Plain data, copied field by field on assignment — see [Structs](#structs--value-semantics) |
| Trait | `trait` | A capability contract — see [Generics and traits](./generics-and-traits.md) |
| Enum | `enum` | Value type; tag plus optional payload — see [Enums](./enums.md) |
| Exception | `exception` | A throwable type — see [Exceptions](#exceptions) |
| Module import | `use` | See [Modules and imports](#modules-and-imports) |
| File constant | `const` | See [Variables](#variables) |

Free functions, classes, structs, traits, and `enum` declarations all
live at the top level of a `.axle` file. Inside a class, fields come
first, then the `constructor` (and an optional `drop()` destructor),
then the methods. Fields are separated by `;` (or `,`, which the
parser also accepts).

A class may declare **several constructors**. Both `new C(args)` and
`super(args)` pick one by **arity, then by argument type**, so a class
can be built two ways without inventing a `static fn` for the second:

```axle
class Texture {
    pub px : i32;
    constructor(size : i32) { self.px = size; }
    constructor(name : string) { self.px = name.length; }
}

fn main() : i32 {
    let a : Texture = new Texture(128);     // the i32 overload
    let b : Texture = new Texture("hero");  // the string one
    if (a.px + b.px != 132) { return 1; }
    return 0;
}
```

An argument the compiler would widen reaches every candidate that accepts the
wider type. Two candidates that stand in a widening relation — `(i32)` and
`(i64)` — make the call **E0774** rather than a guess: `new Texture(1)` is
refused, and so is `let n : i32 = 1; new Texture(n)`, because an `i32` argument
is assignable to both. Give the constructors different arities, or parameter
types neither of which accepts the other.

### Supertypes: one base class, any number of traits

`extends` names the base class, and `:` lists the traits the class
declares. `:` lists traits on every declaration — a class, a
struct, an enum, a trait's super-traits — so a class named in the list is
refused (**E0033**) with the `extends` spelling:

```text
class Sprite extends Node : Renderable, Serialisable { … }
             ────────────   ──────────────────────────
             its one base   the traits it declares
             class          (any number)
```

An exception names its base the same way
(`exception NotFound extends IOException { … }`); without `extends` it
derives `Exception`.

A trait may carry **default method bodies** (inherited by a declarer
that omits the method). A type declared elsewhere — a primitive, a `string`,
a type of another crate — is given a trait of your crate by a module-level
`impl Trait for Type { fn … }` block, whose methods have the trait's
signatures. Pass a trait parameter as `Trait` to make the dynamic dispatch
explicit:

```axle
fn process(r : Reader) : i32 { return r.read(); }
```

`@derive(Eq, Ord, Hashable, ToString, Clone)` on a class synthesises
standard implementations field by field. See
[Generics and traits](./generics-and-traits.md) for bounds
(`<T : A + B>`), the `match type` compile-time type switch, and the
full `@derive` table.

### Enums at a glance

An `enum` is a value type: a named integer tag, never heap-allocated.
The optional `as T` after the name picks the backing integer type
(`i8`–`i64`, `u8`–`u64`, default `i32`), as `x as T` converts a value;
`:` then lists the traits it declares (`enum Level as i8 : Area`). Variants may carry data — scalar
or `string` payloads, stored inline:

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

fn main() : i32 {
    let s : Shape = Shape::Rect(4, 5);
    return match s {
        Shape::Circle(r) => r * r,
        Shape::Rect(w, h) => w * h,      // binds the payload fields
        Shape::Empty => 0,
    };
}
```

A `match` that names every variant needs no `_` arm; a missing variant is a
compile error. An arm may name a variant **bare** — `Circle(r)` or `Empty`
without the `Shape::` prefix — and it resolves against the scrutinee's enum
as that variant, not as a fresh catch-all binding. Enums get their own
chapter — backing types, discriminants, payloads, methods and trait
implementation — in [Enums](./enums.md).

An **or-pattern** arm (`A | B`) may match several tags at once but may **not**
bind a value on any branch — `Some(x) | None` is rejected, because the `None`
branch would leave `x` uninitialised. Match the tag alone (`Some(_) | None`)
or split the binding into its own arm.

## Primitive types

```text
i8 / i16 / i32 / i64            signed integers (`+ - *` wrap on overflow)
u8 / u16 / u32 / u64            unsigned integers (`+ - *` wrap on overflow)
f32 / f64                       IEEE-754 floats
bool                            true / false
char                            a single UTF-32 code point
string                          immutable, UTF-8, refcounted
void                            statement-position only — never a value
```

**Signed and unsigned do not mix.** `a + b`, `a < b`, `a & b` with one of each
is an error, and you write the cast that says which reading you meant:

```axle
fn main() : i32 {
    let big : u32 = 4000000000;
    let one : i32 = 1;

    // big + one                         // E0037 — one is signed, the other is not
    let ok : u32 = big + (one as u32);   // say it, and it compiles
    return 0;
}
```

The rule exists because the same 32 bits are `-1` read signed and `4294967295`
read unsigned, and the two disagree about whether `-1 < 1`. C picks unsigned
and answers *false*; Axle asks instead. Shifts are exempt — `x << n` does not
join its operands — and mixing an integer with a float is unchanged
(`u32 + f64` is `f64`).

`-x` on an unsigned value is an error too (**E0038**): `-a` on a `u32` holding 5
reads as "minus five", which no `u32` holds. Write `~x` for the complement,
or `0 - x` for a subtraction from zero.

There is no literal suffix. A literal takes the type of whatever it flows into,
so `big != 4000000000` compares two `u32`s and `let x : u8 = 300;` is rejected
for being outside `[0, 255]`. A float literal does the same beside an `f32`:
with `a : f32`, `a * 0.5`, `1.0 / a` and `let b : f32 = 1.0 / 3.0;` are `f32`
arithmetic, with no `as f32` to write. A literal with nothing beside it is an
`f64`, and a typed `f64` value beside an `f32` is still a mismatch.

Integer literals accept hexadecimal, binary and octal forms, with `_` as a
separator: `0xFF`, `0b1010_0011`, `0o17`, `1_000_000`.

Composite shapes:

```text
T[N]            fixed-size array, count known at compile time
T[]             dynamic array (`new T[n]`), header carries length
Shared<T>       refcounted handle — see the dedicated chapter
Future<T>       handle for spawned or async work — consumed once with `await`
Thread          handle for a platform thread — consumed once with `.join()`
ptr<T>          unsafe raw pointer for FFI (gated behind `unsafe { }`)
```

### Bounded integers

An integer type can carry a window: `i32<0..28>` holds `0` through `27`, and
`i32<0..=27>` spells the same window inclusively. The bounds are integer literals
(`-3` included) or the names of integer constants.

```axle
fn shifted(day : i32<0..7>) : i32 {
    return day + 4;
}

fn main() : i32 {
    var level : i32<0..10> = 4;     // a constant inside the window: stored as is
    let n : i32 = shifted(3);
    // level = 11;                  // E0808: a constant outside the window
    // level = n;                   // E0820: nothing proves `n` inside the window
    if (n >= 0 && n < 10) {
        level = n;                  // proven: the guard puts `n` in 0..10 here
    }
    return level;
}
```

The window belongs to the slot, not to the value read from it: `day + 1` is an
`i32`.

A bounded type is a contract the compiler **proves**, never a check it runs:
a function taking `v : i32<0..28>` is guaranteed to receive `0` through `27`.

So
every store into a bounded slot — a `let`, an assignment, an argument, a field, a
return — is accepted only when the compiler can show the value inside the window,
and a store it cannot is **E0820**, at compile time, in `axle check` and live in the
editor, at every optimisation level.

A guard proves it:

- `if (x >= 0 && x < 28)`;
- an early `return` on the opposite test (`if (x < 0 || x >= 28) { return 0; }`);
- `x % 28` once `x` is known not to be negative;
- `x.min(27).max(0)`;
- a value read from another bounded slot — a bounded field reads as its window when the window contains `0`, because a field starts at zero before any store reaches it.

There is no cast that skips the proof: `x as i32<0..28>` is
**E0821**.

A bounded integer on an `extern` declaration or an `extern "C"` function
is **E0822**, since a caller outside Axle is not held to the window.

The refused windows:

| Window | Diagnostic |
|---|---|
| an empty window (`i32<5..5>`) | **E0805** |
| a bound outside the base type (`u8<0..300>`) | **E0806** |
| a window on a non-integer (`f64<0..1>`) | **E0807** |
| a window where no store checks it: an array element, a type argument | **E0809** |

`++` and `--` on a bounded slot are refused too: write
`x = x + 1`; `x += 1` is the same store.

A `string` literal has two interchangeable spellings — the classic
double-quote and the TS-style backtick — that lex to the same token and
both support `${…}` interpolation:

```axle
fn main() : i32 {
    let name = "Ada";
    println("hi ${name}");      // hi Ada
    println(`hi ${name}`);     // identical; backticks also span newlines
    return 0;
}
```

## Variables

Three declaration forms:

| Form | Meaning | Note |
|---|---|---|
| `let x : T = v;` | Local binding, never reassigned | **The default** |
| `var x : T = v;` | Local binding the body reassigns | `x = …`, `x += …`, `x++` |
| `const NAME : T = v;` | File-scope constant | Not a local-binding keyword |

`let` and `var` answer one question: may the name be given a new value?
Reassigning a `let` is rejected at compile time with **E0004** "Cannot assign
to immutable variable", and the hint says to declare it `var`.

What a `let` keeps depends on what the name designates:

| The `let` names | A field or element write, a `mut self` call, `f(mut x)` | `x = …` |
|---|---|---|
| a value: a struct, a tuple, a `T[N]` | ✗ **E0004** — the `let` keeps the whole value; declare it `var` | ✗ |
| a handle: an object, a `T[]`, a `Shared<T>` | ✓ — the object changes, the name still designates it | ✗ |

```axle
let b = new Box(1);
b.bump();                    // ✓ `bump` is declared `mut self`
b.x = 99;                    // ✓ the object changes, `b` still names it
b = new Box(2);              // ✗ E0004 — `b` is a `let`

let p = Point { x: 1, y: 2 };
p.x = 5;                     // ✗ E0004 — a struct is a value: declare `var p`
var q = Point { x: 1, y: 2 };
q.x = 5;                     // ✓
```

A struct read out of somewhere else is a copy. When a `var` takes one and the
body changes part of it, the line says which it means, or it is **E0799**:

```axle
var it = items[0];           // a copy of the element…
it.tag = 7;                  // ✗ E0799 — …so this would not change items[0]
var mine = copy items[0];    // ✓ a copy of your own
items[0].tag = 7;            // ✓ the element itself
var albedo = mat.albedo;
albedo = albedo.scaled(2.0); // ✓ replacing the whole value is not a write to `mat`
```

```axle
const MAX_LINES : i32 = 1000;        // a constant, module scope
const pi  = 3.14159;                 // type inferred → f64

fn main() : i32 {
    let count : i32 = 0;             // never reassigned
    // count = 1;                    // ✗ E0004

    var n : i32 = 0;                 // reassigned below
    n = n + 1;                       // ✓ allowed

    let name = "Alice";              // type inferred → string
    println(name);
    return n + MAX_LINES;
}
```

A number, a `bool`, a `char` or a `string` has nothing to change but itself, so
a `let` of one keeps its value for the whole scope — the compiler relies on that
to carry what it proved about the value, a range for instance, to every later
use.

A parameter is never reassigned either: it keeps the value the caller passed,
and `p = …` is **E0004**. A `mut` parameter of a struct is the one exception —
its name is the caller's value, so `p = Point { … }` writes the caller's
struct, as `p.x = …` does. A body that needs to evolve the value copies it into a
local of its own name — `var left = n;`, or `var left = copy p;` for a struct the
body changes in part (**E0799** otherwise) — since a local cannot take a parameter's
name either (**E0003**). What a callee may write *through* a
parameter is the parameter's own marker, `mut`, described with the ownership
keywords below: `mut` says nothing about the binding.

Reach for `var` only when the binding is actually reassigned.

A file-scope
`const` is folded at compile time: its initialiser is a literal, an operator
over constants (`2 * 8`, `1 << 4`, `A < B && C`) or the name of another
constant, declared above or below.

It is typed as a local binding is: a named
constant keeps its own type (`A / B` over two `i32` constants is an integer
quotient, widened into an `f64` slot afterwards), the declared type reaches only
an expression made of literals, a literal beside an unsigned constant takes its
type, and two constants meet where two locals would (an `i32` with an `i64` at
`i64`, never a signed with an unsigned).

The finished value enters its slot by
the rule `let` applies, and an `f32` constant holds single precision.

A result of
`+`, `-` or `*` that does not fit its type is an error rather than a wrap, while a
shift wraps like the instruction (`1 << 31` over an `i32` is its sign bit) and
only a count outside the type's width is refused.

A result of the wrong type
(`const X : i32 = 1 < 2;`) is an error, and each mistake is reported once.

A call
is not a constant, a `var` is not one, and a constant defined in terms of
itself has no value: all three are **E0720**.

```axle
const BASE : i32 = 8;
const PAGE : i32 = 2 * BASE;          // 16
const TOTAL : i32 = PAGE + TAIL;      // declared below: fine
const TAIL : i32 = 4;
const BIG : i64 = BASE * 1099511627776;   // i32 meets i64 at i64
```

## Nullable types

A class or struct reference is non-null by default. Opt into
nullability with `T | null`; the compiler then forces a null check
before any member access:

```axle
class Box {
    pub value : i32;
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
test proves the binding non-null for the guarded body only. A
member reached without one of those is refused — a method call
included, not only a field read.

### Safe navigation

`?.` is the guard written inline. It evaluates the receiver once,
yields `null` when it is null, and otherwise reaches the member —
so the result is nullable and pairs with `??`:

```axle
class Box {
    pub value : i32;
    constructor(v : i32) { self.value = v; }
    pub fn doubled(self) : i32 { return self.value * 2; }
}

struct Point {
    pub x : i32;
    pub y : i32;
    pub fn sum(self) : i32 { return self.x + self.y; }
}

fn main() : i32 {
    let b : Box | null = new Box(21);
    let none : Box | null = null;
    let p : Point | null = Point { x: 3, y: 4 };

    if ((b?.doubled() ?? 0) != 42) { return 1; }
    if ((none?.doubled() ?? -1) != -1) { return 2; }
    if ((p?.sum() ?? 0) != 7) { return 3; }   // a value receiver, too
    return 0;
}
```

`?.` works on every receiver kind — a class, a trait, a `struct`
held by value, a primitive — and on a field of any type as well as
a method. `b?.value` on an `i32` field yields `i32 | null`, so a
present `0` and an absent value stay distinguishable.

For the null-handling operators (`??`, `??=`), see
[Operators](#operators).

## Control flow

```axle
fn main() : i32 {
    let x : i32 = 1;
    var i : i32 = 0;
    let n : i32 = 4;
    let xs : i32[] = [1, 2, 3];
    let cond : bool = false;

    println(match x {
        0           => "zero",
        n if n > 0  => "pos",
        _           => "neg",
    });

    while (i < n) { i = i + 1; }
    do {
        i = i - 1;
    } while (cond);

    for (idx of 0..n) { println(idx.toString()); }   // exclusive upper bound
    for (idx of 0..=n) { println(idx.toString()); }  // inclusive upper bound
    for (v of xs) { println(v.toString()); }         // straight over an array's elements

    let value : i32 = 2;
    let label : string = match value {
        0       => "zero",
        1 | 2   => "small",
        3..=10  => "medium",             // range pattern (inclusive)
        _       => "other",              // `_` catches everything else
    };
    println(label);
    return 0;
}
```

`break` and `continue` work in any loop; a `break` or `continue` applies to
the innermost enclosing loop.

The `for … of` head iterates:

- a **range** (`0..n`, `0..=n`);
- an **array** (`T[N]`, `T[]`);
- an `ArrayList`, a `HashSet` or a `HashMap` (over its keys);
- a class of your own that declares an iteration protocol ([Iterating your own types](./generics-and-traits.md#iterating-your-own-types)).

`for (v of xs)` binds `v` to each element in turn. Over an array it is the same as `for (i of 0..xs.length) { let v = xs[i]; … }`.

A range's end is evaluated once, when the loop starts. In `for (i of 0..next())` the call runs once, and a body that changes a variable the end reads does not change how many times the loop runs. To re-read a bound on every pass, use a `while` loop.

A string is not iterable directly (**E0517**): index over a range instead, as in `for (i of 0..s.length) { … }`.

A range is also a value: `let r = 0..5;`, a `Range<i32>` parameter or struct field, and `for (i of r)` walks it. Its three fields read back as `r.start`, `r.end` and `r.inclusive`. A held inclusive range that ends at its type's maximum (`0..=255` over `u8`) is walked in full, like the same range written in the header.

```axle
fn sum(r : Range<i32>) : i32 {
    var total : i32 = 0;
    for (i of r) {
        total = total + i;
    }
    return total;
}
```

`match` is a rich construct in its own right — literal, binding, range,
or-pattern, struct-destructuring, enum-payload, `null` and guard patterns,
plus the exhaustiveness rule. This section shows the common shapes; the
complete reference is [Pattern matching](./pattern-matching.md).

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

`match type T` is the compile-time counterpart. Inside a generic
**class** method it selects an arm by the static identity of the class's
type parameter, folded to the matching branch per instantiation:

```axle
class Tag<T> {
    v : T;
    constructor(v : T) {
        self.v = v;
    }
    pub fn name(self) : string {
        return match type T {
            i32    => "integer",
            f64    => "float",
            string => "text",
            _      => "other",
        };
    }
}
```

See [Generics and traits](./generics-and-traits.md#match-type-t--compile-time-type-switch)
for the complete rules. A free function can also be generic
(`fn id<T>(v : T) : T`), with its type argument inferred from the call.

## Operators

The usual arithmetic (`+ - * / %`), comparison
(`== != === < <= > >=`), logical (`&& || !`) and bitwise
(`& | ^ ~ << >> >>>`, integer operands) sets, plus:

```axle
class Box { v : i32; constructor(v : i32) { self.v = v; } }

fn lookup() : Box | null { return null; }
fn fallback() : Box { return new Box(0); }
fn check() : bool { return true; }
fn retry() : bool { return false; }

fn main() : i32 {
    var x : i32 = 12;
    x += 5;            // every binary op has a compound form:
    x <<= 2;           // += -= *= /= %=  &= |= ^= <<= >>= >>>=
    var t = "id-";
    t += x;            // on a `string`, `+=` appends: `t = t + x`
    x++;               // increment / decrement (prefix or postfix)

    var s : Box | null = lookup();
    let v = s ?? fallback();   // null-coalesce: `s` when non-null, else `fallback()`
    s ??= fallback();          // assign only when `s` is null

    var ok : bool = true;
    ok &&= check();            // assign only when `ok` is true
    ok ||= retry();            // assign only when `ok` is false
    return x;
}
```

The three short-circuit compounds (`&&=` `||=` `??=`) keep their
binary op's laziness — the right-hand side runs **only when the
assignment can change the target**. Their target must be a plain
variable or field chain: an indexed target is rejected with a hint,
since its receiver would be evaluated twice.

### Integer overflow

An integer `+`, `-`, `*`, unary `-`, `+=`, `-=`, `*=`, `++` and `--` **wraps
modulo 2^bits**: for an `i32` variable `n` holding `i32::MAX`, `n + 1` is
`i32::MIN`, in every build. A constant expression that overflows is a compile
error.

When wrapping on purpose, clamping or a `null` is what you mean, say so. Each
intent is a method on the integer, whose receiver and operand are the same
integer type:

| You mean | Written | `a` and `b` of type `u8`, holding `250` and `10` |
|---|---|---|
| modulo 2^bits | `a.wrappingAdd(b)`, `wrappingSub`, `wrappingMul`, `wrappingNeg()` | `a.wrappingAdd(b)` is `4` |
| the nearest bound | `a.saturatingAdd(b)`, `saturatingSub`, `saturatingMul` | `a.saturatingAdd(b)` is `255` |
| `null` on overflow | `a.checkedAdd(b)`, `checkedSub`, `checkedMul` (answer `T \| null`) | `a.checkedAdd(b)` is `null` |

Hashes and pseudo-random generators wrap with the plain operators, as in
`state * 1664525 + 1013904223`, so they need no spelling at all. A literal operand
of an intent method takes the receiver's type when it fits; an operand of another
integer type is **E0810**, and a wrong number of arguments is **E0811**. Shifts and bitwise operators never
overflow-check, and floats follow IEEE 754.

### Operator summary

| Group | Operators | Notes |
|---|---|---|
| Arithmetic | `+ - * / %` | Integer or float operands of one type (see [Primitive types](#primitive-types)) |
| Compound | `+= -= *= /= %=` `&= \|= ^= <<= >>= >>>=` | Every binary operator has one |
| Short-circuit compound | `&&=` `\|\|=` `??=` | Right side runs only when it can change the target |
| Comparison | `== != < <= > >=` | `==` converts operands (widening, nullable payloads) |
| Identity | `===` `!==` | Same object, array or handle; refused on values (see below) |
| Logical | `&& \|\| !` | Boolean operands |
| Bitwise | `& \| ^ ~ << >> >>>` | Integer operands; `>>>` is the logical right shift (zeros shifted in) |
| Null | `??` `?.` | Null-coalesce and safe navigation |
| Conditional | `cond ? a : b` | An expression; an `if` is a statement |
| Range | `0..n` `0..=n` | First-class values |
| Cast / test | `as` `is` `!is` | Numeric cast; runtime type test |
| Static access | `::` | Never `.` — see below |

`cond ? a : b` is the conditional expression, and it is the way to
choose a value inside one: an `if` is a statement, so there is no
`let x = if …` form to reach for instead.

`===` and `!==` are **identity**: do two names hold the same object? They apply
to objects, `T[]` arrays, `Shared<T>`, `Weak<T>`, trait objects and their
nullable forms. On a value — a number, a `bool`, a `char`, a `string`, an enum,
a struct, a tuple, a `T[N]` — they are refused with **E0772**; write `==` or
`!=`, which compare what the values hold.

```axle
let a = new Tag(1);
let b = new Tag(1);
a === b    // false: two objects
a === a    // true
```

> **Note** — `==` compares **content**. A `struct`, an enum with a payload and
> a class are compared through their `equals`: write `@derive(Eq)` on the type
> (field by field; tag then payload for an enum) or define `equals`. Without
> one, `==` is refused with **E0761** — an enum with a payload is never
> compared by tag alone, and two objects are never compared by address (use
> `===`). A tuple, a fixed-size array, a SIMD vector or a `T | null` over one
> of them is refused too: compare the parts.

`match` is the third way to choose a value, and it is worth reaching for
when the choice is a table rather than a test:

```axle
let (tint, shade) = match fuse >= 0 {
    true  => ("charged", "gold"),
    false => ("plain", "green"),
};
```

```axle
fn main() : i32 {
    let lum : f64 = 0.8;
    let level : i32 = lum > 0.5 ? 7 : 3;
    return level;
}
```

Ranges (`0..n` exclusive, `0..=n` inclusive) are first-class values. `as`
converts between numeric types (with one exception below). `is` / `!is`
tests a runtime type.

Static and namespace access uses **`::`**. A `static fn`,
a stdlib utility method, an `enum` variant, and a module-qualified
name are all reached through `::` — `Account::open("alice")`,
`Color::Red`, `share p`, `math::pi()`. The `.`
operator is for **instance** members only (`account.deposit(5)`);
a static member spelled with `.` is rejected (**E0027**).

Primitive and SIMD vector types follow the same rule for their statics:
`i8::from(x)`, `i32::MAX`, `f32x8::splat(0.5)`.

Two guard rails on the numeric operators:

- `x as i32` converts a float to an integer: it **truncates toward zero**
  and **saturates** at the target's bounds rather than wrapping or
  trapping, and `NaN` maps to `0` — so no input is undefined. The three
  other roundings are named, not spelled: `x.round()` (nearest, half away
  from zero), `x.floorToInt()` and `x.ceilToInt()`. Each of those returns an
  `i64` and saturates the same way.
- A conversion that loses nothing is **implicit**, in a `let`, an argument and
  a `return` alike: `u8 → i16`, `u32 → i64`, `i32 → f64` (an `f64` holds 53
  bits of significand). A conversion that can lose something is never
  implicit — `i64 → i32`, `u32 → i32`, `i32 → f32`, `i64 → f64`,
  `f64 → f32` and any float into an integer need a spelling. See
  [Converting numbers](#converting-numbers) below.
- Integer division by zero is an **error**. A literal zero divisor, `x / 0`,
  is rejected at compile time (**E0019**), and a zero divisor that is only
  known at run time aborts the program (exit code 1, with a message). Float
  `/` and `%` follow **IEEE-754** instead: `1.0 / 0.0` is `+Inf`,
  `-1.0 / 0.0` is `-Inf`, and `0.0 / 0.0` and `x % 0.0` are `NaN`, with no
  abort and no compile error. Under `@float(fast)` that does not hold: the
  function promises LLVM that no operand or result is `NaN` or infinite, so a
  division that produces one has an undefined result. Keep `@float(fast)` off
  code that divides by a value that may be zero.

### Converting numbers

When a value may not fit the type you want, say what should happen to the
values that do not. The conversion is written on the **target** type:

```axle
let a : i8 | null = i8::from(200);   // null: 200 is not an i8
let b : i8 = i8::from(100) ?? 0;     // 100
let c : i8 = i8::clamp(200);         // 127, the nearest i8
let d : i8 = i8::clamp(-500);        // -128
let e : i8 = i8::exact(n);           // n, or an abort naming the value
let f : i32 | null = i32::from(1.5); // null: a fraction is no integer
```

| Spelling | Result | A value that does not fit |
|---|---|---|
| `T::from(x)` | `T \| null`, always | `null` |
| `T::clamp(x)` | `T` | the nearest bound of `T` |
| `T::exact(x)` | `T` | aborts, naming the value and the range |
| `x as T` | `T` | wraps, truncates or saturates, and says nothing |

`T::from` of a float is also `null` for a `NaN`, an infinity and a fraction.
`T::exact` takes integers only. The bounds of an integer type are `i32::MIN` and
`i32::MAX`. A character is a code point: `c.code` reads it as a `u32`, and
`char::from(n)` builds one, `null` when `n` is no Unicode scalar value.

A literal beside an unsigned integer takes that integer's type, so `u != 255` on a
`u8` compares two `u8`. Beside a signed integer it does not: with `s : i8`,
`s + 100` is an `i32` and is `200`, and `let t : i8 = s + 1` needs a cast,
`(s + 1) as i8`, which says the narrowing is meant.

## Tuples — several values, one expression

A tuple groups a fixed number of values of any types. It is the shape a
function reaches for when one return value is not enough and a named type
would be ceremony:

```axle
fn divmod(a : i32, b : i32) : (i32, i32) {
    return (a / b, a % b);
}

fn main() : i32 {
    let r = divmod(17, 5);
    let q = r.0;                         // 3 — elements are read by position
    let m = r.1;                         // 2
    return q + m;
}
```

### Taking one apart

`let (a, b) = …` binds every element at once, and evaluates its right-hand
side exactly once. Like any other `let`, none of the names is reassigned;
`var (a, b)` is the form whose names are, and its single keyword covers every
name:

```axle
fn divmod(a : i32, b : i32) : (i32, i32) { return (a / b, a % b); }
fn bounds() : (i32, i32) { return (0, 100); }

fn main() : i32 {
    let (quotient, remainder) = divmod(17, 5);
    var (lo, hi) = bounds();         // one `mut` covers every name
    lo = lo + 1;
    return quotient + remainder + lo + hi;
}
```

Every position is bound, or none is: a name list that does not cover the
tuple is **E0755** rather than a silent drop, since a shorter list throws
away a value the callee returned on purpose. A non-tuple on the right is
**E0754** — reading by position is what a tuple is for, and everything else
answers by name.

The names are yours, not the type's — they may shadow an outer binding
exactly as a single-name `let` may.

### Naming the positions

A tuple *type* may name its positions, so a caller can read the element by
what it is rather than where it sits:

```axle
fn clientSize() : (w: i32, h: i32) {
    return (1280, 720);
}

fn main() : i32 {
    let size = clientSize();
    return size.w;                       // 1280 — the same element as size.0
}
```

**A name is a reading aid over a position, not part of the type.**
`(w: i32, h: i32)` and `(i32, i32)` are the *same type*: a labelled tuple
flows into an unlabelled parameter and back, and two libraries that both
return a pair of `i32` stay interchangeable without either repeating the
other's names.

```axle
fn clientSize() : (w: i32, h: i32) { return (1280, 720); }

fn area(s : (i32, i32)) : i32 {      // takes the bare form …
    return s.0 * s.1;
}

fn main() : i32 {
    return area(clientSize());       // … and a labelled one flows straight in
}
```

Reading a name no position of the type carries is **E0016**, and the
diagnostic lists the names it does carry.

Reach for a tuple when the grouping is local and obvious — a quotient and a
remainder, a width and a height. Reach for a `struct` the moment the group
has a name worth writing down, is stored in a field, or crosses a module
boundary: a tuple has no methods, no defaults and no visibility.

## Structs — value semantics

A `struct` groups data and is **copied field by field** on assignment, when it
is passed to a function and when it is returned. A struct of plain data
(numbers, booleans, characters, enums without a payload, strings, and structs
made only of those) is copied whole — two bindings never alias:

```axle
struct Point {
    x : i32;
    y : i32;
}

fn main() : i32 {
    let a = Point { x: 1, y: 2 };    // literal initialisation
    let b = a;                       // a full copy, read as it is
    var c = copy a;                  // a copy the body changes says `copy`
    c.x = 99;                        // … and `a.x` is still 1
    return a.x + b.y;
}
```

A struct that holds an **array, an object or a `Shared<T>`** is never copied
in silence. `let b = a;` on one does not compile (`E0794`): the line has to
say what happens to the value.

```axle
struct Buf {
    pub data : i32[];
    pub len  : i32;
}

fn main() : i32 {
    let a = Buf { data: [1, 2, 3], len: 3 };

    var b = copy a;      // an independent value: `b.data` is its own array
    b.data[0] = 99;          // … so `a.data[0]` is still 1

    let c = own a;           // the value itself under a new name: `a` is dead
    return c.data[0];        // reading `a` here would be E0501
}
```

- `copy a` duplicates every array the struct holds, clones its strings and
  shares its `Shared<T>` handles. An object is duplicated by the `clone()`
  its class declares; a struct holding an object of a class without one
  cannot be copied (`E0796`): hand it over with `own`, or hold the object as
  a `Shared<T>`.
- `own a` copies nothing. It takes a variable or an `own` parameter, not a
  field or an element.

A function says in its signature what it does with a struct, and the caller
writes the matching gesture:

| The function declares | The caller writes |
|---|---|
| `fn total(b : Buf)` — reads it | `total(a)` |
| `fn keep(own b : Buf)` — keeps it | `keep(copy a)` or `keep(own a)` |

`keep(a)` and `total(copy a)` do not compile, so turning a parameter into `own`
shows every call that has to choose.

An **array of structs** releases what each element holds when the array goes
away, whether it is a literal (`[make(1), make(2)]`) or a `new Buf[n]` you fill
slot by slot. The whole subject — what a copy duplicates, how a class says how
it is cloned, who releases what — is on
[Structs: `copy` and `own`](../memory/structs-copy-and-own.md).

A `mut` **parameter** is the exception to the copy: it is the caller's own
value, so the function's writes are what the caller reads back:

```axle
struct Point {
    x : i32;
    y : i32;
}

fn bump(mut p : Point) : void {
    p.x = p.x + 1;                   // writes the caller's `Point`
}

fn main() : i32 {
    var a = Point { x: 1, y: 2 };
    bump(mut a);
    return a.x;                      // 2
}
```

The argument names a place — a local, a field (`bump(h.pos)`), an array element
(`bump(xs[i])`). A temporary (`bump(make())`) has no place to write to and is
handed a copy. A function with a `mut` struct parameter cannot be used as a
function value (**E0792**): a call through a value passes every argument by
value. For the same reason a constructor, an `async fn`, an `extern "C"`
function, a lambda and the target of a `spawn` cannot declare one (**E0793**):
each works on a copy of its arguments. Take the struct by value there and
return the new one.

A literal supplies **every** field — omitting one is **E0743**, because the slot
would keep its zero bytes rather than a value you chose. A field whose value
comes from a binding of the same name may be written in shorthand:

```axle
struct Point {
    x : i32;
    y : i32;
}

fn main() : i32 {
    let x = 1;
    let y = 2;
    let p = Point { x, y };              // = Point { x: x, y: y }
    return p.x + p.y;
}
```

A field can carry a **default**, and a literal can fill the rest from a base
with `..`:

```axle
struct Material {
    r : f64 = 0.5;
    g : f64 = 0.5;
    b : f64 = 0.5;
    shine : f64;
}

fn main() : i32 {
    let dull   = Material { shine: 1.0 };              // r/g/b default to 0.5
    let bright = Material { shine: 64.0, ..dull };     // the rest from `dull`
    return bright.shine.truncToInt() as i32;
}
```

The value comes from the first source that supplies it — the literal, then
`..base`, then the default. The base is evaluated once, however many fields
come out of it. A `..base` of a different struct type is **E0747**.

A struct whose fields all carry a default is written `S { }` — the literal
that names nothing and means all of them:

```axle
struct Opts {
    retries : i32 = 3;
    label : string = "none";
}

fn main() : i32 {
    let quiet = Opts { };               // retries 3, label "none"
    return quiet.retries - 3;
}
```

Those braces are a literal because of **where** they are. A `{` opens a block
only at the head of a construct that has one — `if x { }`, `while x { }`,
`match x { }`, `for a of xs { }` — so an identifier there stays an
identifier. A bracket ends the ambiguity and the literal reads again:
`if (P { a: 1 }.ok) { … }` and `if check(P { a: 1 }) { … }` are both fine.

A struct's default must be a **constant**: a literal, operators over
literals, a `::` path such as `Mode::On`, or a literal of another struct
built from those. Anything else is **E0760**, reported at the declaration.
The reason is where the default is lowered — at *each literal's site*, in
that scope (the type names it spells, such as `Mode` in `Mode::On`, still mean what
the declaration meant, even in a crate that never imported them), because it stands in for what you would otherwise have typed
there. A default reading a name would therefore read whatever that name
means at the site, and one that calls would run once per construction,
resolving the callee in the site's scope.

An array literal — `[e, …]` or `T[N](v)` — is a constant by that measure and
is accepted. It is settled by its spelling, a fill is evaluated once per
literal so two values never share one buffer, and a field declared `T[N]`
holds the elements in the struct itself, so there is no buffer to release.
A `T[N]` field's fill must be a constant for the same reason a local's need
not be: the elements *are* the field, so a fill that reads a name would be
evaluated once per element. Writing one otherwise is **E0773**, and the fix
is the index loop that says what you meant.

A **class** field may carry a default too, and it is not restricted: a class
is built by its constructor, so its default is prepended to every constructor
body — one place, one scope. `px : i32[] = new i32[8]` is legal on a
class and **E0760** on a struct.

And the constructor must *actually* assign the fields that need it. A field
whose type is a reference — `Shared<T>`, `Weak<T>`, an owned object, an array,
a `string` — cannot hold "nothing": an unassigned one starts as a null pointer
that its type says can never be null, and the object's teardown dereferences it.
So a constructor that leaves such a field unwritten on a path that completes is
**E0740**, and so is a class that declares one of those fields with **no**
constructor at all:

```axle
class Holder {
    r : string,            // E0740 — nothing ever assigns it
}

class Holder {
    r : string | null,          // ✓ genuinely optional, and the null is checked
}

class Holder {
    r : Shared<Leaf>;
    constructor(r : Shared<Leaf>) { self.r = r; }   // ✓ always assigned
}
```

Numbers, booleans and `T | null` fields are exempt: their zero value is a value
the type already admits.

The choice between the two is **value semantics vs identity**. A
`struct` *is its fields* — copying it copies the data, and two copies
with equal fields are interchangeable (think a 2-D point, an RGB colour,
a size). A `class` *has an identity* — a binding refers to one object, and
assigning it shares that object:

| | `struct` | `class` |
|---|---|---|
| Assignment (`let b = a`) | copies the fields (an array or object field is copied as a handle, see [Structs](#structs--value-semantics)) | shares the object |
| Identity | none — equal fields are equal | each `new` is a distinct object |
| Methods (`fn m(self)`) | yes | yes |
| Constructor | no — the `{ … }` literal is how one is built | yes, `constructor(…)` |
| Traits (`: TraitName`) | yes | yes |
| Base class (`: Base`) | no | yes |
| Created with | a `{ … }` literal | `new T(…)` |
| Reach for it when | small plain data | behaviour, identity, or a lifecycle |

Use a `struct` for small plain-data shapes; reach for a `class` the
moment you want identity, methods, constructors, or inheritance.

## Visibility and member modifiers

A member — a field or a method — is visible in one place, and the marker
names which. The places nest, so each rung admits everything the one
before it did:

| Marker | Who reaches the member |
|---|---|
| *(none)* | The class that declares it — for a `struct` or `enum`, everyone who can reach the type |
| `pub(derived)` | That class and every type deriving from it |
| `pub(file)` | The file the class is declared in |
| `pub(crate)` | The crate |
| `pub` | Everywhere, across the crate boundary |

One ladder, both halves of a class: `pub fn get(self)` and
`pub balance : i64` put the same word in the same place. A method you
call from outside its class therefore needs a marker — including from
`main`, and from another class in the same file, since the unmarked rung
is the *class* and not the file. That is what leaves `pub(file)` a rung
worth writing.

`pub(derived)` is the one rung that names a set of types rather than
a place, and it covers subclasses and trait declarers alike.

The unmarked rung follows the declaration form. A class hides its state
behind its methods, so an unmarked class member belongs to that class. A
struct *is* its state, so its unmarked members are open: as visible as the
struct itself, which keeps `Vec2 { x, y }` readable wherever `Vec2` is. A
struct that must protect an invariant is a class; a struct member can still be
narrowed with `pub(file)` or `pub(crate)`.

Two members take no marker at all. A **constructor** is reached by
`new C(…)`, and a class you can name is a class you can build. A **trait
member** is as visible as the trait: a trait exists to be called through,
so a method implementing its contract stays reachable on the receiver's
own type too, not only through the trait.

There is no `public` / `private` / `protected` keyword; the marker is
always `pub`, optionally narrowed. Two more modifiers attach to members:
`static` for class-level members and `readonly` for write-once fields.
A field may also carry an **initialiser**, `= value`:

```axle
class Account {
    pub static MAX_OVERDRAFT : i64 = 500;   // one slot for the class

    pub owner       : string,    // everywhere
    pub(crate) tag  : i64,       // this crate
    pub(file) cache : i64,       // this file
    balance         : i64 = 0,   // no marker = this class only; runs in every ctor
    readonly id     : i64,       // assignable only in the constructor

    constructor(owner : string, id : i64) {
        self.owner = owner;
        self.cache = 0;
        self.id = id;            // ✓ readonly write — inside the ctor
    }

    pub fn deposit(mut self, amount : i64) : void {
        self.balance = self.balance + amount;
    }

    pub static fn open(owner : string) : Account {
        return new Account(owner, 0);
    }
}
```

A field's initialiser is prepended to every constructor body, in
declaration order and after a leading `super(…)`, so it runs in the
class's own scope and the constructor's own statements still win over
it. A class that declares one and writes no constructor gets one, so
`new Account(…)` never leaves an initialised field zeroed. A struct's
default differs in *where* it runs, not in what it means: it applies at
a literal that omits the field.

A `static` field is one slot for the **class**, not one per instance —
it takes no space in an object and is read through `::`
(`Account::MAX_OVERDRAFT`). Its initialiser is a constant expression, the same
grammar as a file-scope `const` (a literal, an operator over constants, the
name of a constant), since nothing constructs a class-level slot per object;
any other initialiser is **E0720**. The value is materialised at each use, which makes a
`static` field a class-scoped constant. A `struct` field and an `enum`
variant refuse `static`: a struct is a value with no class behind it, and a
variant is not storage.

A write to a `readonly` field outside the owning class's constructor
is rejected at compile time (**E0004** — the same error as reassigning
a `let`). A class method takes `self` or is `static`: `fn zero() : i32` with
neither is refused, and a trait method names `self` the same way. `static fn`
members are called on the
class itself through `::`: `Account::open("alice")`. Reaching a
static member with a `.` (`Account.open(…)`) is an error (**E0027**) —
use `::`.

## Ownership keywords on parameters

A parameter name can carry an optional prefix keyword that
declares the calling-convention contract. Borrowed (no keyword)
is the default and the most common.

```axle
struct Point {
    x : i64;
    y : i64;
}

fn read   (p : Point)        : i64  { return p.x; }    // borrowed — caller keeps ownership
fn modify (mut p : Point)    : void { p.x = p.x + 1; } // mutable in place
fn consume(own p : Point)    : void { }                // takes ownership
fn share  (p : Shared<Point>): void { }                // refcounted handle

fn main() : i32 { return 0; }
```

| Prefix | Contract | Caller after the call |
|---|---|---|
| *(none)* — borrowed | Read-only by contract; the borrow cannot escape the call | Keeps ownership |
| `mut` | The callee may write through the argument | Keeps ownership |
| `own` | The callee takes the value | Must not use it again |
| `Shared<T>` (type, not prefix) | A refcounted handle | Keeps a handle |

`mut` and `own` are prefix qualifiers. For a class, an exception or a trait they
don't change the runtime representation, only the contract. A `struct` is lent by
address under `mut` (the callee writes the caller's value) and passed by value under
any other prefix. A number, a `bool`, a `char`, a `string` or an enum has nothing
a callee can write through, so `mut` on one is refused (**E0797**). The read-only contract of
a plain parameter is enforced (**E0283**): a write through `self`, a struct, an
object, an array or a `Shared<T>` handle — or through a local alias of one — needs
`mut` on the parameter. Whatever the prefix, the parameter itself is never
reassigned (**E0004**).

### The call site writes the right the parameter claims

A parameter claims a right, and the caller grants exactly that one, in front of
the argument, whenever the argument is a variable, a parameter, a field or an
element the caller still holds:

| The parameter declares | `f(x)` | `f(mut x)` | `f(own x)` |
|---|---|---|---|
| nothing (it reads) | ✓ | ✗ nothing is written (**E0795**) | ✗ the callee does not keep it (**E0795**); write `drop x;` after the call to end its life |
| `mut` | ✗ write `f(mut x)` (**E0798**) | ✓ | ✗ (**E0795**) |
| `own` | ✗ write `f(own x)` (**E0798**) | ✗ (**E0795**) | ✓ |

```axle
struct Point {
    x : i64;
    y : i64;
}

class Box {
    pub v : i64;

    constructor(v : i64) {
        self.v = v;
    }
}

fn read(p : Point)         : i64  { return p.x; }
fn reset(mut p : Point)    : void { p.x = 0; }
fn keep(own b : Box)       : void { }

fn main() : i32 {
    var p = Point { x: 1, y: 2 };
    reset(mut p);           // ✓ the callee writes p
    read(p);                // ✓ a read needs no marker
    let b = new Box(1);
    keep(own b);            // ✓ b is the callee's now
    keep(new Box(2));       // ✓ a temporary needs and takes no marker
    // reset(p);            // ✗ E0798 — write reset(mut p)
    // keep(b);             // ✗ E0798 — write keep(own b)
    return 0;
}
```

The marker applies to a value with something to write or hand over: a struct,
an object, a `T[]`, a `Trait`. A number, a `bool`, a `char`, a `string`,
an enum or a `Shared<T>` takes none (a `Shared<T>` is shared by the call: the
callee takes a reference of its own and the caller keeps its). A receiver stays implicit (`b.bump()` on a
`mut self` method), and a call through a function value is not checked, since
its parameters declare nothing to hold the call to.

`Shared<T>` is a real type wrapper (refcounted, 16-byte header) — written in the
type position, not as a prefix.

See the [Memory model](../memory/memory.md) for the escape-analysis rules
and storage tiers, and [`Shared<T>` reference counting](../memory/shared.md)
for the refcount lifecycle in detail.

A parameter named `_` is the discard marker: it still takes its slot in the
signature, but binds no name the body can read, so `fn f(_: u32, _: u32) : void { … }`
is legal — two `_` parameters are not a name collision, since neither is
reachable by name. A lambda's parameter list follows the same rule, but
each parameter still carries its **type** — `(_ : i32, _ : i32) => 1`. An
unannotated parameter takes its type from the function type the lambda is
written against (the call site, or the `let`); **E0730** is the diagnostic
for the case where no such type is available and the parameter stays
unresolved. Repeating any name other than `_`, in a function's parameter
list or a lambda's, is an error (**E0003**).

## Naming arguments at the call site

Six positional arguments of the same type is how a light and an eye end up
swapped. An argument may carry the name of the parameter it is written in
front of, so the call site says what each value is:

```axle
struct Colour {
    r : f64;
    g : f64;
    b : f64;
}

class Texture {
    pub px : i32;
    constructor(px : i32) { self.px = px; }
    pub static fn checker(size : i32, cells : i32, a : Colour, b : Colour) : Texture {
        return new Texture(size * cells);
    }
}

fn main() : i32 {
    let orange = Colour { r: 1.0, g: 0.6, b: 0.1 };
    let brown  = Colour { r: 0.4, g: 0.2, b: 0.1 };
    let t = Texture::checker(size: 128, cells: 8, a: orange, b: brown);
    return t.px;
}
```

The label is checked against the declaration and then removed — the call is
exactly the one the positional form produces. It works on free functions,
constructors, instance methods, and static methods, and mixes with positional
arguments.

A label **annotates a position; it does not move the value**. `checker(cells:
1, size: 2)` is an error (**E0745**), not a reorder — so a swapped pair is caught
at compile time instead of running. A name the callee has no parameter for is
an error too.

## Lambdas

`(params) => expr` is a first-class **function value**; the type is written
the same way, with the parameter types in parentheses:

```axle
fn main() : i32 {
    let add = (x : i32, y : i32) => x + y;   // non-capturing
    let r : i32 = add(2, 3);                 // 5
    return r - 5;
}
```

A lambda that reads an enclosing binding **captures it by value**. The
capture is restricted: a by-value scalar, or a `Shared<T>` handle (co-owned
into the closure's environment, so its refcount is balanced like any other
alias).

```axle
fn makeAdder(n : i32) : (i32) => i32 {
    return (x : i32) => x + n;      // captures `n` by value
}
```

Everything else is refused, each with its own code:

| Rejected shape | Error |
|---|---|
| A parameter with no type and no context to infer it from | E0730 |
| Capturing an owning / non-scalar value | E0731 |
| Writing to a captured binding — the capture is a copy, so the write would not be visible outside | E0733 |
| A capturing closure flowing into `spawn`, or held live across `await` | E0734 |
| A lambda referencing `self`, or a nested capturing lambda | E0700 |
| `async (params) => body` | Parse error — `async` must be followed by `{` (see below) |

## Exceptions

Axle's error handling is **checked, without the ceremony**. A
function that can fail declares what it fails with **in its return
type** — the failure is part of the signature, as visible as the success
type — and the compiler proves at every call site that each possible
failure is handled or re-declared onward. Nothing fails silently, and a
function that *can't* fail carries no error clause at all.

Why put the error set in the return type instead of a separate `throws`
list? Because a fallible function returns one of two things — a value or
an error — and the type should say so. `: i32 ! ArithmeticException`
reads as a sum: "an `i32`, **or** an `ArithmeticException`". The `!` is
the seam between them.

```axle
fn divide(a : i32, b : i32) : i32 ! ArithmeticException {
    if (b == 0) {
        throw ArithmeticException("division by zero");
    }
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

Once a call *can* fail, the compiler forces you to say what happens to
that failure. There are exactly three ways to discharge it:

| Way | Written as | Meaning |
|---|---|---|
| **Handle inline** | `divide(a, b) catch e { … }` | Run a recovery block right at the call |
| **Propagate** | `divide(a, b);` | Re-throw to the caller — the `!` set of *this* fn must already list the error, and the call site carries no marker |
| **Handle in a block** | `try { … } catch e : T { … }` | A `try` covering several fallible calls, one clause per error type |

Any failure a function doesn't list in its `!` set must be caught — the
compiler enforces it statically (**E0005**), and that holds for **every**
family (`RuntimeException` and `Error` included): there is no unchecked
exemption. There is no `panic` keyword; for a bug you never want to
surface, hard-abort with `std::ffi::panic::panicMsg`.

Checked failure is not just for functions *you* mark — stdlib operations
throw too, and the same rule applies. `ArrayList.removeAt` raises a
**checked** `IndexOutOfBoundsException` when the index is out of range, and
ignoring it is the same E0005. A `try` statement discharges it, and costs
nothing on the path that does not throw. Where the call's *value* is what
you want, the inline `expr catch e { … }` form folds the handler into the
expression instead. Note the **trailing `;`**, since the whole thing is one
statement. Its handler must end on a value statement of the guarded type (`value;`) or leave with `return` / `throw`. A handler that
falls through with nothing to produce is refused (**E0001**):

```axle
use std::collections::ArrayList;

fn main() : i32 {
    let xs : ArrayList<i32> = new ArrayList<i32>();
    xs.add(10);
    try {
        xs.removeAt(5);                              // throws: no element at index 5
    } catch e : IndexOutOfBoundsException {
        println("index out of range");
    }
    let first : i32 = xs.removeAt(0) catch e { return 1; };   // removes 10; recovery may exit the fn
    return first + (xs.get(0) ?? -1);                 // get returns `T | null`, not a throw: 10 + -1
}
```

Note the asymmetry that runs through the collections:

| Operation | Out of range | Why |
|---|---|---|
| `get(i)` — fallible read | Returns `null` (`T \| null`), unwrapped with `??` | The read has an obvious "no value" answer |
| `set(i, v)` — write | Returns `false` and writes nothing | A boolean answer, not an exception |
| `removeAt(i)` — fallible removal | Throws `IndexOutOfBoundsException` (checked) | There is no value to return, so it signals failure as an exception |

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
    if (path.isEmpty()) {
        throw NotFound(path);
    }
    return 0;
}
```

A `catch e : Base` clause matches `Base` and every subclass, a
clause can union several types with `|`, and an optional `finally`
block runs on every exit path — normal, caught, rethrown, or an
early `return`:

```axle
fn risky() : void ! FileNotFoundException, IOException, ParseException { }
fn recover() : void { }
fn cleanup() : void { }

fn main() : i32 {
    try {
        risky();
    } catch e : FileNotFoundException {
        recover();
    } catch e : IOException | ParseException {   // bound as the common base
        println(e.message);
    } finally {
        cleanup();                               // always runs
    }
    return 0;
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

`defer` registers a statement to run when the **enclosing block**
exits — through a return, an uncaught throw, a `break` / `continue`
leaving it, or fall-through at its end. At the top level of a function
body that is function exit. Multiple defers fire in LIFO order, and in
that same order relative to the compiler's own cleanup: a `defer`
written under a declaration runs before that binding is destroyed, so
the object it names is still whole.

A `defer` written inside a nested block (`if`, `for`, `{ … }`) runs at
the end of that block, where what it names is still in scope.
Conditional cleanup needs an explicit `if` around the resource
acquisition, not around the `defer` itself.

`try (a : T = init; …) { body }` is the same cleanup in one line. Each
resource is closed with `close()` at every exit of the block, in reverse
declaration order — on the normal path and on an uncaught throw — so a
manually paired `let` + `defer` and the with-resources form lower to the
same thing. The resource's type must declare `close()`.

For a type that declares `Closeable`, the compiler holds the program to this:
the resource must be closed on **every** path that ends its life (each `return`,
each `break` / `continue` leaving its block, the end of its block), or the
function is refused with `E0511`. A hand-written `close()` that only one branch
reaches does not count; the two forms above close at every exit.

A `catch` / `finally` tail may follow, as on a bare `try`. The resources
close **before** the `catch` runs and before the `finally`:

```axle
try (f : BufferedReader = open(p)) {
    readAll(f);
} catch e : IOException {
    report(e);
}
```

## Concurrency

Axle backs one handle type, `Future<T>`, with two execution surfaces, plus
a platform thread for the case that wants a core of its own. The two surfaces
are distinguished by **what carries the suspended work**, not by
threads versus coroutines.

```text
            Future<T>   ┌── spawn f(args)  → a task: a stack from the pool,
                        │                    or a state machine if the body needs no stack
                        └── async fn f()   → a state machine on the heap
                                             (async world, driven by the loop)

            Thread      ── a real platform thread, one per call
```

### The task world — a task you spawn

```axle
fn heavyWork(x : i32) : i32 { return x * 2; }
fn quickWork() : i32 { return 1; }

fn main() : i32 {
    // A stack, handed to the pool.
    let t : Future<i32> = spawn heavyWork(42);
    let other : i32 = quickWork();
    // A non-consuming peek.
    if (t.isAlive()) {
        println("still running");
    }
    // Waits for the end, takes the result.
    let result : i32 = await t;
    return result + other;
}
```

`spawn f(args)` takes a **function call** — never a block — and starts a
task. The compiler picks how the task runs: on a stack of its own, switched
into by hand, or as a small state machine when the body waits only where the
compiler can cut it. The source is the same in both cases.

It returns a `Future<T>`, consumed once with `await`, which waits for the task
to end and hands back its result. `.isAlive()` peeks without consuming
— and without advancing anything: it answers `true` while the task is still
owed a result. A `spawn` is filed on a carrier of the pool: the spawning
carrier, or a peer, another OS thread of the pool the first spawn boots. A peer
that takes it runs the task at the same instant as the frame that spawned it.
That holds from a plain frame and from inside a task alike: the pool is sized
to the machine, and a task that spawns publishes its children to it. A task
yields to the other tasks of its carrier at an `await` and at any wait the
runtime owns — a channel, a lock, a latch, a `Thread.join`, `sleep`, a blocking
socket call.

### The async world — a state machine the loop drives

```axle
async fn partA(x : i32) : i32 {
    await Async::sleep(1);           // a leaf suspension point
    return x * 10;
}

async fn fetch(x : i32) : i32 {
    let r : i32 = await partA(x);    // suspends until partA resolves
    return r + 1;
}

fn main() : i32 {
    let f : Future<i32> = fetch(1);  // runs up to its first wait
    return await f;                  // pumps the machine → 11
}
```

Calling an `async fn` runs its body up to the first wait and returns a
`Future<T>`. `await` drives the cooperative event loop until that machine
resolves. Nothing is blocked while it waits — the loop is free
to advance every other pending coroutine.

A timer is a `Future<void>` too. `spawn sleep(ms)` settles after the delay, and
it runs no body, so it needs neither a stack nor a state machine. `await` it
where the timer is needed, or give it a deadline with `await t.timeout(ms)`.

[How a coroutine works](../concurrency/coroutines.md) explains the state machine,
and [Futures and `await`](../concurrency/futures.md) covers the handle and its
verbs.

### Reading the verb

One verb consumes a `Future<T>` — `await` — and the backing that answers it is
a property of the handle, never a choice the consuming site makes: sema
stamps no choice on the `await`, codegen emits one call, and the runtime
reads the handle's own entry. A `Thread` is the third handle, and the one
whose verb blocks:

| Handle | Mint | Consume | Also | Carried by |
|---|---|---|---|---|
| `Future<T>` | `spawn f(args)` | `await t` | `t.isAlive()` — non-driving peek · `await t.timeout(ms)` — bounded wait, returns `T` | A stack from the pool, or a state machine when the body needs no stack |
| `Future<T>` | call an `async fn` | `await t` | `t.isAlive()` · `await t.timeout(ms)` | A saved state machine on the heap |
| `Thread` | `Thread::run(f, args…)`, or `Thread::create(f, args…)` then `t.run()` | `t.join()` | `t.isAlive()` | A real platform thread |

`await t.timeout(ms)` waits for the handle with a deadline and returns the
value, throwing `TimeoutException` on expiry. `.timeout(ms)` bounds the wait
and `await` waits, so the call is written as the operand of an `await`: without
it the call is refused (**E0728**). On expiry a coroutine
is cancelled, while a `spawn`ed task runs on to its end with nobody waiting
for its value.

The wrong verb is a compile error in both directions: `.join()` on a
`Future<T>` and `await` on a `Thread` are both **E0719**.

`Thread` lives in `std::concurrent`, so a file that names it needs
`use std::concurrent::Thread;` — the statics `Thread::run` and
`Thread::create` are members of the class, not prelude words. The two surfaces
differ in how readily each gives the thread back: a coroutine suspends at every
`await`, so thousands share one loop, while a stackful task yields at an
`await` or a runtime-owned wait, so a spawned function that makes neither runs
to completion with the carrier to itself. A `spawn` reaches a core beyond the
frame it came from, because a peer carrier of the pool may run it beside the
frame that spawned it, and the pool is sized from the machine. A `Thread` buys a platform
thread, and a core, per call, which is why it is proportionate to that one job
rather than a third task world. See
[Tasks and async](../concurrency/tasks-and-async.md) for which surface a given
problem wants, and what a `spawn` actually costs.

The synchronisation primitives (`ReentrantLock`, `AtomicI32`,
`BoundedChannel`, …) live in `std::concurrent` — see
[Concurrency primitives](../concurrency/concurrency-primitives.md) for the
surface, and the [async restrictions](../concurrency/tasks-and-async.md#restrictions)
that apply inside an `async fn` body.

## Modules and imports

`use` imports a single **symbol** (bare name), several symbols from one
module in **braces**, or binds a whole **module** as a namespace:

```axle
use std::collections::ArrayList;                  // one symbol — bare `ArrayList`
use std::io::{FileInputStream, FileOutputStream}; // several from one module
use std::text;                                    // whole module — qualified access

fn main() : i32 {
    let s : string = text::f64ToString(2.0);      // module::name
    println(s);
    return 0;
}
```

> **Note** — a module-qualified name like `text::f64ToString` reaches a
> free function the module exports. A `static fn` on a class is reached
> through the class instead: `Account::open("alice")`, not
> `account::open` (see [Operators — `::`](#operators)). Numeric work
> splits the same way: the per-value operations are **methods** on the
> primitive (`x.sqrt()`, `x.abs()`), while the constants and the
> two-argument functions are free functions in `std::numeric::math`
> (`math::pi()`, `math::atan2(y, x)`).

Which form to reach for is a two-line rule:

| You want… | Import | Then call |
|---|---|---|
| a **type** (class / trait / exception) | the name — `use std::collections::ArrayList;` | `new ArrayList<i32>()` |
| a module's **free functions** | the module — `use std::text;` | `text::f64ToString(x)` |

Prefer importing the **module** when you want its free functions —
`use std::text;` then `text::f64ToString(x)`. One `use` line then covers
every function the module exports, and each call carries the `module::`
prefix that says where it came from. Importing a single function by name
(`use std::text::f64ToString;`, then a bare `f64ToString(x)`) is also
accepted, and is the natural form when a file reaches for exactly one.
Importing a **type** by its bare name is the opposite default
(`use std::collections::ArrayList;`) — a type is used unqualified
(`new ArrayList<i32>()`), so its own name is enough to place it.

**Short module spellings.** A stdlib module answers to its last segment
when that segment is unique in the library: `use std::math;` is the same
module as `use std::numeric::math;`, and `use std::sys::process;` names
`std/sys/process`. A short spelling that matches more than one module is
**E0014** (undefined name) rather than a guess — write the full path in
that case.

User modules follow the same pattern with the `crate::` root
(`use crate::config::SCREEN_W;` → `<src>/config.axle`) — see
[Projects and dependencies](../getting-started/projects.md).

An imported **function** can be renamed with `as`
(`use std::sys::exit as quit;` — then call `quit(0)`).

## FFI

For talking to libc / OS APIs that the stdlib doesn't already
wrap:

```axle
@link(symbol = "write")
extern "C" fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;

fn writeRaw(fd : i32, buf : ptr<i8>, n : i64) : i64 {
    unsafe {
        return libc_write(fd, buf, n);
    }
}
```

The building blocks — `extern "C" fn`, `@link(symbol = …)`, `ptr<T>` / `ptr`,
`extern "C" struct` with `sizeof`/`offsetof`, thin function pointers for
callbacks, and `unsafe { }` — are covered in the dedicated
[FFI page](../interop/ffi.md). `static fn` (class method with no `self`
receiver) is the recommended home for FFI wrappers that conceptually belong
to a class.

The **same marker with a body** goes the other way — this program defines the
symbol and a C caller calls in, with `--emit=header` writing the `.h`. That
direction is [Exporting to C](../interop/exporting.md).

## Performance hints

Two annotations attach to loops:

```axle
fn mix(state : i32, v : i32) : i32 { return state ^ v; }

fn main() : i32 {
    let n : i32 = 64;
    let count : i32 = 64;
    let a : i32[] = new i32[n];
    let b : i32[] = new i32[n];
    var out : i32[] = new i32[n];
    let xs : i32[] = new i32[count];
    let table : i32[] = new i32[n];
    var state : i32 = 0;
    var accum : i32 = 0;

    @vectorize
    for (i of 0..n) { out[i] = a[i] + b[i]; }

    @vectorize(width: 4)
    for (i of 0..n) { out[i] = a[i] * b[i]; }

    @vectorize(disable)
    for (i of 0..n) { state = mix(state, table[i]); }

    @unroll(4)
    for (i of 0..count) { accum = accum + xs[i]; }
    return accum + state;
}
```

| Annotation | Effect |
|---|---|
| `@vectorize` | Ask for vectorisation of the loop that follows |
| `@vectorize(width: N)` | Pin the lane width |
| `@vectorize(disable)` | Keep the loop scalar |
| `@unroll(N)` | Pin the unroll factor |

See [SIMD and auto-vectorisation](../vectorisation/simd.md) for what each one
maps to and how target-feature detection caps the permitted
widths.

## Limits / Uncabled

What the surface does not offer, or offers only in part. The rule each row
states is enforced at compile time unless marked otherwise.

| Feature | State | Detail / workaround |
|---|---|---|
| `for … of` over a string | Refused (**E0517**) | Index over a range: `for (i of 0..s.length) { … }` |
| `for … of` over a `T \| null` | Refused (**E0517**) | Narrow the value first |
| `for ([a, b] of range\|array)` | Refused (**E0754**) | Bind one name per pass, then `let (a, b) = pair;`, or iterate a class declaring `hasNext()` / `next() : (A, B)` |
| A nested `class` / `struct` / `enum` / `trait` / `type`, or a `let` / `use` in statement position | Refused (**E0705**) | Declare type-level items at file or class scope; give the statement its own block |
| Glob import (`use std::collections::*;`) | Does not parse | List every name explicitly |
| `Name { field: … }` pattern on a value-type `struct` | Refused (**E0776**) | Read the fields directly (`if (p.x == 0)`). The class form is supported; see [Pattern matching](./pattern-matching.md#limits--uncabled) |
| `@derive` on a generic class | Unsupported | Write the members by hand |
| `@derive` on an `exception` | Refused | An exception declares no trait |
| `@derive(Ord, ToString, Clone)` on a `struct` or `enum` | Refused | `@derive(Eq, Hashable)` are the traits a struct or enum derives |
| A `struct` default that is not a constant | Refused (**E0760**) | Use a literal, operators over literals, or a `::` path |
| A class field of a reference type left unassigned on a completing path | Refused (**E0740**) | Assign it in every branch of the constructor. `T \| null`, numbers and booleans are exempt |
| Implicit float → integer conversion | Refused | Name the rounding: `as` (toward zero, saturating), `round()`, `floorToInt()`, `ceilToInt()` |
| `==` on a struct, an enum with a payload or a class without `equals` | Refused (**E0761**) | `@derive(Eq)` on the type, or `===` for identity |
| `==` on a tuple, `T[N]`, SIMD vector or function value | Refused (**E0761**) | Compare the parts |
| `async { … }` block at expression position | Not implemented (**E0701**) | Write an `async fn` and call it instead |
| `async (params) => body` | Parse error | An `async` lambda does not exist; write an `async fn` |
| Lambda that captures `self`, or a lambda nested in a capturing lambda | Not implemented (**E0700**) | Pass the value as a parameter |
| Nested `class` / `struct` / `trait` inside a function body | Not implemented (**E0705**) | Declare the type at file scope; only a nested `fn` is lifted |
| A static field or a `const` whose initialiser is not a constant expression (a call, a `var`, a cycle) | Refused (**E0720**) | Use literals, operators and other constants |
| `feature = …` inside `@target` | Refused (**E0757**) | Gate a whole file through a `[port]` in `axle.toml`; see [Projects and dependencies](../getting-started/projects.md) |
| `use std::a::b::name` where nothing under the path exports `name` | Refused (**E0756**) | Check the path; the whole path is resolved |
| `Thread` without an import | Refused (undefined type) | `use std::concurrent::Thread;` — it is not a prelude word |
| A short module spelling that matches two modules | Refused (**E0014**) | Write the full module path |
| `Future` consumed with `.join()`, or `Thread` with `await` | Refused (**E0719**) | Use `await` on a `Future<T>`; `.join()` on a `Thread` |
| `t.timeout(ms)` without an `await` | Refused (**E0728**) | Write `await t.timeout(ms)` |

---

That's the surface. The chapters below take each piece further:

## See also

- [Pattern matching](./pattern-matching.md) — `match` and every pattern
  kind in depth, with the exhaustiveness rule.
- [Enums](./enums.md) — variants, backing types, payloads, methods, and
  trait implementation.
- [Generics and traits](./generics-and-traits.md) — generic classes,
  bounds, `match type T`, and `@derive`.
- [Conventions](./conventions.md) — idiomatic Axle: naming, file
  layout, when to reach for which ownership mode.
- [Memory model](../memory/memory.md) — what `new T(...)` actually does,
  the four storage tiers, and `defer`.
- [`Shared<T>` reference counting](../memory/shared.md) — the one opt-in
  memory model and its lifecycle rules.
- [SIMD and auto-vectorisation](../vectorisation/simd.md) — vector types,
  `@vectorize`, `@unroll`.
- [FFI — calling C from Axle](../interop/ffi.md) — `extern "C" fn`,
  `@link(symbol = …)`, `ptr<T>`, `unsafe { … }`.
- [Annotations reference](../vectorisation/annotations.md) — every `@…` form.
- [Reading compiler errors](../errors/errors.md) — the diagnostic format
  and error-code catalogue.
- [Recipes](../recipes/README.md) — patterns by task.
- [Compiler internals](../internals/README.md) — what the compiler
  does behind the scenes.
- [Concept index](./concept-index.md) — every concept on one
  page.
