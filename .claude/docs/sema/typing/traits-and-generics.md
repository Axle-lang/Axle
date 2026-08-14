# Traits, generics & monomorphisation

How the shipped type-system surface — `trait`, `<T: Bound>` generics,
`match type`, `dyn Trait`, `@derive` — lowers through sema. The founding
contract holds throughout: **sema decides, codegen transcribes** — none of
these constructs reaches codegen as a distinct shape; each is resolved to
an already-handled HIR form by an `axle_sema` pass.

## Traits are the capability contract

A `trait` lowers to `HirTypeDef::Trait` — the one internal representation
for a capability contract. A class satisfies it via the `:` supertype
clause. A trait-typed receiver dispatches at runtime off the RTTI
header (`fn use_reader(r : Reader)` selects the concrete `read` body per
instance). The trait surface carries:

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
  (`hir_analyses::trait_dispatch_rows::build_row`), so a `TraitMethod` call
  finds a non-empty row. Codegen is unchanged (CONV-001). Residual edge
  (`roadmap/README.md` §5.11.2): a default body on a **cross-crate / stdlib**
  trait is not grafted — the body lives on the AST `TraitDecl`, and only the
  contract (with `has_default`) survives in `stdlib_meta`.
- **`impl Self` branches** — an `impl Self { Type => body, … }` table
  inside a trait records, in the `LowerCtx::trait_impl_self` side-table,
  the concrete types (resolved from each branch's `TypePattern`) that
  satisfy the trait without a `:` supertype clause. Each branch body is an
  expression, a `{ block }`, a bare-name delegation, or `unsupported "msg"`.
  This is what lets primitives satisfy a bound. The **expression**, **block**,
  and **delegation** forms each lower (pass 1 `preregister_ids` reserves a
  slot, pass 3 `trait_def::lower_impl_self_bodies` fills it) into a free
  function recorded in `program.impl_self_methods`; a delegation `i32 => g`
  desugars to `{ return g(self, <method params>); }`. A direct call on a
  concrete primitive (`(42).double()`) dispatches statically to that function.
  Only `unsupported` is non-callable (it satisfies a bound but lowers to no
  method).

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

## Value→trait coercion (box-on-coercion, §5.11.5)

A header-less value that *satisfies* a trait also **coerces into a trait-typed
slot**. This covers a **primitive** (via `impl Self`) and a **value type** — a
`struct` / `enum`, both stored inline with no `__type_id` header. When such a
value flows into a trait-typed slot — a call/ctor argument (`take(v)` for `fn
take(x : D)`), a variable init (`let x : D = v;`), or a function return —
`calls::trait_box::try_box_coercion` wraps it in a synthesised one-field **box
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
boxed (`is_copy_safe_value`) — a value owning a resource would risk a
double-free on the box copy, so it is not boxed.

The escape analysis chooses storage: a **non-escaping** box demotes to a
stack slot (no drop); an **escaping** box (stored in a field / returned)
stays on the heap. Heap boxes are memory-safe (no double-free, no dangling
read), but a heap box reached through a trait-typed binding is
**conservatively leaked** — a trait-typed binding is a borrow-view in the
type model, so single-free under escape awaits an owned-trait representation.
Because the box carries no destructor, **`String` is excluded from
`is_boxable_primitive`**: an escaping boxed `String` would free its computed buffer at
the creating scope while the box still points at it (use-after-free). Only
trivially-copyable scalars box today; re-enabling `String` is gated on the
owned-trait representation (the box owning and freeing its field exactly once).

## The `:` supertype clause

`class Foo : Base, Trait1, Trait2 { … }` is the sole supertype form.
The parser stores the supertype list and leaves `base_class = None` as the
marker; sema (`type_def/class.rs` `lower_class_inheritance`) classifies each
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

## Generics: full monomorphisation

A generic class `Box<T>` is a **template**. Each distinct `Box<C>` use site
triggers an instantiation: sema clones the template's methods and runs
`BodySubstituter` (`stdlib_class/instantiate/`) to rewrite every
`TypeParam(i) → C` and `User(template) → User(instance)` in the cloned
bodies. The instantiation cache is keyed on the **concrete argument tuple**
(`instantiation_key`), so two arguments never collapse onto one instance —
the return type of a generic method is the substituted type, not a frozen
placeholder. Template method bodies still carry `TypeParam`; they are never
emitted — codegen skips them via the `is_template_body` flag
(`hir_analyses::template_body`).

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

The reconstructed instance carries `link_name = None`, so codegen emits a
local `define` instead of linking an external symbol — no per-`(K, V)`
factory, and any type argument works. A carried body already holds the stdlib
build's drop-insertion / refcount statements (type-substituted per instance);
the `HirFunction::carried_body` flag makes `hir_passes::{drop_insertion,
refcount_balance}` skip it so they are not inserted twice (a double free). See
`stdlib_class/generic_template.rs` and `instantiate/subst.rs::map_user_ids`.

### Bounds `<T: A + B>`

A type-parameter bound is verified **at instantiation**, not at the
template. `stdlib_class/instantiate/bounds.rs::verify` calls the unified
predicate (`axle_hir::program::queries`) which accepts the argument when it
satisfies the trait by any of three paths:

1. **`class_implements`** — the class declares the trait via `:`.
2. **`trait_impl_self`** — a primitive (or any type) listed in the trait's
   `impl Self` table.
3. **structural conformance** — the class structurally has every method of
   the trait (`hir_checks/trait_conformance::class_satisfies_trait`,
   reusing the signature-matching used for trait conformance). A class that
   satisfies the bound *only* structurally (no `:` clause) gets its
   `trait_dispatch_rows` row grafted at the instantiation site
   (`bounds::graft_structural_impl` records the implicit `: Trait` so the
   dispatch-row build emits a `(bound, class)` row), so a bounded call lowered to
   `HirCallTarget::TraitMethod` dispatches correctly off the receiver's
   `__type_id` instead of hitting an empty row. The graft is restricted to a
   class providing a real body for **every** contract method
   (`class_provides_all_trait_methods`); a structural primitive of a
   **multi-method** trait does not satisfy the bound (the flat `impl Self`
   table records one body per type, so a multi-method trait has no
   unambiguous per-method mapping) and is rejected with **E0601** rather than
   producing an incomplete row.

A bound the argument cannot satisfy is **E0601**. A bound's methods are
**callable through the type parameter**: `self.v.mark()` where `v : T`
resolves against the bound contract via
`calls::trait_fallback::try_bound_param_method` and dispatches to the type
argument's method (`HirCallTarget::TraitMethod` — a class argument dispatches
off its RTTI header). A direct call on a concrete primitive (`(42).double()`)
dispatches through the `impl Self` branch, and a primitive flowing into a
trait-typed slot coerces via the box above (§5.11.5). A **primitive**
type-argument receiving a bound method *through* the parameter
(`Caller<i32>.apply` calling `item.mark()`) also works: instantiation clones
the body's `TraitMethod` target, and the post-pass
`hir_passes::prim_bound_dispatch` then retargets every primitive-receiver
`TraitMethod` to the primitive's static `impl Self` function (mirroring
`try_impl_self_method`), since a primitive carries no RTTI row to dispatch on.

An **exception** (the `HirTypeDef::Exception` variant; `HirProgram::class_is_throwable`
is the O(1) `matches!(.., Exception)` test) may not
declare a trait supertype — **E0609**,
raised by `hir_checks/trait_conformance`. An exception carries its
`__type_id` RTTI tag in a *trailing* slot (the fixed `ExceptionPayload`
ABI), whereas trait dispatch reads the tag from the *leading* header slot,
so a trait call on a throwable implementor would read its first user field
as the tag and miscompile. Sema rejects the combination rather than letting
codegen emit the mis-typed dispatch.

### `when` blocks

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
`calls::trait_fallback::try_bound_param_method` resolves it against the bound
contract and emits `HirCallTarget::TraitMethod`; a class argument dispatches
off its RTTI header, a primitive argument through its coercion box, §5.11.5).
A generic
**free function** (`fn id<T>(…)`) infers its type arguments from the call and
is monomorphised per instantiation (`stdlib_class::instantiate::free_fn`); the
abstract template is skipped by codegen via `type_params`, and a type
parameter inferable from no argument is `E0603`.

## `match type` — compile-time type switch

`match type T { Pattern => body, … }` selects a value by the static
identity of a type (the compile-time counterpart of the value `match`,
reusing the `TypePattern` grammar; an arm body may be
`unsupported "msg"` for a deliberate compile-time failure). Resolved
entirely by sema (`hir_builder/expr/ctrl/match_type.rs`):

- **Concrete scrutinee** (no `TypeParam`) — folded to the matching arm at
  lowering (exact type first, then `_`); no node survives. A scrutinee with
  no matching arm and no `_` is non-exhaustive — **E0001**
  (`match_not_exhaustive`). Selecting an `unsupported "msg"` arm is **E0602**
  (`match_type_unsupported`, carrying the author's message). Both are raised
  by `fold_concrete` in `match_type.rs`.
- **Abstract scrutinee** (a `TypeParam` in a template body) — a
  `HirExprKind::MatchType` node is carried to instantiation, where
  `match_type_fold::fold` (driven by `BodySubstituter`) substitutes the
  scrutinee and splices in the chosen arm's body. A selected `unsupported`
  arm or a non-exhaustive switch at the instantiation is recorded as a
  `MatchTypeInstFailure` and drained into the same E0602 / E0001 diagnostics
  by `method_clone::substitute_body_types`, so sema rejects it before
  codegen. The codegen dispatcher keeps its `MATCH_TYPE_REACHED_CODEGEN`
  `internal_err` only as a safety net for a residual node in an
  un-instantiated template body, which `is_template_body` already skips.

## `dyn Trait`

The explicit, Rust/TS-familiar spelling of a trait-object receiver. Because
a trait-typed value already dispatches dynamically (a trait *is* the
trait contract), the parser consumes the `dyn` marker and resolves it
to the named trait type — reusing the existing dispatch, assignability, and
conformance machinery with no new HIR type variant and no ABI change. A
`dyn Trait` slot only accepts a value whose class satisfies the trait; the
existing trait-typed-receiver assignability gate rejects a non-implementer
at the call site. The real fat-pointer representation stays deferred.

A trait with **zero implementing classes** would be an unguarded edge: its
`trait_dispatch_rows` row set is empty (and it has no `impl_self_methods` /
`trait_box_rows` implementor either), so a value typed as such a trait could
never be dispatched and would ICE at codegen on that uncommon path.
`hir_checks::value_trait_use` closes it: after `hir_analyses::trait_dispatch_rows`
fills the three implementor surfaces, this read-only pass rejects **every
value-position use** (parameter / field / return / local) of a
zero-implementor trait with **E0605** (`trait_no_implementors`). Carried
generic-collection bodies are skipped — their trait-typed signatures resolve
against an implementor in another unit, not a local dispatch table.

### Trait-typed fields — E0709 gates the class-implementer case

A trait-typed **field** (`source : Trait`, including the `own` / `shared`
spellings) splits into two cases the field storage cannot distinguish (both
lower to a guarded opaque pointer — `decl_types` / `types.rs` route
`User(trait)` through `trait_type_ids`):

- A **boxed value** — a primitive / `struct` / `enum` coerced into the trait
  at the argument / var-init / return / element boundary (`calls::trait_box`,
  §5.11.5), stored as a header-carrying box. Reached through a trait-typed
  field it is *conservatively leaked* (a documented limitation), but it is
  memory-safe and **compiles**
  (`compile_pass/oop/primitive_to_trait_value_escaping.axle` stores a boxed
  `i32` into a `Holder.item : D` field). Not gated.
- A **class implementer** — where the contract breaks. `type_def::lower_field`
  **drops** the field's ownership qualifier (the parser collapses `own` /
  `shared` onto a `StructField.is_shared` bool sema never consults), so an
  `own` field would leak its object and a `shared` one is never
  refcount-balanced — the resource silently leaks with no diagnostic.

`hir_checks::trait_field_gate` rejects the second case with **E0709**, run in
`run_value_trait_check` alongside E0605 and gated off the LSP / stdlib paths.
It tells a genuine class implementer from a box by `HirProgram::trait_box_rows`
(`box_class`): a `(trait, class)` row in `trait_dispatch_rows` whose class is not a
recorded box is a real implementer. Partitioned against E0605 (a trait with no
implementor at all in a value position). The full owned/borrow-field lowering
(carry a 3-way ownership on the field through the parser/AST, wrap the field
type by tier in `lower_field`, hook `try_box_coercion` at `assignment::assign`
mirroring `stmt::return_stmt`, and the `own`-field single-free via the deferred
owned-trait representation) is tracked in
[`../../../roadmap/README.md`](../../../roadmap/README.md).

### `dyn Trait[]` — heterogeneous trait-object arrays

An array whose element type is a trait object holds a **pointer to a tagged
object** per slot — a class implementer stored as its own pointer, or a
struct / enum / primitive **boxed on coercion** (§5.11.5). The element type
resolves like any array: `AxleType::Array { element_type: dyn Trait, .. }`
→ `HirType::Array { elem: User(trait_id), size }` (`resolve_array`); the
`is_dyn` marker is dropped, "trait-ness" recovered by the `HirTypeDef::Trait`
check on `trait_id` — the same shape a single `dyn Trait` slot carries.

The literal `[a, b, c]` is normally **homogeneous** (element type inferred
from the first element). When a declared element type is threaded in and it
is a trait object, `collections::array_init_with_target` instead **coerces
each element into the trait slot** and takes the array's element type from
the trait, not the first element — a class / struct / enum mix has no common
concrete type, the trait is the shared one. Per element it runs the same
`try_box_coercion` the argument / var-init boundaries use: a class flows in
as its object pointer, a struct / enum / primitive is boxed into a tagged
class-box, and a **non-implementer** is rejected with the element-type
diagnostic (E0001, worded against the trait). The declared element type
reaches the literal through `stmt::var_decl` (`let items : dyn Draw[] =
[…]`), which threads `declared_array_elem` into `array_init_with_target`
exactly as it already does for `ArrayRepeat`.

Iterating and calling a method per element — `items[i].m(…)` — needs **no
new machinery**: the `Index` expression's type is the array element type
(`peel_indexable` → `User(trait_id)`), so `method_call` peels it to a trait
and routes to `trait_method_call` (`HirCallTarget::TraitMethod`) just as a
`Local` / `Param` / `Field` receiver would. The only new part is that the
receiver came from an array index.

**Ownership.** A `[a, b, c]` literal is a stack `[N x ptr]` value (no heap
buffer, no length header), so it owns nothing itself and never double-frees.
Class elements stay owned by their own locals and are dropped once at scope
exit — leak-free. A **boxed** value element (`HeapAlloc<box>`) reached
through the trait-typed array slot is a borrow-view neither `drop_insertion`
nor `synth_dtor` claims, so it is **conservatively leaked** (memory-safe),
exactly as an escaping boxed value through any trait-typed binding is today
(§5.11.5 / `roadmap/README.md` item 5). Single-free of boxed elements
awaits the same owned-trait representation.

## `@derive(...)`

`@derive(Trait, …)` on a class is expanded at parse time
(`axle_parser/declarations/derive/`, one synthesiser file per derivable
trait, registered in the data-driven `DERIVABLES` table) into synthesised
method members. A purely syntactic expansion — like a macro — so each
method flows through normal lowering, conformance, and codegen unchanged.
Five traits are derivable, each injecting one method over the class's
fields:

| `@derive` name | injected method        |
|----------------|------------------------|
| `Eq`           | `equals(other) : bool` |
| `Ord`          | `compareTo(other)`     |
| `Hashable`     | `hashCode() : i64`     |
| `ToString`     | `toString() : string`  |
| `Clone`        | `clone()`              |

`@derive` synthesises **methods only** — it does not make the class a trait
*implementer*. None of the five derivable names is backed by a real trait
type (the stdlib declares no `Eq` / `Ord` / `Hashable` / `ToString` / `Clone`
trait), so the parser posts **no `:` clause**: doing so would name a
non-existent trait and surface a spurious **E0014**. A derived class therefore
satisfies a `<T : Trait>` bound only by **structural conformance** (which, per
the bounds section, still grafts a `trait_dispatch_rows` row at the use site). The
follow-up, once such a trait exists (stdlib or built-in), is to add a hook in
the parser that posts a `: <Trait>` supertype for the matching derivable — **not
yet wired**.

Rejected at parse time: a collision with a hand-written method of the same
name (`cannot derive Eq: equals is already defined`), an unknown derivable
trait (the message lists the registry), a non-identifier argument
(`@derive("Eq")`), and — deferred — derivation on a generic class (the
synthesised members would need the class's own type arguments).

## See also

- [`assignability.md`](assignability.md) — the subtyping relation traits
  and `dyn Trait` ride on
- [`../../overview/crate-layout.md`](../../overview/crate-layout.md) — why a
  trait reuses the trait representation rather than a new layer
