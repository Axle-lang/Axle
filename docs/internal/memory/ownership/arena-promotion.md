# Arena promotion

**What.** The last escape step: a heap allocation that leaves its block but not its frame becomes an arena bump, which the function's rewind reclaims in bulk.

**Why.** A bump is a pointer increment; a heap allocation costs a `malloc` and a `free` per object. A value the frame still reaches at exit stays on the heap, because the rewind would recycle it under a live reference.

**How to read it.** `ArenaPromoter` keeps on the heap what it cannot prove safe and rewrites the rest to `ArenaAlloc`. The tier itself (chunks, marks, finalizers) is [`../tiers/arena.md`](../tiers/arena.md).

## In the code

| Step or question | File | Entry point |
|---|---|---|
| Driver, runs after the stack rewrite | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/mod.rs` | `promote_arena_allocations` |
| The verdict per allocation | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/promote.rs` | `ArenaPromoter::promote` |
| Which allocations leave the frame | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/frame_escape/` | `collect_frame_escape`, `FrameWalker` |
| Which container children join the arena | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/owned_arena.rs` | `ArenaChildHosts` |

## When arena promotion runs

It is the end of the `escape_promote` row (`promote_stack_allocations`, in `hir_passes/transforms_schedule/pre_check.rs`):

```text
 escape_analyse  (stamp_escapes: does each allocation outlive its scope?)
        │
        ▼
 escape_promote
   1. heap ──► stack    StackPromoter                  (escape-analysis.md)
   2. owned children of non-escaping containers        owned_stack
   3. heap ──► arena    promote_arena_allocations      (this page)
```

It visits every body `HirFunction::is_rewritable_body` accepts: not native, not a machine, not a carried body, and reachable. A body with no arena-eligible allocation yields nothing.

## The verdict for one `HeapAlloc`

The checks run in this order; the first that matches decides.

```text
 HeapAlloc (not already promoted to the stack)
   │
   ├─ in the frame-escaped set ? ───────────── yes ─► stays heap   (read after the rewind)
   ├─ escape = SharesAHeapSlot ? ───────────── yes ─► stays heap   (the place may also hold
   │                                                                an object made elsewhere)
   ├─ a stdlib handle class ? ──────────────── yes ─► stays heap   (an i64 registry handle)
   ├─ teardown of the class:
   │     Trivial ─────────────────────────────────► ArenaAlloc, no finalizer
   │     FieldRelease, site hosts its children ───► ArenaAlloc, no finalizer
   │     FieldRelease / UserEffecting ──┬─ dtor named ──► ArenaAlloc, finalizer registered
   │                                    └─ none named ──► stays heap
```

So **a destructor does not refuse promotion**: the arena site registers it and the rewind drains it ([what the finalizer does](../tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk)). A user `drop()` therefore runs at the rewind of the scope that owns the site, newest first.

Each verdict is journalled (`--emit=decisions`, pass `escape_promote`, subject *allocation tier*) with its blocker: `EscapesFrame`, `SharesAHeapSlot`, `HandleClassHasNoStorage`, `TeardownHasNoDestructor`.

The rewrite moves the storage only: `unwind`, `ctor_fid` and `ctor` carry over, so a spliced constructor is not invoked again.

## What makes a value leave the frame

`FrameWalker` (`collect_frame_escape`) decides which allocations stay heap-resident.

### A constructor argument follows the constructor

In `new Foo(new Bar())`, a constructor that only borrows its parameter does not make the `Bar` escape. `place_ctor_arg` (`frame_escape/walker.rs`) asks `OwnershipFacts::allocation_ctor_args` (`axle_sema_facts::ownership::retention`).

| The argument | Result |
|---|---|
| retained (an `own` parameter stored in a field) | marked frame-escaping |
| anything else | tied to its container: it escapes when the container does |

A retained argument escapes with **everything it carries**. An enum value, a struct, a tuple or an array literal built at the call holds its parts (`HirExpr::literal_contents`), and the walk descends into them, through a call that hands one of them back and through a read of one.

```axle
new Other(Slot::Full(new Node(..)))                          // Node stays on the heap
new Holder(Pair { s: Slot::Full(new Node(..)), k: 2 })       // so does this one
new Holder(first([new Node(..), new Node(..)]))              // and both of these
new Holder(own [new Node(..), new Node(..)][0])              // and these
```

Tied to the container instead, the `Node` would join the arena beside a stack-promoted object, and the destructor would hand an arena block to `libc::free`. The stack walk (`mark_reaching_allocs`) takes the operands of a struct and an enum along too, and puts the elements of a tuple or an array literal on the heap wherever it meets one.

### A store into a field or an element

A store `recv.field = value` normally ties the value's fate to the receiver's (a fixpoint). Two cases differ:

| Store | Result | Why |
|---|---|---|
| a `HeapOwned<class>` value into a field (`is_heap_owned_object`) | force-marked frame-escaping (`mark_frame`) | the container's destructor `libc::free`s the field |
| an object into an element of an owned `T[]` | the same | `FreeArray` with `DtorThenFree` frees each live slot |

That is what bounds a per-field or per-slot `free` to heap blocks: an arena or stack object freed there would hand the allocator a pointer it never gave out (the same reasoning as `ShareOwned`).

Two kinds of children never reach the first arm:

- owned children of a **non-escaping** inlined container were already promoted to `StackAlloc` by the `owned_stack` step of [the escape analysis](escape-analysis.md);
- children of a container the `owned_arena` plan admitted are tied to its local (`add_local_dep`). That container registers no destructor, so nothing frees them and they escape exactly when it does.

A child that does reach the arm belongs to a container that escaped, was built by a call, or failed the gate, and stays on the heap.

## See also

- [`escape-analysis.md`](escape-analysis.md) — the collector and the stack promoter, which run before this step
- [`../tiers/arena.md`](../tiers/arena.md) — the arena tier: chunks, marks, rewind, scratch buffers (`new T[n]` of plain values reaches the arena by allocation routing, not by this pass)
- [`call-retention.md`](call-retention.md) — what a callee keeps of an argument
