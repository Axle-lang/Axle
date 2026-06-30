# User-side monomorphisation of generic stdlib classes

How a pure-Axle generic stdlib class (`HashMap<K,V>`, `HashSet<T>`,
`ArrayList<T>`) is instantiated **in the user's compilation** for any
concrete type argument, with no hand-written per-`(K, V)` factory shim and no
fixed type matrix.

## The problem it solves

The stdlib is precompiled to `stdlib.bc` once, ahead of any user code. A
pure-Axle generic's body must be monomorphised *at the instantiation site* —
but that site is in user code, compiled later. The old design forced the
stdlib build to **pre-instantiate** every supported `(K, V)` pair via
hand-written factory functions
(`fn __hashmap_new_i32_i64() { return new HashMap<i32,i64>(); }`, one per
pair), so the bodies landed in `stdlib.bc` under mangled `__axle_stdlib_*`
symbols the user side then *called*. That was an O(K×V) hand-maintained
explosion **and** a hard ceiling — `HashMap<UserClass, i32>` had no symbol and
was impossible.

The fix: carry the generic method **bodies** to the user compilation and
monomorphise them **locally**, emitting the instantiated methods into the
user's own module. Any `(K, V)` works; the factories are gone.

## The metadata side (build time)

`stdlib_meta.bin` is normally body-free (signatures only). For a method of a
**generic** class (`type_params` non-empty), the build additionally carries
its full lowered `HirFunction` — body included — plus a name table:

- `HirFunctionExport::generic_body : Option<HirFunction>` — the whole lowered
  method (signature + body), populated in
  `axle_stdlib/build_modules/metadata.rs` for `!is_native` methods of generic
  classes (ctor included). `None` for native fns and non-generic methods.
- `HirFunctionExport::generic_body_refs : Option<GenericBodyRefs>` — the
  **id → name** tables (`types` / `fns` / `strings`) for every stdlib-build id
  the body reaches. Built by
  `axle_stdlib/build_modules/generic_body_refs.rs::collect_generic_body_refs`.
  **Names are the only stable key** across two independent `HirProgram`s (the
  stdlib build vs. the user compilation), so the user side re-maps ids by name.

The collector is the **read-only mirror** of the user-side remapper
(`StdlibBodyRemapper`): the set of id-bearing sites it walks must equal the
set the remapper rewrites (CONV-001), and both are exhaustive (no `_` arm) so
a new id-bearing HIR variant breaks the build on both sides at once. A body
reaching an id with **no portable name** — a `LambdaId` (its subprogram lives
in a separate table, not carried) or a `GlobalId` (program-relative) — fails
the build with an actionable message rather than leaking a stale id; no
generic collection uses either today. Schema is `CURRENT_SCHEMA_VERSION = 7`.

## The user-compilation side

When user code instantiates a generic stdlib class, sema rebuilds the
template class from the carried bodies, then monomorphises per concrete arg:

1. **Rebuild the template** — `stdlib_class::generic_template` reconstructs the
   class's methods as real `HirFunction`s from each `generic_body` (a
   non-native body, not the old `is_native`-stub) and registers them.
2. **Remap build-relative ids → user program** —
   `stdlib_class::body_remap::StdlibBodyRemapper` walks the carried body and
   rewrites every id site using the `generic_body_refs` name tables:
   `TypeId` (in `HirType`, alloc strategies, field/struct-init origins,
   type-checks, cast targets, match-type arms, …), `FunctionId` call targets,
   `StringId` literals, and re-allocates `HirNodeId`s fresh. Self-method calls
   are `HirCallTarget::Method { class, .. }` slots, remapped by name against
   the instance's method table.
3. **Monomorphise** — the existing `instantiate::BodySubstituter` substitutes
   `TypeParam(i) → concrete_arg[i]` and `User(template) → User(instance)` over
   the remapped body, cached per concrete-arg tuple (see
   [`../typing/traits-and-generics.md`](../typing/traits-and-generics.md)).
4. **Emit locally** — `instantiate::method_clone` sets `link_name = None` on
   the user side (vs. the mangled stdlib symbol during the stdlib build), so
   codegen **defines** the instantiated method in the user module under its
   unique dim'd name rather than declaring an external `stdlib.bc` symbol.
   This is what makes any `(K, V)` self-contained — and lets LLVM inline the
   collection methods into the caller's hot loops.

## `carried_body` and the analysis passes

A reconstructed body already holds the ownership-cleanup (drop-insertion),
refcount, and escape-promotion decisions the **stdlib build** made,
type-substituted per instance. Re-running those mutating passes user-side
would double-insert / desync them (double free, unbalanced refcount, freed
stack pointer). `HirFunction::carried_body = true` (set by `generic_template`,
inherited by every instance clone) makes
`hir_passes::{drop_insertion, refcount_balance, escape::promote_stack_allocations}`
skip the body.

**`Shared<U>` elements — re-derived per instance.** A `carried_body` collection
skips `refcount_balance`, so a `Shared<U>` element store in its carried body
gets no `RefcountInc` (the element was an abstract `TypeParam` at the stdlib
build). The per-instance pass
[`instantiate::element_ownership`](../../../../crates/axle_sema/src/hir_builder/stdlib_class/instantiate/element_ownership.rs)
restores it: after `BodySubstituter` makes the element type concrete, it
prepends a `RefcountInc` before each backing-array store whose value is a
parameter read (`this.data[i] = value`). The instance's synthesised destructor
already classifies the `Shared<U>[]` backing field as `RefcountDec` and
releases each live slot once — so the inc + the per-slot dec balance.

Two filters keep it sound, neither hard-coding a collection name:
- **Per store** — only a *parameter*-valued store co-owns a fresh element. An
  internal buffer copy (`this.data[i] = oldData[i]`, an `Index`-valued store
  during grow) is a move; the old buffer is freed without a per-slot dec, so it
  is left un-inc'd.
- **Per method** — the inc is applied only to a *public mutator*, never an
  *internal helper*. `internal_helper_fids` computes, from the call graph, which
  collection methods are invoked by a sibling method: `HashMap.__insertRaw` is
  reached from `__rehashInto` with an element moved out of the old buffer, so
  incing there would double-count once per rehash. Only `put` / `add` (reached
  solely from user code) is a genuine co-ownership entry point.

This makes `ArrayList<Shared<U>>` / `HashMap<K, Shared<U>>` /
`HashSet<Shared<U>>` sound across grows and rehashes (drop-counter samples in
`tests/samples/compile_pass/memory/`).

**Still gated (E0604).** A *by-value owned class* element (`ArrayList<Point>`
where `Point` has a destructor or owns a heap field) has no per-element
store-inc and per-instance `DtorThenFree` cleanup is still frozen as `None`, so
it would leak — `bounds::owned_element_in_carried_collection` rejects it. The
design that lifts this is in
[`.claude/plans/owned-collections.md`](../../../plans/owned-collections.md).

This `carried_body` limitation is **distinct** from a *user-defined*
generic class owning a single `own` class-typed field (`class Box<T> {
value : T, constructor(own value : T) … }` at `Box<Point>`). That body is
not carried — it is the user's own function, so the standard
escape-promotion and drop passes run on it: the `own`-into-field argument
is held heap-resident (the arena escape walker reads the constructor's
parameter ownership, [`hir_passes::escape::build_ctor_ownership`]) and the
synthesised destructor frees the concrete field exactly once. Only the
per-element cleanup of a *stdlib collection* remains open.

## Files

- Metadata carry: `crates/axle_hir/src/stdlib_metadata/types.rs`
  (`generic_body`, `generic_body_refs`, schema v7),
  `crates/axle_stdlib/build_modules/metadata.rs` (populate),
  `crates/axle_stdlib/build_modules/generic_body_refs.rs` (collector + guard).
- User side: `crates/axle_sema/src/hir_builder/stdlib_class/`
  `{generic_template, body_remap}.rs`, `instantiate/{body_subst, method_clone,
  subst, element_ownership, bounds}.rs`.
- Flag: `axle_hir::HirFunction::carried_body`.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — how a stdlib
  class (handle or pure-Axle) is synthesised from metadata in the first place.
- [`../typing/traits-and-generics.md`](../typing/traits-and-generics.md) — the
  monomorphisation contract shared by user and stdlib generics.
- [`../../stdlib/collections.md`](../../stdlib/collections.md) — the
  collections' user-facing surface.
