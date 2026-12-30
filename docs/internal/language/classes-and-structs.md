# Classes and structs — the two aggregate kinds

`class` is a reference type with inheritance and methods; `struct` is a value type. What each may declare, and how construction and dispatch differ.

**Why two kinds.** A class has identity and lives on the heap or in an arena, so it can be shared and can inherit. A struct is a plain bundle of fields that is copied field by field on assignment and laid out inline, which is the right shape for small data (a field that is an array or an object is copied as a handle, see *Structs*). **How to choose.** Use a `struct` for a value you pass around; use a `class` when you need a constructor, identity or inheritance.

## Classes

```axle
class MyClass : Parent, Iface1, Iface2 {
    field : i32;

    MyClass(x : i32) {
        super(0);
        self.field = x;
    }

    drop() {
        // destructor
    }

    fn method(self, p : T) : R { ... }
    fn mutate(mut self, p : T) { ... }
    static fn factory() : MyClass { ... }
}
```

- Single inheritance + multiple traits
- A constructor is named after its class — `class Box { Box(n : i32) { … } }`
  — and `new Box(n)` runs it (`new` is only the instantiation expression).
  The word `constructor` does not exist, a constructor takes no `pub` nor `static`
  (`new Box(…)` is allowed wherever `Box` is visible), and the class header takes no
  parameter list. A class may declare **several**;
  `new C(args)` selects one by **arity first, then argument type** — the
  candidate whose every parameter accepts the corresponding argument.
  A class with no explicit constructor is still instantiable: `new Box()`
  works, and the object is zero-filled, so every field reads `0` or
  `null`. The compiler synthesises a zero-argument constructor only when a
  field carries an initialiser, so that initialiser has something to run
  in.
- **Constructor resolution is by assignability, not exactness.** An
  argument the compiler would widen reaches every candidate that accepts
  the wider type, so `new C(n)` with `n : i32` against `(i32)` and `(i64)`
  is **E0774** — ambiguous — rather than resolved to the exact one. Pass a
  value that selects a single candidate, or give the constructors
  different arities. A call whose argument count matches no candidate is
  **E0006** (wrong argument count).
- A derived constructor that does not open with `super(…)` runs the nearest
  ancestor's zero-argument constructor first (`crates/2-sema/axle_sema_lowering/src/hir_builder/function/implicit_super.rs`),
  as if `super()` were written, so the defaults that constructor sets up are
  never skipped. An ancestor with no zero-argument constructor has nothing to
  name: the omission is E0777.
- `super(args)` resolves against the **base's** constructor set by the
  same rule, walking the base chain to the nearest base that declares a
  constructor.
- Destructors are declared with the reserved `drop()` member (no
  parameters). An explicit `drop()` owns the release of its own class's
  heap fields: the compiler appends only the call to the base class's
  destructor, so a heap field the body forgets is leaked. A class with no
  `drop()` gets a synthesised destructor that releases each owned field
  in reverse declaration order.
- **Instance methods name their receiver as the first parameter** —
  `self` (a read-only borrow of the instance), `mut self` (writes to
  fields are visible on the caller's binding), or `own self` (consumes
  the instance). The body refers to the instance through `self`; `self`
  is read-only unless the method declares `mut self`. Constructors and
  `drop()` keep an implicit mutable receiver (their bodies use `self`
  and may write fields). A method with **no** `self` receiver is a
  **static** (class-level) member, called on the type with `::`.
- **Static access uses `::`**: `Random::nextI32()`, `Thread::run(f)`, `MyClass::staticMethod(…)`.
  The `.` operator is for instance members, and a static member reached with it is **E0027**.
  Primitive and SIMD vector types follow the same rule for their statics: `f32x8::splat(…)`, `i8::from(x)`, `i32::MAX`.
- In a class or struct body, a **field** may end with `,` or `;`, and
  **methods**, **constructors** and **destructors** are juxtaposed with no
  separator.

### Method overriding & static dispatch

A subclass method with the same name as a base method overrides it. There
is **no virtual table** — a call is resolved on the receiver's *static*
type at compile time. So `dirt.surface()` on a `Dirt` binding runs
`Dirt.surface`, while the same call through a `Biome`-typed binding runs
`Biome.surface`. To dispatch on a base-typed receiver at runtime, model
the capability as a `trait` (RTTI-backed dispatch) or narrow the concrete
type with an `is` test (below). For a base that supplies shared state and
a default body that subclasses override, a plain `class` suffices.

### Runtime type tests: `is` / `!is` and `as`-downcast

`x is T` / `x !is T` test a class value's runtime type against `T` (and
its subclasses).

A polymorphic class instance carries a hidden `__type_id` tag, stamped at
allocation before the constructor runs, so the test is a real runtime
comparison. A class carries no tag only when sema proves it has no subclass, no trait declarer, is never the receiver of an `is` test, and is not a stdlib class. An `is` test's receiver always carries one.

A successful `is` test **narrows** the binding (smart-cast): inside the
proven scope a base-typed `Local` / `Param` is seen as the subclass, so
its subclass members resolve and a call lands on the subclass override.

```axle
fn measure(s : Shape) : i32 {
    if (s is Square) {
        return s.area();          // s seen as Square here → Square.area()
    }
    return 0;
}
```

The narrowing is flow-scoped (it holds only inside the then-branch / the
guarded loop body) and is dropped if the binding is reassigned. The
else-branch of `if (x !is T)` narrows symmetrically.

A **downcast** `x as Sub` (base → subclass) is allowed **only** where an
`is` has already proven the type; the `is` is the runtime check, so the
`as` is then a zero-cost reinterpret. A downcast without a covering `is`
is rejected with **E0001** — there is no unchecked downcast. An **upcast**
(subclass → ancestor) is always a safe reinterpret and needs no `is`.

## Structs

A `struct` is a **value type**: an aggregate of named fields with no
identity and no inheritance. It may declare **inherent methods** and
associated functions in its body; dispatch is always static (a direct
call — no vtable, no RTTI tag). A `class` is stricter: every method spells
`self` or `static`, and the parser refuses a bare `fn name()` there and in a
`when` group or a trait contract (`messages/receivers.rs`).

```axle
struct Point {
    x: i32;
    y: i32;

    fn new(x : i32, y : i32) : Point { return Point { x: x, y: y }; } // associated fn
    fn sum(self) : i32 { return self.x + self.y; }                    // read receiver
    fn shift(mut self, dx : i32) { self.x = self.x + dx; }            // mutating receiver
}

let p : Point = Point::new(3, 4);       // associated fn, called on the type
let s : i32   = p.sum();                // instance method, value receiver
p.shift(10);                            // `mut self` — the write is visible on `p`
```

- **Value semantics.** Assigning a struct, passing it to a function, returning
  it, or reading it into a derived literal **copies** every field. For a
  struct of plain data (numbers, `bool`, `char`, payload-free enums, `string`,
  and structs of those: an *inert* value type, `HirProgram::is_inert_value_type`)
  mutating one binding never affects another
  (`tests/samples/compile_pass/structs/value_copy_independence.axle`).
- **A struct that holds an array, an object or a `Shared<T>` is never copied in
  silence.** `let b = a;` on one is **E0794**: the line would leave two values
  naming one buffer. The author writes `let b = copy a;` (an independent value,
  `a` stays readable) or `let b = own a;` (the value itself, `a` is dead). The
  same holds for a store, a literal's member, a returned field and an argument
  to an `own` parameter; a plain parameter is *lent* the struct, and storing it
  is E0513
  ([`../memory/ownership/aggregates.md`](../memory/ownership/aggregates.md),
  `tests/samples/compile_pass/structs/copy_then_replace_field_keeps_the_source_readable.axle`).
- **`copy` asks a class how its objects are duplicated.** A struct holding an
  object is copied through the `clone(self)` the object's class declares, by
  hand or with `@derive(Clone)`. A class that declares none has no copy, and
  `copy` of the struct is **E0796**: `own` still hands it over
  (`tests/samples/compile_pass/structs/copy_of_a_struct_holding_an_object_clones_it.axle`).
- **A `mut` parameter is the exception.** `fn bump(mut p : Point)` takes the
  caller's own value by address, so a write through `p`, a whole-value
  `p = Point { … }` included, is what the caller reads back. The argument is a
  place (a local, a field, an element); a temporary is lent a copy
  (`tests/samples/compile_pass/structs/mut_param_writes_through_to_the_caller_local.axle`,
  [`../memory/ownership/aggregates.md`](../memory/ownership/aggregates.md)).
- **`self` as a value.** Inside a struct method `self` is the address of the
  receiver's storage, which is what lets a `mut self` method write through to
  the caller. Where the struct itself is expected — an argument
  (`self.dot(self)`), an annotated `let`, a `return`, a field of a literal —
  the receiver is read through that address and copied, like any other struct
  value (`hir_builder::expr::coerce::struct_value`;
  `tests/samples/compile_pass/structs/self_passed_to_own_method.axle`).
- **Field writes** through a local persist (`p.x = 7;`) and may reach into
  nested struct fields (`outer.inner.x = 1;` —
  `nested_field_write.axle`). The write mutates that local's copy only.
- **Partial literals** are rejected (**E0743**) — every field must be supplied
  in the `Struct { … }` literal. A brace literal is the whole value: codegen
  stores the slots the literal names and no others, so an omitted field would
  keep its zero-initialised bytes — `0` for a number, and null held by a
  non-nullable `string`, array, or object reference. The diagnostic names every
  unwritten field. Naming the same field twice is **E0744**: both writes reach
  one slot, so one value is discarded by emission order rather than by the
  source.
- **Field defaults and `..base`.** A **struct** field may declare a default —
  `shine : f64 = 1.0;` — which the literal uses when it does not supply the
  field; a field with a default stops being required by E0743. `..base` fills
  every field the literal did not, reading them out of a value of the same
  struct. A field's value comes from the first source that supplies it: the
  literal, then `..base`, then the default; what remains is E0743. The base is
  evaluated **once** — bound to a compiler-written temporary when it is a
  computed expression, re-read in place when it is already a binding, which is
  also what keeps the author's binding from being moved out of.

  A struct default must be a **constant** — a literal, operators over
  literals, a `::` path such as `Mode::On`, or a literal of another struct
  built from those. Anything else is **E0760**, reported at the declaration.
  The reason is where the default is lowered: at *each literal's site*, in
  that scope, because it stands in for what the author would otherwise have
  typed there. So a default reading a name reads whatever that name means at
  the site — a module binding `g` in one function and a local `g` in another,
  with the declaration saying neither — and a default that calls runs once per
  construction, resolving the callee in the site's scope. An array literal —
  `[e, …]` or `T[N](v)` — is accepted: it is settled by its spelling, each
  construction allocates its own buffer, and the struct's teardown releases it.

  The **type names** a default spells (`Mode` in `Mode::On`, the struct of a
  nested literal) are the exception to "whatever the site means": they are read
  as the declaring scope resolved them, because a literal in another crate may
  never have imported them, or may declare a different type under the same name.
  The struct records each name with its type at the declaration
  (`SignatureTable::default_scopes`), and the site lowers the default through
  that scope (`IdTable::swap_declaring_scope`). Value names stay the site's, which
  is why they are refused.

  Whatever a default is, it is built in the shape the field's slot asks for,
  through the same function a *written* field's value goes through. That is
  what "stands in for source the author would have repeated" means: a
  `i32 | null` field defaulted to `5` carries the tagged `{ present, value }`
  pair, not a bare `i32` landing on the present flag.

  A **class** field is not restricted, and that asymmetry is the mechanism
  rather than an inconsistency: a class is built by its constructor, so its
  default is lowered *there* — one place, one scope, the class's own. `px :
  i32[] = new i32[8]` is legal on a class and E0760 on a struct.

  ### A struct field may own heap storage

  A struct is a value — no header, no counter — and yet a field of it can hold
  a buffer. What releases that buffer is a destructor synthesised for the
  struct, the same one a class with owning fields gets, run over the value's
  address when the local holding it goes out of scope (`StackDtor`).

  Because a struct value copies, the question of *who* releases is decided by
  where the value was built, not by which name reaches it. A literal whose
  owning fields were all allocated at that literal is storage this body
  obtained; anything else — a copy of another value, a field read, a call
  nothing proves fresh, a literal handed a buffer from elsewhere — states no
  origin, and the release bookkeeping refuses the claim rather than freeing what
  another owner frees. Two names on one value collapse onto one backing, so
  exactly one release is filed.

  An array literal counts as allocated at the literal that holds it, whatever
  its elements are: `Names { names: ["ada", "bob"] }` and
  `Team { ps: [new P(1), new P(2)] }` own the array they are written over.

  An **array** of such structs releases each element with it — a `Buf[]` walks
  its slots before the buffer is freed, a `Buf[N]` in the frame runs one release
  per slot, and a slot written a second time releases what it held
  (`tests/samples/compile_pass/structs/array_of_structs_releases_each_slot.axle`,
  `tests/samples/compile_pass/structs/array_literal_of_structs_releases_each_buffer.axle`).
  The struct itself cannot declare `drop()`: its destructor is always the
  synthesised one, which is what lets an unwritten, zeroed slot be torn down
  safely.

  A field holding a **value** whose own type owns storage is released the same
  way, one level down: it has no binding of its own, so the outer teardown is
  the only thing that reaches it. That closure is transitive — `A { b: B }`,
  `B { c: C }`, `C { buf: i32[] }` all release.

  A struct all of whose fields carry one is written `S { }`, the literal that
  names nothing. What decides that those braces are a literal and not a block
  is the **position**: a `{` opens a body only at the head of a construct that
  has one — `if x { }`, `while x { }`, `match x { }`, `for a of xs { }` — and
  nowhere else. Reading the braces' content cannot answer it, since an empty
  pair has no content and an all-shorthand literal (`Vec3 { x, y, z }`) has no
  colon. A bracket at a head restores the literal reading, because it ends the
  ambiguity: `if (P { a: 1 }.ok) { … }` and `if check(P { a: 1 }) { … }` both
  name a literal.

  A **class** field may declare one too, and it runs at the class's own
  construction site: the initialiser is prepended to every constructor body, in
  declaration order, after a leading `super(…)`. The constructor may then
  overwrite it — the author's later word wins. A class that declares an
  initialiser and no constructor gets one, so the declaration always has
  something to run in. A `..base` whose type is not the literal's struct is
  **E0747** — the spread reads by slot, and two different structs have no
  correspondence to read across.
- **Field shorthand.** `Vec3 { x, y, z }` takes each field's value from the
  binding of the same name — it is `Vec3 { x: x, y: y, z: z }`, expanded in the
  parser into the same field-init the long form builds, and mixable with it
  (`Mix { a, b: 20 }`). An all-shorthand literal carries no colon, so the
  braces cannot be told apart by their content, so the parser decides by
  **position**: a `{` after an identifier is a literal everywhere except at
  the head of `if`, `while`, `match` or `for … of`, where it opens the body.
- A struct is laid out inline (no heap allocation, no refcount); it is the
  right shape for small POD bundles. Reach for a `class` when you need a
  constructor, identity, or inheritance.
- **Methods.** An **instance method** names its receiver as the first
  parameter — `self` (read borrow), `mut self` (writes visible to the
  caller), or `own self` (consume) — and refers to the struct through
  `self` in the body. `self` is read-only unless the method declares
  `mut self`. Because a struct is a value type, the receiver is
  passed by pointer to the caller's storage, which is what makes a
  `mut self` write visible on the caller's binding. A method with **no**
  `self` receiver is an **associated function**, called on the type
  (`Point::new(…)`); it typically builds and returns a struct literal.
  Calling a method the struct does not declare is E0015 (method not
  found), the same code the class path emits. A struct also **declares a
  trait** with a `: Trait` clause: it satisfies the contract through its
  inherent methods (or a grafted trait default) and reaches a trait-typed
  slot by being boxed into a tagged class-box whose `__type_id` drives
  dispatch (see the *Traits* section).

The behaviour is pinned by the samples under
`tests/samples/compile_pass/structs/` (value semantics, copy
independence, nested field writes, whole-field replacement) plus
`struct_method_value.axle`, `struct_method_mut.axle`, and
`struct_assoc_fn.axle` for the method forms.

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/compile_fail/`) |
|---|---|---|---|
| `new C(n)` where two constructors accept `n` | several candidates fit | E0774 | `classes/ambiguous_constructor_call.axle` |
| `new C(…)` with no candidate of that arity | wrong argument count | E0006 | `constructor_wrong_arity.axle` |
| a member `Other(…) { … }` in `class C` | a name followed by `(` is a constructor only when it is the class's own; otherwise it is a method that lost its `fn` | parse error | `classes/constructor_named_after_another_class.axle` |
| `constructor(…) { … }` | the word names no member; the constructor carries the class's name | parse error | `classes/constructor_word_is_not_a_member.axle` |
| `Point(…) { … }` in a `struct` | a struct has no constructor, it is built by a literal | parse error | `classes/struct_has_no_constructor.axle` |
| `Temp.boiling()` for a `static fn` | static member reached with `.` | E0027 | `static_access_via_dot.axle` |
| `S { a: 1 }` omitting a field | brace literal is the whole value | E0743 | `structs/partial_literal.axle` |
| `S { a: 1, a: 2 }` | one slot written twice | E0744 | `structs/duplicate_literal_field.axle` |
| `..base` of another struct type | spread reads by slot | E0747 | `structs/struct_spread_wrong_type.axle` |
| `a : i32 = g;` as a struct default | default is not a constant | E0760 | `structs/field_default_reads_a_name.axle` |
| derived constructor with no `super(…)` and no zero-argument base constructor | the inherited half is never written | E0777 | `classes/derived_constructor_without_a_super_call.axle` |
| `x as Sub` with no covering `is` | unproven downcast | E0001 | `cast_downcast_unproven.axle` |
| `obj.method()` the struct does not declare | method not found | E0015 | `structs/struct_unknown_method.axle` |
| write through a read-only `self` | receiver is read-only | E0283 | `oop/self_readonly_write.axle` |
| write to a `readonly` field outside the constructor | readonly write | E0004 | `classes/readonly_write_outside_ctor.axle` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
- [`enums-and-matching.md`](enums-and-matching.md) — Enums and pattern matching

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `is` narrowing on a field read (`obj.f is T`) | not tracked: only `Local` and `Param` bindings are narrowed | a key for the field place, beside `Binding`, in `crates/2-sema/axle_sema_lowering/src/hir_builder/narrowing/type_scope.rs`, after a purity proof on the read |
| `copy` of a struct holding an object whose class declares no `clone()`, a function value, a `Weak<T>` or a nullable struct | refused with E0796; `own a` is accepted for it (see [`aggregates.md`](../memory/ownership/aggregates.md)) | a duplicate per field shape in `hir_builder::expr::mem::value_gestures` |
