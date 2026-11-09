# Design — collections of owned elements

> **VIABLE — the `Shared<U>` half is in the tree; the owned half is not.**
> A generic stdlib collection (`ArrayList<T>`, `HashMap<K,V>`, `HashSet<T>`)
> holds `Shared<U>` elements soundly today: the per-instance element passes
> (`hir_builder/stdlib_class/instantiate/{element_ownership,element_reclaim}.rs`)
> inc each public-mutator element store and the synthesised destructor decs
> each live slot. A **by-value owned class** element is refused by `E0604`
> (`instantiate/bounds.rs::owned_element_in_carried_collection`), and `own U`
> move elements are unimplemented. This plan is the design for that
> remainder.

Scope: letting a carried-body generic collection hold elements that need
per-element **teardown** — a by-value class with a destructor or an owned
heap field, and the `own U` move surface over it.

## What is in place, and what the remainder rests on

- **Per-instance element passes.** `instantiate/method_clone.rs` runs, per
  instantiated method, `element_ownership::insert_element_incs` (the
  `RefcountInc` on a `Shared<U>` element store) and
  `element_reclaim::insert_reclaim_and_mark_moves` (a
  `HirStmtKind::ReclaimSlot` before an overwriting store, plus the
  `ContainerMove::Consumes` stamp on the source parameter), both under the
  public-mutator gate so a rehash / grow helper — where the displaced
  element is a *move*, not a drop — never reclaims.
- **The aliasing answer.** A move-in is sound only because the caller
  guarantees sole ownership, and `hir_passes::string_acquire` settles that
  upstream: at every call site whose parameter is stamped
  `ContainerMove::Consumes` it clones the argument when its source survives
  the call, leaving a dying temporary bare. Two earlier attempts died on this
  question; it is answered, and the owned-element work inherits the answer.
- **Per-slot cleanup classification.** `ArrayElementCleanup::classify`
  (`axle_hir/src/stmt/element_cleanup.rs`) already returns `DtorThenFree` for an owned
  class. The classification is not the gap.
- **Instance stamping precedent.** `element_ownership::owned_string_array_fields`
  stamps `(instance, field)` into `HirProgram::owned_string_array_fields`,
  which `synth_dtor` reads to classify the backing field
  `ArrayElementCleanup::FreeString`. An owned-class backing needs **no
  analogue**: `synth_dtor` classifies a `T[]` field from the field itself, with
  `objects: SlotOwnership::Owned` handed to `classify` unconditionally.

## The remaining gap

`instantiate/bounds.rs::element_needs_cleanup` rejects (E0604) any type
argument that peels to a class declaring a destructor or owning a heap field.
Behind that gate the teardown itself is complete — the store disposition
(`element_reclaim::store_disposition` → `Moved(Some(DtorThenFree))`) and the
retire path (`resolve_slot_releases`) both exist and both reach a store written
as a block's value expression, which is how `ArrayList.set` writes. What the
element's **life** still lacks, measured on a probe with E0604 lifted:

1. **No caller-side sole-ownership guarantee.** `hir_passes::string_acquire`
   detaches only a `string` argument, so an owned class arrives with whatever
   aliases its source still holds, and the reclaim-on-overwrite plus the
   free-at-drop would both apply. It is the precondition the disposition above
   already assumes.
2. **The backing is walked to its capacity, not to `len`.** The synthesised
   destructor releases every slot of the `T[]` backing, which spans the whole
   allocation; a collection's live elements are its `len`. Measured on
   `ArrayList<T>`: two elements added then `clear()`ed read **two** destructor
   runs, so the walk did not read `len`. `removeAt` is written around this —
   it reallocates so the tail slots are null — and `pop` is written against it
   and is wrong: it leaves a *stale* pointer in the vacated slot, which the
   teardown then releases a second time (masked today by (1)). A `drop()`
   written in the collection's own Axle body walks `0..len`.
3. **A reader hands out a slot the collection owns.** `get` returns the element
   without taking a count, so a caller's scope-exit release drops an object the
   collection still holds; today it reads as sound only because the caller
   emits no release for it at all. This is the move-only surface below.
4. **`clear` releases nothing.** `ArrayList::clear` is `self.len = 0;` and its
   comment says "Drop every element" — true for a value or a `Shared` element,
   false the moment the element is owned. It survives (2) only because the
   stale slots it leaves behind are what the capacity walk then collects.

There is **no** missing stamp, and the per-instance `DtorThenFree` is **not**
frozen to `None`: the instance's destructor is synthesised per instance from its
concrete fields, and an instance whose element is `Shared<U>` already emits the
per-slot walk. Measured, not deduced: `--emit=llvm` on an `ArrayList<Shared<Node>>`
instance shows the synthesised `__dtor` (inlined) reading the length from the
header, looping `i < len`, loading each slot, skipping null, decrementing the
refcount, then freeing the buffer. The two earlier accounts of this — "frozen to
`None`" in `bounds.rs` and "no backing stamp" here — were both wrong.

Also the operations that **move** an element are already right and must stay so:
`__growTo` and `removeAt` free the displaced buffer with no per-slot walk,
because the elements moved into the new one. That is what `realloc_idiom` folds
and what the emitted IR shows, and it is why the carried bodies' `None` is the
correct answer there rather than a freeze to be undone.

The ledger tracks this as open work in
[`.claude/roadmap/refactor.md`](../../../roadmap/refactor.md) §81 ("Collections qui
possèdent un élément de classe : la machinerie de reclaim se ferme d'un bloc"),
which also records that it closes together with the rehash-before-grow
residual: they share the `drop_insertion::field_store` / `synth_dtor` / codegen
`array_free` machinery.

## Ownership contract — the decision

Two models for an element the collection must tear down.

| | `own U` (move, exclusive) | `Shared<U>` (co-own, refcounted) |
|---|---|---|
| `add` | takes `own U`; collection becomes sole owner | **shipped** |
| `get` | can only return a **borrow** into storage — needs a collection-tied lifetime Axle does not have → **unsound / unsupported** | **shipped** (returns a new co-owner) |
| `removeAt` / `remove` | returns `own U` (moves out) — sound | **shipped** |
| drop | dtor + free per live slot | **shipped** (`RefcountDec` per live slot) |
| `contains` / `indexOf` | needs a borrow to peek — same escape problem as `get` | **shipped** |

The decisive asymmetry is **`get`**: with `own`, peeking must return a borrow
that outlives the call only as long as the collection holds the element, and
Axle has no lifetime-parameterised borrow. Therefore the `own U` surface is
**move-only** — `add(own)`, `removeAt → own`, consuming iteration, **no
borrowing `get`**. A peeking accessor waits on borrow-lifetime work and is
out of scope here.

A by-value owned class element that is *not* spelled `own` (today's E0604
shape) is the same teardown problem without the move surface: the collection
owns each live slot and frees it at drop. It is the first half to land,
because it needs no new spelling.

## Implementation steps (each green-able)

1. **The backing's `len` walk.** Move the collection's teardown into its own
   Axle `drop()`, walking `self.len` slots through `releaseSlot` (the retire
   path already resolves the per-slot disposition per instance) and leaving the
   buffer's own release to the field teardown. This is what makes `pop` sound
   rather than accidentally double-releasing, and it is the precondition for
   `clear` meaning what its comment says.
2. **Caller-side sole ownership for an owned class.** `string_acquire`
   today detaches only a `string`; an owned class has no clone, so the
   guarantee has to be the *shape* of the argument — a fresh rvalue or a
   binding read once and never rewritten is handed over bare, anything else is
   refused rather than silently aliased. Mirrors `dying_string_locals`,
   widened to owned types.
3. **Close the read surface.** `get` / `getOrDefault` / `getUnchecked` cannot
   hand an owned element out without a lifetime-parameterised borrow; refuse
   them for an owned element (E0604's diagnostic names `removeAt`, which
   transfers). `pop` / `removeAt` / `replace` already read the element out of
   the slot — their receiver-side transfer is the half step 2's shape rule does
   not cover, since the value leaves through a `return`.
4. **Lift E0604.** Narrow `element_needs_cleanup` to whatever 1–3 do not
   cover, and add `compile_pass` samples in the **run** corpus covering
   add / removeAt / overwrite / iterate / drop of an owned-class element,
   beside the existing `Shared` crossings
   (`tests/samples/compile_pass/collections/arraylist_shared_many_grows_sum.axle`,
   `hashmap_shared_rehash_probe_every_key.axle`). The compile-and-run corpus
   is the anti-double-free tripwire: a regression reads as exit `None` /
   SIGSEGV, not as a failed assertion.
5. **`own U` move surface.** `add(own)`, `removeAt → own`, consuming
   iteration; no borrowing `get`. Only after 1–4 are green, since it adds a
   spelling over a teardown that must already be correct.
6. **Docs.** Update `.claude/docs/stdlib/collections.md` (the "by-value owned
   / heap class elements are rejected" paragraph),
   `.claude/docs/memory/runtime/destructors.md`, and
   `.claude/docs/sema/lowering/stdlib-generic-monomorphisation.md` (the
   "Still gated (E0604)" paragraph) in the same commit as the behaviour
   (CONV-035). `.claude/docs/north-star.md`'s owned/`Shared`-element row and
   the `carried_body` doc comment on `HirFunction`
   (`axle_hir/src/program/model/function.rs`) both still describe the pre-`Shared`
   state and move with it.

## Risks

- **Double-free** is the dominant hazard, and it changes shape from the
  `Shared` case: there the inc and the dec were two halves of one pairing;
  here the reclaim-on-overwrite, the capacity walk and the caller's own
  release must cover **exactly** the live slot set, once each. The caller-side
  sole-ownership rule (step 2) is what makes an alias double-free
  non-representable, and it is what demands a drop-counter validation on a
  clean tree rather than a sample-level check.
- **Carried-body re-processing**: never un-skip the full `drop_insertion` /
  `refcount_balance` for a carried body — only the targeted per-instance
  element passes run. They would re-process the rest of the body and desync
  the statements the stdlib build already froze.
- **Grow / rehash helpers**: the displaced element there is a move, not a
  drop. The public-mutator gate is what keeps the reclaim out of them, and the
  widened disposition must keep that distinction.

## Files

- Sema: `hir_builder/stdlib_class/instantiate/element_ownership.rs` (the store
  inc and the return inc), `.../element_reclaim.rs` (`store_disposition` and the
  slot-retire resolution), `.../slot_ownership.rs` (the classification),
  `.../bounds.rs` (`element_needs_cleanup` / E0604), `.../method_clone.rs` (the
  per-method invocation point), `hir_passes/memory/string_acquire/container.rs` (the
  call-site discipline — the half still `string`-only).
- Stdlib: `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (and its
  `hashmap.axle` / `hashset.axle` siblings) — `clear`, `pop`.
- HIR: `ArrayElementCleanup::classify`, `HirStmtKind::ReclaimSlot`,
  `HirStmtKind::FreeArray`, `ContainerMove`, and
  `visitor::HirStmtRewrite::rewrite_block_result` (the store a collection writes
  as its block's value).
- Codegen: the `FreeArray` per-slot loop and `array_free`.
- Docs: as listed in step 6.
