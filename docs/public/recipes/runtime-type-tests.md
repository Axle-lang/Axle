---
title: "Runtime type tests"
description: "How is and !is test a value's run-time class, how a successful test narrows the binding, and when an as downcast is allowed, including the cross-trait capability test."
tags: ["oop", "is", "as", "downcast", "narrowing"]
---

# Runtime type tests

**What.** `x is T` and `x !is T` test the run-time type of a class value or a trait-typed value, and `x as T` converts it where the type is already proven.

**Why.** A base-typed variable hides its subclass, and a trait-typed variable hides its concrete class. A test at run time is the only way to recover that fact, and the narrowing it gives is the only route to the subclass's members without a runtime cast that could fail.

**How.** The test compares the instance's hidden type tag with the tested type and its subclasses. A proven test narrows the binding inside its branch, and a downcast is accepted only inside that proof.

Each class instance carries a hidden type tag, stamped at allocation, so a
run-time type test is a real comparison.

- `x is T` and `x !is T` test a value's run-time type against `T` **and its
  subclasses**.
- A successful `is` **narrows** the binding. Inside the proven scope, a
  base-typed local or parameter is seen as the subclass, so its members resolve.
  The narrowing covers only the then-branch (or the guarded body). It is dropped
  if the binding is reassigned. `if (x !is T)` narrows the else-branch the same
  way.

```axle
fn measure(s : Shape) : i32 {
    if (s is Square) {
        return s.area();          // s seen as Square here, so Square.area()
    }
    return 0;
}
```

- An **upcast** (subclass to ancestor) is always free and needs no check.
- A **downcast** `x as Sub` is allowed **only** where an `is` has already proven
  the type. The `is` is the run-time check, so the `as` is a zero-cost
  reinterpretation. An unproven downcast is rejected. There is no unchecked
  downcast.

```axle
class Animal {
    pub legs : i32;
    constructor(legs : i32) {
        self.legs = legs;
    }
}

class Dog extends Animal {
    pub barks : i32;
    constructor(barks : i32) {
        super(4);
        self.barks = barks;
    }
}

fn main() : i32 {
    let b : Animal = new Dog(5);
    if (b is Dog) {
        let d : Dog = b as Dog;       // proven by the `is`, so a reinterpretation
        return d.barks;
    }
    return 0;
}
```

## Cross-trait tests: capability narrowing

`is` and `as` also work **between traits**. A value held as one trait, or as a
base class, can be asked at run time whether it has a *different* trait
capability. The test asks whether the value's concrete type is among the types
that declare the queried trait. A proven `is` narrows the binding to that
trait view, so its methods resolve and dispatch through the type tag.

A `Trait[]` is a **heterogeneous** array: each element may be a different
concrete declarer, stored behind the trait view. A `Trait[]` literal (or
a scalar `T[]` literal) is a **dynamic array**. It lives on the heap with a
length header, so it can be passed to a `T[]` parameter and returned from a
call, with bounds checks and a release driven by that header.

```axle
trait Mob {
    fn hit(mut self) : void;
}

trait Flies {
    fn flee(mut self) : void;
}

class Goblin : Mob {
    hp : i32;
    constructor() { self.hp = 10; }
    pub fn hit(mut self) : void { self.hp = self.hp - 1; }
}

class Bat : Mob, Flies {
    hp : i32;
    constructor() { self.hp = 3; }
    pub fn hit(mut self) : void { self.hp = self.hp - 1; }
    pub fn flee(mut self) : void { self.hp = 0; }
}

fn shockwave(mut mobs : Mob[], n : i32) : void {
    for (i of 0..n) {
        let m : Mob = mobs[i];
        m.hit();                       // the Mob contract: every element has it
        if (m is Flies) {              // does this element's concrete type fly?
            (m as Flies).flee();       // proven: Flies view, Flies dispatch
        }
    }
}

fn main() : i32 {
    let g : Goblin = new Goblin();     // Goblin : Mob
    let b : Bat    = new Bat();        // Bat : Mob, Flies
    let mobs : Mob[] = [g, b];     // heterogeneous: mixed concrete types
    shockwave(mut mobs, 2);
    return 0;
}
```

As with the class downcast, `m as Flies` is accepted only where a covering
`is Flies` has proven it. An unproven capability downcast is **E0001**. A
statically known capability (a class to a trait it declares, or a sub-trait to
its super-trait) is always a free reinterpretation and needs no `is`.

> **Note**
> A heap `T[]` literal is offered for scalar and trait-object element types. An
> array of owning objects (a class with a destructor, a `Shared<U>`, an owned
> `string`) keeps the fixed-size inline form, and it cannot cross a call yet.

## Limits / Uncabled

| Feature | State | Workaround |
|---|---|---|
| Unchecked downcast | Not provided: `as` downcast needs a covering `is` | Test with `is` first |
| Capability downcast without an `is` proof | Refused (**E0001**) | Test with `is Trait` in the same block |

## See also

- [Object-oriented programming](./oop.md): the classes whose subclasses these tests narrow
- [Traits in classes](./traits-in-classes.md): the trait contract that the cross-trait test asks about