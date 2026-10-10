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
  guarantees sole ownership, and `hir_passes::container_acquire` settles that
  upstream: at every call site whose parameter is stamped
  `ContainerMove::Consumes` it clones the argument when its source survives
  the call, leaving a dying temporary bare. Two earlier attempts died on this
  question; it is answered, and the owned-element work inherits the answer.
- **Per-slot cleanup classification.** `ArrayElementCleanup::classify`
  (`axle_hir/src/stmt/mod.rs`) already returns `DtorThenFree` for an owned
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
Behind that gate, **one** thing about the teardown is missing, and one about the
rest of the element's life:

1. **No store disposition.** `element_reclaim::store_disposition` classes an
   owned-class store as consume-only **without** a reclaim — deliberately: a
   plain class has no destructor to run on the displaced slot, and an
   unpaired `free` would corrupt. Closing this means the reclaim becomes real
   and the double-free of an alias must be non-representable.
2. **`clear` releases nothing.** `ArrayList::clear` is `self.len = 0;` and its
   comment says "Drop every element" — true for a value or a `Shared` element,
   false the moment the element is owned. The body must walk `0..len` and
   release each live slot; the same question stands for `HashSet::clear` and
   `HashMap::clear`.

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
[`.claude/roadmap/refactor.md`](../../roadmap/refactor.md) §81 ("Collections qui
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

1. **Owned-class backing stamp.** Add the counterpart to
   `owned_string_array_fields`: at instantiation, record `(instance, field)`
   for a template `TypeParam(i)[]` field whose concrete argument is a class
   that declares a destructor or owns a heap field. Keyed on the *template*
   field being a type parameter, never a literal class array — the same
   blast-radius bound the string stamp uses.
2. **`synth_dtor` consumption.** Read the new stamp and classify the backing
   field `ArrayElementCleanup::DtorThenFree` (or a plain per-slot free for a
   class with no destructor but an owned heap field). The per-slot loop is
   already what codegen emits for `FreeArray`; this is a discriminator
   upgrade on an existing statement, not a structural insert.
3. **Store disposition.** Extend `element_reclaim::store_disposition` to
   reclaim an owned-class displaced slot, paired with the
   `ContainerMove::Consumes` stamp `container_acquire` already honours at the
   call site. The inc-on-store half has no analogue here — a move transfers,
   it does not acquire — so the pairing to keep exact is
   *reclaim-on-overwrite* ↔ *free-at-drop*, over the same slot set.
4. **Lift E0604.** Narrow `element_needs_cleanup` to whatever step 3 does not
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
   (`axle_hir/src/program/function.rs`) both still describe the pre-`Shared`
   state and move with it.

## Risks

- **Double-free** is the dominant hazard, and it changes shape from the
  `Shared` case: there the inc and the dec were two halves of one pairing;
  here the reclaim-on-overwrite and the free-at-drop must cover **exactly**
  the live slot set, once each. Removing the public-mutator instance gate
  (step 3) is what makes an alias double-free non-representable, and it is
  what demands a drop-counter validation on a clean tree rather than a
  sample-level check.
- **Carried-body re-processing**: never un-skip the full `drop_insertion` /
  `refcount_balance` for a carried body — only the targeted per-instance
  element passes run. They would re-process the rest of the body and desync
  the statements the stdlib build already froze.
- **Grow / rehash helpers**: the displaced element there is a move, not a
  drop. The public-mutator gate is what keeps the reclaim out of them; step 3
  must keep that distinction when it widens the disposition.

## Files

- Sema: `hir_builder/stdlib_class/instantiate/element_ownership.rs` (the new
  stamp), `.../element_reclaim.rs` (`store_disposition`),
  `.../bounds.rs` (`element_needs_cleanup` / E0604),
  `.../method_clone.rs` (the per-method invocation point),
  `.../mod.rs` (where the instance stamps are published),
  `hir_passes/memory/container_acquire.rs` (call-site clone, already in place).
- HIR: `HirProgram` (the owned-class backing stamp, beside
  `owned_string_array_fields`), `ArrayElementCleanup::classify`,
  `HirStmtKind::ReclaimSlot`, `ContainerMove`.
- Codegen: the `FreeArray` per-slot loop and `array_free`.
- Docs: as listed in step 6.
