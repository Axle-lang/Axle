# `drop_insertion`: element reclaim

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question: when
a store overwrites an element of an array whose slots own objects, which object is
released mid-scope, and when is the displaced object left to leak. The field and
local reclaims are on [`reclaim.md`](reclaim.md).

## Element reclaim

A store into an element of an owned-object array ends one object's lifetime in
the slot and begins the next. `walk/element_store.rs` prepends a `ReclaimSlot`
before the store — the same statement the collection mutators use — so the
displaced object is released through the `ArrayElementCleanup` shape the
teardown walk would use.

What makes a buffer whose slots owe that walk is a fact about the **binding**,
and it is asked wherever the binding receives its value:

- an initialiser that allocates here, comes from a callee proven to hand back a
  fresh array whose slots nobody else owns, or is the block an array literal
  lowers to (`{ let t = new P[…]; t[0] = new P(); t }`, where the temp owes no
  release of its own);
- a binding that **declares no value** and is filled by a store —
  `let mut all : ProcInfo[]; all = list();`. `elements/deferred_buffer.rs`
  reads the stores, accepts the binding only when every one of them clears the
  same test, and `elem_disqualifier` treats that store as the acquisition
  rather than as a rebinding of storage it never examined. Without it, every
  per-refresh snapshot kept the objects of the array it was handed.

The evidence is stricter than the teardown walk's, because the release runs
**mid-scope**. `elements/elem_ownership.rs` answers at scope exit, when every read
of a slot has already happened and an alias parked in a local is harmless. A
release at the store would leave anything that still names the object dangling,
so `elements/element_reclaim.rs` admits a buffer only when its slots are
**written, never read**:

- `arr.length`;
- a scalar field of a slot's object (`arr[i].v`);
- a write of one of its fields through the slot (`arr[i].v = …`);
- a statement-position `arr[i] = <fresh unique owner>`;
- for a field, a whole-field store of a fresh, slot-owning buffer (`new T[n]`,
  or a literal every element of which is fresh).

One read is admitted: `let k = arr[i]` bound to a local that cannot escape the
frame (`ReadPolicy::NonEscapingBinding`). The binding is a borrow that dies with
the call, so it does not alias past a store in another function. Its live range
is kept honest on two sides:

- a body that reads through the binding **and** stores into the same place
  refuses it (`reject_read_then_written`);
- code that runs while the binding is still live — a call, a construction, a
  release, a task-runtime entry (`NodeEffect`) — refuses the place
  (`elements/binding_life.rs`), because it can store into the slot and release
  the object the binding still names. A binding whose last use is an argument of
  that very call is dead afterwards, so `let c = self.kid[0]; return c.measure();`
  still reclaims.

A displaced **buffer** keeps the strict rule (`ReadPolicy::Strict`): any read
refuses it.

Every other appearance refuses the place: an element read outside such a binding,
an element passed or returned, a field that names storage (a borrowed view), or
an element store whose value may be an alias. A refused place keeps the teardown
walk and leaks what a store overwrites — never a second release.

"Aliasing" is asked in one place. `program/callee_returns.rs` answers what a call
hands the caller, and a store, a return path and the ledger's acquisition all
read it there:

- a `Function` / `Method` target resolves to one body and takes that body's
  verdict;
- a `TraitMethod` target names none — the receiver's run-time `__type_id` picks the
  body — so its verdict is the **weakest among every row of
  `HirProgram::trait_dispatch_rows`** for that trait, plus the coercion boxes
  recorded in `trait_box_rows`. One implementer that hands back storage it still
  owns (`return self.kept[0]`) makes the whole trait call unproven; a trait with
  no row, or a row missing the slot, is unproven too, because a call whose
  implementer set is not fully known must not read as a vacuous proof. The rows
  are re-derived (`axle_hir_facts::call::trait_rows::TraitRows`) rather than read off the
  program, because this pass runs before the analysis that fills that field.

The same proof answers two element kinds whose teardown is not a storage
release, because an overwrite still owes the slot something:

- a `Shared<U>[]` / `Weak<U>[]` slot — the displaced value's count is
  decremented (`RefcountDec` / `WeakDec`) through the same `ReclaimSlot` the
  collection mutators use. This is a local array's shape; the field candidate
  set names only object slots;
- a heap class with no `drop()` — the displaced object is freed even though
  there is no destructor to run, in a local array and in a `T[]` field.

`element_reclaim` states that rule once and computes two sets from it:
`LocalElementOwners` refines a body's `sole_object_owners`, and
`FieldElementOwners` proves a standalone class's `T[]` field once for the whole
program (an element read in any body refuses it). Both are frozen before the
first body is rewritten.

The store's value is first materialised into a pass temporary, so every raising
evaluation (`new Big()`) runs **before** the release: a constructor throw then
unwinds with the slot still owning what it holds. The `ReclaimSlot` that follows
null-skips the slot, and the store itself is a pointer write and cannot raise.
`ReclaimSlot` re-evaluates the index, so the index must be a literal, a local or
a parameter; an effectful index is refused.

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| An element store into a buffer `element_reclaim` refuses (an element read or alias anywhere, a non-fresh value, an effectful index) | The displaced object leaks until teardown; nothing is freed twice | the `elements/element_reclaim.rs` rows |

## See also

- [`reclaim.md`](reclaim.md): the field and local reclaims, the other two stores that release what they displace.
- [`unwind.md`](unwind.md): the unwind edge of the `ReclaimSlot`'s own raising evaluation.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
