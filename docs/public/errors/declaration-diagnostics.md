---
title: "Declaration and trait diagnostics"
description: "The compiler errors a declaration earns: a name used twice, an inheritance cycle, a misplaced annotation, an impl block that does not fit its trait, and the constructs Axle refuses."
tags: ["errors", "diagnostics", "classes", "traits", "annotations"]
---

# Declaration and trait diagnostics

**What.** The errors raised while a declaration is read: names, inheritance, annotations, `impl` blocks and the trait contract they must meet. Each entry gives the shape that triggers it and the fix.

**Why.** These errors are about what a declaration says, not about when it runs. Reading the code of one error and its fix does not need the memory or task model, so they are kept apart from [Task, ownership and copy diagnostics](./task-and-memory-diagnostics.md).

**How.** Look up the code from the message. Each heading below is that code, and the table of [code ranges](./errors.md#code-ranges) says which family a code belongs to.

## E0010 — used before it's initialised

A local read before it has been assigned on **every** path that
reaches the read:

```axle
fn pick(flag : bool) : i32 {
    var x : i32;    // declared, not yet assigned
    if (flag) {
        x = 7;          // only the `flag == true` path assigns it
    }
    return x;           // ✗ E0010 — the fall-through path never set `x`
}
```

**Fix:** assign on every path — give `x` an initialiser at the
`let`, or add an `else` (or a default) so each branch sets it
before the read. An exhaustive `match` whose every arm assigns the
local counts as assigning it. After a loop, the local is assigned
when every way out assigned it: the failing test, when the loop has
one, and each `break`. A `continue` is a way into a `for` update, so
the update reads only what every `continue` and the body's end both
assigned.

## E0003 — a name already used

A declaration reuses a name already taken in the same scope — this
includes a global that clashes with a function, or two globals of
the same name:

```axle
let total : i32 = 0;
let total : i32 = 1;   // ✗ E0003 — `total` is already declared
```

A top-level or nested `fn` under a name the compiler resolves ahead of
every user function is refused with the same code — the prelude's names,
the intrinsics `getUnchecked` / `setUnchecked` and the word accesses
(`getU32BE`, …), and the SIMD constructors
(`f32x8`, …) — because a call would never reach it:

```axle
fn getUnchecked(x : i32) : i32 { return x; }   // ✗ E0003 — reserved name
```

A subclass may declare a field of its base again, to give it another default.
It is the same field, so it keeps the type the base gave it:

```axle
class Base { pub size : i64 = 1; Base() {} }
class Named extends Base {
    pub size : string = "one";   // ✗ E0003 — `Base` declares `size` as an `i64`
    Named() { super(); }
}
```

**Fix:** rename one of them. Each top-level name (global, function,
type) must be unique across the file's namespaces.

## E0001 — a `class` may not extend `Exception`

A throwable type is declared with the `exception` keyword, not by
subclassing `Exception` from a plain `class`:

```axle
class MyError extends Exception { }   // ✗ E0001
```

**Fix:** declare it as an exception type instead — it implicitly
derives `Exception` and inherits `message`:

```axle
exception MyError {
    MyError(message : string) {
        super(message);
    }
}
```

## E0032 — an inheritance cycle

A class's base chain loops back to itself:

```axle
class A extends B { }
class B extends A { }   // ✗ E0032 — A → B → A is a cycle
```

**Fix:** break the loop — a class hierarchy must be a tree. One of
the two classes should extend a real base (or nothing).

## E0027 — `.` used for a static member

Static members — a `static fn`, an enum variant, a module name —
are reached with `::`, not `.`:

```axle
class Temp { static fn boiling() : f64 { return 100.0; } }

fn main() : i32 {
    let b : f64 = Temp.boiling();   // ✗ E0027
    return 0;
}
```

**Fix:** use `::` for the static access:

```axle
class Temp { pub static fn boiling() : f64 { return 100.0; } }

fn main() : i32 {
    let b : f64 = Temp::boiling();  // ✓
    return 0;
}
```

The `.` operator is reserved for **instance** members
(`account.deposit(5)`). The `pub` rides along because a static is a
member like any other: unmarked, it belongs to `Temp` alone and
`Temp::boiling()` would earn `E0004` instead.

## E0518 — a `for … of` range must be over integers

The `for … of` loop steps its induction variable by 1 in an
integer register, so the range bounds must be integers:

```axle
fn main() : i32 {
    for (x of 0.0..2.0) { }   // ✗ E0518 — floating-point range
    return 0;
}
```

**Fix:** iterate an integer range and convert inside the body:

```axle
fn main() : i32 {
    for (i of 0..2) {
        let f : f64 = i;              // i32 → f64 is implicit
        println(f.toString());
    }
    return 0;
}
```

## E0011 — an unrecognised declaration annotation

An `@<name>` on a function, a class, a method, or a field that is not one of
the compiler's fixed set of annotations:

```axle
@floatt(fast)
fn dot(a : f64, b : f64) : f64 {
    return a * b;
}
```

```
✗ E0011 — `@floatt` is not a recognised annotation
  Help: Did you mean `@float`? The recognised annotations are @target,
        @link, @float, @heat, @inline, @layout, @upsert, @derive.
```

A value written as an annotation of its own is refused the same way, and the
suggestion is the annotation that takes it — `@fast` answers
``Did you mean `@float(fast)`?``, `@cold` answers ``Did you mean `@heat(cold)`?``.

The same code covers a value an axis annotation does not have:

```
✗ E0011 — `strcit` is not a value of `@float`
  Help: Did you mean `@float(strict)`? It takes one of `@float(fast)`,
        `@float(strict)`, `@float(contract)`.
```

**Fix:** spell it as one of the recognised names or values, or remove it — an
annotation outside this list is rejected rather than compiled away with
its intent silently unapplied.

## E0012 — an annotation where it does not apply

A recognised annotation on a declaration it does not concern — `@layout` on a
function, `@float` on a class, `@link` on a method, `@target` on a field:

```axle
@layout(packed)
fn size() : i32 {
    return 4;
}
```

```
✗ E0012 — `@layout` does not apply to a function
  Help: `@layout` applies to a class, a struct; move it there, or remove it.
```

Nothing would read the annotation there, so the program would compile as if it
were absent. The [annotations reference](../vectorisation/annotations.md) lists
where each one applies.

An `extern "C" from "…"` block is a site of its own, and it admits `@target`
alone: any other annotation written before the block is refused with
**E0012**. `@link(symbol = …)` names one declaration, so it is never bound to
every member at once; write it on the member it describes:

```axle
@target(os = windows)
extern "C" from "winmm" {
    @link(symbol = "timeBeginPeriod")
    fn beginPeriod(ms : i32) : i32;
}
```

**Fix:** move it onto the kind of declaration it names, or remove it.

## E0780–E0786, E0800 — impl-block diagnostics

An `impl Trait for Type { … }` block is validated at its declaration. One wrong
method or target drops the whole block, and every slot it reserved is written
with an error body.

| Code | Trigger |
|---|---|
| `E0800` | the trait is not declared in this crate (the orphan rule) |
| `E0780` | the trait declares type parameters |
| `E0781` | a method names one the trait does not declare |
| `E0782` | a required method has neither a method in the block nor a default |
| `E0783` | the type is given the trait by two blocks |
| `E0784` | the target is declared in this crate, or is a class, a trait, a nullable, a type parameter or an array of one |
| `E0786` | one method is written twice in one block |

```axle
trait Two {
    fn a(self) : i32;
    fn b(self) : i32;
}

impl Two for i32 {          // ✗ E0782 — `b` is never written
    fn a(self) : i32 { return 1; }
}
```

**Fix:** write every required method, or give it a default in the trait; for
E0784, name the trait in the type's own header (`struct Rect : Two`).

## E0801, E0802 — a method that names its trait

In a class, struct or enum, `fn Shape::v(self)` gives the method `v` of the
trait `Shape` its own body.

| Code | Trigger |
|---|---|
| `E0801` | the type declares no trait `Shape`, or `Shape` declares no `v` |
| `E0802` | two traits the type declares both declare `v`, and one plain `fn v` answers both |

```axle
trait Shape { fn v(self) : i32; }
trait Score { fn v(self) : i32; }

class Board : Shape, Score {   // E0802
    Board() { }
    fn v(self) : i32 { return 1; }
}
```

Write `fn Shape::v(self)` and `fn Score::v(self)`, then call
`Shape::v(board)` or `Score::v(board)`.

## E0803 — a redeclaration that changes the inherited signature

A trait may declare again a method of a trait it extends, to document it in
its own terms. It stays the same contract, so its signature does not change.

```axle
trait Flush { fn flush(self) : i32; }
trait Sink : Flush {
    fn flush(self) : i64;   // E0803: Flush declares flush(self) : i32
}
```

Copy the inherited signature, or drop the redeclaration.

## A construct from another language

A word that belongs to another language is refused **where it begins**, once, with the form Axle uses.
Each of these is a single error on exactly the wrong word, and the rest of the function is still read
normally:

| You wrote | The error points at | Write |
|---|---|---|
| `loop { … }` | `loop` | `while (true) { … }` |
| `switch (x) { … }` | `switch` | `match x { … }` |
| `foreach (x in xs) { … }` | `foreach` | `for (x of xs) { … }` |
| `elif (c) { … }`, `elsif`, `elseif` | `elif` | `else if (c) { … }` |
| `unless (c) { … }` | `unless` | `if (!c) { … }` |
| `function f() …`, `def`, `fun`, `func` | the keyword | `fn f() : T { … }` |
| `for x in xs`, `for (x : xs)` | `in` or `:` | `for (x of xs)` |
| `fn f() -> T`, `fn f() T` | the arrow or the type | `fn f() : T` |
| `a and b`, `a or b`, `not a` | the word | `a && b`, `a \|\| b`, `!a` |
| `println!(…)` | the `!` | `println(…)` |
| `new shared C(…)` | `shared` | `share new C(…)` |

The refusal only fires in the shape that cannot be anything else: a function named `switch`, or a variable
called `loop` or `and`, keeps working.
