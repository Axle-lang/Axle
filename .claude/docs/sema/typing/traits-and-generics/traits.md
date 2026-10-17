# Traits

## Traits are the capability contract

A `trait` lowers to `HirTypeDef::Trait` — the one internal representation
for a capability contract. A class satisfies it via the `:` supertype
clause. A trait-typed receiver dispatches at runtime off the RTTI
header (`fn use_reader(r : Reader)` selects the concrete `read` body per
instance); the slot it dispatches through is resolved **breadth-first from the
receiver's own contract** (`calls::trait_dispatch::resolve_in_trait_closure`),
so a method a trait redeclares is dispatched against that trait and not the
supertrait it inherits from. The emitted `method_index` indexes the declaring
trait's `trait_dispatch_rows` row, so losing that order is not a matter of
picking another equivalent body: it indexes another row
(`test_trait_dispatch_redeclared_method_resolves_against_the_receivers_own_contract`). The trait surface carries:

- **Default method bodies** — a `TraitMethod` carries `default_body` and the
  contract `HirTraitMethod` carries a `has_default` flag (stamped in
  `trait_def::lower_contract_method`). A class that omits a defaulted method
  satisfies conformance (`trait_conformance` accepts `None` when
  `has_default`). The graft is split across two passes so it is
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
  (`hir_analyses::dispatch::trait_dispatch_rows::build_row`), so a `TraitMethod` call
  finds a non-empty row. Codegen is unchanged (CONV-001).
  A stdlib trait's default body is carried in the metadata
  (`HirTraitMethodExport::default_body`) and grafted cross-crate by the same
  two-pass shape, but only for the self-referential primitive bodies the build
  admits (`default_body_graftable`); see the Limits table at the end of this page.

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

- **`impl Self` branches** — an `impl Self { Type => body, … }` table
  inside a trait records, in the `GenericsCtx::trait_impl_self` side-table,
  the concrete types (resolved from each branch's `TypePattern`) that
  satisfy the trait without a `:` supertype clause. Each branch body is an
  expression, a `{ block }`, a bare-name delegation, or `unsupported "msg"`.
  This is what lets primitives satisfy a bound. An `impl Self` table is
  admitted only on a trait with exactly one method (E0771): a branch names a
  type and a body, never a method, so the table can answer for one method alone. The **expression**, **block**,
  and **delegation** forms each lower (pass 1 `preregister_ids` reserves a
  slot, pass 3 `trait_def::lower_impl_self_bodies` fills it) into a free
  function recorded in `program.impl_self_methods`; a delegation `i32 => g`
  desugars to `{ return g(self, <method params>); }`. A direct call on a
  concrete primitive (`(42).double()`) dispatches statically to that function.
  Two branch shapes lower to no callable method: `unsupported` (it satisfies
  a bound, and pass 1 reserves no slot for it) and a branch whose receiver
  type does not resolve (its E0014 is the defect; the slot pass 1 reserved is
  still written, once, with an explicit error body — a write-once table
  cannot tell a placeholder from a body nobody wrote).

Lowering lives in `hir_builder/type_def/trait_def.rs` (`trait_def`,
`lower_contract_method`, `resolve_impl_self_types`). Two later passes
service the contract:

- **Conformance** — `hir_checks::trait_conformance` walks each class's
  `:` supertype closure (`collect_trait_closure`, the visited-set
  walker shared with the dispatch-row build so the two never disagree) and
  requires a signature-exact body for every contract method — **E0026**
  (missing), **E0029** (signature mismatch). The check re-walks the full
  **base chain**, so an inherited / overriding method whose signature drifts
  from the contract is caught (E0029), not silently accepted. A **static**
  class method never satisfies an instance contract: `signature_matches`
  rejects a receiver-less method (trait dispatch prepends a receiver with no
  parameter slot to land in), so the contract method is reported missing
  (**E0026**). `class_satisfies_trait` is the reusable structural predicate
  the bound check also calls. A **struct** or **enum** satisfies a trait too:
  a value type carries no base chain, so conformance walks its
  `value_type_trait_closure` and resolves each contract slot through the
  type's own inherent `methods` (`resolve_value_method_fid`) — the same
  **E0026 / E0029** obligations, checked over `check_type_against_trait` (the
  shared class/struct/enum path).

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

A header-less value that *satisfies* a trait also **coerces into a trait-typed
slot**. This covers a **primitive** (via `impl Self`) and a **value type** — a
`struct` / `enum`, both stored inline with no `__type_id` header. When such a
value flows into a trait-typed slot — a call/ctor argument (`take(v)` for `fn
take(x : D)`), a variable init (`let x : D = v;`), or a function return —
`calls::traits::trait_box::try_box_coercion` wraps it in a synthesised one-field **box
class** laid out so its RTTI tag sits at offset 0 like any class. The coercion
is hooked at each of those boundaries (`signature.rs` / `allocation.rs` for
arguments, `stmt::var_decl` for the init, `stmt::return_stmt` against the
builder-pinned `current_return_type` for the return; the late
`hir_checks::return_type` check is box-aware).

The wrap is a `HeapAlloc` typed `HeapOwned<box>`; a synthesised ctor stores the
value into the box field (a struct/enum value is `own`ed in, a primitive
copied), and one **unbox shim** per trait method loads the field and
tail-calls the concrete body — a primitive's `impl Self` value-self body, or
the struct/enum's inherent method (falling back to a grafted trait default,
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
pointer (`convert_default_method`, like an inherent struct method), an **enum**
**by value** (`convert_default_method_value`, so `match self` in the default
reads the variant tag) — and the shim passes the receiver in whichever shape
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
  `implements` closure;
- each primitive carrying an `impl Self` body for the trait.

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

`class Foo : Base, Trait1, Trait2 { … }` is the sole supertype form.
The parser stores the supertype list and leaves `base_class = None` as the
marker; sema (`type_def/class_inherit.rs` `lower_class_inheritance`) classifies each
resolved supertype as **base class** vs **trait** using the
`name → DeclarationKind` registry populated in pass 1 (`preregister_ids`) —
*not* the `HirTypeDef`, which may still be the pre-pass `Struct` placeholder
at that point. More than one base class is **E0033**. The `:` clause is the
only supertype syntax; there is no separate base-class or trait keyword.

A trait may itself name **super-traits** (`trait Reader : Closeable`), and
the subtyping relation honours them: a value statically typed as a sub-trait
flows into a super-trait slot. `assignability::is_subclass_of` routes a
trait `sub` through `axle_hir::program::trait_chain_reaches` (the same walk
the conformance/dispatch-row build uses), so a `Reader` argument is accepted where
a `Closeable` is expected.

## See also

- [`../assignability.md`](../assignability.md) — the subtyping relation traits ride on
- [`dispatch.md`](dispatch.md) — trait dispatch tables and box coercion at call sites
- [`generics.md`](generics.md) — bounds checking and structural conformance

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Stdlib trait default body that is not a self-referential primitive body | not grafted cross-crate: `default_body_graftable` refuses it | a shared id remapper for the carried body (see the `//!` of `type_def/trait_default.rs`) |
