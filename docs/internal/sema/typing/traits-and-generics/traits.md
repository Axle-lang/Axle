# Traits

**What.** What a trait is in the HIR, how a class, struct or enum is checked
against it, how a header-less value is boxed into a trait slot, and how a trait
application carries its type arguments.

**Why.** A trait-typed call dispatches by the receiver's RTTI word through a
per-`(trait, class)` row, so every pair must have a row, and every coercion that
changes representation must build a box.

**How to read it.** Contract, defaults and `impl` blocks first, then
conformance; the value-to-trait section is the representation decision, the
generic-trait section covers the arguments.

## Traits are the capability contract

A `trait` lowers to `HirTypeDef::Trait`, the one internal representation of a
capability contract. A class satisfies it through the `:` supertype clause, a
struct or enum through that clause or an `impl` block.

```axle
trait Reader {
    fn read(self) : i32;
    fn twice(self) : i32 { return self.read() * 2; }   // default body
}
class Mem : Reader {
    v : i32;
    Mem(v : i32) { self.v = v; }
    fn read(self) : i32 { return self.v; }
}
fn use_reader(r : Reader) : i32 { return r.twice(); }
```

## In the code

| Question | File | Entry point |
|---|---|---|
| Contract lowering | `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_def.rs` | `trait_def`, `lower_contract_method` |
| Default grafts | `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default.rs` | `reserve_trait_default_grafts`, `fill_trait_default_bodies` |
| `impl` blocks | `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_impl.rs` | `TraitImplLowering` |
| Conformance | `crates/2-sema/axle_sema_passes/src/hir_checks/traits/trait_conformance.rs` | `check` |
| Signature match | `crates/0-base/axle_hir/src/program/query/traits/trait_conformance.rs` | `TraitBinding::signature_matches` |
| Which body fills a slot | `crates/0-base/axle_hir/src/program/query/traits/trait_slot.rs` | `trait_slot_member`, `trait_slot_body` |
| Boxing a value | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs` | `try_box_coercion`, `synth_declared_boxes` |

## How a trait-typed call picks its body

A trait-typed receiver dispatches at runtime off the **RTTI header**:
`fn use_reader(r : Reader)` selects the concrete `read` body per instance.

- The slot is resolved **breadth-first from the receiver's own contract**
  (`calls::trait_dispatch::resolve_in_trait_closure`). A method a trait
  redeclares is dispatched against that trait, not the supertrait it inherits
  from.
- A redeclaration keeps the inherited signature
  (`hir_checks::traits::trait_redeclared_methods`, E0803).
- The arms of the dispatch are the classes serving the **receiver's** trait
  (`HirProgram::trait_call_arms`): an `InputStream` value calling a `Closeable`
  slot reaches `InputStream` declarers only.
- The emitted `method_index` indexes the declaring trait's
  `trait_dispatch_rows` row, so losing the resolution order indexes another row.

Guard:
`test_trait_dispatch_redeclared_method_resolves_against_the_receivers_own_contract`.

## Default method bodies

A `TraitMethod` carries `default_body`, and the contract `HirTraitMethod` carries
a `has_default` flag (stamped in `trait_def::lower_contract_method`). A class that
omits a defaulted method conforms only when `trait_default_impls` holds an entry
for the omission.

That table is the one the dispatch row reads, so conformance cannot accept a
default the row cannot supply. Without the entry it raises E0026
(`trait_default_unavailable`).

### The graft is split across two passes

| Pass | Function | Does |
|---|---|---|
| 1 | `type_def::reserve_trait_default_grafts` (from `preregister_ids::on_class`) | decides from the AST which defaulted methods the class omits, reserves a `FunctionId`, records `program.trait_default_impls` |
| 3 | `type_def::fill_trait_default_bodies` (from `lower_decls::on_class`) | lowers the AST body against the class into that id (`convert_default_method`, pinned on the class so `self.…` resolves) |

Both passes are therefore independent of declaration order.

| Receiver | How the default is reached |
|---|---|
| concrete (static dispatch) | `trait_fallback::try_trait_default_method` → `HirCallTarget::Function` |
| trait-typed (dynamic) | the graft id fills the omitted slot in `trait_dispatch_rows` (`axle_sema_facts::call::trait_rows::build_table`) |

Codegen is unchanged (CONV-001).

The reserved row carries the trait the reservation could name, a local trait
above the declarer or a dependency trait. `try_trait_default_method` reads that
contract's signature when the call is lowered **above** the declarer, before its
graft body exists.

A row whose trait the reservation could not name (a local trait declared below
the declarer) falls back to the graft function. A generic trait's contract is not
used: its specialised body is the authority.

### Stdlib and dependency traits

- A **stdlib** trait's default body is carried in the metadata
  (`HirTraitMethodExport::default_body`) and grafted by the same two-pass shape,
  but only for the self-referential primitive bodies the build admits
  (`default_body_graftable`, see [Limits](#limits--uncabled)).
- Both passes read one walk over the stdlib `extends` graph
  (`TraitScope::stdlib_trait_closure`, last-named trait first, each trait once).
  It stops at any name the unit already resolves, so reservation and fill agree
  on the supplying trait.
- A **dependency crate** trait grafts the same way, for classes, structs and
  enums. A dependency's AST is gone when its dependent is lowered, so
  `record_exports` keeps each declaration beside its id
  (`ExportTable::trait_source`, supertraits resolved in the declaring crate).
- `type_def::trait_source`'s `TraitScope` is the one door both passes read: a
  local name, or a name an import bound to a dependency trait's id. The closure
  walk is **by id** for a dependency trait, because a supertrait name written
  there may mean nothing in the dependent crate.
- The body is lowered in the declarer's crate against the trait's **resolved
  contract** (`convert_dependency_default_method`: parameters, return and
  `throws` come from `HirTraitMethod`).

A dependency body is carried only when it names nothing but literals, `self`, the
method's parameters and the members reached through them
(`type_def/trait_default_carry.rs`). Any other body (a free function, a type
written by name, a local declaration) and a generic trait are refused with E0026
`trait_default_not_carried`, naming the trait, the method and the construct. The
reserved graft stays, so no second diagnostic about a short row follows.

### Which default wins in a diamond

**The walk's order decides.** The supertype closure (`type_def::supertypes`, the
one walk the class and value-type grafts share) is LIFO, so the **last-named**
supertype is visited first, and `fill_trait_default_bodies` grafts the first body
carrying a default. `class Combo : A, B` therefore runs `B`'s default.

A closure handed back as a set (`axle_sema_kernel::dataflow::propagate`) would
leave the choice to hash iteration, and one source would call a different default
from one build to the next.

Guard: `test_trait_default_diamond_body_comes_from_the_last_named_trait`.

## `impl` blocks

A module-level `impl Trait for Type { fn … }` block gives a type declared
elsewhere (a primitive, `string`, a struct or enum of another crate) a trait.

| Rule | Refusal |
|---|---|
| the trait must be declared by the unit (orphan rule, `lower_decls::on_impl`) | E0800 |
| a type the unit declares names the trait in its own header | E0784 |
| a method whose signature is not the contract's | E0029 |
| other block-shape faults (`TraitImplLowering`) | E0780–E0786 |

- The unit's blocks are gathered by trait (`pre_passes::impl_index`). Pass 1
  reserves a slot per method under
  `naming::impl_method_fn(trait, method, block_idx)`, and pass 3 lowers them with
  the trait, wherever the block is written.
- A block records its target in `GenericsCtx::trait_impl_targets` **only when it
  answers the whole contract**, which is what lets a primitive satisfy a bound.
- Each method lowers into a free function recorded in `program.impl_methods` as
  `ImplMethod { trait_id, receiver, method, function }`, against the parameter
  names its author wrote.
- Every callable row is recorded before any body is lowered, so a method may call
  another of the same block, or itself. An omitted method with a default is
  lowered after the written ones.
- A direct call on a concrete receiver dispatches statically. A struct receiver
  is passed by pointer, a primitive, `string` or enum by value.
- A method whose body is `{ unsupported "msg" }` answers the contract (the target
  joins the bound membership) but reserves no slot and records no row. A direct
  call, or a call through a bound, is E0015
  (`hir_checks::impl_unsupported_call`).
- A block that fails validation writes an error body into every slot it reserved:
  a write-once table cannot keep pass 1's placeholder.

## Homonym methods across traits

Two traits whose blocks both give one type a method of the same name are both
lowered.

- A bare `value.method()` resolves through `HirProgram::traits_giving`: one trait
  is a static call to its block's body, two is E0785
  (`trait_fallback::try_impl_method`).
- `Trait::method(value, …)` is lowered by `calls::traits::trait_qualified`: the
  block's body when the trait gives the value one, else dispatch through the
  trait for a class implementing it or a value typed by it. A struct or enum
  naming it is boxed first. A value the trait does not reach is E0601.

## A method that names its trait

In a type body, `fn Shape::v(self)` keeps its whole spelling as the member key
(`FunctionDecl::member_name` gives `v`, `served_trait` gives `Shape`), so
`Shape::v` and `Score::v` are two members.

Every reader that fills a trait slot asks one door,
`HirProgram::trait_slot_member` / `trait_slot_body`. The order is a member naming
the trait (matched by its last path segment), then a plain member up the base
chain, then a grafted default.

Conformance, the dispatch rows, the value-type bodies and the box shims all go
through it, so a call through the trait runs the body the check accepted. A bare
`c.v()` with no plain `v` takes the one qualified member, and refuses two
(E0785, `method::trait_qualified_member`).

| `hir_checks::traits::trait_qualified_members` refuses | Code |
|---|---|
| a path that serves no implemented trait declaring the method | E0801 |
| one plain member that would answer two traits declaring the same name | E0802 |

The AST default grafts compare `member_name`, so a qualified member also stands in
for a defaulted slot of the same name.

## Conformance

`hir_checks::trait_conformance` (run by the checks schedule, after
`trait_edge_arity`) walks each class's `:` supertype closure across the base
chain (`declared_trait_closure`, built on `collect_trait_closure`, the walker the
dispatch-row build shares).

| Failure | Code |
|---|---|
| no body for a contract method | E0026 |
| parameter, return or passing mismatch | E0029 |
| the body throws an exception the contract's `!` set does not cover | E0029 |
| an exception class listing a trait | E0609 |

**Matching is invariant**, apart from `Self`: a trait call selects the class body
directly, so a covariant return would need a shim codegen does not emit.

- Each parameter must pass the same way (`HirParameter.passing`): a body taking a
  `mut` struct by address where the contract passes it by value is a mismatch.
- Each parameter must honour the contract's ownership
  (`OwnershipKind::honours`): equal conventions, or a read-only parameter under a
  `mut` one. An `own` body under a lent argument would release what the caller
  owns, and a borrowing body under `own` would leak.
- The receiver is not held to it: the stdlib streams close and read through
  `mut self` under `self` contracts.
- A **static** method never satisfies an instance contract, so the method is
  reported missing (E0026). A machine (suspending) method is refused the same
  way by `signature_matches`, and reported E0029.
- Throws are compared **by name** plus the name-based subclass chain, never by
  `TypeId` (a synthesised stdlib trait resolves names to distinct ids). A name
  that does not resolve is accepted.
- Inherited and overriding methods are re-checked over the full base chain.

Synthesised stdlib classes are skipped: the stdlib build verified them.

An `impl` block asks the same parameter question through
`HirProgram::parameter_honours_contract` (ownership honours **and** the same call
convention, since the block is judged before `passing` is stamped). Its receiver
must match exactly.

A **struct** or **enum** conforms too. It has no base chain, so conformance walks
its `value_type_trait_closure` and resolves each slot through the type's inherent
`methods` (`resolve_value_method_fid`), over the same
`TraitImplementer::check_against` path.

## Dispatch rows

`hir_analyses::trait_dispatch_rows` precomputes, for every `(trait, class)` pair,
the row of concrete `FunctionId`s in contract order into
`HirProgram::trait_dispatch_rows`.

A trait-typed call (`HirCallTarget::TraitMethod`) keeps the receiver a plain
object pointer. Codegen selects the row by the runtime `__type_id` and indexes it
by `method_index`: no fat pointer, no ABI change. A class that inherits an
implementation through its base chain gets its own row.

A struct or enum reaches a trait slot **boxed** (below), so its row is the box's
`(trait, box_class)` row, never a raw `(trait, struct)` one.

## Value→trait coercion (box-on-coercion)

The decision a trait-typed slot makes about an incoming value:

```text
value of type T flows into a trait-typed slot
  T is a class (object header carries __type_id)  -> no box: the object pointer
                                                     is the trait value (zero cost)
  T is a primitive, struct or enum (no header)
      boxable_shape(trait, T)?   no  -> no box is built for the pair
      T a struct/enum?           yes -> classify: is_copy_safe_value?
                                        no  -> no box (the copy would own a resource)
                                        yes -> try_box_coercion: HeapAlloc<box>,
                                               unbox shim per contract method
```

A header-less value that *satisfies* a trait also **coerces into a trait-typed
slot**. This covers a **primitive** and a **value type** — a `struct` / `enum`,
both stored inline with no `__type_id` header — equipped by an impl block, or a
struct/enum that names the trait in its `:` clause.

When such a value flows into a trait-typed slot,
`calls::traits::trait_box::try_box_coercion` wraps it in a synthesised one-field
**box class** laid out so its RTTI tag sits at offset 0 like any class.

The boundaries are:

- a call or ctor argument, through a resolved or a trait-typed receiver alike (`take(v)` for `fn take(x : D)`);
- a variable init (`let x : D = v;`);
- a store (`x = v;`, `obj.f = v;`, `xs[i] = v;`);
- a struct literal's field, an enum payload, a `super(...)` argument or a function return.

Those boundaries reach it through `coerce::slot_fit::fit_to_declared_slot`
(`coerce_call_args`, `var_decl`, `assignment`, `struct_literal`, `enum_ctor`,
`super_call`, and `return_stmt` against the pinned `current_return_type`; the
late `hir_checks::return_type` check is box-aware). Trait-qualified calls and
`Trait[]` literals call `try_box_coercion` directly.

Guard: `tests/samples/compile_pass/oop/primitive_to_trait_value_escaping.axle`.

The wrap is a `HeapAlloc` typed `HeapOwned<box>`; a synthesised ctor stores the
value into the box field (a struct/enum value is `own`ed in, a primitive
copied), and one **unbox shim** per trait method loads the field and tail-calls
the concrete body — the impl-block method, or the struct/enum's inherent method
(falling back to a grafted trait default, `resolve_value_method_fid` /
`trait_default_impl_for`).

The shim inspects that body's own `self` slot to shape the receiver: a
**pointer** `&self.value` for a struct or grafted-default body (struct methods
take a pointer receiver), the **loaded value** for a primitive or by-value enum
receiver.

Each box is recorded in `HirProgram::trait_box_rows`;
`hir_analyses::trait_box_synth` materialises its
`trait_dispatch_rows[(trait, box_class)]` dispatch row (after
`trait_dispatch_rows` rebuilds the class rows), so `expr/trait_dispatch.rs`
dispatches the box exactly like a class — **unchanged, zero ABI change**.

Additive: class→trait stays zero-cost, and a throwable box never arises (the box
is a plain class, so E0609 is unaffected).

A struct or enum trait **default** grafts exactly like a class default
(`type_def::trait_default_value`): pass 1 reserves a `FunctionId` for each
omitted defaulted method, pass 3 lowers its body against the declarer; the box
shim then reaches it through `trait_default_impl_for`.

The two value kinds differ only in the grafted body's receiver shape — a
**struct** takes `self` by pointer (`convert_default_method` with
`DefaultReceiver::Pointer`, like an inherent struct method), an **enum** **by
value** (`DefaultReceiver::Value`, so `match self` in the default reads the
variant tag) — and the shim passes the receiver in whichever shape that body's
own `self` slot declares.

Only value types whose fields / payloads are trivially-copyable scalars are
boxed **at a coercion site** (`is_copy_safe_value`) — a value owning a resource
would risk a double-free on the box copy, so no coercion into it is emitted.

### A box per declared pair, not per coercion site

A coercion site is not the only place a box is needed.

Codegen lowers a `TraitMethod` call in **every** body that writes one — a
`fn total(a : Area)` nothing calls included — and resolves it against the
trait's dispatch rows, so a row must exist for every pair the program's
declarations state, not only for the pairs a reachable coercion happens to
build.

`calls::traits::trait_box::synth_declared_boxes` therefore mints one box, once
every crate has been lowered and before the freeze, for every pair
`boxable_shape` states:

- each **concrete** struct / enum (not a template, and not an instantiation whose
  substitution still names a type parameter) naming the trait in its
  `traits` closure, or given it by an impl block;
- each primitive given the trait by an impl block answering every contract
  method.

`boxable_shape` is the *declaration* question — does the type satisfy the trait
— and is the predicate `classify` builds on, so the synthesis half and the
coercion half cannot disagree about what a boxable pair is.

A declaration box is **inert** until a coercion site allocates one: the class
exists, but no object carries its `__type_id`, so the extra dispatch row is
never selected and `x is Trait` (whose accept-set is `trait_dispatch_rows`'
keys) gains a tag nothing holds.

The copy-safety gate above therefore applies **only** to the coercion path,
where a value is actually copied in.

The escape analysis chooses storage: a **non-escaping** box demotes to a stack
slot (no drop); an **escaping** box (stored in a field / returned) stays on the
heap.

Heap boxes are memory-safe (no double-free, no dangling read), but a heap box
reached through a trait-typed binding is **conservatively leaked** — a
trait-typed binding is a borrow-view in the type model, so single-free under
escape awaits an owned-trait representation.

Because the box carries no destructor, **`String` is not a boxable primitive**
(`boxable_shape` in `trait_box/mod.rs`; the test
`test_is_boxable_primitive_rejects_string_and_aggregates` pins it): an escaping
boxed `String` would free its computed buffer at the creating scope while the
box still points at it (use-after-free).

Only trivially-copyable scalars box today; re-enabling `String` is gated on the
owned-trait representation (the box owning and freeing its field exactly once).

## The `:` supertype clause

`class Foo extends Base : Trait1, Trait2 { … }`: the parser stores the `extends`
type in `base_class` and the `:` list in `traits` (an exception likewise,
defaulting its base to `Exception`).

Sema (`type_def/class_inherit.rs` `lower_class_inheritance`) resolves the base
and checks that every `:` entry is a trait, using the `class_type_ids` set
stamped in pass 1 (`preregister_ids`), read through `ClassEdges::resolve` —
*not* the `HirTypeDef`, which may still be the pre-pass `Struct` placeholder at
that point.

A class in the `:` list is **E0033**, whose hint gives the `extends` spelling.
`extends` is contextual: a word only after a class or exception name.

A trait may itself name **super-traits** (`trait Reader : Closeable`), and
the subtyping relation honours them: a value statically typed as a sub-trait
flows into a super-trait slot. `assignability::is_subclass_of` routes a
trait `sub` through `axle_hir::program::trait_chain_reaches` (the same walk
the conformance/dispatch-row build uses), so a `Reader` argument is accepted where
a `Closeable` is expected.

## Generic traits: the clause binds the parameters

`trait Iterator<T> { fn next(self) : T; }` declares a type parameter. `HirTypeDef::Trait::type_params` keeps its name (`["T"]`), and the contract slot naming it is `TypeParam(0)`, the parameter's position.

**The clause records the arguments.**

- `class Counter : Iterator<i32>` states what that position is.
- `lower_class_inheritance` records a `TraitEdgeArgs { class, trait_id, args }` row on the program (`HirProgram::trait_edge_args`), one per listed trait; a bare `: Iterator` records an empty `args`. `trait_def` records the same row for each supertrait clause, owned by the subtrait.
- Rows are read through `HirProgram::edge_args_of`, which walks the base chain.
- The arguments resolve in the class's own scope, so `class Box<T> : Iterator<T>` records `TypeParam(0)`.
- An instantiation (`Instantiated::carry_trait_edges`, `stdlib_class/instantiate/mint.rs`) copies the row with the class's arguments substituted, so a reader never substitutes twice.

**Conformance binds before it compares.**

- `TraitBinding::admits` (`axle_hir`) rewrites the contract slot's `TypeParam(i)` to `args[i]` (`HirType::with_type_params_bound`) and `Self` to the class (`HirType::with_user_type_as`).
- The class's slot must equal the result: `next : T` is `next : i32` for `: Iterator<i32>`.
- A slot that names a type parameter is compared only against the bound slot.
- The trait's `TypeParam(i)` and the class's own `TypeParam(i)` are different scopes. So `class Pair<K, V> : Iterator<V>` with `next : K` is E0029 even though both are index `0`.
- The verbatim match stays only for a slot naming no parameter, such as a genuine trait-typed parameter.
- A slot naming a parameter the edge has no argument for is accepted without a comparison (see Limits).

**The arity is checked by name.** The `trait_edge_arity` row (`edge_arity::check`) reports a count that differs from the trait's declared parameters (E0001, `trait_arity_mismatch`):

- once, on the declaring template rather than on each instantiation;
- for a bare clause on a generic trait, which writes none;
- for an `exception`, which keeps its edges for the refusal of its traits.

`trait_conformance` reads the same edges through `edge_arity::MismatchedEdges`. It does not judge the signatures of such an edge: the wrong count is reported alone, with no cascaded E0029. A missing method (E0026) is still reported.

- The set answers for the clause a base wrote: `HirProgram::edge_of` walks the base chain, so a subclass of a class with a wrong clause is suppressed as well.
- The suppression is load-bearing for a clause with too many arguments, where the extra ones would otherwise bind real types. A bare clause binds nothing, so it reports no signature error either way.

A `struct` or `enum` clause takes bare names, so type arguments on one are a parse error and no row exists for them. A stdlib trait's parameter names cross `stdlib_meta.bin` on `HirTraitExport::generic_params`.

**The edge is conformance's fact.** The `for (x of it)` desugar does not read
it: it recognises the protocol by the methods a class declares and types the
element by what the method returns, so a class that omits the clause iterates
too
([`../../checks/range-and-double-await.md`](../../checks/range-and-double-await.md)).

A parameter that appears only in a *supertrait's* contract is bound through the
supertrait edge: `HirProgram::closure_args_of` follows the edges from the trait
the clause names.

**The application carries the arguments.** `fn drain(s : Source<i32>)` writes the trait applied, and that is a type: `HirType::TraitObject { trait_id, args }`, built by the resolver (`ResolveCtx::trait_application`) wherever the name appears — a parameter, a field, a local, a return, an argument, and nested inside another type (`Source<i32>[]`, `Source<i32> | null`), because the resolver is the one place every position goes through.

- A **bare** reference writes no arguments and stays `HirType::User(trait_id)`: the contract it names is the trait's own, and its `TypeParam` slots have nothing to bind them. `ResolveCtx::trait_application` builds the applied form; the one-door compatibility test for a class value is `HirProgram::serves_trait_application`.
- A trait is **not monomorphised** the way a class is. `Box<i32>` is a second `HirTypeDef` with its own `TypeId`, which is where its arguments live; a trait application has no such second id — one declaration carries the dispatch rows, the conformance edges and the RTTI path — so the arguments ride on the type instead.
- A call through the value binds the contract with them (`HirTraitMethod::with_type_params_bound`): `Source<i32>`'s `pull(self) : T` is an `i32` at that site, and `push(self, v : T)` takes one. Only a slot that *is* a type parameter is rewritten; one nested in another type (`Wrapper<T>`) is that type's own argument list, which no edge records — see the Limits table below.
- A method reached through `extends` is written over the **declaring** trait's parameters. The lowering of `trait Sub<T> : Source<T>` records a row in `trait_edge_args` owned by `Sub` (not by a class), carrying the arguments it applies `Source` to in its own scope; `closure_args_of(class, Source)` binds them to what the class wrote for `Sub` (`class C : Sub<i32>` binds `Source`'s `T` to `i32`), and conformance reads the slots through that answer.
- Two applications are one type only when they agree on their arguments
  (`assignability::rules`, refined by the clause check in
  `assignability::is_assignable_in_program`, the one door): a `Source<string>`
  does not reach a `Source<i32>` slot, because the callee would read its
  contract through arguments the value does not satisfy.

  A **class** value reaches an applied slot when its own clause bound the same
  arguments — or through a coercion box, which writes no clause.
  - A **trait** reference reaches one only with its own arguments, so a bare reference and an application of *another* trait reach none: neither states this trait's arguments, and this test does not follow the supertrait edges conformance follows (see the Limits table).
  - An applied value reaches a **bare** slot freely: the slots it leaves unbound are the ones the callee cannot type.
- Codegen adds no case of its own: a trait object lowers to the object pointer either way, and the dispatch still keys on the declaration.

## See also

- [`../assignability.md`](../assignability.md) — the subtyping relation traits ride on
- [`dispatch.md`](dispatch.md) — trait dispatch tables and box coercion at call sites
- [`generics.md`](generics.md) — bounds checking

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A generic trait a class lists bare (`class C : Sub` over `trait Sub<T> : Source<T>`), or a bound `T : Sub` whose arguments the class never wrote | The contract slot naming the parameter is accepted unexamined, so a wrong implementation goes unreported: no clause binds it, and deciding the slot by index would accept one class by coincidence and reject its correct twin. | take the arguments from the bound or the use site (`T : Source<i32>`), not from a clause the class never wrote |
| A trait application reaching a slot of its own supertrait (`Sub<i32>` into a `Source<i32>` slot) | Judged by the reference's own arguments only (see the paragraph above): the supertrait edges are not followed | follow the supertrait edges there as `closure_args_of` does |
| A contract slot that names a generic class on the trait's parameter (`Wrapper<E>`) | Not bound: the parameter is rewritten only where it stands alone as a leaf | a class-argument substitution in `HirType::with_type_params_bound` |
| Stdlib trait default body that is not a self-referential primitive body | not grafted cross-crate: `default_body_graftable` refuses it | a shared id remapper for the carried body (see the `//!` of `type_def/trait_default.rs`) |
| Dependency-crate trait default body that names anything but literals, `self`, its parameters and members reached through them; a generic dependency trait | refused with E0026 at the declarer (`trait_default_not_carried`) | resolve the body in the declaring crate's namespace (re-enter its name view) instead of the declarer's |
| A generic class instance that omits a defaulted method | conformance does not judge it: the template's graft is typed in the template's parameters, so the instance's dispatch row stays short | graft per instantiation (`stdlib_class::instantiate`) |
| A class declared above the `use` that imports a dependency trait | pass 1 walks in source order, so the graft is not reserved and conformance reports E0026 `trait_default_unavailable` | resolve the dependency imports before the class walk |
