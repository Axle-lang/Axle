# Synthesised destructors

**What.** The destructor of a class: the function that releases the class's own
heap fields when an instance is torn down. A class with a `drop()` member
compiles that body; a class with owned fields and no `drop()` gets one
synthesised by sema.

**Why.** A field holding a `T[]`, a `Shared<U>` or a `HeapOwned<U>` owns an
allocation that no scope exit releases on its own. The destructor is the one
place that does, and it runs once per instance.

**How to read it.** Sema builds the destructor body as HIR
(`hir_passes::synth_destructors`), one cleanup statement per owned field.

Codegen emits the body like any other function. The release shape of each field
is chosen by sema and read off the statement; codegen never re-derives it.

Related: [`destructors.md`](destructors.md) (index), [`explicit-drop.md`](explicit-drop.md)
(the same releases spelled by hand).

## The two cases

| Class declares | Destructor | Per-field cleanup |
|---|---|---|
| `drop()` | the user body, then a tail (`synth_destructors::explicit_tail`) | one statement per owned field the body leaves alone, after the body |
| no `drop()`, owns heap fields | synthesised by `hir_passes::synth_destructors` | one statement per owned field |
| no `drop()`, owns no heap field, has an ancestor with a destructor | chain-only | none |
| no `drop()`, owns nothing, but a subclass has something to release | empty | none |
| no `drop()`, owns nothing, no ancestor and no subclass with a release | none (`DtorOrigin::None`) | none |

An explicit `drop()` body runs first; the owned fields it never touches are then
released exactly as a synthesised destructor releases them. A field the body
releases (`drop self.buf;`), names a second time (`let b = self.buf;`), stores
over, or hands to a callee that keeps it is left to the body: a release after it
would free the storage twice, or read a place the ownership check marks dropped.

The doubt runs toward a leak. A field the body only reads *through*
(`self.buf[0]`, `self.c.n`, a borrowing argument) is released by the tail.

### Which types end with a destructor

`synth_destructors/teardown_set.rs` (`TeardownSet`) answers it before any function is
pushed. Each reason closes over the one before it:

| # | Reason | How it is found |
|---|---|---|
| 1 | the type declares one | the explicit set |
| 2 | one of its own fields owns heap storage | the field's type (an enum field whose payload owns a resource included), or an owned `string` field |
| 3 | one of its fields holds a **value** whose type owns storage | a fixpoint over the field graph |
| 4 | an ancestor is in the set | closed over the subclass edges: a chain-only destructor |
| 5 | a subclass has a release of its own | the ancestors of reasons 1 to 3 |

A struct joins on the same terms as a class, with no base. Reason 5 pulls in the
bases of a class that releases something, and none of its siblings.

`TeardownSet::nearest_base_with_destructor` is the chain target: the closest
ancestor whose destructor does something. The empty one reason 5 gives a base is
never chained to.

Guard: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/teardown_set_tests.rs`.

## The explicit `drop()` body

`ClassName::__dtor(self)` is the mangled name (`axle_hir_core::naming::dtor_of`).
`drop()` takes no parameters.

The body is the user's; sema appends its tail: the release of every owned field
the body leaves alone (reverse declaration order), then the base-destructor
chain call, so an ancestor's `drop()` still runs. A body's last statement, which
lowering parks as the block's result, is moved back among the statements first,
or it would run after the tail: a field released before the line that reads it,
a base destructor before the derived one.

The body is walked by `drop_insertion` like any other: a local it builds and a
`drop` it writes owe their releases there. Its receiver is a borrowed `self`,
which the walk never releases.

A non-generic **stdlib** class that declares `drop()` (the `FILE*`-backed io
classes) reaches a user program as an extern destructor bound to the body compiled
into `stdlib.bc` (`HirClassExport::has_destructor`). `synth_destructors` sees the class as
having an explicit destructor and adds nothing, so an object holding one in a field
closes it at teardown.

## The synthesised body

Built by `hir_passes::synth_destructors` (`plan.rs::build_body`):

1. one cleanup per owned field, in **reverse declaration order** (LIFO, mirroring
   scope exit);
2. then the base-destructor chain call, when an ancestor has a destructor.

A subclass's layout is flattened (`class B : A` stores `[A's fields…, B's
own…]`). Each destructor releases its class's **own** fields only, then
tail-invokes the nearest ancestor destructor on the same object pointer
(`StackDtor { class: base }`, dtor-only, no free).

Each inherited field is released by exactly one destructor of the chain. Codegen
invokes only the most-derived destructor per teardown site; the chaining lives
in the HIR bodies.

The body's `self` receiver is typed `HirType::heap_owned_class`, a pointer like every
method, so the `StackDtor` and refcount-drop call sites pass the object pointer.

The pass runs after `freeze()` (fresh `FunctionId`s, no index shift) and before any
check, because escape and arena promotion and the drop passes read the destructor
registry.

## An owner typed by a base

An owner knows the class it was declared with, not the class of the object it
holds. Two questions follow, and they have two answers:

| What is known | Who asks | Function run |
|---|---|---|
| the object's own class | `StackDtor`: a stack object, the end of a destructor | `Class::__dtor` |
| the type of the owner: a field, a slot, a `Shared` handle, an `own` parameter, a task's result | every other release | `__axle_class_teardown$Class` when a subclass has more to release, `Class::__dtor` otherwise |

```text
 class Animal { drop() }          release of a field typed Animal
 class Dog  : Animal { i32[] }                 │
 class Wolf : Dog    { drop() }                ▼
                                  __axle_class_teardown$Animal(self)
                                    │
                                    ├─ self is Wolf ? ─► Wolf::__dtor ─► Dog::__dtor ─► Animal::__dtor
                                    ├─ self is Dog  ? ─────────────────► Dog::__dtor ─► Animal::__dtor
                                    └─ otherwise     ─────────────────────────────────► Animal::__dtor
                                               │
                                               ▼
                                  the release then frees the block
```

`synth_destructors/runtime_class.rs` builds the function as HIR, a chain of
`is` tests over `StackDtor`, so every analysis reads its body like any other.

| Rule | Reason |
|---|---|
| The deepest classes are asked first | `is Dog` accepts a `Wolf` |
| A subclass that adds nothing is never asked | the test of the class above it answers for it |
| A class no subclass adds to has no such function | its releases call the destructor directly, at no cost |
| The base gets a destructor even when it owns nothing | the last arm ends on it, and a slot typed by the base is walked because it has one |
| An `exception` and a standard library base are left out | the first is released under its thrown class, the second was laid out without the program's subclasses |

- Recorded in `HirProgram::class_teardown_fns`; `DtorIndex`
  (`crates/0-base/axle_hir/src/query/lookup/destructors.rs`) is the one index both
  questions are read from: `of_exactly` and `of_object`.
- No call to it is written in the HIR: codegen's releases emit it, and a frame's
  release table holds its address. It therefore counts as address-taken and keeps
  the C convention.

Guards: `synth_destructors/runtime_class_tests.rs`;
`tests/samples/compile_pass/memory/an_object_owned_by_its_base_is_torn_down_as_itself.axle`.

## Field release shapes

`hir_passes::synth_destructors::field_cleanup::owned_field_cleanup` maps each owned field
type to a `ReleaseShape`, and `field_cleanup_stmts_with_receiver` builds the statements.

| Field type | `ReleaseShape` | Emitted release | Null handling |
|---|---|---|---|
| `T[]` (dynamic) | `Array(element cleanup)` | `HirStmtKind::FreeArray { ptr: self.field, element_cleanup }` | guarded on the buffer pointer |
| `T[N]` whose elements owe a release | `Slots(InlineSlots)` | one `ReclaimSlot(self.field[i])` per slot: there is no buffer | each slot is skipped when empty |
| `Shared<U>` | `Shared(class)` | `RefcountDec` on the field | `PointerNullability::MaybeNull` |
| `Weak<U>` | `Weak` | `WeakDec` on the field | `PointerNullability::MaybeNull` |
| `HeapOwned<class>` | `Object(Some(class))` | `DropOwnedObject { class_id, ptr, nullable: true }`: the class destructor, then `free` | behind `ptr != null` |
| `HeapOwned<non-class>` | `Object(None)` | `Free` | null-safe `free` |
| `string` the object allocated | `String` | `axle_string_free` | null-safe |
| a struct value with owning fields | `Value(type)` | the type's destructor over the field's address | no allocation to free |
| an enum whose payload owns a resource | `Enum(enum)` | a bound copy of the field, then `DropEnumPayload` over it: the tag selects the variant's release | each payload slot behind a null test |
| `T | null` / `T[] | null` over an owned object | the payload, as above | the same release | skips a null |

The element cleanup of a `T[]` field is the same `ArrayElementCleanup` a local array gets, `ValueDtor` included: a
field holding an array of structs runs each struct's destructor on its slot's address before the buffer is freed
([`../tiers/element-cleanup-walk.md`](../tiers/element-cleanup-walk.md)). The one exception is a `T[][]`
field: the destructor grants no `ElementOwnership::buffers` evidence, so it frees the outer buffer and leaves the
inner ones to the class's own `drop()`, which may free them by hand.

A **struct** cannot declare `drop()`, so its destructor is always this synthesised one, and every release in it
skips a null. That is the property an array of structs leans on: a slot nothing wrote is a struct of null handles,
and tearing it down releases nothing.

The payload of `DropObject` is the class of the **object**, not the presence of a
destructor. A class pointee takes the `DropOwnedObject` path whether or not it has a
destructor; the release statement then carries the class and the codegen decides
whether a destructor call is emitted. Keying the release on "has a destructor"
would conflate two questions.

Every field release skips a null slot. This is load-bearing: an instance whose
constructor does not write every field is zeroed (`zero_init`), and a class with no
constructor writes none, so a `Shared<T>` field, which is non-nullable in the type,
holds null at teardown. The verdict is stamped on the `RefcountInc` / `RefcountDec`
node by sema, not derived from the field type at the emit site.

A new `FieldCleanup` variant carries its own null-skip.

### Why `owned_field_cleanup` decides each shape as it does

| Shape | Decision | What goes wrong otherwise |
|---|---|---|
| `T[]` | Reuses `ArrayElementCleanup::classify_with` | A synthesised destructor and a local's scope exit would release different element shapes |
| `string[]` | Element-owning only for a collection's backing array (`elements.strings`) | A plain user `string[]` would free literals |
| Owned objects in `T[]` | Walked only while `elements.objects` holds, withheld from a field some store fills with a non-unique owner | A slot held by two owners would be freed twice; withholding frees the buffer and leaks the objects instead |
| `T[N]` | Same evidence as a `T[]`, read off every store into a slot **and** into the whole field; withheld from every kind of element, counted handles included | An array written in place would leak its objects; one filled from names would free them under those names |
| `T | null` over a buffer or object | Owns what `T` owns; every release skips a null | An emptied field would cost the teardown a crash |
| `HeapOwned<T>` | The payload is the pointee's class, `None` only for a non-class | Keying on "has a destructor" answers the member registry's question |
| `Weak<T>` | One weak decrement, not a strong one | The weak slot never reaches zero and the refcount block leaks, defeating the cycle break a `Weak` edge exists for |
| `string` | `owns_string` carries what the program stores into it | The type cannot say literal (a release crashes) or allocation (no release leaks) |
| Struct value with a teardown | The teardown runs over the field's address | The inner value has no binding, so no scope exit reaches it |
| Enum with an owning payload | Written as a candidate, kept only for a field the field plan proves has no second holder; a `T | null` enum field is not released | The enum is an inline value, so a copy read out of the field names the same payload pointers; releasing under that copy is a use after free |
| Everything else | Each owns-nothing variant is named, never a `_` arm | A swept variant answers "no release" indistinguishably from "owns nothing", and a family of fields leaks |

`Borrow`, `Ptr`, `ArenaRef` and `Vec` name storage somebody else releases.

### An enum field

`DropEnumPayload` reads a **local**, so the destructor binds the field's value
to a temp first (`let copy = self.s; DropEnumPayload(copy)`). The copy is not a
second owner: its declaration reads a field place, which `drop_insertion` files
as the container's, so no scope exit releases it again. The temp is a local of
the destructor, minted through `LocalMinter` and committed onto it, like an
explicit destructor's tail.

It carries the role `LocalRole::FieldReleaseCopy`, stamped through
`HirLocal::set_role`: the field plan is solved again once destructors exist, and
it reads that role as the release itself rather than as a whole-enum copy, which
would otherwise refuse every field the destructor was synthesised for and leave
the stores' displaced payloads unreleased. The role is a property of the
binding, so an author's local never matches it whatever it is named; it is not
persisted, and a local that reaches a later build without it costs a leak, never
a second release.

Whether the holder is the payload's only holder is the field plan's question, asked
once, after the transforms (the plan of
[`reclaim.md`](../../sema/transforms/drop-insertion/reclaim.md#field-reclaim) restricted to
enum fields).

The destructor does not wait for it. It is built with the teardown of every
enum field whose payload owns a resource, as a candidate, and a class holding such a field
receives a destructor by the field's type alone (`teardown_set.rs`, reason 2), so the arena
and constructor-inlining gates see the class as owning before any proof exists.

`drop_insertion` solves the plan over the transformed program and, before it rewrites a
body, deletes from every destructor the candidates that plan does not prove
(`synth_destructors::enum_teardown::prune`, driven from
`drop_insertion/program/enum_teardown_check.rs` in the driver prologue).

It then checks the teardowns left against the plan both ways
(`TeardownClaims::verify`, the kernel's `FieldClaims`). A teardown the plan
refutes after the pruning is an internal error at the destructor, reported
before the first body is rewritten.

A field the plan refuses keeps
its payload unreleased, which leaks and never frees under a live copy: a whole-enum copy that
leaves the function (`return self.s` whose call is bound, a copy handed on or stored), a store
that does not move a fresh enum in, and a `T | null` enum field. A read through a `match` binder is not an alias and keeps the field eligible.

A whole-enum copy bound to a local (`let t = h.s`) is a view of the payload, judged like the
view an accessor returns (`AccessorViews`, `fields/accessor_views.rs`). It keeps the field
eligible while the holder is a name (`h`, a parameter or `self`, never a temporary) and every
read of the copy leaves it in place: a `match` over it whose binders are read only as numbers,
or a lent argument whose result names no storage.

It disqualifies the field when the copy
escapes, when a store the function can reach rebinds the field, or when the function can
release an object (`CallerReach::may_release_a_holder`: it overwrites a pointer-carrying place,
runs a release statement or passes a pointer to a callee that takes it over), which would run
the holder's destructor under the view.

A constructor's store into the object it is building, and the release such a
store makes, reach its callers but not the functions that merely build an object
with it.

A payload built into a named local first (`let n = new Node(1); self.s = Slot::Full(n);`)
is a move, not an alias, when the local is a clean move-in temp
(`clean_move_ins`: allocated once, taken by exactly one store, never named again): the
store's enum is then fresh and the field keeps its teardown. A local read after the store,
stored twice, or moved under a loop it is declared outside of keeps the payload unreleased.

| Finding | Meaning | Severity |
|---|---|---|
| a teardown left where the plan refutes it | the pruning missed a candidate: a free under a copy | internal error |
| a field the plan proves sole-held that no destructor tears down | the payload leaks at teardown | internal error |

A field an author's `drop()` keeps counts as torn down: its fate is the author's.

A field
the plan merely never saw stored is not accused: the destructor frees what a constructor
stored, and no copy exists to read it. The non-enum releases are decided by the type, so the
plan cannot refute them.

A sole-held one whose holder has no destructor is filed as a
declared leak, `Leaked { HolderWithoutDestructor }` in the kernel's `FieldDecisions`
table under `FieldScope::Teardown`, and listed under `AXLE_OWNERSHIP_AUDIT`.

### The `!nonnull` load

The load that feeds such a release must not carry `!nonnull`
(`hir_analyses::abi::load_abi_attrs`). A `!nonnull` load, once a redundancy pass
forwards the zero-init store into it, makes the path contradict itself, and LLVM
removes the function body. The pass that stamps load attributes therefore reads the
field as the raw slot it is.

## Array fields and the shared-slot test

A `T[]` field of owned objects is walked only while nothing else can hold a
slot's object. `synth_destructors/shared_slots.rs` lists the fields that some
element store fills with a value that is not a unique owner: an allocation, a
`null`, a clean temporary, a call whose callee hands its result over, or an
`own` parameter read once. The call verdict is `CalleeReturns::hands_over`, read
off `ProgramCallees::returns()`.

It is solved over the program as `synth_destructors` sees it by
`ProgramCallees::solved_returns` (`synth_destructors/field_payloads.rs`),
reached through `hir_analyses::memory`. It is a second solve: it omits the
taken-element refinement `drop_insertion` applies, which only adds verdicts that
hand a result over, so this list can name a field the store-time reclaim would
treat as owned and leak its objects, never the reverse. `drop_insertion`
refuses, as an internal error (`callee_returns_refinement_lost`), a program
where the refined solve drops a verdict the early one proved.

Example: `self.b[0] = self.a[0]` lists `b`; `self.items[i] = make(v)` with a
`make` that returns a fresh object does not. Its destructor frees the buffer and
abandons the objects, so `a` alone releases the shared one. Without the list,
both destructors would release the same object.

The direction this test errs is a leak. A store through a local alias of the buffer
names no field and is not seen.

**One decision for the destructor and the reclaim.** The shared-slot list and
the owned-`string` fields are decided once, by
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/field_payloads.rs`,
and stamped on `HirProgram::ownership_proofs` (`set_field_payloads`).

The overwrite reclaim (`drop_insertion`'s `FieldPlan::build`) reads that stamp
through `owns_string_field` / `slots_may_be_shared` instead of asking again on
the transformed program. Before the stamp exists the doors answer in the safe
direction: no owned string, every slot possibly shared.

## Stdlib generic collections

A `HashMap`, `HashSet` or `ArrayList` instance gets a field-freeing destructor per
monomorphised instance. The raw template (`type_params` non-empty) gets none: it is
never instantiated as a value, and only concrete instances (empty `type_params`)
receive one.

- A `Shared<U>[]` backing field frees each live slot with `RefcountDec`. Each
  store into the collection takes its own count: `instantiate::element_ownership::insert_element_incs`
  inserts a `RefcountInc` on every public mutator, so grows and rehashes keep the
  count balanced.
- A `string[]` backing field frees each live slot with `FreeString`. The field is
  stamped element-owning at instantiation (`HirProgram::owned_string_array_fields`),
  which lets the shared classifier pass `StringElemOwnership::Owned`. A plain user
  `string[]` is never stamped, so its possibly aliased elements stay unfreed.

A rehash or grow copies each slot from the old buffer to the new one as a **move**
(an `Index`-valued store) and frees the old buffer bare, so a moved element is never
freed by the old buffer's teardown.

A displaced element without a move-out (`HashMap.put` over an existing key, an
insert into a `remove` tombstone) is released by a `HirStmtKind::ReclaimSlot {
place, cleanup }` inserted before the overwriting store
(`instantiate::element_reclaim::insert_reclaim_and_mark_moves`). Codegen
(`axle_codegen_lowering::mem::reclaim_slot`) loads the slot, skips a null, and dispatches
on the same `ArrayElementCleanup` disposition the teardown walk uses.

A fresh or tombstoned slot is null, so a plain insert is unaffected. The rewrite
never runs in a rehash or grow helper.

Acquisition follows the same rewrite. A container takes its own reference to every
element it stores:

| Element | Stored as | Caller keeps |
|---|---|---|
| `Shared<U>` | acquired by the callee with a `RefcountInc`; not consumed | its own reference |
| `string`, owned class | a move; the parameter is stamped `ContainerMove::Consumes` | nothing; the ownership check rejects a later read (E0501) |

For a `string` the caller makes the move sound: `hir_passes::string_acquire` wraps the
argument in `__string_clone` at the call site whenever its source survives, so the
container takes a payload with no other owner.

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| Owned-class (`HeapOwned`) elements of a generic collection | refused with E0604 at instantiation (`hir_builder::stdlib_class::instantiate::bounds`). The `ArrayElementCleanup::DtorThenFree` disposition exists but no collection reaches it. A `Trait` element is supported: `slot_ownership::classify` stamps the move-in and the `TraitObject` release, and the instance destructor's field walk dispatches on the slot's tag. | Lifting the gate needs the element's store-side acquisition stamped, and the element fields stamped in `hir_passes::synth_destructors` for monomorphised instances, read by `field_cleanup::owned_field_cleanup`. |

## See also

- [`destructors.md`](destructors.md): index and the teardown mechanisms side by side.
- [`explicit-drop.md`](explicit-drop.md): the same release written by hand, and what it leaves empty.
- [`../tiers/element-cleanup-walk.md`](../tiers/element-cleanup-walk.md): the element walk and its dispositions.
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md): the destructor invoked at strong count zero.
