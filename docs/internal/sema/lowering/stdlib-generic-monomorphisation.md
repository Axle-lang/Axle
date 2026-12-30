# User-side monomorphisation of generic stdlib classes

**What.** How a generic stdlib class written in Axle is instantiated in the user's compilation.

**Why.** The stdlib is compiled before user code exists, so no fixed type matrix can cover every instance.

**How to read it.** The build side first (what the metadata carries), then the
user compilation, then what the analysis passes skip. [In the code](#in-the-code)
maps each step to its file.

How a pure-Axle generic stdlib class (`HashMap<K,V>`, `HashSet<T>`,
`ArrayList<T>`) is instantiated **in the user's compilation** for any
concrete type argument, with no hand-written per-`(K, V)` factory shim and no
fixed type matrix.

```axle
var m = new HashMap<i32, i64>();
m.put(1, 2 as i64);
```

This instantiates `HashMap<i32, i64>` in the user's module.

## In the code

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Carried body fields | `0-base/axle_hir_exports/src/schema/function_export.rs` | `generic_body`, `generic_body_refs` |
| Schema version | `0-base/axle_hir_exports/src/schema/mod.rs` | `CURRENT_SCHEMA_VERSION` |
| Build: populate the metadata | `5-stdlib/axle_stdlib/build_modules/metadata.rs` | the `generic_body` population |
| Build: collect the name tables | `5-stdlib/axle_stdlib/build_modules/generic_body_refs.rs` | `collect_generic_body_refs` |
| Shared id walker | `0-base/axle_hir/src/build/type_id_rewrite.rs` | `HirTypeIdRewrite` |
| Rebuild and remap | `2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/` | `generic_template`, `body_remap` |
| Substitute and clone | `.../stdlib_class/instantiate/` | `body_subst`, `method_clone`, `respecialise` |
| Per-element ownership | `.../stdlib_class/instantiate/` | `element_ownership`, `element_reclaim`, `bounds` |
| The skip flag | `0-base/axle_hir/src/program/model/functions/function.rs` | `HirFunction::carried_body` |

## The problem it solves

The stdlib is precompiled to `stdlib.bc` once, ahead of any user code. A
pure-Axle generic's body must be monomorphised *at the instantiation site* — but
that site is in user code, compiled later.

Pre-instantiating every supported `(K, V)` pair in the stdlib build via
hand-written factory functions
(`fn __hashmap_new_i32_i64() { return new HashMap<i32,i64>(); }`, one per pair)
would land the bodies in `stdlib.bc` under mangled `__axle_stdlib_*` symbols the
user side calls — an O(K×V) hand-maintained explosion with a hard ceiling
(`HashMap<UserClass, i32>` has no such symbol and would be impossible).

Instead, the generic method **bodies** are carried into the user compilation
and monomorphised **locally**, emitting the instantiated methods into the
user's own module. Any `(K, V)` works, and no per-`(K, V)` factory shim exists.

## The metadata side (build time)

`stdlib_meta.bin` is normally body-free (signatures only). For a method of a
**generic** class (`type_params` non-empty), the build additionally carries
its full lowered `HirFunction` — body included — plus a name table:

- `HirFunctionExport::generic_body : Option<HirFunction>` — the whole lowered
  method (signature + body), populated in
  `axle_stdlib/build_modules/metadata.rs` for `!is_native` methods of generic
  classes (ctor included). `None` for `extern "C"` fns and non-generic methods.
- `HirFunctionExport::generic_body_refs : Option<GenericBodyRefs>` — the
  **id → name** tables (`types` / `fns` / `strings`) for every stdlib-build id
  the body reaches. Built by
  `axle_stdlib/build_modules/generic_body_refs.rs::collect_generic_body_refs`.
  **Names are the only stable key** across two independent `HirProgram`s (the
  stdlib build vs. the user compilation), so the user side re-maps ids by name.
- `HirTraitMethodExport::default_body` / `default_body_refs` — the same pair
  for a stdlib trait's **default method body**, so a user class that
  declares the trait and omits the method can be grafted the stdlib body.

  Same mechanism, same hazard: the blob carries a whole `HirFunction`, so the
  shape canary `stdlib_metadata_shape_is_pinned_to_schema_version`
  (`axle_stdlib/tests/ffi_symbols.rs`) watches both carriers and the HIR node
  types they embed.

The collector (`BodyRefCollector`, a read-only `HirVisit`) is the **mirror** of
the user-side remap (`body_remap::remap_stdlib_body`, which drives the
exhaustive `axle_hir::build::HirTypeIdRewrite` walker): the set of id-bearing
sites it enumerates must equal the set the rewrite touches (CONV-001), and both
walks are exhaustive so a new id-bearing HIR variant breaks the build on both
sides at once.

A body reaching an id with **no portable name** — a `GlobalId`
(program-relative) — fails the build with an actionable message rather than
leaking a stale id; no generic collection uses one. Schema is
`CURRENT_SCHEMA_VERSION` (`axle_hir_exports::types`).

## The user-compilation side

When user code instantiates a generic stdlib class, sema rebuilds the
template class from the carried bodies, then monomorphises per concrete arg:

```text
  stdlib_meta.bin: generic_body + generic_body_refs (name tables)
          │
          ▼
  generic_template ── rebuild HirFunction, carried_body = true
          │           build_type_map / build_fn_map / build_string_map
          ▼           remap_stdlib_body  (an IdDrift is a diagnostic)
  body_subst ── TypeParam(i) → arg[i], User(template) → User(instance)
          │      respecialise: generic free-fn calls on concrete args
          ▼
  method_clone ── link_symbol None ⇒ defined in the user module;
          │       element_ownership: per-instance Shared<U> incs
          ▼
  instance emitted in the user's module
```

1. **Rebuild the template** — `stdlib_class::generic_template` reconstructs the
   class's methods as real `HirFunction`s from each `generic_body` (a
   non-native body), rebinding each method's
   `HirFunctionKind` onto the user class through the shared
   `instantiate::rebind_kind_class` helper, and registers them.
2. **Remap build-relative ids → user program** —
   `stdlib_class::body_remap::remap_stdlib_body` drives the shared
   `axle_hir::build::HirTypeIdRewrite` with hash-map closures built from the
   `generic_body_refs` name tables, rewriting every id site: `TypeId` (in
   `HirType`, alloc strategies, field/struct-init origins, type-checks, cast
   targets, match-type arms, …), `FunctionId` call targets, `StringId` literals,
   and re-allocates `HirNodeId`s fresh.

   An unmapped id of any of the three kinds (a `stdlib_meta.bin`-vs-compiler
   drift) is **not** left at identity: `remap_stdlib_body` returns an `IdDrift`
   that `generic_template` surfaces as a typed `stdlib_metadata_id_drift`
   diagnostic, because a surviving stdlib-relative id would index the wrong
   user-table entry — a wrong class layout, a wrong string literal or an
   out-of-range read (CONV-001).

   The type map is complete before the walk or the body is given up:
   `build_type_map` resolves every name the collector wrote, synthesising on
   demand, and a name it cannot place is reported as drift there, naming the
   type, whether or not a synthesiser already spoke on the way.

   Nothing downstream would catch a stale class id — it names whichever user
   class inherited the slot, and that class's layout is what every field access
   through it reads.

   The function map is completed on the one axis the naming table cannot answer:
   a carried body may call a stdlib **free function** the user's own code never
   names — a helper the generic class uses internally — which no import
   registered.

   `build_fn_map` hands each unresolved name to
   `stdlib_class::free_function::synthesize`, the same door a user's bare-name
   `sqrt(x)` goes through, binding the call target to a bodiless extern over the
   symbol the stdlib build emitted for it. Left unresolved, the target keeps its
   stdlib-relative id and the body is given up as drift.

   Self-method calls are `HirCallTarget::Method { class, .. }` slots, retargeted
   by `body_remap::MethodSlotRemapper` against the class's final method table;
   that stdlib→user slot map matches the k-th stdlib occurrence of a short name
   to the k-th user occurrence, which is what lets an overload set (`sort(self)`
   / `sort(self, dir)`) remap without a per-signature key.

   The match is positional, so the user table must hold every declared method in
   declaration order: `register_methods` never skips one — a method whose body
   is missing from the metadata or whose carried ids do not remap is reported as
   drift and the class keeps **no** method table, because a table with one
   overload dropped would seat every later overload of that name one slot early
   and mis-dispatch every internal call.

   A slot the map still cannot place (the build's `method_slots` and the class's
   `methods` disagree) is the same drift, reported by
   `remap_template_method_slots`, and the class gives up its table over it too.

   A `Method` target on *another* class is refused the same way: its slot
   indexes that class's table, which the remapper is not handed, so the value
   can neither be retargeted nor trusted (the `foreign` field of
   `body_remap::MethodSlotRemapper`).
3. **Monomorphise** — `body_subst::BodySubstituter` substitutes
   `TypeParam(i) → concrete_arg[i]` and `User(template) → User(instance)` over
   the remapped body (a `match type` fold prepass — which leaves a scrutinee the
   substitution did not make concrete for a later instantiation — then the same
   shared `HirTypeIdRewrite` configured with the substitution maps), cached per
   concrete-arg tuple (see
   [`../typing/traits-and-generics.md`](../typing/traits-and-generics.md)).

   A call in the body to a generic free `fn` made with one of the class's own
   parameters was specialised at lowering on an abstract argument — a copy that
   keeps its `type_params` and is skipped by codegen — and is re-specialised
   here (`instantiate/respecialise.rs`) once the argument types are concrete.
4. **Emit locally** — `instantiate::method_clone` re-mangles the template's
   `link_symbol` for the user side; because the carried pure-Axle collection
   methods carry `link_symbol = None` at the stdlib build, the clone's
   `link_symbol` is `None` too, so codegen **defines** the instantiated method
   in the user module under its unique dim'd name rather than declaring an
   external `stdlib.bc` symbol.

   A class method stating its own `@link(symbol = …)` is refused by the stdlib
   build instead, because an importer synthesises a method's symbol and never
   reads `link_symbol` (`axle_stdlib/build_modules/method_links.rs`).

   This is what makes any `(K, V)` self-contained — and lets LLVM inline the
   collection methods into the caller's hot loops.

## `carried_body` and the analysis passes

A reconstructed body already holds the ownership-cleanup (drop-insertion),
refcount, and escape-promotion decisions the **stdlib build** made,
type-substituted per instance. Re-running those mutating passes user-side would
double-insert / desync them (double free, unbalanced refcount, freed stack
pointer).

`HirFunction::carried_body = true` (set by `generic_template`, inherited by
every instance clone) makes
`hir_passes::{drop_insertion, refcount_balance, escape::promote_stack_allocations}`
skip the body.

The field-element read proof (`elements/element_reclaim.rs`, `FieldElementOwners`)
skips the same bodies, and so does it for a user `drop()`: their slot reads are
decided by the stdlib build and are not examined user-side. The stores of a carried
body are still counted by the field plan, so a carried body can disqualify a field
but never clear one; a read it makes is the one thing the proof does not see.

**`Shared<U>` elements — re-derived per instance.** A `carried_body` collection
skips `refcount_balance`, so a `Shared<U>` element store in its carried body
gets no `RefcountInc` (the element was an abstract `TypeParam` at the stdlib
build).

The per-instance pass
[`instantiate::element_ownership`](/crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/element_ownership.rs)
restores it: after `BodySubstituter` makes the element type concrete, it
prepends a `RefcountInc` before each backing-array store whose value is a
parameter read (`self.data[i] = value`).

The instance's synthesised destructor already classifies the `Shared<U>[]`
backing field as `RefcountDec` and releases each live slot once — so the inc +
the per-slot dec balance.

Two filters keep it sound, neither hard-coding a collection name:
- **Per store** — only a *parameter*-valued store co-owns a fresh element. An
  internal buffer copy (`self.data[i] = oldData[i]`, an `Index`-valued store
  during grow) is a move; the old buffer is freed without a per-slot dec, so it
  is left un-inc'd.
- **Per method** — the inc is applied only to a *public mutator*, never an
  *internal helper*.

  `internal_helper_fids` computes, from the call graph, which collection methods
  are invoked by a sibling method: `HashMap.__insertRaw` is reached from
  `__rehashInto` with an element moved out of the old buffer, so incing there
  would double-count once per rehash.

  Only `put` / `add` (reached solely from user code) is a genuine co-ownership
  entry point.

The return half is `element_ownership::insert_return_incs`: each `return` of a
strong `Shared` projection is prefixed with the `RefcountInc` that makes the
caller's value a co-owner. It is not gated on the internal-helper test, because
a helper that returns a stored element hands a reference out like any reader.

This makes `ArrayList<Shared<U>>` / `HashMap<K, Shared<U>>` /
`HashSet<Shared<U>>` sound across grows and rehashes.

Guard: `arraylist_shared_many_grows_sum.axle`,
`hashmap_shared_rehash_probe_every_key.axle`
(`tests/samples/compile_pass/collections/`).

Two sibling per-instance rewrites in `element_ownership` close the remaining
element-teardown gaps:
- **Displaced-slot reclaim** — `insert_reclaim_and_mark_moves` inserts a
  `HirStmtKind::ReclaimSlot` before every move-in / co-own element store, so a
  store that overwrites a still-live slot without moving it out (`HashMap.put`
  over an existing key, an insert into a `remove` tombstone) drops the displaced
  element first (a null slot is a no-op drop).

  A store spelled as the enclosing block's *value* — `{ data[i] = value }`,
  which is how `ArrayList.set` writes — is not a statement, so the rewriters
  reach it through `HirStmtRewrite::rewrite_block_result`, the seam a sibling
  insert needs since the value expression follows every statement.

  The same walker also settles **which element stores are moves**: a `string`,
  an owned class and a `Weak<U>` are taken from the caller, so the parameter is
  stamped `ContainerMove::Consumes` and a caller's use-after-move fires E0501.

  What makes the `string` case sound is not here but upstream —
  `hir_passes::memory::string_acquire` reads that stamp and clones the argument
  at the call site whenever its source survives, so this store never takes a
  payload someone else still names.

  The internal-helper gate keeps the reclaim out of rehash moves, exactly like
  the store-inc gate.
- **Owned `string` elements** — `owned_string_array_fields` records each
  instance field whose template type is `TypeParam(i)[]` instantiated at
  `string` into `HirProgram::owned_string_array_fields`; `synth_destructors` reads it
  (`synth_destructors/mod.rs`) and gives the field the per-slot string free
  (`ArrayElementCleanup::FreeString`), so the synthesised destructor frees
  each live `string` slot.

## Refused elements

`instantiate/bounds.rs` refuses these arguments of a carried-body collection.

| Code | Refused | Guard sample (under `tests/samples/compile_fail/generics/`) |
|---|---|---|
| E0604 | a by-value class with teardown, or a struct holding a resource | `owned_class_element_in_arraylist.axle`, `collection_of_a_struct_holding_a_buffer.axle` |
| E0791 | a `T \| null` over a `struct` or `enum` | `hashmap_value_nullable_struct.axle` |
| E0790 | a float key of `HashMap` or `HashSet` | `hashmap_keyed_by_a_float.axle`, `hashset_keyed_by_a_float.axle` |

**Still gated (E0604).** A *by-value owned class* element (`ArrayList<Point>`
where `Point` has a destructor or owns a heap field) is refused by
`bounds::owned_element_in_carried_collection`.

The same refusal applies to a `struct` that holds an array, an object or a
`Shared<T>`, and it does not depend on the order of the declarations: an element
still a reservation at the instantiation is recorded
(`GenericsCtx::awaited_elements`) and judged by
`bounds::settle_awaited_elements` once `lower_bodies` has lowered the crate's
declarations.

The reason is **not** the teardown: `synth_destructors` skips a generic
*template* and synthesises a destructor per instance from the concrete fields,
and `owned_field_cleanup` hands `classify` `objects: SlotOwnership::Owned`
unconditionally for a `T[]` field — so an instance whose element is `Shared<U>`
already emits a per-slot walk, which the emitted IR shows.

What the element's life still lacks is everything around that teardown: the
caller-side sole-ownership guarantee covers only a `string`
(`hir_passes::memory::string_acquire` detaches nothing else), `get` hands back a
slot the collection still owns, and `clear` resets `len` without releasing one.

The design that lifts this is a collection-level teardown that walks `len` slots
through the per-slot release, with sole ownership on `get` and `clear`.

This `carried_body` limitation is **distinct** from a *user-defined* generic
class owning a single `own` class-typed field
(`class Box<T> { value : T, Box(own value : T) … }` at `Box<Point>`).

That body is not carried — it is the user's own function, so the standard
escape-promotion and drop passes run on it: the `own`-into-field argument is
held heap-resident (the arena escape walker reads the constructor's parameter
ownership off the shared
`axle_sema_facts::ownership::retention::OwnershipFacts::allocation_ctor_args`)
and the synthesised destructor frees the concrete field exactly once.

Only the per-element cleanup of a *stdlib collection* remains open.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — how a stdlib
  class (handle or pure-Axle) is synthesised from metadata in the first place.
- [`../typing/traits-and-generics.md`](../typing/traits-and-generics.md) — the
  monomorphisation contract shared by user and stdlib generics.
- [`../../stdlib/collections.md`](../../stdlib/collections.md) — the
  collections' user-facing surface.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| By-value owned class element of a stdlib collection (`ArrayList<Point>` with a destructor) | refused with **E0604** by `bounds::owned_element_in_carried_collection` | the owned-collections design: a collection-level `drop()` walking `len` slots, plus sole-ownership on `get` / `clear` |
| Per-element teardown beyond `string` and `Shared<U>` | not in the tree | the same owned-collections design; `synth_destructors` already classifies the `T[]` field per instance |
