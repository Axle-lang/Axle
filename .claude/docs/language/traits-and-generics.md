# Traits, `match type`, and `@derive`

The capability contract (`trait`), the compile-time type switch (`match type`), and the annotation that generates boilerplate against the derivable contracts.

## Traits

**What it is.** The contract mechanism of the language: a `trait` names a set of methods, and a type satisfies it. **Why it matters.** Bounds, dynamic dispatch and `@derive` all reduce to one question: does this type have these methods. **How to use it.** Write `trait` for a capability, `<T : Trait>` to require it, and `match type` to branch on a type at compile time.

A `trait` is the sole named capability contract. A class satisfies it with
a `: Trait` clause, and a trait-typed receiver dispatches at runtime off the
RTTI header.

A trait also carries two other things:

- **Default method bodies**, grafted onto an implementer that omits the method.
- **`impl` blocks**, written at module level, that give a type declared
  elsewhere — a primitive, `string`, a type of another crate — a trait of the
  crate. The methods are ordinary methods with the contract's signatures:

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

  The trait is the crate's own (the orphan rule, **E0800**); a type the crate
  declares writes the trait in its header (**E0784**). A method with a
  default may be omitted; the default runs for that type.
  `fn stop(self) : i32 { unsupported "msg" }` satisfies a bound but is not
  callable: a call to it, direct or through the bound, is **E0015**. A generic
  trait is refused (**E0780**) until a bound binds its arguments.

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
  instantiation site (E0601) by four paths: a class's `: Trait` clause, a
  struct's or enum's `: Trait` clause, an `impl` block, or structural
  conformance (the class has all the trait's methods). The bound's methods are **callable through the type
  parameter** — `item.mark()` where `item : T` resolves against the bound
  contract and dispatches to the type argument's method (a class argument via
  its RTTI header; a *primitive* argument to its impl-block body, retargeted
  by `hir_passes::dispatch::bound_dispatch`). A generic **free function** infers its
  type arguments from the call (`id(42)`); a type parameter inferable from no
  argument is `E0603`.
- **A trait name is a type** — `fn f(r : Reader)`, `Reader[]`, a field of
  type `Reader` hold any value implementing it and dispatch through the RTTI
  path. `dyn Reader` is refused at parse (`ERR_DYN_IS_RETIRED`), with the bare
  name in the hint: the marker changed nothing.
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
arm body may be `unsupported "msg"` for a deliberate compile-time failure. The
failure is raised only when that arm is selected (**E0602**), so a type
argument that never reaches it is not an error.

The switch lives inside a generic body, a generic class method or a generic
free function, switching on a type parameter in scope:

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
A class's `clone()`, derived or written by hand, is also what `copy` calls to
duplicate an object held by a struct
([`classes-and-structs.md`](classes-and-structs.md)).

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

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `new C<f64>()` where `C<T : Marker>` and `f64` lacks `Marker` | a bound the argument does not satisfy | E0601 | none located |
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
| `fn Score::v` where the type implements no `Score`, or `Score` declares no `v` | the method serves no contract | E0801 | `compile_fail/oop/trait_qualified_member_serves_nothing.axle` |
| `trait Sink : Flush` redeclaring `flush` with another signature | a redeclaration restates the inherited contract | E0803 | `compile_fail/oop/trait_redeclaration_changes_signature.axle` |
| one plain `fn v` for two implemented traits that both declare `v` | each trait gets its own `fn Trait::v` | E0802 | `compile_fail/oop/trait_shared_method_unqualified.axle` |
| a bare `b.v()` on a type with `fn Shape::v` and `fn Score::v` | the call names no trait | E0785 | `compile_fail/oop/trait_qualified_bare_call_ambiguous.axle` |
| `fn Shape::v` outside a type body | only a type body names the trait a method serves | parse error (`ERR_QUALIFIED_FREE_FN`) | `compile_fail/oop/trait_qualified_free_function.axle` |
| a call to a method marked `unsupported "msg"`, direct or through a bound | the target does not implement it | E0015 | `compile_fail/oop/impl_block_unsupported_not_callable.axle`, `compile_fail/generics/when_bound_unsatisfied.axle` |
| a `match type` arm `unsupported "msg"` that is selected | a deliberate compile-time refusal | E0602 | `compile_fail/generics/match_type_unsupported_selected.axle` |
| `@derive(Eq)` on a generic class | derivation needs the class's own type arguments | parse error (`ERR_DERIVE_ON_GENERIC_CLASS`) | none located |
| `@derive(Eq)` where the class already has `equals` | a hand-written method collides with the derived one | parse error | none located |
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
| `@derive` on a generic class | Refused at parse time. | The derive synthesisers would thread the class's type arguments through. |
| A class stored in a trait-typed field, `own` and `shared` spellings included | Refused with E0709: the trait-typed field representation for a class implementer is not fully lowered. | The field storage in `crates/2-sema/axle_sema/src/hir_checks/traits/trait_field_gate.rs`, once the class-implementer case lowers. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| A class in a trait-typed field, `own` and `shared` spellings included, is refused with E0709 | The `own` / `shared` field qualifier is refused at parse (`ERR_FIELD_OWNERSHIP_QUALIFIER`); E0709 (`trait_typed_field_unlowered`) covers only the class-implementer case | wrong | `crates/1-frontend/axle_parser/src/messages.rs` (`ERR_FIELD_OWNERSHIP_QUALIFIER`), `crates/2-sema/axle_sema/src/hir_checks/traits/trait_field_gate.rs` (`check`) |
| `@derive` section lists only the collision refusal and the generic-class limit | `@derive` on an `exception` is refused at parse (`ERR_DERIVE_ON_EXCEPTION`), as are an unknown trait name and a non-identifier argument | missing | `crates/1-frontend/axle_parser/src/declarations/derive/mod.rs` (`expand_derives`) |
