# Arena promotion

**What.** The third escape step: a heap allocation that escapes its block but not its frame becomes an arena bump, which the function's exit reset reclaims in bulk.

**Why.** A bump is a pointer increment, where a heap allocation costs a `malloc` and a `free` for each object. A value the frame still reaches at exit must stay on the heap, because the rewind would recycle it under a live reference.

**How.** `ArenaPromoter` (`hir_passes/memory/escape/arena/promote.rs`) keeps on the heap the shapes it cannot prove safe and rewrites the rest to `ArenaAlloc`. A mark is taken in the entry block and rewound on every exit and unwind edge. A class with a non-trivial teardown registers a finalizer that the rewind drains.

`hir_passes/memory/escape/arena/{mod, promote}.rs` and `arena/frame_escape/` —
a third sub-pass runs after the heap → stack rewrite. It promotes the
`HeapAlloc`s the stack pass declined — a value that escapes its block but
stays confined to the frame — to `ArenaAlloc` (bulk-reclaimed by the
function's exit reset). It walks every non-machine, non-native, non-carried
body (`arena/mod.rs`); a body with no arena-eligible allocation simply
yields nothing.

`ArenaPromoter` (`arena/promote.rs`) keeps three shapes on the
heap and takes the rest, in this order:

```
HeapAlloc(node_id, ty), not already frame-escaped by the fixpoint of `seal.rs`
        │
   node_id in the frame-escaped set?         ── yes ──▶ stay HeapAlloc
        │ no                                             (caller may read
        ▼                                                 after the reset)
   ty is a stdlib handle class?               ── yes ──▶ stay HeapAlloc
        │ no                                             (value is an i64
        ▼                                                 registry handle,
   teardowns.finalization_of(ty):                         not a real struct)
     Trivial            → finalizer = None
     FieldRelease on the  → finalizer = None  (its children share its tier)
     binding of a planned
     container
     FieldRelease /      → teardown.get(ty).dtor:
     UserEffecting          Some(f) → finalizer = Some(f)
                             None   → stay HeapAlloc  (the fact calls the
                                       class non-trivial but names no
                                       destructor — an internal disagreement,
                                       so nothing would run the release)
        │
        ▼
   HeapAlloc → ArenaAlloc { finalizer, .. }
```

So the promoter does **not** refuse every class with a destructor: a
`FieldRelease` or `UserEffecting` class is promoted with a registered
finalizer — see
[`../tiers/arena.md`](../tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk)
for what the finalizer registration and the rewind-time drain do.
Only a class whose non-trivial verdict names no destructor function, a
frame-escaping allocation, or a stdlib handle class stays on the heap.

Constructor arguments follow the constructor's own ownership. A
`new Foo(new Bar())` whose `Foo` constructor takes its parameter by
`borrow` / `mut` does not make the `Bar` escape: `place_ctor_arg`
(`arena/frame_escape/walker.rs`) asks `OwnershipFacts::allocation_ctor_args`
(`axle_sema_facts::ownership::retention`). A retained argument, an `own`
parameter the constructor stores in a field, is marked frame-escaping. Any
other argument is tied to its container instead.

A retained argument escapes with **everything it carries**. An enum value or a
struct literal built at the call stores its operands
(`HirExpr::aggregate_flow`, `AggregateFlow::Stores`), and the walk that collects
the allocations a value reaches descends into them. So
`new Other(Slot::Full(new Node(..)))` and
`new Holder(Pair { s: Slot::Full(new Node(..)), k: 2 })` keep the `Node` on the
heap, where the kept object's destructor frees it. Tied to the container
instead, the `Node` would join the arena beside a stack-promoted object, and
the destructor would hand an arena block to `libc::free`.

The stack walk (`mark_reaching_allocs`) reads the same door, so a struct
literal and an enum value that leave take their operands along in both passes.

`FrameWalker` (`arena/frame_escape/`) decides which allocations must stay
heap-resident (`collect_frame_escape`). A field/index store
`recv.field = value` normally ties `value`'s lifecycle to the receiver
alloc's escape status (the fixpoint). The **exception** is a
`HeapOwned<class>` object value (`is_heap_owned_object`): the container's
synthesised destructor reclaims that field with `libc::free`, and an arena
pointer cannot be individually freed — so such a value is force-marked
frame-escaping (`mark_frame`) and stays a real heap allocation (mirror of
the `ShareOwned` case). Two shapes do not reach this arm. The owned children
of a *non-escaping* inlined container were already promoted to `StackAlloc` by
the `owned_stack` step of [the escape analysis](escape-analysis.md). The children of a container the `owned_arena`
plan admitted are tied to its local with `add_local_dep` instead: that
container registers no destructor, so nothing frees them, and they escape
exactly when it does. A child that reaches the arm therefore belongs to a
container that escaped, was built by a call, or failed the gate, and correctly
stays heap.

An **element** store into an owned `T[]` takes the same tie. The array's
teardown walks its live slots and frees each one (`FreeArray` with a
`DtorThenFree` cleanup), so an object placed there is force-marked heap just as
a `HeapOwned` field value is. That is what bounds the per-slot free to heap
classes: a stack-promoted or arena-resident object would be freed by
`libc::free` through a pointer the allocator never handed out.

## See also

- [`escape-analysis.md`](escape-analysis.md): the collector and the stack promoter, which run before this step.
- [`../tiers/arena.md`](../tiers/arena.md): the arena tier itself, its chunks and its rewind.
- [`call-retention.md`](call-retention.md): what a callee keeps of an argument, which decides whether a value passed to a call may join the arena.
