# Destructors, `defer`, RAII: index

**What.** The mechanisms that run cleanup code at a known point, with no GC: a class's
destructor, which runs when its object is torn down; `defer`, a statement that runs
at the exit of its block; `drop`, a release written by hand; and the releases an
exception owes when it leaves a frame. Together they tie every heap allocation and
every resource to an owner whose life has a known end.

**Why.** A GC would pause at unpredictable points, and a program that holds a file,
a socket or a lock needs its release at a known point. The compiler therefore
inserts every release on each exit edge of the scope that owns it.

**How to read it.** This page is a router: find the question under [Pages](#pages) or [Who releases what](#who-releases-what-automatically).

Sema decides which binding owes a release and of what kind, and `drop_insertion` places the release statements. Codegen transcribes them and runs the few exit-path steps with no HIR form; it never re-derives which release a value owes.

```text
 synth_destructors ─► class `__dtor`          (what a teardown releases)
 drop_insertion    ─► release statements      (when a scope releases)
                              │
                              ▼
 codegen: alloc/free, scope exit ─► runtime calls (free, refcount, arena rewind)
```

## In the code

| Step | Path (under `crates/`) |
|---|---|
| Destructor synthesis | `2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/` |
| Release placement | `2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` |
| Emission | `3-codegen/axle_codegen_lowering/src/alloc/` (`free.rs`, `dtor.rs`, `array_free.rs`) |

## Pages

| Page | Answers |
|---|---|
| [`synthesised-destructors.md`](synthesised-destructors.md) | what a class's `__dtor` releases, in which order, and how each field's release is chosen; the element teardown of stdlib collections |
| [`explicit-drop.md`](explicit-drop.md) | what `drop x;` accepts and refuses, what it leaves empty, and how aliases of a released place are found |
| [`defer.md`](defer.md) | how `defer` and try-with-resources are scheduled against the block's own releases |
| [`exit-chain.md`](exit-chain.md) | the order of the cleanup steps at each clean exit, the scratch freed under a returned value, and what the arena rewind drains |
| [`unwind-floor.md`](unwind-floor.md) | what an exception releases when a `try` of the same function catches it |
| [`propagated-exception.md`](propagated-exception.md) | what an exception leaving the frame owes, the edge that releases it, and what a `finally` holds back |
| [`task-and-thread-results.md`](task-and-thread-results.md) | which values a `spawn`, a `Thread` entry or an `await` hands over, and who releases them |

## Who releases what, automatically

Each row is a binding or a field and the release it owes at its scope exit or teardown.
Sema chooses the statement; the page named in the last column explains the choice.

| Owned value | Release emitted | Page |
|---|---|---|
| `Shared<T>` binding | `RefcountDec`; on count zero, the destructor and `axle_shared_free` | [`exit-chain.md`](exit-chain.md) |
| owned object (`HeapOwned`) | `DropOwnedObject`: the destructor of the [object's own class](synthesised-destructors.md#an-owner-typed-by-a-base), then `free` at the raw pointer, under a null guard when the binding is nullable | [`synthesised-destructors.md`](synthesised-destructors.md) |
| dynamic `T[]` | `FreeArray` or `DropArray`, with the element walk when the elements own something | [`../tiers/element-cleanup-walk.md`](../tiers/element-cleanup-walk.md) |
| stack object of a class with `drop()` | `StackDtor`: a direct call to the destructor at frame pop, no `free` (the frame reclaims the storage) | [`synthesised-destructors.md`](synthesised-destructors.md) |
| struct local whose fields hold storage | `StackDtor` over the local's **address**: the fields' storage is released, the value itself dies with the frame | [`../ownership/aggregates.md`](../ownership/aggregates.md#who-releases-the-value) |
| `T[]` of such structs | `FreeArray` with `ValueDtor`: the destructor on each slot's address, then the buffer | [`../ownership/aggregates.md`](../ownership/aggregates.md#an-array-of-structs) |
| `T[N]` laid out in the frame, whose slots hold objects, handles, buffers, such structs, or rows of them | one `ReclaimSlot` per slot, those of a row in its place | [`elements.md`](../../sema/transforms/drop-insertion/elements.md#an-array-laid-out-in-the-frame) |
| struct taken by an `own` parameter and not handed on | `StackDtor` on the parameter's entry binding, at every exit | [`../ownership/aggregates.md`](../ownership/aggregates.md#who-releases-the-value) |
| `string` binding | `StringFree`; a reassigned accumulator frees each superseded value | [`exit-chain.md`](exit-chain.md) |
| enum local with an owning payload | `DropEnumPayload`: the tag selects the variant's payload release | [`../../codegen/lowering/memory/lifecycle.md`](../../codegen/lowering/memory/lifecycle.md) |
| enum field with an owning payload, no second holder | a bound copy then `DropEnumPayload` in the holder's destructor, and on each store that displaces a value | [`synthesised-destructors.md`](synthesised-destructors.md#an-enum-field) |
| arena object with a finalizer | registered at allocation, run by the rewind, LIFO | [`exit-chain.md`](exit-chain.md) |
| thread entry result | released on the worker by the launch thunk | [`task-and-thread-results.md`](task-and-thread-results.md) |

## Where a release can differ from the scope exit

| Moment | What runs instead of, or before, the scope exit | Page |
|---|---|---|
| `drop x;` | the same release the scope exit would take, at the statement, plus a clear of the place | [`explicit-drop.md`](explicit-drop.md) |
| `defer` | the deferred body, interleaved with the scope's releases in reverse registration order | [`defer.md`](defer.md) |
| a `return` whose value reads a local | the value is hoisted before the releases, or the local is kept | [`exit-chain.md`](exit-chain.md) |
| an exception caught in the same function | only what the `try` body declared is released | [`unwind-floor.md`](unwind-floor.md) |
| an exception leaving the function | the releases owed at the raising site, after any `finally` | [`propagated-exception.md`](propagated-exception.md) |

## Invariants that hold across the pages

- Every release statement is decided by sema and read by codegen (CONV-001).
- A release is emitted once. A path that already released a value leaves the value
  either cleared (a field or a slot) or outside the list of releases the other path
  runs.
- A release that cannot be decided is left out and reported as a leak, never guessed
  into a free. The leak is the safe direction.
- The order of releases is one list per frame: deferred bodies and scope releases
  interleave by registration order, and codegen's steps follow the fixed order in
  [`exit-chain.md`](exit-chain.md).

## See also

- [`allocator-routing.md`](allocator-routing.md): `lower_alloc` and the constructor call inside it.
- [`block-cache.md`](block-cache.md): the thread-local recycler that freed `Shared<T>` blocks and string buffers return to.
- [`abi-attributes.md`](abi-attributes.md): the parameter attributes sema stamps on each pointer argument.
- [`../tiers/arena.md`](../tiers/arena.md): the finalizer list and the rewind.
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md): the destructor invoked at strong count zero.
- [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md): the catch dispatch and the `finally` lowering.
- [`../../codegen/lowering/scope-exit.md`](../../codegen/lowering/scope-exit.md): the codegen side of the clean exit.
