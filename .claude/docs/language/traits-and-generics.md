# Traits, `match type`, and `@derive`

The capability contract (`trait`), the compile-time type switch (`match type`), and the annotation that generates boilerplate against the derivable contracts.

## Traits

A `trait` is the sole named capability contract. A class satisfies it with
a `: Trait` clause and a trait-typed receiver dispatches at
runtime off the RTTI header. A trait also carries **default method bodies**
(grafted onto an implementer that omits the method) and an `impl Self` table
that equips types it owns (primitives, stdlib) with the capability without a
`: Trait` clause. A branch of that table is `Type => body` and names no method,
so the table serves a trait declaring exactly one method and nothing of it
survives on a multi-method one.

```axle
trait Reader {
    fn read(self) : i32;
}
class Mem : Reader {                 // class Mem : Reader, Other for more supertypes
    v : i32;
    constructor(v : i32) {
        self.v = v;
    }
    fn read(self) : i32 {
        return self.v;
    }
}
// dynamic dispatch
fn use_reader(r : Reader) : i32 {
    return r.read();
}
```

- **`<T : Trait>` bounds** on a generic *class* are verified at the
  instantiation site (E0601) by three paths: an explicit `: Trait` clause, the
  trait's `impl Self` table, or structural conformance (the class has all the
  trait's methods). The bound's methods are **callable through the type
  parameter** — `item.mark()` where `item : T` resolves against the bound
  contract and dispatches to the type argument's method (a class argument via
  its RTTI header; a *primitive* argument to its `impl Self` body, retargeted
  by `hir_passes::prim_bound_dispatch`). A generic **free function** infers its
  type arguments from the call (`id(42)`); a type parameter inferable from no
  argument is `E0603`.
- **`dyn Trait`** is the explicit, Rust/TS-familiar spelling of a trait-object
  receiver — it resolves to the same trait type and reuses the same dynamic
  dispatch (`fn f(r : dyn Reader)`). The real fat-pointer representation is a
  later phase; today it is a clarity marker over the RTTI path.
- **`when T : Bound { … }`** gates a method group on a generic so the methods
  exist on an instantiation only when the bound holds. The gated methods are
  lowered as templates (`type_def::when_methods` → `HirProgram::class_when_methods`)
  and materialised onto each satisfying instantiation
  (`instantiate::when_materialise`); a non-satisfying instantiation leaves them
  out (a call is `E0015`).

See [`sema/typing/traits-and-generics.md`](../sema/typing/traits-and-generics.md).

## `match type` — compile-time type switch

`match type T { Pattern => value, _ => … }` selects a value by the static
identity of a type (the compile-time counterpart of the value `match`). It is
resolved entirely at compile time: folded to the chosen arm when the scrutinee
is concrete, or carried into a generic body and resolved per instantiation. An
arm body may be `unsupported "msg"` for a deliberate compile-time failure.
The switch lives inside a generic body — a generic class method or a generic
free function — switching on a type parameter in scope:

```axle
class Tag<T> {
    v : T;
    constructor(v : T) {
        self.v = v;
    }
    fn tag(self) : i32 {
        return match type T { i32 => 1, f64 => 2, _ => 0 };
    }
}
```

## `@derive(...)` — generated boilerplate

`@derive(Trait, …)` on a class synthesises the standard implementation of each
listed trait at parse time — field-by-field, so the methods stay correct as
fields change. Derivable today: **`Eq`** (`equals`), **`Ord`** (`compareTo`),
**`Hashable`** (`hashCode`), **`ToString`** (`toString`), **`Clone`**
(`clone`). A collision with a hand-written method of the same name is rejected.

```axle
@derive(Eq, Ord, Hashable)
class Point {
    x : i32;
    y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}
```

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`enums-and-matching.md`](enums-and-matching.md) — Enums and pattern matching
