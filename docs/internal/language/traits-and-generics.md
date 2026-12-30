# Traits, `match type`, and `@derive`

**What.** The capability contract (`trait`), bounds on generics, the compile-time type switch (`match type`), and `@derive`.

**Why.** Bounds, dynamic dispatch and `@derive` all reduce to one question: does this type declare this trait. **How to read it.** Find the construct below; the typing machinery is in [`../sema/typing/traits-and-generics.md`](../sema/typing/traits-and-generics.md).

| Question | File | Entry point |
|---|---|---|
| Parsing a trait and an `impl` block | `crates/1-frontend/axle_parser/src/declarations/structs/` | `trait_decl.rs`, `trait_impl.rs` |
| Does an argument satisfy a bound | `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/bounds.rs` | `satisfies` |
| Conformance of a declarer | `crates/2-sema/axle_sema_passes/src/hir_checks/traits/trait_conformance.rs` | `check` |
| Which bodies a trait call can run | `crates/3-codegen/axle_codegen_lowering/src/expr/trait_dispatch.rs` | the `__type_id` switch |
| Derivable traits | `crates/1-frontend/axle_parser/src/declarations/derive/mod.rs` | `DERIVABLES` |

## Traits

**A `trait` is the sole named capability contract.** A class, struct or enum satisfies it by naming it in its `: Trait` list; having the methods is not enough.

```axle
trait Reader {
    fn read(self) : i32;
}
class Mem : Reader {                 // class Mem : Reader, Other for more supertypes
    v : i32;
    Mem(v : i32) {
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

A trait also carries:

- **supertraits**: `trait Sink : Flush` requires everything `Flush` does;
- **default method bodies**, grafted onto a declarer that omits the method;
- **`impl` blocks**, written at module level.

### `impl` blocks give a trait to a type declared elsewhere

An `impl Trait for Type` block equips a primitive, `string` or a type of another crate with a trait of this crate.

```axle
trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
}

impl Doubler for i32 {
    fn double(self) : i32 { return self * 2; }
    fn triple(self) : i32 { return self * 3; }
}
```

| Rule | Code |
|---|---|
| The trait is this crate's own (the orphan rule) | E0800 |
| A type this crate declares names its traits in its header | E0784 |
| A trait with type parameters is refused in a block | E0780 |

A method with a default may be omitted, and the default runs for that type.
`fn stop(self) : i32 { unsupported "msg" }` satisfies a bound but is not callable: a call to it, direct or through the bound, is **E0015**.

### A trait name is a type

`fn f(r : Reader)`, `Reader[]` and a parameter or local of type `Reader` hold any value implementing it.

```text
r.read()   on  r : Reader
   │
   ├─ load the object's `__type_id`   (a plain pointer, no fat pointer)
   ├─ switch on it ──► Mem.read / File.read / …
   └─ a primitive, struct or enum value is boxed into a class first
```

A call whose receiver is a known class with one possible body is made static (`hir_passes/dispatch/sole_class_bodies.rs`).
A trait nothing declares is **E0605** as a value type; an `exception` cannot declare one (**E0609**); a trait-typed field accepts a boxed value but not a class (**E0709**).

## Generic bounds `<T : Trait>`

**A generic class checks its bounds where it is instantiated (E0601).** `T : A + B` requires both. Three declarations satisfy a bound:

| Declaration | For |
|---|---|
| `: Trait` in a class header, or inherited from a base | classes |
| `: Trait` in a `struct` or `enum` header | value types of this crate |
| an `impl` block | primitives, `string`, another crate's types |

Matching the method shapes alone satisfies nothing.

The bound's methods are **callable through the type parameter** inside a generic class: `item.mark()` where `item : T` dispatches to the type argument's method. A class argument goes through its `__type_id`; a primitive one is retargeted to its impl-block body (`hir_passes/dispatch/bound_dispatch.rs`).

**A generic free function does not use bounds.** `fn id<T>(v : T)` infers `T` from the call (`id(42)`), and a parameter no argument fixes is **E0603**. A bound written on it is parsed and neither checked nor callable through: `v.show()` on `v : T` is E0015, so take the trait itself (`v : Show`) instead.

Guard: `tests/samples/compile_fail/bounds/trait_bound_violated.axle`, `compile_fail/bounds/undeclared_class_fails_the_bound.axle`, `compile_fail/generics/generic_free_fn_uninferrable.axle`.

### `when T is Bound` gates a method group

The methods of a `when` block **exist on an instantiation only when the bound holds**. They are lowered as templates (`type_def::when_methods` into `HirProgram::class_when_methods`) and materialised onto each satisfying instantiation (`instantiate::when_materialise`). A call on any other instantiation is **E0015**.

## `match type` — compile-time type switch

`match type T { Pattern => value, _ => … }` **selects a value by the static identity of a type**, the compile-time counterpart of the value `match`. A pattern is one type, a `|` list of types (`i8 | i16`), or `_`.

| Scrutinee | When the arm is chosen |
|---|---|
| a concrete type (`match type i32`) | at lowering; no node survives |
| a type parameter in scope | at each instantiation |

An arm body may be `unsupported "msg"` for a deliberate compile-time failure, raised only when that arm is selected (**E0602**). A type no arm covers is refused (E0001).

```axle
class Tag<T> {
    v : T;
    Tag(v : T) {
        self.v = v;
    }
    fn tag(self) : i32 {
        return match type T { i32 => 1, f64 => 2, _ => 0 };
    }
}
```

## `@derive(...)` — generated boilerplate

`@derive(Trait, …)` **synthesises the standard implementation of each trait at parse time**, field by field, and posts the `: Trait` conformance.

| Trait | Method | On a class | On a struct or enum |
|---|---|---|---|
| `Eq` | `equals` | yes | yes |
| `Hashable` | `hashCode` | yes | yes |
| `Ord` | `compareTo` | yes | no |
| `ToString` | `toString` | yes | no |
| `Clone` | `clone` | yes | no |

A hand-written method of the same name collides and is rejected. A class's `clone()`, derived or written by hand, is what `copy` calls to duplicate an object held by a struct ([`classes-and-structs.md`](classes-and-structs.md)).

```axle
@derive(Eq, Ord, Hashable)
class Point {
    x : i32;
    y : i32;
    Point(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}
```

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `new C<f64>()` where `C<T : Marker>` and `f64` lacks `Marker` | a bound the argument does not satisfy | E0601 | `compile_fail/bounds/trait_bound_violated.axle` |
| `id()` where `T` appears only in the return type | a type parameter no argument fixes | E0603 | `compile_fail/generics/generic_free_fn_uninferrable.axle` |
| `f<i32>()` where `f` is not generic | a turbofish on a non-generic function | E0608 | `compile_fail/generics/explicit_type_args_free_call.axle` |
| `impl Closeable for i32` | the trait is not the crate's own (the orphan rule) | E0800 | `compile_fail/oop/impl_block_trait_from_another_crate.axle` |
| an `impl` block giving a generic trait | the contract names parameters the block cannot bind | E0780 | `compile_fail/oop/impl_block_generic_trait.axle` |
| a method naming one the contract does not declare | no such contract method | E0781 | `compile_fail/oop/impl_block_unknown_method.axle` |
| a required method neither written nor defaulted | the target does not answer the contract | E0782 | `compile_fail/oop/impl_block_missing_method.axle` |
| two blocks for one target | one target gets a trait once | E0783 | `compile_fail/oop/impl_block_duplicate.axle` |
| a method written twice in one block | one method is written once | E0786 | `compile_fail/oop/impl_block_duplicate_method.axle` |
| a block target the crate declares, or a class, a trait, a nullable, a parameter | the type names its traits in its own header, or is not a concrete value | E0784 | `compile_fail/oop/impl_block_target_declared_here.axle` |
| a bare `value.method()` two traits answer | the call names no trait | E0785 | `compile_fail/oop/impl_block_method_ambiguous.axle` |
| `fn Score::v` where the type declares no `Score`, or `Score` declares no `v` | the method serves no contract | E0801 | `compile_fail/oop/trait_qualified_member_serves_nothing.axle` |
| `trait Sink : Flush` redeclaring `flush` with another signature | a redeclaration restates the inherited contract | E0803 | `compile_fail/oop/trait_redeclaration_changes_signature.axle` |
| one plain `fn v` for two implemented traits that both declare `v` | each trait gets its own `fn Trait::v` | E0802 | `compile_fail/oop/trait_shared_method_unqualified.axle` |
| a bare `b.v()` on a type with `fn Shape::v` and `fn Score::v` | the call names no trait | E0785 | `compile_fail/oop/trait_qualified_bare_call_ambiguous.axle` |
| `fn Shape::v` outside a type body | only a type body names the trait a method serves | parse error (`ERR_QUALIFIED_FREE_FN`) | `compile_fail/oop/trait_qualified_free_function.axle` |
| a call to a method marked `unsupported "msg"`, direct or through a bound | the target does not implement it | E0015 | `compile_fail/oop/impl_block_unsupported_not_callable.axle`, `compile_fail/generics/when_bound_unsatisfied.axle` |
| a `match type` arm `unsupported "msg"` that is selected | a deliberate compile-time refusal | E0602 | `compile_fail/generics/match_type_unsupported_selected.axle` |
| `@derive(Eq)` on a generic class | derivation needs the class's own type arguments | parse error (`ERR_DERIVE_ON_GENERIC_CLASS`) | none located |
| `@derive` on a generic struct or enum | derivation needs its type arguments | parse error (`ERR_DERIVE_ON_GENERIC_VALUE`) | none located |
| `@derive(Eq)` where the class already has `equals` | a hand-written method collides with the derived one | parse error | none located |
| `@derive` on an `exception` | derivation is not offered on an exception | parse error (`ERR_DERIVE_ON_EXCEPTION`) | `compile_fail/derive/derive_on_exception_rejected.axle` |
| `@derive` of a trait nothing synthesises | unknown derive | parse error | `compile_fail/derive/derive_unknown_trait.axle` |
| `@derive(Ord)` on a struct or enum | only `Eq` and `Hashable` there | parse error | none located |
| a trait no class, block or box declares, used as a value type | no dispatch row to land on | E0605 | `compile_fail/oop/trait_no_declarer_value_type.axle` |
| an `exception` declaring a trait | its `__type_id` is not the leading word | E0609 | `compile_fail/oop/throwable_declares_trait.axle` |
| a call through a `when` group the type does not satisfy | the method is absent on that instantiation | E0015 | `compile_fail/generics/when_bound_unsatisfied.axle` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`enums-and-matching.md`](enums-and-matching.md) — Enums and pattern matching

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Fat-pointer trait dispatch | Not built. A trait-typed value is a thin pointer dispatched off its `__type_id`. | Codegen trait dispatch and the trait-object type in sema. |
| `where` clause on a generic | Not built. The `when` block is the shipped form (the parser refuses `where` by name). | Sema generics bounds. |
| An `impl` block giving a generic trait | Refused with E0780: a generic bound does not bind its arguments yet. | Bound-argument binding, then `impl Source<i32> for Type`. |
| A class of another crate as an `impl` block target | Refused with E0784: a local trait for a foreign class needs a dispatch table beside its vtable. | A per-crate trait row for a foreign class. |
| Bounds on a generic free function | Parsed, neither checked nor usable (an unknown trait name is accepted too). | `stdlib_class/instantiate/free_fn.rs`, running `bounds::verify` as `args.rs` does for a class. |
| `@derive` on a generic class | Refused at parse time. | The derive synthesisers would thread the class's type arguments through. |
| A class stored in a trait-typed field | Refused with E0709: the trait-typed field representation for a class declarer is not fully lowered. | The field storage in `crates/2-sema/axle_sema_passes/src/hir_checks/traits/trait_field_gate.rs`, once the class-declarer case lowers. |
