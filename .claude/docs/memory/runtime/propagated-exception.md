# A propagated exception: the owed releases on the unwind edge

**What.** The releases an exception owes when it leaves a raising site: a call, a
constructor, an `await` or a launch that throws, and a `throw` statement. The exit
path that runs them is the unwind edge.

**Why.** A callee that throws leaves the caller's frame by a path that never
reaches the normal scope exit. Without a release on that path, every owned local
live at the call leaks, and a `Shared<T>` count stays raised. The release also must
not run twice: the normal path does not run on the edge it leaves.

**How to read it.** Sema snapshots the releases live at each raising site and stamps
them on the site's own unwind edge (`axle_hir_facts::cfg::unwind`). Codegen replays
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
| an `await` or `await … timeout` | the `Await` / `AwaitTimeout` node's `UnwindEdge` | `concurrency/await_op.rs` | an owned local live across the await |
| a launch the platform refuses (`spawn`, `Thread::run`) | the `Spawn` node's `UnwindEdge` | `concurrency/spawn.rs` | an owned local live across the launch |

The edge rides the node, so it survives a clone that a node-id-keyed table would not.
The `Thread::create` door raises nothing, so its edge is never taken.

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
        │        receive: the try's dispatch chain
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
dispatch chain. A `finally` runs in the rethrow block that chain ends in, and it may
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

## Async bodies

A body that is an `async fn` stamps no withheld levels. Its locals become fields of
the coroutine frame afterwards, and the pre-lowering stamps refer to locals that no
longer exist. When a suspension sits inside the machine, `async_lowering::rewrite`
rewrites the edge's statements onto frame fields, and the segmenter hands the source
`await`'s edge to the re-entry node that codegen's post-call check reaches. Without
both halves the cleanup is either orphaned (a leak) or runs against a stale local (a
use after free). See
[`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md).

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| Release of owned locals when an exception leaves a `try` with a `finally` | built for a call and for a `throw` statement in a synchronous body. An allocation, an `await`, an `async fn`, and a local declared inside the outermost `try` still leak on that exit, because their stamps carry no withheld levels. | the exit release in [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md) |

## See also

- [`unwind-floor.md`](unwind-floor.md): the same stamps when a `try` of the frame
  receives the exception.
- [`exit-chain.md`](exit-chain.md): the normal exit, which runs the same
  `cleanup::steps` list.
- [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md): the
  dispatch chain, the failure transport and the `finally` lowering.
