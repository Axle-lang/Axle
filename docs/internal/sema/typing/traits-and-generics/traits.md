# Traits

- **What this page answers:** what a trait is at the HIR level, how a class, struct
  or enum is checked against a contract, how a header-less value is boxed into a
  trait-typed slot, and how a trait application carries its type arguments.
- **Why it is shaped this way:** a trait-typed call dispatches by the receiver's RTTI word
  through a per-`(trait, class)` row, so every pair must have a row, and every
  coercion that changes representation must build a box.
- **How to read it:** the contract and default-method rules come first; the value-to-trait
  coercion section is the representation decision; the generic-trait section covers the arguments.

## Traits are the capability contract

A `trait` lowers to `HirTypeDef::Trait` — the one internal representation
for a capability contract. A class satisfies it via the `:` supertype
clause. A trait-typed receiver dispatches at runtime off the RTTI
header (`fn use_reader(r : Reader)` selects the concrete `read` body per
instance); the slot it dispatches through is resolved **breadth-first from the
receiver's own contract** (`calls::trait_dispatch::resolve_in_trait_closure`),
so a method a trait redeclares is dispatched against that trait and not the
supertrait it inherits from; a redeclaration keeps the inherited signature
(`hir_checks::traits::trait_redeclared_methods`, E0803). The arms of the
`switch` are the classes serving the *receiver's* trait
(`HirProgram::trait_call_arms`): a value typed `InputStream` calling a slot
`Closeable` declares reaches `InputStream` implementers only.

The emitted `method_index` indexes the declaring
trait's `trait_dispatch_rows` row, so losing that order is not a matter of
picking another equivalent body: it indexes another row
(`test_trait_dispatch_redeclared_method_resolves_against_the_receivers_own_contract`). The trait surface carries:

- **Default method bodies** — a `TraitMethod` carries `default_body` and the
  contract `HirTraitMethod` carries a `has_default` flag (stamped in
  `trait_def::lower_contract_method`). A class that omits a defaulted method
  satisfies conformance (`trait_conformance` accepts `None` when
  `has_default` **and** a `trait_default_impls` entry exists for the omission —
  the one table the dispatch row also reads, so conformance cannot accept a
  default the row cannot supply; without the entry it raises E0026,
  `trait_default_unavailable`).

  The graft is split across two passes so it is
  order-independent: pass 1 (`type_def::reserve_trait_default_grafts`, from
  `preregister_ids::on_class`) takes the decision from the AST — which
  defaulted methods the class omits — reserves a `FunctionId`, and records the
  `program.trait_default_impls` entry; pass 3
  (`type_def::fill_trait_default_bodies`, from `lower_decls::on_class`) lowers
  the AST default body against the class into that reserved id
  (`convert_default_method`, a `Method`-kind free function pinned on the class
  so `self.…` resolves). **Static dispatch** (concrete receiver) falls back
  through `trait_fallback::try_trait_default_method` → `HirCallTarget::Function`.

  **Dynamic dispatch** (trait-typed receiver) works because the graft fid fills
  the omitted contract slot in `program.trait_dispatch_rows`
  (`axle_sema_facts::call::trait_rows::build_table`), so a `TraitMethod` call
  finds a non-empty row. Codegen is unchanged (CONV-001).
  A stdlib trait's default body is carried in the metadata
  (`HirTraitMethodExport::default_body`) and grafted cross-crate by the same
  two-pass shape, but only for the self-referential primitive bodies the build
  admits (`default_body_graftable`); see the Limits table at the end of this page.
  Both passes read one walk over the stdlib `extends` graph
  (`TraitScope::stdlib_trait_closure`, last-named trait first, each trait once),
  which stops at any name the unit already resolves, so the trait that supplies a
  method is the same in reservation and in fill.

  The reserved row carries the trait the reservation could name (a local trait
  above the implementer, or a dependency trait), so `try_trait_default_method`
  reads the contract's signature and return type when the call is lowered
  **above** the implementer and its graft body does not exist yet. A row whose
  trait the reservation could not name — a local trait declared below the
  implementer — falls back to the graft function; a generic trait's contract is
  not used, its specialised body being the authority.

  **A trait of a dependency crate** grafts the same way, for classes, structs and
  enums. A workspace lowers every crate into one program, but a dependency's
  AST is gone by the time its dependent is lowered, so `record_exports` keeps
  each trait's declaration beside its id (`ExportTable::trait_source`, with the
  supertraits resolved in the declaring crate).

  `type_def::trait_source`'s
  `TraitScope` is the one door pass 1 and pass 3 read: a name in the unit's own
  trait map, or a name an import bound to a dependency trait's id. The closure
  walk is by id for a dependency trait, because a supertrait name written there
  may mean nothing in the dependent crate.

  The body is lowered in the
  implementer's crate against the trait's **resolved contract**
  (`convert_dependency_default_method`: parameters, return and `throws` come
  from `HirTraitMethod`, so a type the dependent crate never imported still
  resolves).

  A body is carried only when it names nothing but literals, `self`,
  the method's own parameters and the methods and fields reached through them
  (`type_def/trait_default_carry.rs`); any other body — a free function, a type
  written by name, a local declaration — and a generic trait are refused with
  E0026 `trait_default_not_carried` at the implementer, naming the trait, the
  method and the construct. The reserved graft stays, so no second diagnostic
  about a short dispatch row follows.

  **Which default wins in a diamond is decided by the walk's order.** The
  supertype closure (`type_def::supertypes`, the one walk both the class and
  the value-type graft path ride so the two cannot answer differently) is a
  LIFO walk: the *last*-named supertype is visited first, and
  `fill_trait_default_bodies` grafts the body of the first trait in that order
  carrying a default for the method. `class Combo : A, B` therefore runs `B`'s
  default. The order is part of the answer, not an artefact of it — a closure
  handed back as a set (`axle_sema_kernel::dataflow::propagate`) would leave
  the choice to hash iteration, and the same source would call a different
  default from one build to the next. Pinned by
  `test_trait_default_diamond_body_comes_from_the_last_named_trait`.

- **`impl` blocks** — a module-level `impl Trait for Type { fn … }` block
  gives a type declared elsewhere (a primitive, `string`, a struct or enum of
  another crate) a trait of the crate. The orphan rule holds it to a trait
  the unit declares (`lower_decls::on_impl`, E0800); a type the unit declares
  names the trait in its own header and is refused as a target (E0784). The
  unit's blocks are gathered by the trait they name (`pre_passes::impl_index`), so
  pass 1 reserves a slot per method under
  `naming::impl_method_fn(trait, method, block_idx)` and pass 3 lowers them
  with the trait, wherever the block is written. `TraitImplLowering`
  validates each block (E0780–E0786, E0029 for a method whose signature is not
  the contract's) and records the target in `GenericsCtx::trait_impl_targets`
  only when it answers the whole contract, which is what lets a primitive
  satisfy a bound. Each method lowers into a free function recorded in
  `program.impl_methods` as `ImplMethod { trait_id, receiver, method,
  function }`, against the parameter names its author wrote. Every callable
  row is recorded before any body is lowered, so a method may call another
  method of the same block, or itself, whatever the contract order. An omitted
  method with a default is lowered for the target after the written ones, so
  the default may call one. A direct call on a concrete receiver dispatches
  statically to that function; a struct receiver is passed by pointer, a
  primitive, string or enum by value. A method whose body is
  `{ unsupported "msg" }` answers the contract (the target still joins the
  bound membership) but reserves no slot and records no row, so calling it
  finds no body: a direct call, and a call through a bound, are refused with
  E0015 (`hir_checks::impl_unsupported_call`). A block that fails validation
  writes an error body into every slot it reserved — a write-once table
  cannot keep pass 1's placeholder.

- **Homonym methods** — two traits whose blocks both give one type a method
  of the same name are both lowered. A bare `value.method()` resolves through
  `HirProgram::traits_giving`: one trait is a static call to its block's body,
  two is E0785 at the call (`trait_fallback::try_impl_method`). The qualified
  call `Trait::method(value, …)` — a `::` path whose head names a trait — is
  lowered by `calls::traits::trait_qualified`: the block's body when the trait
  gives the value one, else dispatch through the trait for a class
  implementing it or a value typed by it, a struct or enum naming it boxed
  into it first, and E0601 for a value the trait does not reach.

- **A method that names its trait** — in a type body, `fn Shape::v(self)` keeps
  its whole spelling as the member key (`FunctionDecl::member_name` gives `v`,
  `served_trait` gives `Shape`), so `Shape::v` and `Score::v` are two members.
  Every reader that fills a trait slot asks one door,
  `HirProgram::trait_slot_member` / `trait_slot_body`
  (`crates/0-base/axle_hir/src/program/query/traits/trait_slot.rs`): a member naming the trait (matched
  by its last path segment), then a plain member, up the base chain, then a
  grafted default. Conformance, the dispatch rows, the value-type bodies and
  the box shims all go through it, so a call through the trait runs the body
  the check accepted. A bare `c.v()` with no plain `v` takes the one qualified
  member, and refuses two (E0785, `method::trait_qualified_member`).
  `hir_checks::traits::trait_qualified_members` refuses a path that serves no
  implemented trait declaring the method (E0801), and one plain member that
  would answer two traits declaring the same name (E0802). The AST default
  grafts compare `member_name`, so a qualified member also stands in for a
  defaulted slot of the same name.

Lowering lives in `hir_builder/type_def/trait_impl.rs` (`TraitImplLowering`),
beside `trait_def.rs` (`trait_def`, `lower_contract_method`). Two later passes
service the contract:

- **Conformance** — `hir_checks::trait_conformance` walks each class's
  `:` supertype closure (`collect_trait_closure`, the visited-set
  walker shared with the dispatch-row build so the two never disagree) and
  requires a signature-exact body for every contract method — **E0026**
  (missing), **E0029** (signature mismatch). Exact means the type of each
  parameter and how it is passed: a body that takes a `mut` struct by address
  where the contract passes it by value, or the reverse, is a mismatch too
  (`signature_matches` compares `HirParameter.passing`). Each parameter must
  also honour the contract's ownership convention (`OwnershipKind::honours`):
  equal conventions, or a read-only parameter under a `mut` one. A call through
  the trait trusts the contract while the class body runs, so an `own` body
  under a lent argument would release what the caller still owns and a
  borrowing body under `own` would leak — both E0029. The receiver is not held
  to it: the stdlib streams close and read through `mut self` under `self`
  contracts, and a borrowed receiver is not otherwise held read-only.

  An `impl Trait for Type` block asks the same question of each non-receiver parameter through `HirProgram::parameter_honours_contract` (ownership honours **and** the call convention is the same, since a `mut` struct goes by address and the block is judged before `passing` is stamped); its receiver must match exactly.

  The check re-walks the full
  **base chain**, so an inherited / overriding method whose signature drifts
  from the contract is caught (E0029), not silently accepted.

  A **static**
  class method never satisfies an instance contract: `TraitBinding::signature_matches`
  (`axle_hir`) rejects a receiver-less method (trait dispatch prepends a receiver with no
  parameter slot to land in), so the contract method is reported missing
  (**E0026**). `HirProgram::class_satisfies_trait` is the reusable structural predicate
  the bound check also calls.

  A **struct** or **enum** satisfies a trait too:
  a value type carries no base chain, so conformance walks its
  `value_type_trait_closure` and resolves each contract slot through the
  type's own inherent `methods` (`resolve_value_method_fid`) — the same
  **E0026 / E0029** obligations, checked over `TraitImplementer::check_against`
  (the shared class/struct/enum path).

- **Vtables (value types)** — a struct / enum reaches a trait-typed slot by
  being **boxed** (below), so its dispatch row is the box's
  `trait_dispatch_rows[(trait, box_class)]` row, not a raw `(trait, struct)` row.
  The box shim tail-calls the type's inherent method (or grafted default).

- **Vtables** — `hir_analyses::trait_dispatch_rows` precomputes, for every
  `(trait, class)` pair, the row of concrete `FunctionId`s in contract
  order into `HirProgram::trait_dispatch_rows`. A trait-typed call
  (`HirCallTarget::TraitMethod`) keeps the receiver a plain object
  pointer; codegen selects the row by the receiver's runtime `__type_id`
  and indexes it by `method_index` — no fat pointer, zero ABI change.
  Every implementing class (including one that inherits the impl through
  its base chain) gets its own row.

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
struct/enum that names the trait in its `:` clause. When such a
value flows into a trait-typed slot, `calls::traits::trait_box::try_box_coercion`
wraps it in a synthesised one-field **box class** laid out so its RTTI tag sits at
offset 0 like any class.

The boundaries are:

- a call or ctor argument, through a resolved or a trait-typed receiver alike (`take(v)` for `fn take(x : D)`);
- a variable init (`let x : D = v;`);
- a store (`x = v;`, `obj.f = v;`, `xs[i] = v;`);
- a struct literal's field or a function return.

Every one of those boundaries reaches it through `coerce::slot_fit::fit_to_declared_slot`
(`signature::coerce_call_args` for arguments, `stmt::var_decl` for the init,
`assignment::assign` for a store, `stmt::return_stmt` against the
builder-pinned `current_return_type` for the return; the late
`hir_checks::return_type` check is box-aware).

The wrap is a `HeapAlloc` typed `HeapOwned<box>`; a synthesised ctor stores the
value into the box field (a struct/enum value is `own`ed in, a primitive
copied), and one **unbox shim** per trait method loads the field and
tail-calls the concrete body — the impl-block method, or the struct/enum's
inherent method (falling back to a grafted trait default,
`resolve_value_method_fid` / `trait_default_impl_for`). The shim inspects that
body's own `self` slot to shape the receiver: a **pointer** `&self.value` for a
struct or grafted-default body (struct methods take a pointer receiver), the
**loaded value** for a primitive or by-value enum receiver. Each box is
recorded in `HirProgram::trait_box_rows`; `hir_analyses::trait_box_synth`
materialises its `trait_dispatch_rows[(trait, box_class)]` dispatch row (after
`trait_dispatch_rows` rebuilds the class rows), so `expr/trait_dispatch.rs`
dispatches the box exactly like a class — **unchanged, zero ABI change**.
Additive: class→trait stays zero-cost, and a throwable box never arises (the
box is a plain class, so E0609 is unaffected).

A struct or enum trait **default** grafts exactly like a class default
(`type_def::trait_default_value`): pass 1 reserves a `FunctionId` for each
omitted defaulted method, pass 3 lowers its body against the implementer; the
box shim then reaches it through `trait_default_impl_for`. The two value kinds
differ only in the grafted body's receiver shape — a **struct** takes `self` by
pointer (`convert_default_method` with `DefaultReceiver::Pointer`, like an
inherent struct method), an **enum** **by value** (`DefaultReceiver::Value`, so
`match self` in the default reads the variant tag) — and the shim passes the receiver in whichever shape
that body's own `self` slot declares.

Only value types whose fields / payloads are trivially-copyable scalars are
boxed **at a coercion site** (`is_copy_safe_value`) — a value owning a resource
would risk a double-free on the box copy, so no coercion into it is emitted.

### A box per declared pair, not per coercion site

A coercion site is not the only place a box is needed. Codegen lowers a
`TraitMethod` call in **every** body that writes one — a `fn total(a : Area)`
nothing calls included — and resolves it against the trait's dispatch rows, so a
row must exist for every pair the program's declarations state, not only for the
pairs a reachable coercion happens to build.
`calls::traits::trait_box::synth_declared_boxes` therefore mints one box, once every
crate has been lowered and before the freeze, for every pair `boxable_shape`
states:

- each **concrete** struct / enum (not a template, and not an instantiation whose
  substitution still names a type parameter) naming the trait in its
  `implements` closure, or given it by an impl block;
- each primitive given the trait by an impl block answering every contract
  method.

`boxable_shape` is the *declaration* question — does the type satisfy the trait —
and is the predicate `classify` builds on, so the synthesis half and the coercion
half cannot disagree about what a boxable pair is. A declaration box is **inert**
until a coercion site allocates one: the class exists, but no object carries its
`__type_id`, so the extra dispatch row is never selected and `x is Trait` (whose
accept-set is `trait_dispatch_rows`' keys) gains a tag nothing holds. The
copy-safety gate above therefore applies **only** to the coercion path, where a
value is actually copied in.

The escape analysis chooses storage: a **non-escaping** box demotes to a
stack slot (no drop); an **escaping** box (stored in a field / returned)
stays on the heap. Heap boxes are memory-safe (no double-free, no dangling
read), but a heap box reached through a trait-typed binding is
**conservatively leaked** — a trait-typed binding is a borrow-view in the
type model, so single-free under escape awaits an owned-trait representation.
Because the box carries no destructor, **`String` is not a boxable
primitive** (`boxable_shape` in `trait_box/mod.rs`; the test
`test_is_boxable_primitive_rejects_string_and_aggregates` pins it): an escaping boxed `String` would free its computed buffer at
the creating scope while the box still points at it (use-after-free). Only
trivially-copyable scalars box today; re-enabling `String` is gated on the
owned-trait representation (the box owning and freeing its field exactly once).

## The `:` supertype clause

`class Foo extends Base : Trait1, Trait2 { … }`: the parser stores the
`extends` type in `base_class` and the `:` list in `traits` (an exception
likewise, defaulting its base to `Exception`). Sema
(`type_def/class_inherit.rs` `lower_class_inheritance`) resolves the base and
checks that every `:` entry is a trait, using the `class_type_ids` set stamped
in pass 1 (`preregister_ids`), read through `ClassEdges::resolve` — *not* the
`HirTypeDef`, which may still be the pre-pass `Struct` placeholder at that
point. A class in the `:` list is **E0033**, whose hint gives the `extends`
spelling. `extends` is contextual: a word only after a class or exception
name.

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
- The binding applies to the structural predicate `class_satisfies_trait` too.

**The arity is checked by name.** The `trait_edge_arity` row (`edge_arity::check`) reports a count that differs from the trait's declared parameters (E0001, `trait_arity_mismatch`):

- once, on the declaring template rather than on each instantiation;
- for a bare clause on a generic trait, which writes none;
- for an `exception`, which keeps its edges for the refusal of its traits.

`trait_conformance` reads the same edges through `edge_arity::MismatchedEdges`. It does not judge the signatures of such an edge: the wrong count is reported alone, with no cascaded E0029. A missing method (E0026) is still reported.

- The set answers for the clause a base wrote: `HirProgram::edge_of` walks the base chain, so a subclass of a class with a wrong clause is suppressed as well.
- The suppression is load-bearing for a clause with too many arguments, where the extra ones would otherwise bind real types. A bare clause binds nothing, so it reports no signature error either way.

A `struct` or `enum` clause takes bare names, so type arguments on one are a parse error and no row exists for them. A stdlib trait's parameter names cross `stdlib_meta.bin` on `HirTraitExport::generic_params`.

**The edge is conformance's fact.** The `for (x of it)` desugar does not read it: it recognises the protocol by the methods a class declares and types the element by what the method returns, so a class that omits the clause iterates too ([`../../checks/range-and-double-await.md`](../../checks/range-and-double-await.md)). A parameter that appears only in a *supertrait's* contract is bound through the supertrait edge: `HirProgram::closure_args_of` follows the edges from the trait the clause names.

**The application carries the arguments.** `fn drain(s : Source<i32>)` writes the trait applied, and that is a type: `HirType::TraitObject { trait_id, args }`, built by the resolver (`ResolveCtx::trait_application`) wherever the name appears — a parameter, a field, a local, a return, an argument, and nested inside another type (`Source<i32>[]`, `Source<i32> | null`), because the resolver is the one place every position goes through.

- A **bare** reference writes no arguments and stays `HirType::User(trait_id)`: the contract it names is the trait's own, and its `TypeParam` slots have nothing to bind them. `ResolveCtx::trait_application` builds the applied form; the one-door compatibility test for a class value is `HirProgram::serves_trait_application`.
- A trait is **not monomorphised** the way a class is. `Box<i32>` is a second `HirTypeDef` with its own `TypeId`, which is where its arguments live; a trait application has no such second id — one declaration carries the dispatch rows, the conformance edges and the RTTI path — so the arguments ride on the type instead.
- A call through the value binds the contract with them (`HirTraitMethod::with_type_params_bound`): `Source<i32>`'s `pull(self) : T` is an `i32` at that site, and `push(self, v : T)` takes one. Only a slot that *is* a type parameter is rewritten; one nested in another type (`Wrapper<T>`) is that type's own argument list, which no edge records — see the Limits table below.
- A method reached through `extends` is written over the **declaring** trait's parameters. The lowering of `trait Sub<T> : Source<T>` records a row in `trait_edge_args` owned by `Sub` (not by a class), carrying the arguments it applies `Source` to in its own scope; `closure_args_of(class, Source)` binds them to what the class wrote for `Sub` (`class C : Sub<i32>` binds `Source`'s `T` to `i32`), and conformance reads the slots through that answer.
- Two applications are one type only when they agree on their arguments (`assignability::rules`, refined by the clause check in `assignability::is_assignable_in_program`, the one door): a `Source<string>` does not reach a `Source<i32>` slot, because the callee would read its contract through arguments the value does not satisfy. A **class** value reaches an applied slot when its own clause bound the same arguments — or through a coercion box, which writes no clause.
  - A **trait** reference reaches one only with its own arguments, so a bare reference and an application of *another* trait reach none: neither states this trait's arguments, and this test does not follow the supertrait edges conformance follows (see the Limits table).
  - An applied value reaches a **bare** slot freely: the slots it leaves unbound are the ones the callee cannot type.
- Codegen adds no case of its own: a trait object lowers to the object pointer either way, and the dispatch still keys on the declaration.

## See also

- [`../assignability.md`](../assignability.md) — the subtyping relation traits ride on
- [`dispatch.md`](dispatch.md) — trait dispatch tables and box coercion at call sites
- [`generics.md`](generics.md) — bounds checking and structural conformance

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A generic trait a class lists bare (`class C : Sub` over `trait Sub<T> : Source<T>`), or a class reaching a generic trait by structural conformance with no clause | The contract slot naming the parameter is accepted unexamined, so a wrong implementation goes unreported: no clause binds it, and deciding the slot by index would accept one class by coincidence and reject its correct twin. | take the arguments from the bound or the use site (`T : Source<i32>`), not from a clause the class never wrote |
| A trait application reaching a slot of its own supertrait (`Sub<i32>` into a `Source<i32>` slot) | Judged by the reference's own arguments only (see the paragraph above): the supertrait edges are not followed | follow the supertrait edges there as `closure_args_of` does |
| A contract slot that names a generic class on the trait's parameter (`Wrapper<E>`) | Not bound: the parameter is rewritten only where it stands alone as a leaf | a class-argument substitution in `HirType::with_type_params_bound` |
| Stdlib trait default body that is not a self-referential primitive body | not grafted cross-crate: `default_body_graftable` refuses it | a shared id remapper for the carried body (see the `//!` of `type_def/trait_default.rs`) |
| Dependency-crate trait default body that names anything but literals, `self`, its parameters and members reached through them; a generic dependency trait | refused with E0026 at the implementer (`trait_default_not_carried`) | resolve the body in the declaring crate's namespace (re-enter its name view) instead of the implementer's |
| A generic class instance that omits a defaulted method | conformance does not judge it: the template's graft is typed in the template's parameters, so the instance's dispatch row stays short | graft per instantiation (`stdlib_class::instantiate`) |
| A class declared above the `use` that imports a dependency trait | pass 1 walks in source order, so the graft is not reserved and conformance reports E0026 `trait_default_unavailable` | resolve the dependency imports before the class walk |
