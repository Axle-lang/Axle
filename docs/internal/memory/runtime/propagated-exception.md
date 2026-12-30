# A propagated exception: the owed releases on the unwind edge

**What.** The releases an exception owes when it leaves a raising site: a call, a
constructor, an `await` or a launch that throws, and a `throw` statement. The exit
path that runs them is the unwind edge.

**Why.** A callee that throws leaves the caller's frame by a path that never
reaches the normal scope exit. Without a release on that path, every owned local
live at the call leaks, and a `Shared<T>` count stays raised. The release also must
not run twice: the normal path does not run on the edge it leaves.

**How to read it.** Sema snapshots the releases live at each raising site and stamps
them on the site's own unwind edge (`axle_sema_facts::cfg::unwind`). Codegen replays
the stamp on whichever edge it takes. The snapshot is taken by
`walker_ops::stamp_throwing_calls` from the `drop_insertion` walk.

Related: [`destructors.md`](destructors.md) (index), [`unwind-floor.md`](unwind-floor.md)
(what an exception releases when a `try` of the same frame catches it),
[`exit-chain.md`](exit-chain.md) (the normal exit).

## Which sites carry an edge

| Site | Sema stamp | Codegen lowerer | Releases on the edge |
|---|---|---|---|
| a throwing call | `CallEffect::site` | `exceptions/post_call_check.rs` | the owned locals live at the call |
| a constructor-invoking allocation (`HeapAlloc`, `StackAlloc`, `ArenaAlloc`, `SharedAlloc`) | the allocation node's `UnwindEdge` | `call_ctor` passes the node's edge | the locals live at `new C(…)` |
| `super(…)` in a derived constructor | `HirSuperCall::unwind` | `expr/super_call.rs` | the locals live at the call; what `super` was given is the base constructor's |
| an `await` or `await … timeout` | the `Await` / `AwaitTimeout` node's `UnwindEdge` | `concurrency/await_op.rs` | an owned local live across the await |
| a launch the platform refuses (`spawn`, `Thread::run`) | the `Spawn` node's `UnwindEdge` | `concurrency/launch/spawn.rs` | an owned local live across the launch |

`super(…)` is the one site that is a statement. `HirStmt::unwind_cleanups` reads its list, and a pass that rewrites releases asks it beside `cfg::unwind`. Three frames release in turn:

```text
 new Derived(…) ─► Derived ─► super(…) ─► Base throws
                                            │
   Base         its locals, the fields it wrote
   Derived      stops at super(…): its locals, the fields it wrote
   the caller   the block, then its own locals
```

The edge rides the node, so it survives a clone that a node-id-keyed table would not.
The `Thread::create` door raises nothing, so its edge is never taken.

## The block a raising constructor abandons

A heap or shared allocation takes its block **before** the constructor runs, so when
the constructor raises no local names the block and no stamped release can reach it.
The `HeapAlloc` site (and a bare `Foo(args)` construction, which always heap-allocates)
frees it on the constructor's unwind arm, before the replayed locals, with the same
`free` the scope exit of a raw heap block uses; a `SharedAlloc` site returns its
refcounted block through the release a last strong drop calls, without a destructor or
a count change. Both go through one door, `AbandonedBlock::release`
(`crates/3-codegen/axle_codegen_lowering/src/alloc/abandoned.rs`), whose owner is the allocation's tier. The arm is private to
the site: the address is a value of that site, so it is never shared with a twin of
the same cleanup set.

The constructor's **arguments** open no such window: the allocation evaluates them
before it obtains the block, so an argument that raises finds nothing to release. A
nested `new A(new B())` takes `B`'s block before `A`'s.

A constructor that declares what it throws is spliced into its `let` site by
`ctor_inline` only when the container does not escape. A spliced body has no
constructor call, hence no edge on which the allocation could release the block;
the container is a named local instead, whose scope release and unwind replay free
what the stores wrote, and its block is zeroed because a constructor that can raise
never proves it writes every field (`hir_analyses::ctor_init`). A container that
escapes has no scope release, so it keeps the call and the edge the call owns.

The release is conditional on a proof that nothing else names the block. A constructor
that stored `self` in a field, a collection or a global, captured it, launched it, or
passed it to a call that may keep it would leave a reference to freed memory.
`hir_passes::memory::retention` stamps `HirFunction::receiver_retention` on every
constructor it can read: `Contained` when the shared capture walk
(`axle_sema_facts::ownership::param::capture`) never sees the receiver leave the
body, `Kept { at }` otherwise. The walk (`ReceiverWalk`) clears exactly one position
the `nocapture` stamp refuses, `super(…)`, and only into a base constructor that is
itself contained; the ownership kernel's `RetentionTable` solves that greatest
fixpoint over the base chain. `drop_insertion` asks the kernel's `decide_unwind`, with
that retention and the field plan's sole-held fields, who releases the abandoned block and
stamps `HirFunction::unwind_owner`: `Allocation { fields }` for a contained receiver, a
declared `Leaked` otherwise, which keeps the conservative behaviour: the block leaks on the
throwing path. Codegen transcribes the owner and picks the release the tier needs; the fields
are released by the constructor itself, on its own raising paths
([`unwind.md`](../../sema/transforms/drop-insertion/unwind.md#fields-a-raising-constructor-wrote)).

The stamp is taken before `factory_inline` and `ctor_inline` rewrite any
constructor body, and the escape analysis reads the same stamp: a constructor
that parks `self` has its own allocation escaped, so it is neither stack-promoted nor
arena-promoted (the arena rewinds at the allocating frame's exit, the holder outlives it). Two
readers of one proof is the point: a block escape keeps in a frame slot is a block the
holder's teardown would hand to `free`.

| Case | On the constructor's unwind edge |
|---|---|
| the block of a constructor proven to keep no copy of `self` | freed once; the object is not built, so no destructor runs |
| the block of a constructor that parks `self`, or whose callee or base may keep it | left alone: a leak, never a dangling reference |
| a field the constructor wrote before it raised | released by the constructor, at the raises its store dominates: a store that is a statement of the body files the release of the field's current value on the raising exits, so the block is freed by the allocation and the field by the constructor, and the author's `drop()` never runs. A store in a branch, a loop or a `try` leaks |
| storage inside a parent object (an inlined field) | untouched: the parent's teardown frees it |
| the payload of a `share new` whose constructor is proven contained | returned through the refcounted release once; no destructor runs and no count moves |
| a stack slot, an arena bump | untouched: the frame or the arena rewind owns it |

The tier is the node's own kind and the containment is the stamped set, so codegen
reads both and derives nothing. Guards:
`tests/samples/compile_pass/exceptions/heap_object_whose_constructor_raises_is_freed.axle`,
`share_new_with_a_raising_constructor_releases_the_block.axle`,
`new_with_a_raising_argument_releases_the_block.axle`,
`inlined_raising_constructor_releases_the_block.axle` and
`throw_raising_value_releases_once.axle`, all held to balanced allocation counts,
and `heap_object_whose_constructor_parks_self_then_raises.axle` for the case that must
not free.

Guards: the invariant `ctor_invoking_alloc_carries_unwind_cleanup_stamp` in
`crates/2-sema/axle_sema/tests/invariants.rs`; the samples
`tests/samples/compile_pass/memory/owned_locals_freed_on_ctor_throw.axle` and
`tests/samples/compile_pass/memory/owned_locals_freed_on_await_unwind.axle`.

## The edge, step by step

`emit_post_call_unwind_check` (`exceptions/post_call_check.rs`) runs after the raising
node:

```
raising node returns with the exception flag armed
        │
        ├── no release owed and no finally on the way ──► unwind terminator (bare edge)
        │
        ▼
  take the exception into SSA first, on both branches
  (the thread-local is clear before any finally runs, so a call inside
   the finally does not re-observe the same exception)
        │
        ├── innermost try of this frame ──► route_into_try_scope      (unwind_route.rs)
        │        finallies above the try's depth
        │        the stamped releases the try body declared
        │        synchronized unlocks above the try's depth
        │        caught-exception objects above the try's depth
        │        receive: the try's catch dispatch
        │
        └── no try in this frame ────────► propagate_out_of_frame     (unwind_route.rs)
                 every active finally, floor 0
                 the stamped releases, all owned locals of the frame
                 re-stash the exception, propagation terminator
```

On the propagate path the stamped releases run after the `finally` bodies: a
`finally` may read the locals it names, so none of them may be freed earlier. The
edge leaves the frame, so the normal-path releases for the same locals never run
on it. The two cannot double-release.

## A `finally` holds back what the `try` was entered with

The releases below a `try` with a `finally` are not released on the edge into the
catch dispatch. A `finally` runs in the rethrow block that chain ends in, and it may
read below the floor. Releasing first would hand it freed storage. On a buffer
allocated through the huge tier, the freed pages fault on that read instead of
returning stale data.

Sema therefore stamps, beside the call's own list, one **withheld level per
enclosing `try`**, innermost first (`UnwindCleanups::withheld`). A `throw` statement
carries the same on its payload (`HirThrowStmt::withheld`), minus every binding the
thrown value reads, because one of them may be the exception in flight.

Codegen (`exceptions/exit_release.rs`):

1. Each `try` scope owns an exit-release slot beside its value and class slots. The
   selector stored there names the site that registered the levels; a site with
   nothing withheld stores the selector that owes nothing. A stale selector therefore
   cannot replay another site's list.
2. The levels a site registers are kept per open `try`.
3. Each rethrow tail is a `try` being left. After that `try`'s `finally` bodies, the
   registered sites give up the level of that `try`, and `emit_exit_release` switches
   on the selector to replay it.
4. The exception then goes on, to the enclosing `try` with its selector, or out of the
   frame when no scope is left.

A level is owed only on the path where the exception **leaves** its `try`. A rethrow
that routes into an enclosing `try` replays the inner level and keeps the outer ones:
the enclosing handler reads below the outer floor, and those locals are still live.

Samples:

| Path | Sample (under `tests/samples/compile_pass/memory/`) |
|---|---|
| the exception leaves the `try` with a `finally`: the release happens after the `finally` | `local_before_try_finally_freed_when_throw_leaves.axle` |
| an enclosing `try` of the frame catches it: nothing is owed | `local_before_try_kept_when_throw_is_caught_in_frame.axle` |

The integration test `test_a_finally_releases_what_the_try_was_entered_with_after_the_finally`
in `crates/6-tools/axle_cli/tests/integration/unwind_floor_reach.rs` makes the order
visible: the buffer is a huge (mmap) one, so a release that ran before the `finally`
faults rather than reading freed storage.

## A message given to an object

`new Note(e.message)` and `super(e.message)` hand a view to a constructor. When that
constructor keeps it, `string_acquire` gives it a copy, since the object may outlive the
exception. The two sites are read by one function (`string_acquire/exception.rs`,
`acquire_args`).

## A handler's message kept in a nullable

An exception's `message` is a view of a buffer the exception frees with itself, so a
handler that stores it into a name declared outside the `try` stores a copy
(`string_acquire`). When that name is a `string | null`, the copy has an owner: the
local is a string accumulator, so each store releases the value it displaces and
every exit of the declaring scope, the early `return` and the end of the iteration
included, releases the last. The release is null-safe, so a path on which no handler
stored anything frees nothing. A nullable that is also read through `??`, `?.` or `!`
is left alone, since those reads yield a view of the buffer. Guard:
`tests/samples/compile_pass/exceptions/caught_message_kept_in_a_nullable_local_is_released.axle`.

## Machine bodies

A body that is a machine stamps no withheld levels. Its locals become fields of
the coroutine frame afterwards, and the pre-lowering stamps refer to locals that no
longer exist. When a suspension sits inside the machine, `machine_lowering::frame::rewrite`
rewrites the edge's statements onto frame fields, and the segmenter hands the source
`await`'s edge to the re-entry node that codegen's post-call check reaches. Without
both halves the cleanup is either orphaned (a leak) or runs against a stale local (a
use after free). See
[`../../sema/transforms/machine-lowering.md`](../../sema/transforms/machine-lowering.md).

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| Release of owned locals when an exception leaves a `try` with a `finally` | built for a call and for a `throw` statement in a synchronous body. An allocation, an `await`, a machine, and a local declared inside the outermost `try` still leak on that exit, because their stamps carry no withheld levels. | the exit release in [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md) |

## See also

- [`unwind-floor.md`](unwind-floor.md): the same stamps when a `try` of the frame
  receives the exception.
- [`exit-chain.md`](exit-chain.md): the normal exit, which runs the same
  `cleanup::steps` list.
- [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md): the
  catch dispatch, the failure transport and the `finally` lowering.
