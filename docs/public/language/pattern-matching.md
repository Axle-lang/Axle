---
title: "Pattern matching"
description: "Axle's match in depth: every pattern kind — literals, bindings, ranges, or-patterns, class destructuring, enum payloads and null — the guard clause, and the exhaustiveness rule the compiler enforces."
tags: ["match", "pattern", "destructuring", "guards", "exhaustiveness", "control-flow"]
---

# Pattern matching

`match` chooses one arm by testing a value — the **scrutinee** — against a
list of **patterns**, top to bottom, and runs the first arm that fits. It
is the single construct that unifies three jobs other languages split
apart: a multi-way branch (like `switch`), a value test, and
**destructuring** (pulling a class or enum apart into its parts and
binding them to names in one step).

This page covers:

- the shape of a `match` — arms, guards, statement vs expression position;
- every pattern kind (wildcard, literal, binding, const, range,
  or-pattern, class destructuring, enum variant, `null`);
- the exhaustiveness rule the compiler enforces, and what makes an arm
  total.

The [tour](./tour.md#control-flow) introduces `match` in a paragraph; this
page is the complete reference.

Two properties make it more than a `switch`:

- **`match` is an expression.** Its chosen arm produces a value, so a
  `match` can be returned, bound to a `let`, or passed as an argument
  directly — no accumulator variable, no fall-through.
- **`match` is checked for exhaustiveness.** For the types the compiler
  can reason about completely, a missing case is a *compile* error, not a
  value that silently slips through at runtime.

## Anatomy of a `match`

```text
match scrutinee {
    pattern           => arm_body,
    pattern if guard  => arm_body,
    _                 => arm_body,
}
```

```text
   match x {                 ← scrutinee: any expression
       0      => "zero",     ← arm: pattern, then `=>`, then body
       n if n > 0 => "pos",  ← guarded arm: pattern, `if`, condition
       _      => "neg",      ← wildcard arm
   }
```

- The **scrutinee** is the value being examined — any expression.
- Each line is an **arm**: a `pattern`, an optional `if guard`, the arrow
  `=>`, and the **arm body**.
- The arm arrow is **`=>`** everywhere in Axle (`match`, a trait `impl
  Self` table, a lambda). It is never `->`.
- Arms are tried **top to bottom**; the first whose pattern (and guard, if
  any) matches wins, and no later arm runs.

The arm body is an **expression** whose value becomes the value of the
whole `match`:

```axle
fn classify(x : i32) : string {
    return match x {
        0      => "zero",
        1..=9  => "small",
        _      => "large",
    };
}
```

When you use `match` in **statement position** — for its side effects, not
its value — an arm may instead be a `{ block }` of statements:

```axle
fn main() : i32 {
    let x : i32 = 2;
    match x {
        1 => { println("one"); }
        2 => { println("two"); }
        _ => { println("other"); }
    }
    return 0;
}
```

> **Note** — a `{ block }` arm runs statements for their effect; it does
> not *yield* a value the way a Rust block does. In expression position —
> where the `match` produces a value — write an **expression** arm
> (`2 => "even"`), not a block.

## The pattern kinds

Every pattern below is a real, compilable form. They combine freely: a
class pattern can nest a range, an or-pattern can hold a mix of literals
and ranges, any arm can carry a guard.

| Kind | Example | Matches | Irrefutable? |
|---|---|---|---|
| Wildcard | `_` | Anything, binds nothing | Yes |
| Literal | `200`, `true`, `"start"`, `'a'`, `null` | One value, by equality | No |
| Binding | `n` | Anything, binds it to `n` | Yes |
| Const | `SPACE` (a file `const`) | Equal to the constant | No |
| Range | `0..10`, `'a'..='z'` | A span of integers or code points | No |
| Or | `1 \| 3 \| 5` | Any listed alternative | If one branch is |
| Class | `Point { x: 0 }` | A class whose listed fields match | Only if every listed field binds |
| Enum variant | `Shape::Rect(w, h)` | One variant, binding its payload | If every variant is covered |

### Wildcard — `_`

`_` matches any value and binds nothing. It is the catch-all, and by
convention the last arm:

```axle
fn classify(x : i32) : string {
    return match x {
        0 => "none",
        1 => "one",
        _ => "many",       // everything else
    };
}
```

### Literal patterns

An integer or boolean literal matches by equality:

```axle
fn status(code : i32) : string {
    return match code {
        200 => "ok",           // arm bodies may be any type — here strings
        404 => "not found",
        _   => "other",
    };
}

fn bit(flag : bool) : i32 {
    return match flag {        // bool needs no `_` — see Exhaustiveness
        true  => 1,
        false => 0,
    };
}
```

A `string` or `char` scrutinee matches literals of its own kind:

```axle
fn codeOf(command : string) : i32 {
    return match command {
        "start" => 1,
        "stop"  => 2,
        _       => 0,
    };
}

fn kindOf(c : char) : string {
    return match c {
        'a'..='z' => "lower",
        '0'..='9' => "digit",
        _         => "other",
    };
}
```

String arms compare **content**, not addresses — a string built at
runtime matches the literal it equals. `char` is a 32-bit codepoint, so
a `char` range orders by codepoint.

> **Note** — a range's two bounds must be the same kind: `'a'..='z'` or
> `0..=9`, never `'a'..9` (**E0001**). Both spellings lower to a 32-bit integer,
> so a mixed range would compile into a comparison that runs and means nothing.

### Binding patterns

A bare lowercase name binds the scrutinee to a new local, usable in the
arm body. A binding matches **anything**, so it is irrefutable:

```axle
fn triple(x : i32) : i32 {
    return match x {
        0 => 0,
        n => n * 3,        // `n` binds the value; matches every non-zero x
    };
}
```

Because a top-level binding matches everything, it plays the same
exhaustiveness role as `_` — with the difference that it gives the value a
name.

### Const-equality patterns

A name in pattern position usually *binds*. But if the name is a
**file-scope constant** of a comparable type, the pattern becomes an
**equality test** against that constant's value — `SPACE => …` behaves like
`c == SPACE`:

```axle
const SPACE   : i32 = 32;
const TAB     : i32 = 9;
const NEWLINE : i32 = 10;

fn classify(c : i32) : i32 {
    return match c {
        SPACE   => 1,
        TAB     => 2,
        NEWLINE => 3,
        _       => 0,      // still needed — the three constants don't cover i32
    };
}
```

This is what lets you match against named constants instead of scattering
magic numbers through the arms. Three rules decide the meaning of a name in
pattern position:

| The name… | Pattern is |
|---|---|
| Is a file-scope `const` of type integer, `bool`, `char` or `string`, and no local or parameter of that name is in scope | An equality test against the constant |
| Is a file-scope `const` but a local or parameter of the same name is in scope | A fresh binding (the local shadows the constant) |
| Is not a constant at all | A fresh binding |

A `const` of type `f64` (or of a class type) in pattern position is **not**
compared: the name binds, so the arm is irrefutable. Compare floats with an
`if` chain instead (see [Limits](#limits--uncabled)).

### Range patterns

A range pattern matches a span of integers or `char` codepoints. Both range
forms from the [operators](./tour.md#operators) carry over:

| Pattern | Matches |
|---|---|
| `lo..hi` | `lo` up to **but not including** `hi` (exclusive) |
| `lo..=hi` | `lo` up to **and including** `hi` (inclusive) |

```axle
fn size(n : i32) : string {
    return match n {
        0..10   => "small",     // 0..=9
        10..=99 => "medium",    // up to 99 inclusive; 100 falls through
        _       => "large",
    };
}
```

A bound is an integer or `char` literal (negated if needed) or a name, so a range
pattern can be keyed on locals:

```axle
fn inBand(value : i32, lo : i32, hi : i32) : i32 {
    return match value {
        lo..=hi => 1,          // matches when lo <= value <= hi
        _       => 0,
    };
}
```

### Or-patterns — `A | B | C`

An **or-pattern** lets one arm cover several alternatives. The arm fires
when *any* alternative matches. Alternatives may mix literals and ranges:

```axle
fn classify(n : i32) : i32 {
    return match n {
        1 | 3 | 5        => 1,     // three literals
        2 | 4 | 6        => 2,
        0 | 7..=9 | 100  => 3,     // literal + range + literal in one arm
        _                => 4,
    };
}
```

**Restriction — an or-pattern may not bind a value on any branch.** The
compiler rejects `Some(x) | None` (**E0001**), because the `None` branch would
leave `x` uninitialised. Match the tag alone (`Some(_) | None`) or split the
binding into its own arm.

### Class destructuring

A `Class { field: pattern, … }` pattern tests a **class** scrutinee field
by field. Each listed field is read and matched against its sub-pattern;
**unlisted fields are implicit wildcards**. A field's sub-pattern can be a
literal (test), a binding (capture), or a nested class pattern.

A destructuring pattern reads the named fields through the field's own
visibility. A field reached from outside its declaring class needs a
marker — `pub`, or one of the narrower rungs — exactly as a field read in
an expression does:

```axle
class Point {
    pub x : i32;
    pub y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

fn describe(p : Point) : i32 {
    return match p {
        Point { x: 0, y: 0 } => 1,       // both fields tested
        Point { x: 0 }       => 2,        // y unlisted → any y
        Point { x: xv }      => xv * 10,  // binds x, ignores y — irrefutable
    };
}
```

Patterns nest to any depth — an outer field can itself be a class pattern,
and a deep binding captures the innermost value:

```axle
class Inner {
    pub value : i32;
    constructor(v : i32) { self.value = v; }
}

class Outer {
    pub inner : Inner;
    constructor(own i : Inner) { self.inner = i; }
}

fn dig(o : Outer) : i32 {
    return match o {
        Outer { inner: Inner { value: v } } => v,   // v = the innermost i32
        _                                   => 0,   // a nested pattern is refutable
    };
}
```

> **Note** — this pattern shape is for `class`, whose scrutinee is a
> pointer. A value-type `struct` scrutinee is refused (**E0776**); read its
> fields directly (`if (p.x == 0)`). See [Limits](#limits--uncabled).

### Enum variant patterns

An enum scrutinee matches by variant, and a payload-carrying variant
**destructures its payload** into bindings in the same step:

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

fn area(s : Shape) : i32 {
    return match s {
        Shape::Circle(r)  => r * r * 3,
        Shape::Rect(w, h) => w * h,      // binds both payload fields
        Shape::Empty      => 0,
    };
}
```

A variant may be named **bare** — `Circle(r)` or `Empty` without the
`Shape::` prefix — and it still resolves against the scrutinee's enum as
that variant, not as a fresh binding. Enums have their own chapter — see
[Enums](./enums.md) for construction, payloads, and methods.

### The `null` pattern

`null` in pattern position matches the null case of a nullable
(`T | null`) scrutinee. The scrutinee's type **must** be nullable — a
non-null binding can never equal `null`, so the compiler rejects the
pattern on a non-nullable type (**E0001**):

```axle
class Box { pub value : i32, constructor(v : i32) { self.value = v; } }

fn unwrap(b : Box | null) : i32 {
    return match b {
        null             => -1,
        Box { value: v } => v,     // refutable here — see Exhaustiveness
        _                => 0,
    };
}
```

## Guards — `pattern if condition`

A **guard** adds a boolean side-condition to an arm: the arm fires only
when the pattern matches **and** the guard is `true`. If the guard is
`false`, matching continues to the next arm. Guards let one binding drive
several outcomes:

```axle
fn sign(n : i32) : i32 {
    return match n {
        x if x < 0 => 0 - 1,     // any negative
        0          => 0,
        _          => 1,          // the remaining positives
    };
}
```

A guard can read the bindings the pattern introduced, which is what makes
`x if x < 0` work — `x` is bound first, then tested. A guard must be a
`bool` (**E0001** otherwise).

> **Guards do not count toward exhaustiveness.** The compiler can't prove a
> runtime condition covers every value, so a `match` whose only non-`_`
> arms are guarded still needs an irrefutable arm. `match n { x if x > 0
> => 1, x if x <= 0 => 2 }` is rejected as non-exhaustive even though the
> two guards *look* total — add a `_` or a bare binding.

## Exhaustiveness — the rule

A `match` must be **exhaustive**: for every possible scrutinee value, some
arm must match. A `match` that can fall through every arm is rejected at
compile time with **E0001** ("match on `T` is not exhaustive"). This is the
guarantee that a new enum variant, or a forgotten case, becomes a build
error instead of a silent gap.

An arm is **irrefutable** when it matches every value of the scrutinee's
type. A `match` is exhaustive when it *either* contains an irrefutable
arm, *or* the compiler can prove the arms cover the type:

| Scrutinee | Proved exhaustive when… | Otherwise |
|---|---|---|
| `bool` | Both `true` and `false` appear (unguarded) | Needs an irrefutable arm |
| `enum` | Every variant appears (unguarded) | Needs an irrefutable arm |
| `i32`, `char`, `string`, class, `T \| null`, … | An irrefutable arm is present | Needs an irrefutable arm |

An arm is irrefutable in exactly these shapes:

| Arm | Irrefutable when… |
|---|---|
| `_` (wildcard) | Always |
| A bare binding (`other => …`) | Always |
| An or-pattern (`A \| B`) | Any branch is irrefutable — `1 \| _` is total |
| A class pattern (`Point { x: xv }`) | **Every listed field** binds or ignores its value, **and** the scrutinee is not nullable |

A **guard** takes an arm out of this count: the compiler cannot prove a
runtime condition covers anything, so a guarded arm never contributes to
exhaustiveness (see [Guards](#guards--pattern-if-condition)).

Two consequences that surprise people:

- **`Point { x: xv }` is total on a non-nullable `Point`.** Every listed
  field binds, and an unlisted field is an implicit wildcard, so the arm
  matches every `Point`. The earlier example's third arm therefore needs no
  `_`.
- **The same arm is refutable on `Point | null`**, because `null` is a
  value of the scrutinee's type and the pattern can miss it. Nested
  patterns are refutable for the same reason: `Outer { inner: Inner { … } }`
  carries an inner pattern the compiler does not descend into, so a `_`
  stays required.

```axle
enum Direction { North, East, South, West }

class Point {
    pub x : i32;
    pub y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

fn main() : i32 {
    let ready : bool = true;
    let dir : Direction = Direction::North;
    let x : i32 = 7;
    let p : Point = new Point(0, 1);

    // bool: exhaustive with no `_`
    match ready { true => 1, false => 0 }

    // enum: exhaustive with no `_` when all variants are named
    match dir { North => 0, East => 1, South => 2, West => 3 }

    // i32: a bare binding is irrefutable → exhaustive
    match x { 0 => 0, n => n * 3 }

    // class: a literal test is refutable, so a `_` is required …
    match p { Point { x: 0 } => 1, _ => 0 }

    // … while a pattern that binds every listed field is total on its own
    match p { Point { x: a, y: b } => a + b }

    return 0;
}
```

## When to reach for `match`

`match` and `if / else if` overlap, but each reads better for a different
shape:

| Reach for `match` when… | Reach for `if` when… |
|---|---|
| Branching on a **closed set** (an enum, a fixed set of codes) | Testing an **open** boolean condition |
| You want **destructuring** in the same step | There is nothing to pull apart |
| **Exhaustiveness** should be enforced | The cases are not meant to be total |
| The branch **produces a value** to bind or return | You branch for side effects only |

An enum plus an exhaustive `match` is the idiomatic way to model a closed
set of states: add a variant, and every `match` that forgot to handle it
fails to compile — the compiler becomes your checklist.

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| Float literal in pattern position (`1.5 => …`) | Not parsed: `1.5 =>` is a syntax error (*Expected pattern*) | Compare floats with an `if` chain, where the tolerance is written down |
| `const` of type `f64` (or a class type) in pattern position | Binds instead of comparing (the arm is irrefutable) | Compare with an `if`, or use an integer or `char` constant |
| `Name { field: … }` on a value-type `struct` | Refused (**E0776**) | Read the fields directly: `if (p.x == 0)`. An empty pattern `Vec2 {}` is accepted and reads nothing |
| Class pattern reading a computed property | Not supported | Only stored fields can be listed; a computed property has no slot for the pattern to load |
| Destructured field without its visibility marker | Refused (**E0004**) | Give the field a marker, as for an ordinary field read |
| Nested class pattern counted as irrefutable | Not counted (the compiler does not descend into it) | Keep a `_` arm. The miss is in the safe direction: an extra arm, never a fall-through |
| Guard counted toward exhaustiveness | Not counted | Add a `_` or a bare binding |

## See also

- [Enums](./enums.md) — the value type `match` most often destructures.
- [Language tour → Control flow](./tour.md#control-flow) — `match` in the
  context of the other control constructs.
- [Generics and traits → `match type T`](./generics-and-traits.md#match-type-t--compile-time-type-switch)
  — the compile-time counterpart that switches on a *type*, not a value.
- [Reading compiler errors](../errors/errors.md) — the E0001
  non-exhaustive diagnostic.
- [Concept index](./concept-index.md) — every keyword on one page.
