# `drop_insertion`: exits and the exit frames

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question:
when control leaves a block, a loop or a function, which releases run, in what
order, and which bindings they must not touch. The releases themselves are
filed on the [ledger](ledger.md); this page covers the walk that emits them.

## A call that never returns is an exit with no edge

`walk/terminates.rs::stmt_exits` asks `HirStmt::terminates`, which counts a
statement call stamped `CallReturn::NeverReturns` (`exit`, `panicMsg`, the panic
helpers). Unlike `Return` and `Throw`, nothing flushes the scope's cleanups
before such a call, and nothing needs to: the process ends there. So no
scope-exit cleanups are appended after it (`finalize_block_tail` only pops the
frame), and an owned local live before an `exit(...)` is not released, exactly
as it is not on the path of a runtime abort. A `defer` body that ends in such a
call cuts the batch the way one that returns does. Only a statement call counts;
a never-returning call in a `let` initialiser or an argument keeps the ordinary
shape.

## The exit frames

The frames of the open blocks, the loop bodies and the `try` bodies live in the
kernel's `ExitFrames` (`Walker::exits`), defined in
`axle_sema_kernel::ownership::exits`. The walk opens and closes a frame per block
and enters a region per loop and per `try`. Every exit asks the frames for its
list, and never slices the stack itself. See
[`../../../overview/kernels/ownership.md`](../../../overview/kernels/ownership.md).

| Query on `ExitFrames` | Asked at | Answers |
|---|---|---|
| `leaving_body` | `return` | every open frame, innermost first, each frame's entries newest first |
| `leaving_loop` | `break`, `continue` | the frames opened since the innermost loop was entered; an error when no loop is open |
| `raising` | a throwing site (a call, an allocation, an `await`, a launch) | the releases down to the floor of the innermost `try` that receives the raised class, and one `WithheldLevel` per enclosing `try`, innermost first |
| `close` | the end of a block | pops the block's frame, so the block's entries are no longer offered to later exits |

`raising` takes the innermost handler whose predicate accepts the raised class. On
the path where that handler catches the exception, everything below its floor is
still read. A site no handler receives leaves the body, so it releases every frame
and withholds nothing.

Two drift checks sit on this stack. `walk_loop_body` reports a loop region the
walk left open; a frame operation the kernel refuses is reported as
`drop_insertion_scope_imbalance` (`Walker::report_drift`), and nothing is released
from a slice that does not exist.

## What an exit keeps

An exit that hands out a value must not release a binding the value still reaches.
Two queries answer that, both on `Walker`, both closed over the same set:

- `Walker::kept_at_exit(value)`: the bindings the value may name storage of
  (`ExitRetention::locals_kept_by`). These are skipped by the exit's releases.
- `Walker::read_at_exit(value)`: every binding the value reads. These are not
  released while the value is still to be evaluated.

Both add the `own` parameters the body adopted (a value may carry a pointer read
through one) and the owners each borrow alias points into
(`bindings::borrow_alias`), by the `held_with` closure in `walk/exit_retention.rs`.

A net-zero `Shared<T>` alias takes no share and owes no release, so the value it
reads is the value of its source. `Walker::reads_through` widens an expression's
reads by the `Reach` that `bindings::net_zero_alias::sources_of` builds from the
declarations, so `return alias.child` keeps the source alive. Without that, the
source's release would land before the projection is evaluated.

## The order of one batch

Every emitter of an exit batch goes through `Walker::batch`
(`ledger/release_order.rs`). It does three things, in this order:

1. It cuts the batch after the first `defer` that leaves the frame. The emitter
   stops there, so nothing after it is emitted.
2. It marks, for the batch about to be emitted, which releases cannot be the one
   that frees a shared object. Two bindings that alias one `Shared<T>` allocation
   each hold a share, and only the last release in the batch can reach zero. A
   release whose root has a later release in the same batch is ruled out
   (`Walker::ruled_out`). The mark is per batch, not per function, so a release
   that an enclosing frame still holds is never counted.
3. Its caller reads the cut batch's cleanup-set identity (`cleanup_set_of`). A batch
   of releases only shares an identity with its twins; a batch holding a `defer`
   body answers `CleanupSetId::UNSHAREABLE`.

The answer is per batch because a batch is emitted whole. A caller that looped over
its entries directly would read the mark of whichever batch was emitted last, and a
release wrongly marked ruled out emits no free at all.

## The return path

`Walker::handle_return` (`walk/return_exit.rs`) flushes every frame at a `return`.
It first stamps the throwing calls in the returned expression, then picks one of
three shapes:

- a scalar value that reads through a local while an owning binding is in scope is
  hoisted into a temporary, the owning bindings are released, and the temporary is
  returned. A scalar copy cannot alias freed storage;
- otherwise the locals the value may name (`kept_at_exit`) are kept alive while the
  frames are released, which is the set a `return` must not release.

The block-tail mirror, `block_tail::hoist_result_past_decs`, applies the same rules
to a single block frame. The tail rules are on
[`match-and-value-blocks.md`](match-and-value-blocks.md#value-position-blocks).

## See also

- [`ledger.md`](ledger.md): the releases an exit emits, and the filing that makes each one once.
- [`unwind.md`](unwind.md): the raising sites, which `raising` answers for.
- [`match-and-value-blocks.md`](match-and-value-blocks.md): the block-tail rules that share this walk.
- [`../drop-insertion.md`](../drop-insertion.md): the index.
