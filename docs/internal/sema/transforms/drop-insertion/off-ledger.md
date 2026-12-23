# `drop_insertion`: off-ledger releases

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question: which
releases are decided outside the one-release [ledger](ledger.md), and what decides
them. Two producers are off the ledger: `HeapShared<T>` (balanced, not once) and the
`Future<T>` launch handle (a must-analysis on the handle's reads).

## Off-ledger releases

`HeapShared<T>` is the first off-ledger release. A `Future<T>` handle is the second:

- **Selected:** a handle that a launch (`spawn` or an await of a machine) minted,
  and that **no path leaving the body reads**, plus the handles only a store reads
  (below). `handles::abandoned::abandoned_future_handles` computes the first set.
  A local **copy** (`let h = g;`) names the same one-shot handle and does not read
  it away: the reservation follows the handle's owner, one cancel is emitted on
  that owner, and a reading through either name settles the whole alias set. Only
  a **declared** copy is released — its target dies no later than the source.
  An assignment copy (`h = g;`) is left alone, because the two names' lifetimes
  are unordered there and a cancel under a surviving name is a double release.
- **Why the must-polarity:** this set is the *must* dual of the set E0769 reads. A
  refusal may rest on one path that abandons a borrow. A release may not, because it
  is emitted at every exit.
- **Emitted:** `emit_dec` builds a scope-exit `CancelFutureHandle` for the handle.
  Codegen lowers it to `axle_coro_cancel`, which abandons a live task so that its
  settled result is released, or releases a settled one outright.
- **What mints a handle:** `HirExpr::is_launch`: a `spawn`, a direct call to a
  machine, or a `Future::all`, whose row owns its children and gives them up with it.
- **Handed over by a store:** a launch-minted handle whose only reads are
  statement-position stores into a place joins the set
  (`handles::abandoned::HandleStoreScan::handed_over_once`).
  - Each store is followed by `x = NO_TASK_HANDLE` (`axle_common::abi`, the value the
    runtime never mints), so the exit cancel reaches only a handle still owned here.
  - The scan names the handles stored once and the walk counts the clearings (`HandleStores`).
    A mismatch is one reported invariant break per handle, naming it, never a silent
    cancel under a surviving owner.
  - A store parked in a block's tail (`if (c) { g = h; }`) is lifted into the
    statements first — by `settle_tail_stores`, which does the same for a string
    accumulator and a `Shared<T>` store — but only where nobody reads the block's
    value: an assignment is typed by its target, so a block in value position (and
    the body of a function that returns a value) keeps its tail, and the scan refuses
    a handle stored there.
  - Not eligible: a handle stored more than once, a store deeper in a loop than the
    declaration, a store in a `defer` or a value-position block, a
    store into another local.
- **Overwritten by a launch** (`x = spawn …`): the task `x` held loses its only name,
  so the displaced handle is cancelled once the new launch has been evaluated.
  - Eligible: a handle handed over by a store, as above, and one whose every write is
    a launch and every read the operand of an `await`
    (`handles::relaunched::RelaunchScan`). An `await` consumes the handle, so a cancel
    after one finds no row.
  - A copy, an argument, a capture or any other read may be a second owner: the
    displaced task is left alone, which leaks its result and never cancels a task
    another name awaits.
- **Left alone:** a handle that any other path reads (awaited, returned, passed,
  stored) is absent from the set and left to that owner. It leaks where a path
  abandons it, instead of being cancelled under a surviving owner.
- **Outside the set:** a handle held in a `Future<T>[]` element. The release is
  registered per scalar local and the walk cannot name one element of a buffer,
  so a partly-drained array leaks its unread elements rather than cancelling a
  handle an index may still read.

## On the unwind edge

A cancel that the scope exit emits is also on the unwind edge of a raising site
inside its scope. The path, read from the code:

1. `walk/decl.rs` registers an abandoned handle through
   `Walker::file_abandoned_handle_release`, which files the same entry every other
   owned local gets, so the handle is an ordinary release entry of its frame.
2. `emit_dec` (`walk/emit_dec.rs`) builds the entry's statement. For a
   `Future<T>` local that is `CancelFutureHandle`, with no filter on the handle
   kind.
3. `stamp_throwing_calls` (`walk/walker_ops.rs`) stamps each raising site that
   `axle_sema_facts::cfg::unwind` names, with `active_unwind_decs`. Its statements
   come from `release_batch(raise.released)`, the same batch the normal exit
   emits. So the cancel is in the replayed list of every such site whose frame
   holds the handle.
4. A site inside a `try` also carries the cancel in its withheld levels: the
   levels come from `raise.withheld`, built by the same `release_batch` path
   (`unwind/unwind_withheld.rs`). A body that is a machine keeps its released
   statements and drops its withheld levels (`replayable`), because its locals move
   into the coroutine frame after this pass.

Codegen replays the stamped statements on the unwind edge (see
[`unwind.md`](unwind.md)); `CancelFutureHandle` is one of the statement kinds its
statement lowering covers (`axle_codegen_lowering/src/stmt/cleanup.rs`). A handle that no
path reads is therefore cancelled at each raising site inside its scope as well as
at the normal exit. A handle that some path reads is absent from the set, as above, and is not
cancelled on either edge.

## See also

- [`ledger.md`](ledger.md): the one-release filing, and the `HeapShared` balance it is kept off.
- [`unwind.md`](unwind.md): the unwind lists the cancel rides in.
- [`exits.md`](exits.md): the exit batch the cancel is emitted into.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
