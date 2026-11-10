# `drop_insertion`: the release ledger and the filing door

Part of [`drop_insertion`](../drop-insertion.md). This page answers two questions:
which release statements the pass can emit (the vocabulary), and how a storage
backing receives **one** release, with the withholdings that take a binding out of
that answer. The ledger named here is the kernel's `axle_sema_kernel::ownership::ReleaseLedger`,
the bookkeeping of one body's releases; it is not an open-work list.

## What it emits

Per-binding classification, producing cleanup statements at **every exit edge**
of each scope (fall-through, `Return`, `Throw`, `Break`, `Continue`) and at each
`defer` flush:

| Statement | Releases |
|---|---|
| `RefcountDec` (an expression) | a `Shared<T>` count |
| `Free` / `FreeArray` / `DropArray` | a buffer. Tier-aware: `libc::free` or `__axle_runtime_huge_free` |
| `StringFree` | an owned string |
| `MutexDestroy` | a mutex |
| `StackDtor` | a stack object's destructor |
| `DropOwnedObject` | an owned heap object: dtor, then `libc::free`, with the `try_unwrap` recovery |
| `DropTraitObject` | a `dyn Trait` value: a run-time dispatch on `__type_id` over the trait's implementers, each arm running the concrete class's dtor (when it has one) then the object's release |
| `ReclaimSlot` | the object an element store displaces, through the per-slot shape `ArrayElementCleanup` names; see [Element reclaim](elements.md) |
| `DropEnumPayload` | the payload of an enum local that owns one |
| `CloseStdlibHandle` | a stdlib handle, closed once at scope exit |
| `DropClosureEnv` | the heap environment of a closure |
| `WeakDec` (an expression) | a `Weak<T>` slot |
| `CancelFutureHandle` | an abandoned `Future<T>` handle; see [Off-ledger releases](off-ledger.md) |

## One backing, one release

Every single-owner cleanup is filed against the *storage*, not the binding that
names it. The filing lives in the kernel's `axle_sema_kernel::ownership::ReleaseLedger`.

- A re-bind (`let b = a`) and a field projection parked in a local
  (`let old = obj.buf`) each give one piece of storage a second name. A second
  filing against that storage is **refused** rather than created.
- Aliases of one backing collapse onto it (`ReleaseLedger::alias`), so the
  release is filed once for every name that reaches the storage.
- What a backing owes is a `ReleasePlan` (`drop_insertion/ledger/release.rs`), decided
  where the allocation is declared:

| `ReleasePlan` | Storage | Release |
|---|---|---|
| `Buffer` | a headerless heap array (`new T[n]`) | `DropArray`, at the tier and offset the allocation chose |
| `ClosureEnv` | a heap closure environment | `DropClosureEnv` |
| `StackDtor` | a stack-promoted class with a destructor | `StackDtor`; the frame reclaims the bytes |
| `ByType` | read off the binding's type in `emit_dec` | `FreeArray` (dynamic `T[]`), `WeakDec`, `CloseStdlibHandle`, `DropEnumPayload`, `DropOwnedObject`, `DropTraitObject` |
| `Container` | a field or element projection parked in a local | nothing in this scope; the container releases it |
| `BeforeFieldStore` | the value a field store displaces | released right before that store (see [Field reclaim](reclaim.md#field-reclaim)) |

The filing door is `Walker::file_release`. It returns nothing: it reads the claim
verdict itself (`ReleaseLedger::claim`) and registers the release only when the
claim is granted. The plan is recorded whatever the verdict, first writer winning,
because the consumer that performs another name's release needs the shape too.

A dynamic `T[]` local whose `new T[k]` initialiser the frame holds (the tier
`alloc_routing` stamps `StackAlloca`, asked through `allocates_in_frame`) files
**no** plan at all: the frame reclaims the slot, and the dispatcher free that
`ByType` would emit is a `free` of a stack address. "Never re-bound, only indexed
or measured" is `axle_hir_facts::ownership::index_only::IndexOnlyLocals`, the
answer the escape stamp that placed it there was given too.

### `dyn Trait` values

A trait-typed value is a bare object pointer: the class, and therefore the
destructor, is known only at run time. `program/owned_object.rs` classifies
`User(trait)` and `TraitObject` as an owned object through the program's trait
set, and `emit_dec` turns that into `DropTraitObject`; the same classifier
answers the `own`-parameter gate. Only a fresh allocation, a call proven to hand
its result over, or an `own` parameter's entry binding registers, so a `dyn`
read out of a field or an array is never released as a second owner. A local
`dyn Trait[]` takes the same dispatch as its per-slot cleanup when
`elements/elem_ownership.rs` proves every slot sole-owned, and a `dyn Trait[]`
**field** is walked by the class's synthesized destructor
(`synth_dtor/field_cleanup.rs`). A bare trait-typed field is still refused
(E0709).

A `dyn Trait` **local** is a reclaimable owned type, so a reassignment
(`c = new Big(2)`) releases the value it displaces before the store and scope
exit releases the last one. The type alone cannot answer it — `User(Cell)` is a
trait or a struct value — so `bindings/reclaimable_ty.rs` reads the program's
trait set; the release is the same `DropTraitObject` the scope exit emits. A
`TraitObject { .. }` local names its trait in the type and needs no table.

### Reassignment

`a = c` moves the one name it names. Every other name that reached `a`'s previous
backing keeps reaching it. For example, `b` still holds that buffer's address in
machine terms.

- The release does not travel with the name. It passes to a name that still reaches
  the old backing, and it is registered in *that* name's declaring block. If no
  such name exists, the backing is abandoned and leaks.
- Two refusals keep the successor from becoming a second release:
  - the reclaim before the store stands down when the release was handed on. Doing
    it anyway would free the buffer early, under a name that reads it below the store;
  - a release that the author writes by hand follows the **name**. The ledger finds
    it through its name-keyed index, not its per-backing one.

A strong `Shared<T>` target is outside all of this: it files no release, and its
scope entry releases the *final* value of the name, which a reassignment does not
change. The entry stays. What the store displaces is released by
`reclaim::shared_reclaim`, when the new value arrives with a count of its own (a fresh
allocation, a call, `null`) — `let old = p; p = v; dec(old);`, the same
snapshot-then-release shape a `string` accumulator uses. An aliasing store
(`p = q`) is already paired by `refcount_balance`; a right-hand side that may be
either (a conditional) is left alone and leaks rather than double-frees.

### A value-less declaration

`let a : T[];` has no initialiser, so no provenance question has an answer where
the declaration sits. `walk/first_store.rs` folds the value into the declaration
when the binding's first mention is a plain store in the same statement list. A
store inside a branch is not folded: `walk/decl.rs` starts the declaration at
null, and the store itself files the release
(`Walker::claim_store_release`) in the block that owns the binding. Every path
that exits before the store releases the null, which frees nothing; the path
that stored releases what it acquired.

### Origin

A backing carries an `Origin`. A claim on a backing that nobody vouched for is
refused rather than granted. The refusal is `Claim::Unproven`, and storage whose
provenance cannot be stated is left alone and leaks. An example is a value that a
call hands back as a field of its receiver: the body did not acquire it, so it may
not release it.

A body whose walk ends with storage it acquired and no producer released or
handed over is refused: `ledger/release_audit.rs::unreleased` returns the
internal error for that body. Storage nobody vouched for is not refused; it is
only reported, behind `AXLE_OWNERSHIP_AUDIT`.

## Withholdings

Six reasons a binding can fail to own what it names are recorded **before** the
walk. Each one carries its reason (`Withheld`, in `ledger/release/vocab.rs`):

1. **moved out**: passed as an `own` argument, stored into a longer-lived place,
   or spawned. The new holder releases it;
2. **released by hand**: a `drop local` the author wrote. A second release of the
   same handle would be a double free. The release itself is lowered by
   `bindings/explicit_free` through the scope exit's own chooser, and empties the
   field or slot it names (see [`destructors.md`](../../../memory/runtime/destructors.md#an-explicit-drop));
3. **consumed by a transition**: an `own ↔ Shared` transition
   (`share`, `unshare`) reclaims the operand in its own lowering;
4. **handle index escaped**: a stdlib handle whose registry index the body read out
   as a bare `i64` (`inp.rawHandle()`). That index has a holder that no name in the
   HIR reaches, so the scope releases nothing;
5. **caller owned**: a parameter whose convention is not `own`. Its owner is the
   caller, who releases it at the call site;
6. **displaced field value**: a value that a field store displaces and that
   `field_store` declines to release. The decline reason is recorded with it.

A producer whose discipline is exactly-*balanced* rather than exactly-*once* is kept
off the ledger. `HeapShared<T>` is the example: its aliases are balanced one-for-one
by `refcount_balance`. Its dec stays through a move and is dropped only by a genuine
consumption. That is why `HeapShared` is deliberately **off the ledger**.

## See also

- [`exits.md`](exits.md): which of these releases an exit emits, and in what order.
- [`reclaim.md`](reclaim.md): the reassignment and field-store releases built on the filing door.
- [`elements.md`](elements.md): the `ReclaimSlot` releases of element stores.
- [`off-ledger.md`](off-ledger.md): `CancelFutureHandle` and the `HeapShared` exception.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
