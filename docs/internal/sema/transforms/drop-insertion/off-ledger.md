# `drop_insertion`: off-ledger releases

Part of [`drop_insertion`](../drop-insertion.md).

**What.** The releases decided outside the one-release [ledger](ledger.md):
`HeapShared<T>` and the `Future<T>` launch handle.

**Why.** A `Shared<T>` is *balanced*, not released once. A handle's release rests on
what **no** path reads, a must-analysis.

**How to read it.** Which handles are selected, what stores and overwrites add, then
the unwind edge.

| Producer | Rule | Refusal costs |
|---|---|---|
| `HeapShared<T>` | every alias keeps its `RefcountDec`, matched by a `RefcountInc` of `refcount_balance` | n/a |
| `Future<T>` handle | a `CancelFutureHandle` on every exit of its owner | a leak of the task's result, never a cancel under another owner |

## Off-ledger releases

`HeapShared<T>` is the first off-ledger release. A `Future<T>` handle is the second.

```axle
let g : Future<i32> = spawn work();   // no path reads g
return 0;                             // cancel(g) is emitted here
```

```text
 launch-minted scalar Future local
   │
   ├── no path leaving the body reads it ─────────────► cancel at every exit
   ├── only reads: one statement-position store ──────► store clears it, cancel at every exit
   ├── any other read (await, return, argument) ──────► left to that owner (leak if abandoned)
   └── overwritten by `x = spawn …`, no second name ──► cancel the displaced task after the launch
```

### Which handles are selected

| Point | Rule |
|---|---|
| What mints a handle | `HirExpr::is_launch`: a `spawn`, a direct call to a machine, or a `Future::all` (whose row owns its children and gives them up with it) |
| Selected | a handle a launch minted that **no path leaving the body reads**, plus the handles only a store reads (below). `handles::abandoned::abandoned_future_handles` computes the first set |
| A declared copy (`let h = g;`) | names the same one-shot handle and does not read it away. The reservation follows the owner: one cancel, and a reading through either name settles the whole alias set |
| An assignment copy (`h = g;`) | left alone: the two lifetimes are unordered, and a cancel under a surviving name is a double release |
| Why the must-polarity | it is the *must* dual of the set E0769 reads. A refusal may rest on one path that abandons a borrow; a release may not, since it is emitted at every exit |
| Emitted | `emit_dec` builds a scope-exit `CancelFutureHandle`; codegen lowers it to `axle_coro_cancel`, which abandons a live task (its settled result is released) or releases a settled one outright |

### Handed over by a store

A launch-minted handle whose only reads are statement-position stores into a place
joins the set (`handles::abandoned::HandleStoreScan::handed_over_once`).

- Each store is followed by `x = NO_TASK_HANDLE` (`axle_common::abi`, a value the
  runtime never mints), so the exit cancel reaches only a handle still owned here.
- The scan names the handles stored once and the walk counts the clearings
  (`HandleStores`). A mismatch is one reported invariant break per handle, naming
  it, never a silent cancel under a surviving owner.
- A store parked in a block's tail (`if (c) { g = h; }`) is lifted into the
  statements first, by `settle_tail_stores` (which does the same for a string
  accumulator and a `Shared<T>` store), but only where nobody reads the block's
  value. An assignment is typed by its target, so a block in value position (and
  the body of a function that returns a value) keeps its tail, and the scan refuses
  a handle stored there.
- **Not eligible:** a handle stored more than once, a store deeper in a loop than
  the declaration, a store in a `defer` or a value-position block, a store into
  another local.

### Overwritten by a launch or a copy

On `x = spawn …` or `x = other` the task `x` held loses its only name, so the
displaced handle is cancelled **after** the right-hand side has been evaluated: one
that raises leaves `x` naming the old task.

```text
 var x = spawn a();   x ─► a
 x = spawn b();       a is cancelled, x ─► b      x holds a task of its own again
 x = other;           b is cancelled, x ─► the task of `other`
                                                  from here nothing may cancel x
```

- Eligible: a handle handed over by a store (above), and one launched at its
  declaration whose every read is the operand of an `await`
  (`handles::relaunched::RelaunchScan`). An `await` consumes the handle, so a cancel
  after one finds no row.
- Its stores are either all launches, or one copy that no loop repeats. After a copy
  two names hold one task, and a second store would cancel the task of the other name.
- A copy, an argument, a capture or any other read may be a second owner: the
  displaced task is left alone, which leaks its result and never cancels a task
  another name awaits.

### A task under two names

After `x = other` both names hold one task. Every exit gives it up through `other`,
which finds no row once either name was awaited:

```text
 var x = spawn a();
 let other = spawn b();
 x = other;                 a is cancelled, b has two names
 if (c) { await x; … }      b is consumed: the exit's cancel finds no row
 return …;                  b is cancelled, whichever path ran
```

`RelaunchScan::copied_handles` requires all of these:

| Condition | Otherwise the exit could give up a task |
|---|---|
| a launch of the same block declares both names | the outer name still awaits |
| the only reads are that copy and `await`s | a third owner holds |
| the copy is the one overwrite of `x`, and `other` is never overwritten | of another launch |
| no `defer` awaits either name | a `defer` written before `other` awaits after it is released |

### Left alone

- A handle that any other path reads (awaited, returned, passed, stored) is absent
  from the set and left to that owner. It leaks where a path abandons it, instead
  of being cancelled under a surviving owner.
- A handle held in a `Future<T>[]` element is outside the set. The release is
  registered per scalar local and the walk cannot name one element of a buffer, so
  a partly-drained array leaks its unread elements rather than cancelling a handle
  an index may still read.

## On the unwind edge

A cancel that the scope exit emits is also on the unwind edge of a raising site
inside its scope. The path, read from the code:

1. `walk/decl.rs` registers an abandoned handle (`BoundStorage::TaskHandle`) with the
   same entry every other owned local gets, so the handle is an ordinary release entry
   of its frame.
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

## Guards

Guard: the unit tests of `handles/stores.rs` and `handles/relaunched.rs`, and
`test_mk_dec_stmt_future_handle_emits_cancel_handle` (`walk/emit_dec.rs`).

## See also

- [`ledger.md`](ledger.md): the one-release filing, and the `HeapShared` balance it is kept off.
- [`unwind.md`](unwind.md): the unwind lists the cancel rides in.
- [`exits.md`](exits.md): the exit batch the cancel is emitted into.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
