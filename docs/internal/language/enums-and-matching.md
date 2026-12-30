# Enums and pattern matching

Payload-bearing enums as inline tagged unions, and the `match` forms that destructure them — including exhaustiveness and guards.

**What it is.** Enums are named sets of variants, each a tag with an optional payload. **Why it matters.** A `match` that names every variant is checked for exhaustiveness, so adding a variant turns every incomplete `match` into a compile error. **How to use it.** Use a payload-free enum for a closed set of names, and a payload enum when each case carries its own data.

## Enums

```axle
enum Color as i32 {
    Red,
    Green = 5,
    Blue,
}
```

An enum is a value type — a named integer tag, never heap-allocated. The
optional `as T` clause sets the **backing** integer type (`i8` / `i16` /
`i32` / `i64`, `u8`…`u64`, default `i32`); the tag is stored at that width,
and an `as` cast to a wider integer reads it by that type's signedness — a
`u8` repr zero-extends, so `E::B = 200` widens to `200` and not to `-56`
(`tests/samples/compile_pass/enums/unsigned_repr_widening.axle` holds the
unsigned and signed reprs side by side).

Each variant carries a **discriminant** (its runtime tag): an explicit
`= <const int>` (a literal or a constant fold of literals, e.g. `1 << 4`),
otherwise one more than the previous variant (`Red` → 0, `Green` → 5,
`Blue` → 6). Two variants may not share a discriminant, and each must fit
the backing type. The HIR holds it as an `i128`, wider than every backing type, so the upper half of
`u64` keeps its value from the declaration to the stored tag.

An enum whose variants carry no payload also receives `E::from(raw) : E | null`,
synthesised by the parser (`axle_parser::declarations::structs::enum_from`):
one `if (raw == (E::V as T)) { return E::V; }` per variant, then `null`, over
the backing type `T`. Casting each variant rather than spelling its value
compares against the discriminants sema computes. The method sits in the
enum's `methods`, flagged by `EnumDecl::raw_conversion` so the formatter
prints only the written ones (`EnumDecl::written_methods`); a written `from`
is refused (`ERR_ENUM_FROM_DECLARED`).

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
required, and a missing variant is refused with **E0001**
(`match_not_exhaustive_enum`), which names the gap. The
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

A payload enum is still a **value type**: an inline tagged union
(`{ tag, storage }`) sized to the largest variant, never heap-allocated.

Payload fields may be:

- a scalar (`i*` / `f*` / `bool` / `char`);
- a **payload-free `enum`**, a named integer at its own backing width
  (`KeyDown(Scancode)` is the shape a tagged union exists for);
- a `string`, an owning object (a class type), a `Shared<T>` or `Weak<T>`
  handle, or a dynamic `T[]`.

A payload-bearing enum is refused as a payload (**E0001**,
`enum_payload_unsupported`): releasing it would need a nested tag dispatch.
A static `T[N]`, a tuple or a vector is not accepted either.

A resource-owning field is owned by the enum value. A tag-keyed teardown
frees it exactly once at scope exit: a `string` through the string free, an
object through its destructor and then the free. A `let`-alias, a by-value
pass, or a move of a local into the payload does not double-free.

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
- **Trait conformance.** An enum also **declares a trait** with a `: Trait`
  clause. It satisfies the contract through its inherent methods (or a
  grafted trait default, lowered with the same by-value receiver); flowing
  into a trait-typed slot boxes the enum into a tagged class-box whose
  `__type_id` drives dynamic dispatch (see the *Traits* section).

The method forms are pinned by `enum_method_match_self.axle`,
`enum_assoc_fn.axle`, and `enum_method_mut.axle`; trait conformance by
`enum_declares_trait.axle` and `enum_trait_default_inherited.axle`, all
under `tests/samples/compile_pass/enums/`.

## Pattern matching

`=>` is the only arm arrow (for `match`, `match type`,
and a lambda).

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

An arm that follows an unguarded `_` or bare binding can never be reached,
and is refused with **E0001** (`unreachable_match_arm`).

A `null` pattern is accepted only against a nullable scrutinee. On a
non-nullable one it is **E0001** (`null_pattern_on_non_nullable`).

Patterns the compiler does not accept (tuple patterns, float literal patterns,
a binding inside an or-pattern branch) are listed under the limits below.

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `match` missing an enum variant | not exhaustive, names the gap | E0001 (`match_not_exhaustive_enum`) | `compile_fail/enums/non_exhaustive_match.axle` |
| `match` on an integer with no `_` | not exhaustive, no proof available | E0001 (`match_not_exhaustive`) | `compile_fail/match_not_exhaustive.axle` |
| arm after an unguarded `_` | unreachable | E0001 (`unreachable_match_arm`) | `compile_fail/match_unreachable_arm.axle` |
| same literal in two arms | second arm can never win | E0001 (`duplicate_match_arm`) | `compile_fail/match_duplicate_literal_arm.axle` |
| `null` arm on a non-nullable scrutinee | dead arm | E0001 (`null_pattern_on_non_nullable`) | none; unit test `null_pattern_on_non_nullable_errors` in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs` |
| range `'a'..9` | mixed `char` and numeric bounds | E0001 (`range_pattern_bound_mismatch`) | `compile_fail/match_range_bounds_mixed.axle` |
| binding inside an or-pattern | would read an unset slot | E0001 (`or_pattern_binding`) | `compile_fail/enums/or_pattern_nested_binding.axle`, `compile_fail/enums/or_pattern_two_bindings.axle` |
| `enum E as i8 { X = 200 }` | discriminant does not fit the backing | E0001 (`enum_discriminant_out_of_range`) | none; unit test `test_enum_discriminant_out_of_range_for_backing_reports_e0001` in `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/enum_.rs` |
| `Red = 1, Green = 1` | two variants share a tag | E0001 (`duplicate_enum_discriminant`) | `compile_fail/enums/duplicate_discriminant.axle` |
| payload of a payload-bearing enum | inline union cannot nest | E0001 (`enum_payload_unsupported`) | `compile_fail/enums/payload_carries_payload_enum.axle` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Tuple patterns in `match` | Not accepted: the pattern grammar has no tuple form. | The pattern grammar in `axle_parser` (`crates/1-frontend/axle_parser/src/patterns.rs`) and the AST pattern. |
| Float literal patterns | Sema lowers the arm to `Unsupported(FLOAT_LITERAL)` without a diagnostic of its own, so codegen reports an `Unsupported` error on a program sema accepted. | A float comparison in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs` and in codegen's `crates/3-codegen/axle_codegen_lowering/src/expr/match_pattern.rs`. |
| A binding inside an or-pattern branch (`a \| Binding(x) \| b`) | Refused by sema with **E0001** (`or_pattern_binding`). | Or-pattern lowering, which must agree the bound names across branches. |
