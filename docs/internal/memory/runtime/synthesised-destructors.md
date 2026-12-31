# Synthesised destructors

**What.** The destructor of a class: the function that releases the class's own
heap fields when an instance is torn down. A class with a `drop()` member
compiles that body; a class with owned fields and no `drop()` gets one
synthesised by sema.

**Why.** A field holding a `T[]`, a `Shared<U>` or a `HeapOwned<U>` owns an
allocation that no scope exit releases on its own. The destructor is the one
place that does, and it runs once per instance.

**How to read it.** Sema builds the destructor body as HIR, one cleanup statement per owned field; codegen emits it like any function and never re-derives a release shape.

| Question | Section |
|---|---|
| Which classes get a destructor? | [The two cases](#the-two-cases) |
| The owner is typed by a base: whose destructor runs? | [An owner typed by a base](#an-owner-typed-by-a-base) |
| What does each field release? | [Field release shapes](#field-release-shapes) |
| Enum fields? Arrays of objects? | [An enum field](#an-enum-field), [Array fields](#array-fields-and-the-shared-slot-test) |
| Generic collections? | [Stdlib generic collections](#stdlib-generic-collections) |

```text
 synth_destructors: TeardownSet ─► PlannedTeardowns ─► field_cleanup (one statement per owned field)
                                                              │
 drop_insertion: prune refuted enum teardowns ────────────────┘
                              ▼
 codegen: emit `ClassName::__dtor` like any function
```

## In the code

| Step | File (under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/`) | Entry point |
|---|---|---|
| Who ends with a destructor | `teardown_set.rs` | `TeardownSet` |
| Every function and tail the run adds, decided before any is written | `planned.rs` | `PlannedTeardowns` |
| Body | `plan.rs`, `explicit_tail.rs` | `DtorPlan`, `ExplicitTail` |
| Teardown through a base | `runtime_class.rs` | `TeardownByRuntimeClass` |
| Field shapes | `field_cleanup.rs` | `owned_field_cleanup` |
| Enum field candidates | `enum_teardown.rs` | `prune` |
| How a field is released | `field_teardown.rs` | `FieldTeardowns` |
| Shared-slot and owned-string decision | `field_payloads.rs`, `shared_slots.rs` | `set_field_payloads` |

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

An explicit `drop()` body runs first; the owned fields it never touches are then released exactly as in a synthesised destructor. A field is **left to the body** when the body:

- releases it (`drop self.buf;`);
- names it a second time (`let b = self.buf;`);
- stores over it;
- hands it to a callee that keeps it.

A release after any of those would free twice or read a dropped place, so doubt runs toward a leak. A field the body only reads *through* (`self.buf[0]`, `self.c.n`, a borrowing argument) is released by the tail.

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

`ClassName::__dtor(self)` is the mangled name (`axle_hir_core::naming::dtor_of`); `drop()` takes no parameters. Sema appends a tail to the user's body:

1. the release of every owned field the body leaves alone, in reverse declaration order;
2. the base-destructor chain call, so an ancestor's `drop()` still runs.

- The body's last statement, which lowering parks as the block's result, is first moved back among the statements, or it would run after the tail.
- `drop_insertion` walks the body like any other; its receiver is a borrowed `self`, never released.
- A non-generic **stdlib** class declaring `drop()` (the `FILE*`-backed io classes) reaches a user program as an extern destructor bound to the body in `stdlib.bc` (`HirClassExport::has_destructor`); `synth_destructors` adds nothing, so an object holding one closes it at teardown.

## The synthesised body

Built by `hir_passes::synth_destructors` (`plan.rs`, `DtorPlan`):

1. one cleanup per owned field, in **reverse declaration order** (LIFO, mirroring
   scope exit);
2. then the base-destructor chain call, when an ancestor has a destructor.

- A subclass's layout is flattened (`class B : A` stores `[A's fields…, B's own…]`). Each destructor releases its class's **own** fields, then tail-invokes the nearest ancestor destructor on the same pointer (`StackDtor { class: base }`, no free).
- Each inherited field is released by exactly one destructor of the chain; a release runs only the most-derived one, [asking the object](#an-owner-typed-by-a-base) which it is when the owner cannot tell.
- `self` is typed `HirType::heap_owned_class`, so `StackDtor` and refcount-drop sites pass the object pointer.
- The pass runs after `freeze()` (fresh `FunctionId`s) and before any check, because escape, arena promotion and the drop passes read the destructor registry.

## An owner typed by a base

An owner knows the class it was declared with, not the class of the object it
holds. Two questions follow, and they have two answers:

| What is known | Who asks | Function run |
|---|---|---|
| the object's own class | `StackDtor`: a stack object, the end of a destructor | `Class::__dtor` |
| the type of the owner: a field, a slot, a `Shared` handle, an `own` parameter, a task's result | every other release | `__class_teardown$Class` when a subclass has more to release, `Class::__dtor` otherwise |

```text
 class Animal { drop() }          release of a field typed Animal
 class Dog  : Animal { i32[] }                 │
 class Wolf : Dog    { drop() }                ▼
                                  __class_teardown$Animal(self)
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

The element cleanup of a `T[]` field is the same `ArrayElementCleanup` a local array gets, `ValueDtor` included ([`element-cleanup-walk.md`](../tiers/element-cleanup-walk.md)). The exception is a `T[][]` field: the destructor grants no `ElementOwnership::buffers` evidence, so it frees the outer buffer only and leaves the inner ones to the class's `drop()`.

A **struct** cannot declare `drop()`, so its destructor is always synthesised, and every release skips a null. An array of structs relies on it: an unwritten slot is a struct of null handles and tearing it down releases nothing.

- The payload of `Object` is the class of the **object**, not whether it has a destructor: every class pointee takes the `DropOwnedObject` path, and codegen decides whether a destructor call is emitted.
- **Every field release skips a null slot.** An instance whose constructor does not write every field is zeroed (`zero_init`), so a non-nullable `Shared<T>` field can hold null at teardown. Sema stamps the verdict on the `RefcountInc` / `RefcountDec` node.
- A new `ReleaseShape` variant carries its own null-skip.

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

`DropEnumPayload` reads a **local**, so the destructor binds the field to a temp first (`let copy = self.s; DropEnumPayload(copy)`). The copy is not a second owner: its declaration reads a field place, which `drop_insertion` files as the container's.

The temp carries `LocalRole::FieldReleaseCopy` (`HirLocal::set_role`), so the second field-plan solve reads it as the release itself, not as a whole-enum copy that would refuse every field. It is not persisted; a local without it costs a leak, never a second release.

#### When the teardown is kept

Whether the holder is the payload's only holder is the field plan's question ([`reclaim.md`](../../sema/transforms/drop-insertion/reclaim.md#field-reclaim), restricted to enum fields):

1. The destructor is built with a **candidate** teardown for every enum field whose payload owns a resource; the class gets a destructor by the field type alone (`teardown_set.rs`, reason 2), so arena and ctor-inlining gates see it as owning.
2. `drop_insertion` solves the plan over the transformed program and prunes unproven candidates before rewriting a body (`synth_destructors::enum_teardown::prune`, driven from `drop_insertion/program/enum_teardown_check.rs`).
3. It checks the remaining teardowns both ways (`TeardownClaims::verify`, the kernel's `FieldClaims`); a teardown the plan refutes after pruning is an internal error at the destructor.

A refused field leaks its payload and never frees under a live copy. It is refused for:

- a whole-enum copy that leaves the function (`return self.s` whose call is bound, a copy handed on or stored);
- a store that does not move a fresh enum in;
- a `T | null` enum field.

A read through a `match` binder is not an alias and keeps the field eligible.

#### A whole-enum copy bound to a local

`let t = h.s` is a view of the payload, judged like an accessor's view (`AccessorViews`, `fields/accessor_views.rs`).

| Field stays eligible when | Field is disqualified when |
|---|---|
| the holder is a name (`h`, a parameter or `self`, never a temporary) and every read of the copy leaves it in place (a `match` whose binders are read only as numbers, or a lent argument whose result names no storage) | the copy escapes, a reachable store rebinds the field, or the function can release an object (`CallerReach::may_release_a_holder`), which would run the holder's destructor under the view |

A constructor's store into the object it builds reaches its callers, not functions that merely build an object with it.

A payload built in a named local first (`let n = new Node(1); self.s = Slot::Full(n);`) is a move when the local is a clean move-in temp (`clean_move_ins`: given one new value, taken by one store, never named again). A local read after the store, stored twice, or moved under a loop it is declared outside of keeps the payload unreleased.

What makes the value new is the engine's answer (`Premises::provenance_of`), given
what the reader knows of the callees:

```text
 let it = new Item(i);      made here              ┐
 let it = make(i);          `make` hands it over   ├─► clean ─► the slot releases it
 let it = c ? make(i)       both branches are new  ┘
            : new Item(i);

 let it = first(row);       `row` still holds it   ───► not clean ─► the slot releases nothing
```

| Finding | Meaning | Severity |
|---|---|---|
| a teardown left where the plan refutes it | the pruning missed a candidate: a free under a copy | internal error |
| a field the plan proves sole-held that no destructor tears down | the payload leaks at teardown | internal error |

- A field an author's `drop()` keeps counts as torn down.
- A field the plan never saw stored is not accused: the destructor frees what a constructor stored. Non-enum releases are decided by type, so the plan cannot refute them.
- A sole-held field whose holder has no destructor is a declared leak, `Leaked { HolderWithoutDestructor }` in `FieldDecisions` under `FieldScope::Teardown`, listed by `AXLE_OWNERSHIP_AUDIT`.

### The `!nonnull` load

The load that feeds such a release must not carry `!nonnull`
(`hir_analyses::abi::load_abi_attrs`). A `!nonnull` load, once a redundancy pass
forwards the zero-init store into it, makes the path contradict itself, and LLVM
removes the function body. The pass that stamps load attributes therefore reads the
field as the raw slot it is.

## Array fields and the shared-slot test

An array field of owned objects is walked only while nothing else can hold a slot's object. `synth_destructors/shared_slots.rs` lists the fields that fail either half of the test:

```text
            goes in                                 goes out
  h.nodes[0] = value ───► ┌──────────┐ ───► eat(own h.nodes[0])
                          │ nodes[0] │
  is `value` held by      └────┬─────┘      does the object get
  anyone else?                 ▼            another owner?
                             Node
                  released by the destructor
                    only on "no" and "no"
```

### What goes in

A **unique owner** is an allocation, a `null`, a clean temporary, a call whose callee hands its result over (`CalleeReturns::hands_over`, from `ProgramCallees::returns()`), or an `own` parameter read once.

A `T[N]` field has no buffer to move: the array is copied into it slot by slot, by a struct literal, a constructor or a store. Each of these is judged on the literal it writes.

```text
 Pair { nodes: [make(1), new Node(2)] }      Pair { nodes: [a, b] }

  ┌──────────┬──────────┐                     ┌──────────┬──────────┐
  │ nodes[0] │ nodes[1] │                     │ nodes[0] │ nodes[1] │
  └────┬─────┴────┬─────┘                     └────┬─────┴────┬─────┘
       ▼          ▼                                ▼          ▼
     Node       Node                       a ──► Node       Node ◄── b
  the slots are the only route:            `a` and `b` are released by name:
  the destructor releases both             the destructor leaves both slots
```

| A `T[N]` field receives | Its slots |
|---|---|
| a literal whose every element moves in | released by the destructor |
| a literal naming an `own` parameter the function reads once | released by the destructor: the caller gave the object up |
| a literal naming a local, which is still released under that name, or the same handle twice | left |
| anything but a literal: a local, another object's field, a call | left |

### What goes out

`drop_insertion/elements/slot_departures/` follows an object read out of a slot to whoever holds it, over the whole program. `ValuePositions` says where each value goes, and the kernel's `Reach` closes the relation.

```text
 c.node = n ──► n ──► t.nodes[0]                         a name
 c.node = bag.first() ──► result of `first` ──► self.nodes[0]     an accessor
 keep(t.nodes)   { c.node = a[1]; }  ──► a ──► t.nodes    a callee, which names no field
```

| The object is | The slot |
|---|---|
| given to an `own` parameter, stored in a field, a slot, a payload or a tuple, thrown, shared, captured by a launch | left: the new owner releases it |
| only read, compared, lent | released |
| returned | released, unless a caller gives the result away: the frame that returns it keeps the owner |
| released by `drop t.nodes[i]` | released: the statement empties the slot |
| copied into an array that `self` puts back in the same field, as a growing buffer does | released |
| copied into a slot of another field of the same `self` | released: the field it goes to is listed by the first half, and both end together |
| copied into an array another object receives, even for the same field | left: two fields hold it |

The body of a collection moves elements between its own slots, and gives nothing away.

### What a listed field costs

One store or one departure that lists a field lists it for the whole program, because the destructor belongs to the type. Each files `Declined(SlotMayHaveAnotherOwner)` in the [decision journal](../../sema/analyses/decision-journal.md). A store that replaces the whole array releases nothing of the one it displaces.

Example: `self.b[0] = self.a[0]` lists `b`; `self.items[i] = make(v)` with a fresh `make` does not. `b`'s destructor then frees the buffer and abandons the objects, so `a` alone releases the shared one.

- The test errs toward a leak; a store through a local alias of the buffer names no field and is not seen.
- It is solved over the program as `synth_destructors` sees it (`ProgramCallees::solved_returns`, through `hir_analyses::memory`). It omits the taken-element refinement `drop_insertion` applies, which only adds verdicts, so the list can only over-name. `drop_insertion` refuses (`callee_returns_refinement_lost`) a refined solve that drops an early verdict.

**One decision for destructor and reclaim.** The shared-slot list and owned-`string` fields are decided once (`field_payloads.rs`) and stamped on `HirProgram::ownership_proofs` (`set_field_payloads`). The overwrite reclaim (`FieldPlan::build`) reads it through `owns_string_field` / `slots_may_be_shared`; before the stamp exists the doors answer safely (no owned string, every slot possibly shared).

**One table says how a field is released.** `FieldTeardowns` (`field_teardown.rs`) reads that decision and the type of the field. The destructor is written from it, and so is every release of the same field outside a destructor.

```text
 field_payloads ──stamps──► ownership_proofs ─┐
 type of the field ───────────────────────────┼─► FieldTeardowns ─► OwnedField
 classes with a destructor ───────────────────┘        │
        ┌──────────────────────┬───────────────────────┤
        ▼                      ▼                       ▼
 synthesised destructor   tail of a written   store that replaces the field,
                          `drop()`            constructor that throws
```

The destructor pass asks before it writes the destructors, a store asks after. Both see one set of classes, which `field_teardown_tests.rs` holds on a program where every shape depends on it.

## Stdlib generic collections

Each monomorphised `HashMap`, `HashSet` or `ArrayList` instance gets its own field-freeing destructor; the raw template (`type_params` non-empty) gets none.

- A `Shared<U>[]` backing field frees each live slot with `RefcountDec`. Each
  store into the collection takes its own count: `instantiate::element_ownership::insert_element_incs`
  inserts a `RefcountInc` on every public mutator, so grows and rehashes keep the
  count balanced.
- A `string[]` backing field frees each live slot with `FreeString`. The field is
  stamped element-owning at instantiation (`HirProgram::owned_string_array_fields`),
  which lets the shared classifier pass `StringElemOwnership::Owned`. A plain user
  `string[]` is never stamped, so its possibly aliased elements stay unfreed.

- A rehash or grow **moves** each slot (an `Index`-valued store) and frees the old buffer bare, so a moved element is never freed twice.
- A displaced element with no move-out (`HashMap.put` over an existing key, an insert into a `remove` tombstone) is released by `HirStmtKind::ReclaimSlot { place, cleanup }` before the overwriting store (`instantiate::element_reclaim::insert_reclaim_and_mark_moves`). Codegen (`axle_codegen_lowering::mem::reclaim_slot`) loads the slot, skips a null and dispatches on the same `ArrayElementCleanup` as the teardown walk.
- A fresh or tombstoned slot is null, so a plain insert is unaffected. The rewrite never runs in a rehash or grow helper.

Acquisition follows the same rewrite. A container takes its own reference to every
element it stores:

| Element | Stored as | Caller keeps |
|---|---|---|
| `Shared<U>` | acquired by the callee with a `RefcountInc`; not consumed | its own reference |
| `string`, owned class | a move; the parameter is stamped `ContainerMove::Consumes` | nothing; the ownership check rejects a later read (E0501) |

For a `string` the caller makes the move sound: `string_acquire` wraps the argument in `__string_clone` whenever its source survives.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Owned-class (`HeapOwned`) elements of a generic collection | refused with E0604 at instantiation (`hir_builder::stdlib_class::instantiate::bounds`). The `ArrayElementCleanup::DtorThenFree` disposition exists but no collection reaches it. A `Trait` element is supported: `slot_ownership::classify` stamps the move-in and the `TraitObject` release, and the instance destructor's field walk dispatches on the slot's tag. | Lifting the gate needs the element's store-side acquisition stamped, and the element fields stamped in `hir_passes::synth_destructors` for monomorphised instances, read by `field_cleanup::owned_field_cleanup`. |

## See also

- [`destructors.md`](destructors.md): index and the teardown mechanisms side by side.
- [`explicit-drop.md`](explicit-drop.md): the same release written by hand, and what it leaves empty.
- [`../tiers/element-cleanup-walk.md`](../tiers/element-cleanup-walk.md): the element walk and its dispositions.
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md): the destructor invoked at strong count zero.
