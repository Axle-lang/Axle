# A propagated exception: the owed releases on the unwind edge

**What.** The releases an exception owes when it leaves a raising site: a call, a
constructor, an `await` or a launch that throws, and a `throw` statement. The exit
path that runs them is the unwind edge.

**Why.** A callee that throws leaves the caller's frame by a path that never
reaches the normal scope exit. Without a release on that path, every owned local
live at the call leaks, and a `Shared<T>` count stays raised. The release also must
not run twice: the normal path does not run on the edge it leaves.

**How to read it.** Sema snapshots the releases live at each raising site and stamps them on that site's unwind edge (`walker_ops::stamp_throwing_calls`, during the `drop_insertion` walk); codegen replays the stamp on whichever edge it takes.

```text
 drop_insertion ─► stamp on the raising node (UnwindEdge)
                          │
                          ▼
 codegen emit_post_call_unwind_check ─┬─► into an enclosing try's dispatch
                                      └─► out of the frame (all owned locals)
```

## In the code

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Snapshot | `2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/walker_ops.rs` | `stamp_throwing_calls` |
| Post-call check | `3-codegen/axle_codegen_lowering/src/exceptions/post_call_check.rs` | `emit_post_call_unwind_check` |
| Route | `3-codegen/axle_codegen_lowering/src/exceptions/unwind_route.rs` | `route_into_try_scope`, `propagate_out_of_frame` |
| Withheld levels | `3-codegen/axle_codegen_lowering/src/exceptions/exit_release.rs` | `emit_exit_release` |
| Abandoned block | `3-codegen/axle_codegen_lowering/src/alloc/abandoned.rs` | `AbandonedBlock::release` |
| Who releases it | `2-sema/axle_sema_ownership/src/decide/` | `decide_unwind`, `RetentionTable` |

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

A heap or shared allocation takes its block **before** the constructor runs. When the constructor raises, no local names the block, so no stamped release can reach it.

| Site | On the constructor's unwind arm |
|---|---|
| `HeapAlloc` (and a bare `Foo(args)`, which always heap-allocates) | `free`, before the replayed locals |
| `SharedAlloc` | the release a last strong drop calls, with no destructor and no count change |

Both go through `AbandonedBlock::release` (`alloc/abandoned.rs`), keyed by the allocation's tier. The arm is private to the site, since the address is a value of that site.

The constructor's **arguments** open no such window: they are evaluated before the block is obtained (`new A(new B())` takes `B`'s block before `A`'s).

**Spliced constructors.** `ctor_inline` splices a throwing constructor into its `let` site only when the container does not escape.

There is then no constructor call, hence no edge; the container is a named local whose scope release and unwind replay free what the stores wrote, and its block is zeroed, since a raising constructor never proves it writes every field (`hir_analyses::ctor_init`). An escaping container keeps the call and its edge.

#### The proof that nothing else names the block

A constructor that stored `self` in a field, collection or global, captured or launched it, or passed it to a call that may keep it, would leave a reference to freed memory.

1. `hir_passes::memory::retention` stamps `HirFunction::receiver_retention` on every constructor it can read: `Contained` when the capture walk (`axle_sema_facts::ownership::param::capture`) never sees the receiver leave, `Kept { at }` otherwise.
2. The walk (`ReceiverWalk`) clears one position the `nocapture` stamp refuses, `super(…)`, and only into a base constructor that is itself contained; `RetentionTable` solves that greatest fixpoint over the base chain.
3. `drop_insertion` asks `decide_unwind` (with that retention and the sole-held fields) and stamps `HirFunction::unwind_owner`: `Allocation { fields }` for a contained receiver, else a declared `Leaked`.
4. Codegen transcribes the owner and picks the release for the tier. Fields are released by the constructor, on its own raising paths ([`unwind.md`](../../sema/transforms/drop-insertion/unwind.md#fields-a-raising-constructor-wrote)).

The stamp is taken before `factory_inline` and `ctor_inline` rewrite any body, and **escape analysis reads the same stamp**: a constructor that parks `self` keeps its allocation escaped (neither stack nor arena promoted). Otherwise the holder's teardown would hand a frame slot to `free`.

| Case | On the constructor's unwind edge |
|---|---|
| the block of a constructor proven to keep no copy of `self` | freed once; the object is not built, so no destructor runs |
| the block of a constructor that parks `self`, or whose callee or base may keep it | left alone: a leak, never a dangling reference |
| a field the constructor wrote before it raised | released by the constructor, at the raises its store dominates: a store that is a statement of the body files the release of the field's current value on the raising exits, so the block is freed by the allocation and the field by the constructor, and the author's `drop()` never runs. A store in a branch, a loop or a `try` leaks |
| storage inside a parent object (an inlined field) | untouched: the parent's teardown frees it |
| the payload of a `share new` whose constructor is proven contained | returned through the refcounted release once; no destructor runs and no count moves |
| a stack slot, an arena bump | untouched: the frame or the arena rewind owns it |

Codegen reads the tier (the node kind) and the containment (the stamped set) and derives nothing.

Guards, under `tests/samples/compile_pass/exceptions/` (balanced allocation counts):

- `heap_object_whose_constructor_raises_is_freed.axle`
- `share_new_with_a_raising_constructor_releases_the_block.axle`
- `new_with_a_raising_argument_releases_the_block.axle`
- `inlined_raising_constructor_releases_the_block.axle`
- `throw_raising_value_releases_once.axle`
- `heap_object_whose_constructor_parks_self_then_raises.axle` (must **not** free)

Also the invariant `ctor_invoking_alloc_carries_unwind_cleanup_stamp` (`crates/2-sema/axle_sema/tests/invariants.rs`) and the samples `tests/samples/compile_pass/memory/owned_locals_freed_on_ctor_throw.axle` and `owned_locals_freed_on_await_unwind.axle`.

## The edge, step by step

`emit_post_call_unwind_check` runs after the raising node:

```text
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

On the propagate path the stamped releases run after the `finally` bodies, since a `finally` may read those locals. The edge leaves the frame, so the normal-path releases never run on it and nothing is released twice.

## A `finally` holds back what the `try` was entered with

Releases below a `try` with a `finally` are **not** run on the edge into the catch dispatch: the `finally` runs in the rethrow block that chain ends in and may read below the floor. Releasing first would hand it freed storage (on the huge tier, a fault).

Sema therefore stamps, beside the call's own list, one **withheld level per enclosing `try`**, innermost first (`UnwindCleanups::withheld`). A `throw` statement carries the same (`HirThrowStmt::withheld`), minus every binding the thrown value reads, since one may be the exception in flight.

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

A level is owed only where the exception **leaves** its `try`. A rethrow routed into an enclosing `try` replays the inner level and keeps the outer ones: that handler reads below the outer floor.

Samples:

| Path | Sample (under `tests/samples/compile_pass/memory/`) |
|---|---|
| the exception leaves the `try` with a `finally`: the release happens after the `finally` | `local_before_try_finally_freed_when_throw_leaves.axle` |
| an enclosing `try` of the frame catches it: nothing is owed | `local_before_try_kept_when_throw_is_caught_in_frame.axle` |

The integration test `test_a_finally_releases_what_the_try_was_entered_with_after_the_finally` (`crates/6-tools/axle_cli/tests/integration/unwind_floor_reach.rs`) uses a huge (mmap) buffer, so a release before the `finally` faults instead of reading freed storage.

## A message given to an object

`new Note(e.message)` and `super(e.message)` hand a view to a constructor. When that
constructor keeps it, `string_acquire` gives it a copy, since the object may outlive the
exception. The two sites are read by one function (`string_acquire/exception.rs`,
`acquire_args`).

## A handler's message kept in a nullable

An exception's `message` is a view of a buffer the exception frees with itself, so a handler storing it into a name declared outside the `try` stores a copy (`string_acquire`).

- When that name is a `string | null`, the local is a string accumulator: each store releases the value it displaces and every exit of the declaring scope releases the last (null-safe).
- A nullable also read through `??`, `?.` or `!` is left alone, since those reads yield views of the buffer.

Guard:
`tests/samples/compile_pass/exceptions/caught_message_kept_in_a_nullable_local_is_released.axle`.

## Machine bodies

A machine body stamps no withheld levels: its locals become coroutine-frame fields, and pre-lowering stamps would name locals that are gone. When a suspension sits inside the machine, `machine_lowering::frame::rewrite` rewrites the edge's statements onto frame fields, and the segmenter hands the source `await`'s edge to the re-entry node the post-call check reaches.

Without both halves the cleanup is orphaned (a leak) or runs on a stale local (a use after free). See [`../../sema/transforms/machine-lowering.md`](../../sema/transforms/machine-lowering.md).

## Limits / Uncabled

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
