# Dispatch: `match type`, trait-typed values, and `@derive`

**What.** How `match type`, a trait-typed value, a trait call and `@derive` are resolved.

**Why.** All are decided in sema; codegen sees ordinary HIR forms.

**How to read.** One section per construct; [How a trait call is dispatched](#how-a-trait-call-is-dispatched)
is the runtime half.

## In the code

| Construct | File (under `crates/`) | Entry point |
|---|---|---|
| `match type` at lowering | `2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_type.rs` | `check`, `fold_concrete` |
| `match type` at instantiation | `2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/match_type_fold.rs` | `fold` |
| Zero-declarer trait | `2-sema/axle_sema_passes/src/hir_checks/traits/value_trait_use.rs` | `check` |
| Trait-typed field | `2-sema/axle_sema_passes/src/hir_checks/traits/trait_field_gate.rs` | `check` |
| Box a value into a trait | `2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs` | `try_box_coercion` |
| Devirtualise a call | `2-sema/axle_sema_passes/src/hir_passes/dispatch/bound_dispatch.rs` | `run` |
| `@derive` | `1-frontend/axle_parser/src/declarations/derive/` | `DERIVABLES` |

## `match type` — compile-time type switch

`match type T { Pattern => body, … }` selects a value by the static
identity of a type (the compile-time counterpart of the value `match`,
reusing the `TypePattern` grammar; an arm body may be
`unsupported "msg"` for a deliberate compile-time failure). Resolved
entirely by sema (`hir_builder/expr/ctrl/match_type.rs`):

```axle
fn describe<T>(x : T) : string {
    return match type T { i32 => "int", _ => "other" };
}
```

- **Concrete scrutinee** (no `TypeParam`) — folded to the matching arm at
  lowering (exact type first, then `_`); no node survives. A scrutinee with
  no matching arm and no `_` is non-exhaustive — **E0001**
  (`match_not_exhaustive`). Selecting an `unsupported "msg"` arm is **E0602**
  (`match_type_unsupported`, carrying the author's message). Both are raised
  by `fold_concrete` in `match_type.rs`.

- **Abstract scrutinee** (a `TypeParam` in a template body) — a
  `HirExprKind::MatchType` node is carried to instantiation.

  The node stands in for its value with the type of the first arm that has a
  real body — an `unsupported` arm's body is an `Error` placeholder, and reading
  a placeholder as the node's type would absorb every check the template body
  runs on the value.

  The arms are not reconciled against each other here: the instantiation's fold
  checks the arm it selects. A switch whose every arm is `unsupported` stands in
  as `Unit` until an instantiation selects one and reports E0602.

  At instantiation `match_type_fold::fold` (driven by `BodySubstituter`)
  substitutes the scrutinee and splices in the chosen arm's body.

  A selected `unsupported` arm or a non-exhaustive switch at the instantiation
  is recorded as a `MatchTypeInstFailure` and drained into the same E0602 /
  E0001 diagnostics by `method_clone::substitute_body_types`, so sema rejects it
  before codegen.

  The codegen dispatcher keeps its `MATCH_TYPE_REACHED_CODEGEN` `internal_err`
  only as a safety net for a residual node in an un-instantiated template body,
  which `is_template_body` already skips.

- **Scrutinee still abstract after substitution** — an instantiation can itself
  be a template: a generic free `fn` called from a generic class's body with
  that class's own parameter (`describe(self.value)` inside `Wrap<U>`) is
  specialised at `T = U`.

  No `Exact` arm can name an abstract type, so `fold` **defers** the node
  instead of reporting it non-exhaustive (`contains_type_param` on the rewritten
  scrutinee, the same test the lowering-side guard applies).

  The abstract specialisation keeps its `type_params` — codegen skips it like a
  template — and the instantiation that makes the caller concrete (`Wrap<i32>`)
  re-specialises the call (`instantiate/respecialise.rs`), at which point the
  fold picks the arm.

```
              match type T { … }
                     │
                     ▼
      T has no TypeParam (concrete scrutinee) ─────yes────▶ fold_concrete (lowering)
                     │ no                                    ├─ arm names T exactly ─▶ splice arm, node gone
                     ▼                                        ├─ no arm, no `_` ─▶ E0001 match_not_exhaustive
      HirExprKind::MatchType node carried to instantiation     └─ selects `unsupported "m"` ─▶ E0602
                     │
                     ▼           (match_type_fold::fold, at instantiation)
      substituted scrutinee still contains a TypeParam? ──yes──▶ fold DEFERS the node
                     │ no                                        (kept as its own template,
                     ▼                                            re-specialised when the
      fold picks the matching arm                                 outer call turns concrete)
        ├─ arm found, real body ─▶ splice, node gone
        ├─ arm found, `unsupported "m"` ─▶ MatchTypeInstFailure::Unsupported → E0602
        └─ no matching arm ─▶ MatchTypeInstFailure::NonExhaustive → E0001
```

Guard: `tests/samples/compile_pass/generics/match_type_tag.axle`,
`tests/samples/compile_pass/generics/match_type_free_fn_from_generic_class.axle`,
`tests/samples/compile_fail/generics/match_type_unsupported_selected.axle`,
`tests/samples/compile_fail/generics/match_type_instantiation_non_exhaustive.axle`.

## A trait name as a type

A trait-typed value dispatches dynamically: the trait *is* the contract, and the
named trait type reuses the dispatch, assignability and conformance machinery
with no HIR variant of its own.

A trait written *with arguments* is `HirType::TraitObject`, the application's
variant (see [`traits.md`](traits.md)). A `Trait` slot accepts only a value whose
class satisfies the trait, and the trait-typed-receiver assignability gate
rejects a non-declarer at the call site.

A fat-pointer representation is not built.

A trait with **zero classes that declare the trait** would be an unguarded edge:
its `trait_dispatch_rows` row set is empty (and it has no `impl_methods` /
`trait_box_rows` declarer either), so a value typed as such a trait could never
be dispatched and would ICE at codegen on that uncommon path.

`hir_checks::value_trait_use` closes it: after
`hir_analyses::trait_dispatch_rows` fills the three declarer surfaces, this
read-only pass rejects **every value-position use** (parameter / field / return
/ local) of a zero-declarer trait with **E0605** (`trait_no_declaring_class`).

Carried generic-collection bodies are skipped — their trait-typed signatures
resolve against a declarer in another unit, not a local dispatch table.

Guard: `tests/samples/compile_fail/oop/trait_no_declarer_value_type.axle`,
`tests/samples/compile_fail/generics/collection_of_a_trait_nobody_declares.axle`.

### Trait-typed fields — E0709 gates the class-declarer case

A trait-typed **field** (`source : Trait`; a field owns what its type says, and an
`own` / `shared` qualifier in front of it is refused at parse) splits into two cases the field storage cannot distinguish (both
lower to a guarded opaque pointer — `decl_types` / `types/table.rs` route a
trait reference through `trait_type_ids`, which is seeded from the declarations,
so an applied `TraitObject` reaches the same lowering):

- A **boxed value** — a primitive / `struct` / `enum` coerced into the trait at
  the argument / var-init / return / element boundary
  (`calls::traits::trait_box`), stored as a header-carrying box.

  Reached through a trait-typed field it is *conservatively leaked* (a
  documented limitation), but it is memory-safe and **compiles**
  (`compile_pass/oop/primitive_to_trait_value_escaping.axle` stores a boxed
  `i32` into a `Holder.item : D` field). Not gated.

- A **class declarer** — where the contract breaks. A field's ownership is
  its type, and a trait-typed field has no class to release, so the object stored
  into it is conservatively leaked and never refcount-balanced — the resource
  silently leaks with no diagnostic.

| | Boxed value | Class declarer |
|---|---|---|
| Source | primitive / `struct` / `enum` coerced into the trait at a boundary (`calls::traits::trait_box`) | an object of a class that declares the trait |
| Field storage | header-carrying box (guarded opaque pointer, same shape as the other case) | guarded opaque pointer to the object itself |
| Ownership of the field | irrelevant — boxed on coercion | its type: a trait-typed field has no class to release |
| Reached through the field | conservatively **leaked** — memory-safe, documented limitation | the stored object leaks and is never refcount-balanced — silent resource leak |
| Diagnostic | none — compiles (`primitive_to_trait_value_escaping.axle`) | **E0709** (`trait_field_gate`) |
| Told apart by | `HirProgram::trait_box_rows` (`box_class`) marks it a recorded box | a `(trait, class)` row in `trait_dispatch_rows` whose class is **not** a recorded box |

`hir_checks::trait_field_gate` rejects the second case with **E0709**, run in
`run_value_trait_check` alongside E0605 and gated off the LSP / stdlib paths.

It tells a genuine class declarer from a box by `HirProgram::trait_box_rows`
(`box_class`): a `(trait, class)` row in `trait_dispatch_rows` whose class is
not a recorded box is a real declarer. Partitioned against E0605 (a trait with
no declarer at all in a value position).

Two types of the table are not asked, since their author wrote no field: the struct
that stands for an owning tuple, and the frame of a machine
(`HirProgram::machine_frames`). A function that waits may therefore take an object
through a trait, or keep one in a local, and `drop_insertion` releases it as in any
other function. Guards: `compile_fail/oop/class_stored_in_a_trait_typed_field.axle`,
`compile_pass/concurrency/task_holds_an_object_through_a_trait.axle`.

The full owned/borrow-field lowering (carry a 3-way ownership on the field
through the parser/AST, wrap the field type by tier in `lower_field`, and the
`own`-field single-free via the deferred owned-trait representation; the boxing
at `assignment::assign` is already in place through
`slot_fit::fit_to_declared_slot`) is listed under
[Limits / Uncabled](#limits--uncabled).

### `Trait[]` — heterogeneous trait-object arrays

An array whose element type is a trait object holds a **pointer to a tagged
object** per slot — a class declarer stored as its own pointer, or a struct /
enum / primitive **boxed on coercion**.

The element type resolves like any array:
`AxleType::Array { element_type: Trait, .. }` →
`HirType::Array { elem: User(trait_id), size }` (`resolve_array`); "trait-ness"
is the `HirTypeDef::Trait` check on `trait_id` — the same shape a single `Trait`
slot carries.

The literal `[a, b, c]` is **homogeneous**: its element type is the declared one
when a slot gives it one, and the first element's otherwise.

Under a declared type each element is normally *lowered into* it (an untyped `0`
in an `i64[]` is an `i64`); when that type is a trait object,
`collections::array_init_with_target` instead **coerces each element into the
trait slot** — a class / struct / enum mix has no common concrete type, the
trait is the shared one, and boxing rather than re-typing is what fits a value
type into it.

Per element it runs the same `try_box_coercion` the argument / var-init
boundaries use: a class flows in as its object pointer, a struct / enum /
primitive is boxed into a tagged class-box, and a **non-declarer** is rejected
with the heterogeneous-element diagnostic (`array_heterogeneous`), worded
against the trait.

The declared element type reaches the literal from a `let`
(`let items : Draw[] = […]`), which `expr::coerce::into_slot::lower_by_shape`
answers by threading `declared_array_elem` into `array_init_with_target` exactly
as it already does for `ArrayRepeat`.

Iterating and calling a method per element — `items[i].m(…)` — needs **no
new machinery**: the `Index` expression's type is the array element type
(`peel_indexable` → `User(trait_id)`), so `method_call` peels it to a trait
and routes to `trait_method_call` (`HirCallTarget::TraitMethod`) just as a
`Local` / `Param` / `Field` receiver would. The only new part is that the
receiver came from an array index.

**Ownership.** A `[a, b, c]` literal bound to a `Trait[]` is a heap buffer
(`HeapArrayInit`). The escape pass marks each class element it takes as
escaping, so the element's own local files no scope-exit release; the array's
per-slot walk releases it instead, dispatching the destructor off the slot's
`__type_id`.

That walk is named only when `elem_ownership` proves the binding the sole owner,
which for a literal means every element is a fresh allocation or a clean temp
(`clean_move_in_locals`: one allocation, read nowhere else, taken by exactly one
literal, once per execution: a move under a loop its allocation is outside of,
or a read after the move, refuses it).

An element that fails the test leaves the whole array unreleased — a leak, never
a double free.

A **boxed** value element (`HeapAlloc<box>`) reached through the trait-typed
array slot is a borrow-view neither `drop_insertion` nor `synth_destructors`
claims, so it is **conservatively leaked** (memory-safe), exactly as an escaping
boxed value through any trait-typed binding is.

Single-free of boxed elements awaits the same owned-trait representation.

## `@derive(...)`

`@derive(Trait, …)` on a class is expanded at parse time
(`axle_parser/declarations/derive/`, one synthesiser file per derivable
trait, registered in the data-driven `DERIVABLES` table) into synthesised
method members. A purely syntactic expansion — like a macro — so each
method flows through normal lowering, conformance, and codegen unchanged.
Five traits are derivable, each injecting one method over the class's
fields:

| `@derive` trait | Injected method |
|---|---|
| `Eq` | `equals(other) : bool` |
| `Ord` | `compareTo(other)` |
| `Hashable` | `hashCode() : i64` |
| `ToString` | `toString() : string` |
| `Clone` | `clone()` |

`clone` has a second reader besides the author: `copy` of a struct holding an object duplicates that object by
calling the `clone()` its class declares, derived or hand-written
([`value-gestures.md`](../../lowering/value-gestures.md#an-object-is-copied-by-its-class)). The derived body rebuilds
the receiver through the positional constructor, so it is a fresh object the copy owns.

Each synthesiser also posts the matching capability trait as a `:` supertype.
The five traits (`Eq`, `Ord`, `Hashable`, `ToString`, `Clone`) are declared in
the runtime's `lang.axle`, so a derived class is a real trait declarer and
satisfies `<T : Trait>` through the declared-trait path.

Guard: `tests/samples/compile_fail/derive/derive_unknown_trait.axle`,
`tests/samples/compile_fail/derive/derive_on_exception_rejected.axle`.

Rejected at parse time:

- a collision with a hand-written method of the same name
  (``cannot derive `Eq`: `equals` is already defined``);
- an unknown derivable trait (the message lists the registry);
- a non-identifier argument (`@derive("Eq")`);
- derivation on a generic class (`ERR_DERIVE_ON_GENERIC_CLASS`): the
  synthesised members would need the class's own type arguments;
- derivation on an `exception` (`ERR_DERIVE_ON_EXCEPTION`): an exception
  declares no trait, so the synthesised supertype would be refused (E0609).

## How a trait call is dispatched

```
  call site   m.hit()        (m : Mob, a trait-typed receiver)
        │  trait_method_call: resolve `hit` in Mob's contract (E0030 if absent)
        ▼
  HirCallTarget::TraitMethod { trait_id: Mob, method_index }
        │  hir_passes::dispatch::bound_dispatch, after instantiation
        ├── value receiver with an impl-block method ──▶ Function(method body), direct call
        ├── class whose instances all run one body ─▶ Function(sole body), direct call
        └── anything else ─────────────────────────▶ kept: codegen reads __type_id,
                                                     indexes trait_dispatch_rows
```

The direct call is what the ownership walks can see through; the kept
`TraitMethod` is the one that needs the RTTI tag. `x is Trait` reads the same
declarer set (`trait_impl_closure`).

## See also

- [`traits.md`](traits.md) — trait declaration, default bodies, and conformance
- [`generics.md`](generics.md) — bounds checking
- [`../assignability.md`](../assignability.md) — the subtyping relation traits ride on
- [`../../lowering/method-call-dispatch.md`](../../lowering/method-call-dispatch.md) — where a trait receiver sits in the dispatch order.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Owned-trait representation (single free of a boxed value or an `own` class behind a trait-typed binding or field) | not built: a boxed value is conservatively leaked and a class declarer in a trait-typed field is refused with E0709 | a 3-way ownership carried on the field through the parser and AST, with `lower_field` wrapping the type by tier |
| `String` as a boxed primitive | not a boxable primitive (`boxable_shape` in `trait_box/mod.rs`): the box has no destructor, so an escaping box would free the buffer at the creating scope | the owned-trait representation above |
| `Trait` as a fat pointer | deferred: the spelling resolves to the named trait and reuses the dispatch-row machinery | a separate representation, with an ABI change |
| `@derive` on a generic class | refused at parse time (`ERR_DERIVE_ON_GENERIC_CLASS`) | the derive synthesisers would thread the class's type arguments through |
