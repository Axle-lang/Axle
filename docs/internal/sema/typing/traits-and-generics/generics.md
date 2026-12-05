# Generics and bounds

Sema instantiates every generic class and free function once per distinct
concrete argument list, and checks each bound at that instantiation. This page
covers the instantiation cache, the stdlib path, the bound paths, `when` blocks
and the refusals. Dispatch through a bound is in [`dispatch.md`](dispatch.md).

## Full monomorphisation

A generic class `Box<T>` is a **template**. Each distinct `Box<C>` use site
triggers an instantiation: sema clones the template's methods and runs
`BodySubstituter` (`stdlib_class/instantiate/`) to rewrite every
`TypeParam(i) → C` and `User(template) → User(instance)` in the cloned
bodies. The instantiation cache is keyed on the **concrete argument tuple**
(an `InstantiationKey`), so two arguments never collapse onto one instance —
the return type of a generic method is the substituted type, not a frozen
placeholder. Template method bodies still carry `TypeParam`; they are never
emitted — codegen skips them via the `is_template_body` flag
(`hir_analyses::dispatch::template_body`).

```
  class Box<T>        template: bodies carry TypeParam, never emitted
        │
        ├── Box<i32>     key (Box, [i32])     BodySubstituter: T := i32    emitted
        ├── Box<string>  key (Box, [string])  second cache entry            emitted
        └── Box<i32>     key (Box, [i32])     cache hit: the same instance
```

### A generic class naming another on its own parameter

`class Box<T> { inner : Wrapper<T>; … }` is instantiated as a whole:
`Box<i32>` holds a `Wrapper<i32>`, allocated by its constructor and read through
its methods, each resolved from the same cache as a `Wrapper<i32>` the program
names directly. While `Box<T>` is lowered, `Wrapper<T>` is an *abstract instance*
— `Wrapper` cut over `Box`'s parameters, so the body type-checks against
`Wrapper`'s real members and is never emitted; each instantiation of `Box`
**rebinds** it to the concrete instance its arguments determine
(`stdlib_class::instantiate::rebinding`). The chain has any depth (`Outer<T>` → `Mid<T>` →
`Leaf<T>`), the inner class may take a different parameter than the outer one
(`Pair<K, V>` holding `Wrapper<V>`), and the instances are per argument, so
`Box<i32>`, `Box<string>` and `Box<Tag>` each own theirs. The mechanism, and
what stays answered by the template, is in
[`../../lowering/stdlib-class-synthesis.md`](../../lowering/stdlib-class-synthesis.md).

The class named must be declared **above** the class that applies it to a type
parameter, the same ordering a concrete `Wrapper<i32>` already needs: a template
is instantiable once its members are lowered. A bound on the inner class
(`Wrapper<U: Ord>`) is checked when `Box<C>` is instantiated, at that site.

### Generic stdlib classes monomorphise user-side

A pure-Axle generic stdlib class (`HashMap<K, V>`, `ArrayList<T>`,
`HashSet<T>`) is **not** precompiled per `(K, V)` in `stdlib.bc`. Its method
and constructor bodies travel whole in the metadata
(`HirFunctionExport::generic_body`), and user compilation reconstructs each
as a real (non-native) template via
`stdlib_class::generic_template::synthesise_generic_template_fn`, then
monomorphises it locally at each use site through the same `BodySubstituter`
path. Because the serialised body carries ids relative to the *stdlib build*
program, companion name tables (`GenericBodyRefs { types, fns, strings }` +
`HirClassExport.method_slots`, populated by `collect_generic_body_refs` at
build time) let synthesis re-map every id **by name** — the only stable key
across two independent `HirProgram`s:

- **TypeId** (`User`, `Constructor`, `Method{class}`, alloc / cast / field
  origins) → the owning class maps to the synthesised `class_id`; other
  classes (`IndexOutOfBoundsException`, …) resolve or synthesise on demand.
- **FunctionId** (free-function call targets) → by qualified name.
- **StringId** (`StringLiteral`, e.g. a `throw` message) → re-interned into
  the user program's string table.
- **MethodId** (internal `self.method(…)` call *slots*) → re-mapped in a
  post-backfill pass (`remap_template_method_slots`): the ctor sits in the
  stdlib slot table but is filtered + appended on the user side, so the slots
  shift. `HirNodeId`s are re-allocated.

The reconstructed instance carries `link_symbol = None`, so codegen emits a
local `define` instead of linking an external symbol — no per-`(K, V)`
factory, and any type argument works. A carried body already holds the stdlib
build's drop-insertion / refcount statements (type-substituted per instance);
the `HirFunction::carried_body` flag makes `hir_passes::{drop_insertion,
refcount_balance}` skip it so they are not inserted twice (a double free). See
`stdlib_class/generic_template.rs` and `instantiate/subst.rs::map_user_ids`.

A library class that names another generic class on its own `T` (`OptionalCell<T>` holds
an `Optional<T>`) lists that application in `HirClassExport::abstract_instances`.
Synthesis mints each entry before it resolves the class, so the carried bodies'
name tables find the instance, and each user instantiation rebinds it to the
concrete one (`OptionalCell<i32>` → `Optional<i32>`), as for a user class.

## Bounds `<T: A + B>`

A type-parameter bound is verified **at instantiation**, not at the
template. `stdlib_class/instantiate/bounds.rs::verify` checks each bound with
`bounds::satisfies`, which accepts the argument by any of three paths:

1. **`class_implements`** — the class declares the trait via `:`.
2. **`trait_impl_targets`** — a primitive, `string`, `struct` or `enum`
   equipped by an **`impl` block** inside the trait, when the block answers
   every contract method.
3. **structural conformance** — the class structurally has every method of
   the trait (`hir_checks/traits/trait_conformance::class_satisfies_trait`,
   reusing the signature-matching used for trait conformance). A class that
   satisfies the bound *only* structurally (no `:` clause) gets its
   `trait_dispatch_rows` row grafted at the instantiation site
   (`bounds::graft_structural_impl` records the implicit `: Trait` so the
   dispatch-row build emits a `(bound, class)` row), so a bounded call lowered to
   `HirCallTarget::TraitMethod` dispatches correctly off the receiver's
   `__type_id` instead of hitting an empty row. The graft is restricted to a
   class providing a real body for **every** contract method
   (`class_provides_all_trait_methods`).

| Path | Accepted when | Recorded as | Refused with |
|---|---|---|---|
| `class_implements` | the class names the trait in its `:` clause | the declared `traits` list | E0601 |
| `trait_impl_targets` | the type is equipped by an `impl` block that answers every method | the block's arms | E0601 |
| structural | the class has every contract method with a matching signature | a `(bound, class)` dispatch row, grafted when every method has a body | E0606 if it leans on a default, else E0601 |

A bound the argument cannot satisfy is **E0601**. A structural class that omits a
method the trait supplies only as a default is refused with **E0606**
(`structural_default_reliance`): the default body is grafted only for a declared
implementor. A bound's methods are
**callable through the type parameter**: `self.v.mark()` where `v : T`
resolves against the bound contract via
`expr::dispatch::calls::traits::trait_fallback::try_bound_param_method` and dispatches to the type
argument's method (`HirCallTarget::TraitMethod` — a class argument dispatches
off its RTTI header). A direct call on a concrete primitive (`(42).double()`)
dispatches through the impl-block method, and a primitive flowing into a
trait-typed slot coerces via the box above. A **primitive**
type-argument receiving a bound method *through* the parameter
(`Caller<i32>.apply` calling `item.mark()`) also works: instantiation clones
the body's `TraitMethod` target, and the post-pass
`hir_passes::dispatch::bound_dispatch` then retargets every value-receiver
`TraitMethod` (primitive, `string`, `struct`, `enum`) to the static impl-block
body (mirroring `try_impl_method`), since such a value carries no RTTI row to
dispatch on. A struct's body takes `self` by pointer, so the pass wraps the
receiver in `&receiver` exactly as a direct call does.

An **exception** (the `HirTypeDef::Exception` variant; `HirProgram::class_is_throwable`
is the O(1) `matches!(.., Exception)` test) may not
declare a trait supertype — **E0609**,
raised by `hir_checks/traits/trait_conformance`. An exception carries its
`__type_id` RTTI tag in a *trailing* slot (the fixed `ExceptionPayload`
ABI), whereas trait dispatch reads the tag from the *leading* header slot,
so a trait call on a throwable implementor would read its first user field
as the tag and miscompile. Sema rejects the combination rather than letting
codegen emit the mis-typed dispatch.

## `when` blocks

`when T: Ord { … }` gates a method group: the methods exist on an
instantiation only when the gated parameter satisfies the listed bounds.
`type_def::when_methods` lowers each group to template methods recorded on
`HirProgram::class_when_methods` (kept off the class's own method table, so an
un-instantiated template doesn't expose them ungated); at each instantiation
`instantiate::when_materialise` clones the methods of every group whose bound
holds for the concrete argument (reusing the shared `bounds::satisfies`
predicate) onto the instance's method table, and leaves out the rest (a call
on a non-satisfying instantiation stays `E0015`). A bound's methods *are* callable
through the type parameter (`item.mark()` where `item : T` →
`expr::dispatch::calls::traits::trait_fallback::try_bound_param_method` resolves it against the bound
contract and emits `HirCallTarget::TraitMethod`; a class argument dispatches
off its RTTI header, a primitive argument through its coercion box).

A generic **free function** (`fn id<T>(…)`) infers its type arguments from the call and
is monomorphised per instantiation (`stdlib_class::instantiate::free_fn`); the
abstract template is skipped by codegen via `type_params`, and a type
parameter inferable from no argument is `E0603`.

## See also

- [`traits.md`](traits.md) — trait declaration and conformance checking
- [`dispatch.md`](dispatch.md) — structural conformance and instantiation-time grafting

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An `impl` block giving a generic trait | refused with E0780: a generic bound does not bind its arguments yet | bound-argument binding, then `impl Source<i32> for Type` |
| A class as an `impl` block target | refused with E0784: a class carries its own `: Trait` clause | an order-independent impl edge on the program |
| A float key in a hashing collection, or a nullable `struct` / `enum` element in a carried-body collection | refused with E0790 (`float_key_in_hashing_collection`) and E0791 (`nullable_value_in_carried_collection`), at the instantiation that names it | the element rule of the collection |
| Per-instance cleanup of a generic stdlib collection's owned elements | gated with E0604 for by-value owned class elements | the owned-collections design (see [`../../lowering/stdlib-generic-monomorphisation.md`](../../lowering/stdlib-generic-monomorphisation.md)) |
| A library class that holds another generic class which in turn holds it back (`ArrayList<T>` and an iterator over it) | refused like any cycle between generic classes (next row) | completing an abstract instance after both classes are lowered |
| A generic function called with a value typed `Wrapper<T>` inside `Box<T>` | refused by name (`generic_call_on_open_class_argument`) | rebinding the function's specialised copy per instantiation of the class, as `instantiate::free_fn` already re-cuts one for a bare `T` |
| Two generic classes naming each other on their parameters (`List<T>` and `ListIterator<T>`, each holding the other) | the one declared first reads the other as a reservation and is refused with E0001 (`class … is not generic`), the answer any use of a generic class above its declaration gets | completing an abstract instance after both classes are lowered, instead of cutting it from members that are not lowered yet |
| A method signature naming a generic class, called above its own declaration | the call sees the signature recorded before bodies lower, which names the template | resolving class-member signatures with instantiation enabled before the first body of the class lowers |
