# Synthesised destructors

**What.** The destructor of a class: the function that releases the class's own
heap fields when an instance is torn down. A class with a `drop()` member
compiles that body; a class with owned fields and no `drop()` gets one
synthesised by sema.

**Why.** A field holding a `T[]`, a `Shared<U>` or a `HeapOwned<U>` owns an
allocation that no scope exit releases on its own. The destructor is the one
place that does, and it runs once per instance.

**How to read it.** Sema builds the destructor body as HIR (`hir_builder::synth_dtor`),
one cleanup statement per owned field. Codegen emits the body like any other
function. The release shape of each field is chosen by sema and read off the
statement; codegen never re-derives it.

Related: [`destructors.md`](destructors.md) (index), [`explicit-drop.md`](explicit-drop.md)
(the same releases spelled by hand).

## The two cases

| Class declares | Destructor | Per-field cleanup |
|---|---|---|
| `drop()` | the user body | **none** appended: the body owns its own class's fields |
| no `drop()`, owns heap fields | synthesised by `hir_builder::synth_dtor` | one statement per owned field |
| no `drop()`, owns no heap field, has an ancestor with a destructor | chain-only | none |
| no `drop()`, owns nothing, no ancestor destructor | none (`DtorOrigin::None`) | none |

An explicit `drop()` body that forgets a heap field leaks it: the synthesised
cleanup exists only for classes without an explicit destructor.

## The explicit `drop()` body

`ClassName::__dtor(self)` is the mangled name (`axle_hir::naming::dtor_of`).
`drop()` takes no parameters. The body is the user's; sema appends only the
base-destructor chain call as its tail, so an ancestor's `drop()` still runs.

A non-generic **stdlib** class that declares `drop()` (the `FILE*`-backed io
classes) reaches a user program as an extern destructor bound to the body compiled
into `stdlib.bc` (`HirClassExport::has_destructor`). `synth_dtor` sees the class as
having an explicit destructor and adds nothing, so an object holding one in a field
closes it at teardown.

## The synthesised body

Built by `hir_builder::synth_dtor` (`plan.rs::build_body`):

1. one cleanup per owned field, in **reverse declaration order** (LIFO, mirroring
   scope exit);
2. then the base-destructor chain call, when an ancestor has a destructor.

A subclass's layout is flattened (`class B : A` stores `[A's fields…, B's own…]`).
Each destructor releases its class's **own** fields only, then tail-invokes the
nearest ancestor destructor on the same object pointer (`StackDtor { class: base }`,
dtor-only, no free). Each inherited field is released by exactly one destructor of
the chain. Codegen invokes only the most-derived destructor per teardown site; the
chaining lives in the HIR bodies.

The body's `self` receiver is typed `HirType::heap_owned_class`, a pointer like every
method, so the `StackDtor` and refcount-drop call sites pass the object pointer.

The pass runs after `freeze()` (fresh `FunctionId`s, no index shift) and before any
check, because escape and arena promotion and the drop passes read the destructor
registry.

## Field release shapes

`hir_builder::synth_dtor::field_cleanup::owned_field_cleanup` maps each owned field
type to a `FieldCleanup`, and `field_cleanup_stmt_with_receiver` builds the statement.

| Field type | `FieldCleanup` | Emitted release | Null handling |
|---|---|---|---|
| `T[]` (dynamic) | `FreeArray(element cleanup)` | `HirStmtKind::FreeArray { ptr: self.field, element_cleanup }` | guarded on the buffer pointer |
| `Shared<U>` | `RefcountDec` | `RefcountDec` on the field | `PointerNullability::MaybeNull` |
| `Weak<U>` | `WeakDec` | `WeakDec` on the field | `PointerNullability::MaybeNull` |
| `HeapOwned<class>` | `DropObject(Some(class))` | `DropOwnedObject { class_id, ptr, nullable: true }`: the class destructor, then `free` | behind `ptr != null` |
| `HeapOwned<non-class>` | `DropObject(None)` | `Free` | null-safe `free` |
| `string` the object allocated | `FreeString` | `axle_string_free` | null-safe |
| a struct value with owning fields | `NestedValue(type)` | the type's destructor over the field's address | no allocation to free |
| `T | null` / `T[] | null` over an owned object | the payload, as above | the same release | skips a null |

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

### The `!nonnull` load

The load that feeds such a release must not carry `!nonnull`
(`hir_analyses::abi::load_abi_attrs`). A `!nonnull` load, once a redundancy pass
forwards the zero-init store into it, makes the path contradict itself, and LLVM
removes the function body. The pass that stamps load attributes therefore reads the
field as the raw slot it is.

## `T[]` fields and the shared-slot test

A `T[]` field of owned objects is walked only while nothing else can hold a slot's
object. `synth_dtor/shared_slots.rs` lists the fields that some element store fills
with a value that is not a unique owner: an allocation, a `null`, a clean temporary,
or an `own` parameter read once. Example: `self.b[0] = self.a[0]` lists `b`. Its
destructor frees the buffer and abandons the objects, so `a` alone releases the shared
one. Without the list, both destructors would release the same object.

The direction this test errs is a leak. A store through a local alias of the buffer
names no field and is not seen.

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
insert into a `remove` tombstone) is released by a `HirStmtKind::ReclaimSlot { place, cleanup }`
inserted before the overwriting store
(`instantiate::element_reclaim::insert_reclaim_and_mark_moves`). Codegen
(`hir_codegen::mem::reclaim_slot`) loads the slot, skips a null, and dispatches on the
same `ArrayElementCleanup` disposition the teardown walk uses. A fresh or tombstoned
slot is null, so a plain insert is unaffected. The rewrite never runs in a rehash or
grow helper.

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
| Owned-class (`HeapOwned`) elements of a generic collection | refused with E0604 at instantiation (`hir_builder::stdlib_class::instantiate::bounds`). The `ArrayElementCleanup::DtorThenFree` disposition exists but no collection reaches it. A `dyn Trait` element is supported: `slot_ownership::classify` stamps the move-in and the `TraitObject` release, and the instance destructor's field walk dispatches on the slot's tag. | Lifting the gate needs the element's store-side acquisition stamped, and the element fields stamped in `hir_builder::synth_dtor` for monomorphised instances, read by `field_cleanup::owned_field_cleanup`. |

## See also

- [`destructors.md`](destructors.md): index and the teardown mechanisms side by side.
- [`explicit-drop.md`](explicit-drop.md): the same release written by hand, and what it leaves empty.
- [`../tiers/dynamic-arrays.md`](../tiers/dynamic-arrays.md#element-cleanup-walk): the element walk and its dispositions.
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md): the destructor invoked at strong count zero.
