# Enums and pattern matching

Payload-bearing enums as inline tagged unions, and the `match` forms that destructure them — including exhaustiveness and guards.

## Enums

```axle
enum Color : i32 {
    Red,
    Green = 5,
    Blue,
}
```

An enum is a value type — a named integer tag, never heap-allocated. The
optional `: T` annotation sets the **backing** integer type (`i8` / `i16` /
`i32` / `i64`, `u8`…`u64`, default `i32`); the tag is stored at that width,
and an `as` cast to a wider integer reads it by that type's signedness — a
`u8` repr zero-extends, so `E::B = 200` widens to `200` and not to `-56`.

Each variant carries a **discriminant** (its runtime tag): an explicit
`= <const int>` (a literal or a constant fold of literals, e.g. `1 << 4`),
otherwise one more than the previous variant (`Red` → 0, `Green` → 5,
`Blue` → 6). Two variants may not share a discriminant, and each must fit
the backing type.

A variant is referenced as `Color::Green` and compared with `==` / `!=`.
`match` dispatches on the tag and supports per-variant patterns:

```axle
match c {
    Color::Red => 0,
    Color::Green => 1,
    Color::Blue => 2,
}
```

A `match` that names every variant is **exhaustive** — no `_` arm is
required, and a missing variant is a compile error that names the gap. The
same holds for a `bool` scrutinee whose arms cover `true` and `false`,
whether they are written as literals or as `const bool`s declared at
module level, and for a class scrutinee matched by a struct
pattern whose fields all bind or ignore their value (`Point { x: a, y: _ }`
matches every `Point`; on `Point | null` it leaves `null` uncovered).

A variant may **carry data** (`Circle(i32)`, `Rect(i32, i32)`):

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

let s : Shape = Shape::Rect(4, 5);
match s {
    Shape::Circle(r) => r * r,
    Shape::Rect(w, h) => w * h,   // binds the payload fields
    Shape::Empty => 0,
}
```

A payload enum is still a **value type** — an inline tagged union
(`{ tag, storage }`) sized to the largest variant, never heap-allocated.
Payload fields may be scalar (`i*` / `f*` / `bool` / `char`), a **payload-free
`enum`** (a named integer at its own backing width — `KeyDown(Scancode)` is
the shape a tagged union exists for), `string`, or an owning object (a class
type). A resource-owning field is owned by the enum value: it is freed exactly
once by a tag-keyed teardown at scope exit — a `string` via the string free, an
object via its destructor then free — and a `let`-alias, a by-value pass, or a
move of a local into the payload never double-frees. A **payload-bearing** enum
is not accepted as a payload (releasing it would need a nested tag dispatch),
nor is a static `T[N]`, a tuple or a vector.

An enum may declare **inherent methods** and associated functions in its
body, mirroring the struct-body method path; dispatch is always static (a
direct call — no vtable, no RTTI tag):

```axle
enum Shape {
    Circle(i32),
    Rect(i32, i32),

    fn area(self) : i32 {
        return match self {           // `self` is the enum value
            Shape::Circle(r) => r * r,
            Shape::Rect(w, h) => w * h,
        };
    }

    fn unit() : Shape { return Shape::Circle(1); }   // associated fn
}

let s : Shape = Shape::Rect(4, 6);
let a : i32   = s.area();             // instance method, value receiver
```

- **Methods.** An **instance method** names its receiver as the first
  parameter — `self`, `mut self`, or `own self` — and refers to the enum
  through `self`; `self` is read-only unless the method declares `mut self`.
  Because an enum is a value type, the receiver is passed
  **by value**: `self` is the enum value itself, so `match self` dispatches
  on the receiver's variant with no pointer to dereference. A `mut self`
  body therefore mutates the callee's local copy only (reassigning `self`
  is not an lvalue); a transforming method returns a new value instead.
- A method with **no** `self` receiver is an **associated function**, called
  on the type (`Shape::unit()`); it typically builds and returns a variant.
- Calling a method the enum does not declare is E0015 (method not found),
  the same code the struct / class paths emit.
- **Trait conformance.** An enum also **implements a trait** with a `: Trait`
  clause. It satisfies the contract through its inherent methods (or a
  grafted trait default, lowered with the same by-value receiver); flowing
  into a trait-typed slot boxes the enum into a tagged class-box whose
  `__type_id` drives dynamic dispatch (see the *Traits* section).

The method forms are pinned by `enum_method_match_self.axle`,
`enum_assoc_fn.axle`, and `enum_method_mut.axle`; trait conformance by
`enum_implements_trait.axle` and `enum_trait_default_inherited.axle`, all
under `tests/samples/compile_pass/enums/`.

## Pattern matching

`=>` is the only arm arrow (for `match`, `match type`, a trait
`impl Self` table, and a lambda).

```axle
match x {
    0 => "zero",
    1..=10 => "small",
    n if n > 100 => "huge",
    _ => "unknown",
}
```

Supported patterns: integer / bool / char / string / null literals,
ranges over integers or characters (`1..10`, `1..=10`, `'a'..='z'`),
wildcard `_`, variable bindings, guards (`n if n > 100`), or-patterns
(`a | b`), enum variant patterns including payload destructuring
(`Shape::Rect(w, h)`), and struct destructuring (`Point { x: 0, y: _ }`).

A string arm compares **content**, through `__stringEquals` — an `icmp eq`
on the two pointers would answer identity, so a runtime-built string would
miss the arm it equals. A `string | null` scrutinee has the call guarded
behind a present check, because `__stringEquals` dereferences both
operands; the guard is stamped on the pattern by sema, since codegen sees
the scrutinee as an untyped value.

A range's bounds must agree in kind. `char` and the integer types both
lower to `i32`, so `'a'..9` is rejected here or nowhere.

A pattern identifier that **names a file-scope constant** — a `const`, of
an integer, `bool`, `char`, or `string` type — is a *constant-equality*
pattern: `match c { SPACE => … }` matches when `c == SPACE`, not a
catch-all binding. **Any other identifier binds**, including one that
shadows an immutable local of the same name: a local is the arm's own
name, whatever it holds. The rule is the arm's alone — nothing above the
`match` decides it — which is what keeps `match x { n => … }` a binding
however many `n`s the enclosing scopes declare.

Two arms naming the same literal value is an error: the second can never
be the first to succeed. The check is per-value, so `0 => …, 0 | 1 => …`
is accepted — the second arm still answers for `1`. It covers the literal
families only; a duplicate range, struct or variant arm goes unreported,
which is the direction that refuses no correct program.

Not yet implemented (sema rejects with a diagnostic): tuple patterns,
float literal patterns, and a binding inside an or-pattern branch.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
