# Handle space — `TaskTable` and `TaskEntry`

**What.** The registry that maps each `i64` handle to the state of its task.

**Why.** A handle is a plain integer, so it crosses the ABI and can be stored in a
field. The state it names has to live somewhere the runtime can find it from the
integer alone.

**How.** One process-wide sequence mints the handles, and each thread keeps one
table of rows keyed by them.

| Question | Section |
|---|---|
| What can a row be, which verb consumes it, what does a wake do? | [`TaskEntry`](#taskentry) |
| Which indices sit beside the rows? | [`TaskTable`](#tasktable) |
| How is a suspended coroutine or task filed against its dependency? | [park and wakeup](#park-and-waiter-wakeup) |
| How is a handle minted, and what do its bits carry? | [Handle counter](#handle-counter) |

## In the code

| What | File | Entry point |
|---|---|---|
| Rows | `crates/4-runtime/axle_runtime/src/concurrency/task/table.rs` | `TaskEntry` |
| Writes, parks, wakes | `.../concurrency/task/table_write.rs`, `table_wake.rs` | `park`, `wake_handle` |
| Mint | `.../concurrency/task/handle_bind.rs` | `mint_handle` |
| Consume | `.../concurrency/carrier/drive.rs`, `coro/consume.rs` | `axle_await` |

## Two rules of the handle space

**One sequence, one table per thread.**

- One process-global monotonic `i64` sequence serves both backings
  (`NEXT_SEQUENCE`, an `AtomicI64`, minted only through
  `handle_bind::mint_handle`).
- `TASKS` is a `thread_local!` `LazySlot<TaskTable>`, reached through
  `with_tasks`: a plain borrow, no lock, because nothing outside the owning
  thread can see it.

**A handle is consumable only on the thread that minted it.** The counter is
global so two tables never mint the same `i64`. On any other thread the key is
absent, which the consume verbs report as `IllegalStateException`, never a data
race or an aliased entry. The `TaskEntry` variant then decides which consumption
verb is legal.

```text
 NEXT_SEQUENCE (process-global AtomicI64, starts at 1)
   mint_handle(owner) ─► handle = owner tag (bits from 48) | sequence
          │
          ├──────────────── thread A ───────────────┐  ┌──────── thread B ────────┐
          │  TASKS: TaskTable  (plain borrow)       │  │ TASKS: TaskTable         │
          │    h=7  Stackful(block)                 │  │   h=9  Coro(..)          │
          │    h=8  Io(..)                          │  │                          │
          │                                         │  │                          │
          │  consume h=9 on A ─► key absent         │  │                          │
          │                    ─► IllegalStateException
          └─────────────────────────────────────────┘  └──────────────────────────┘
```

`with_tasks`'s closure must not re-enter `with_tasks`: a syscall, a native
callback, or a coroutine `resume` may touch the table, so every call site
releases the borrow before making such a call.

`with_tasks` answers `Option<R>`, and every caller names what it does with
`None` — see [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)
for why the miss is reported rather than asserted.

---

## `TaskEntry`

Defined in `axle_runtime::task_table`, and imported from there by every module
that reads it — `thread` re-exports none of it. The
`Thread` payload, `ThreadHandle`, is defined in `axle_runtime::thread_finish` —
a module above both `task_table` and `thread`, importing neither, so the table
holds the handle and the thread module builds it with no edge between the two:

| Variant | Minted by | Consumed by | A wake of it on a table holding the row |
|---|---|---|---|
| `Thread(ThreadHandle<ThreadOutcome>)` | `axle_thread_spawn`, or `start_created_thread` for a `Thread::create` | `axle_thread_await` (`.join()`) | `Applied` — queued here |
| `Stackful(Box<TaskControlBlock>)` | `axle_task_spawn_releasing` (or `axle_task_spawn`) | `axle_await` (`await`), or a peek | `Applied` — queued here |
| `OnLoan` | the minting carrier, when another carrier is to run the task | `axle_await` on the owner; the row becomes `Done` when the result comes home | **`HeldElsewhere`** — nothing of this table's to run; the block or the frame is where the task runs |
| `Coro(CoroTask)` | `axle_coro_create`, or `axle_coro_launch` for a `spawn` with no stack | `axle_await` (`await`) | `Applied` — queued here |
| `Done { result, exception, result_drop }` | scheduler on coro completion | `axle_await` | `Applied` — queued here |
| `Timer { deadline }` | `axle_timer_create` | `axle_await` once expired | `Applied` — queued here |
| `Io(Box<dyn IoPollable>)` | `register_io` / `register_io_eager` | `axle_await` once ready | `Applied` — queued here |
| `PrimitiveWait(PrimitiveWait)` | `coro::primitive_wait::register_wait` (a lock, permit, latch, channel, thread end) | `axle_await`, once a look ends the wait | `Applied` — queued here |
| `Offload(Arc<OffloadSlot>)` | `register_offload` | `axle_await` once finished | `Applied` — queued here |
| `Handoff { slot }` | `blocker::handoff::submit` — a blocking foreign call handed to the worker pool | `axle_await` once the carrier's drain (`carrier::drain::settle_round`) filed it | `Applied` — queued here |

### A wake returns a verdict, not a bool

`TaskTable::wake_handle` answers
[`WakeOutcome`](/crates/4-runtime/axle_runtime/src/concurrency/task/table_write.rs):
three outcomes lead to three places, and a table only speaks for its own rows.

| Verdict | Means |
|---|---|
| `Applied` | the story ends here |
| `HeldElsewhere` / `Absent` | *this table cannot make the task runnable* — the thread that parked it can, and the waiter names it |

For the last row:

1. A waiter carries the inbox of the thread that parked it
   (`Waiter::Handle { handle, home }`).
2. `wake_task_homed` posts the wake there
   ([`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)).
3. That thread's drain applies it, once, on the thread holding the block.

A block that has run never moves, so the inbox stays right for the whole wait and
nothing is looked up at wake time (no holder table, no owner tag). This also
reaches a task parked on a thread outside the pool.

### One door covers every task entry

`axle_await` is the consuming verb for `Stackful`, `OnLoan`, `Coro`, `Done`,
`Timer`, `Io`, `PrimitiveWait`, `Offload` and `Handoff`. How it waits is read off
the **caller**, not the entry (`carrier/drive.rs`, `wait_consumed`):

- a frame running on a task's stack parks the task on the handle, and its
  carrier runs the others;
- a frame with no task to park — `main`, an OS thread's body — drives the
  carrier's full step (the coroutine round *and* the task half) until the
  consume succeeds.

The entry kind only decides what the consume answers: a settled row hands its
result over, a pending one — an `OnLoan` row included, whose peer's posted
result is what turns it into `Done` — keeps the caller waiting.

A thread `Thread::create` prepared and nothing has started is not a row: it sits
in `TaskTable::unstarted_threads` until `start_created_thread` files the `Thread`
row, so no exhaustive reader of `TaskEntry` has to decide what to do with a
thread that cannot yet be joined. `axle_thread_await` on such a handle raises the
never-started refusal.

`Thread` is the one entry with a door of its own. Wrong-verb calls
(`axle_thread_await` on anything but a `Thread`, `axle_await` on a `Thread`,
`axle_coro_await` on a `Thread`) raise `IllegalStateException` and leave the
entry intact so the correct verb can still consume it — tested in
`coro/tests.rs`.

### A running task's row is out of the table

A `Stackful` entry **leaves the table while its task runs** on that carrier:
the carrier takes the block out to execute it, so the map holds only the
suspended and the settled ones. A task out on loan is the exception — the
owner's table keeps the `OnLoan` marker, so the row stays while the block is
elsewhere.

No wait on a task's stack drives a loop that could run another task above it,
so the one task whose block is out of the table while a verb runs on this
thread is the task running the verb. An absent handle is therefore not the
same answer on every path:

- `axle_task_is_alive` asks the carrier's own binding whether the handle names
  the task it is running, and only then answers `true`;
- a consume of that handle raises `IllegalStateException` ("a task cannot wait
  for its own handle") rather than waiting on itself.

### An abandoned task reads as consumed

A handle nobody waits on is given up through `axle_coro_cancel`. Two sites
reach the verb: a `.timeout` that expires, and the death of a `Future<T>` local
drop-insertion found **no** path reads — every exit of the frame leaves it
unread, so the handle dies with its frame (`HirStmtKind::CancelFutureHandle`).
The polarity is the load-bearing half: the cancel is emitted once at a scope
exit every reaching path shares, so a handle read on any one path is another
owner's and is left uncancelled. A task that still runs is not stopped, whether
it has a stack or a frame, since it may hold a lock: the verb abandons the handle
(`TaskTable::abandon`):

1. every verb that consumes or peeks reads the row through `TaskTable::row`,
   which answers `None` for it;
2. the task runs on to its end;
3. the outcome it then settles is diverted by `insert_done` to a release the
   next round runs with the table borrow dropped (`task/table_abandon.rs`).
   A thread that ends before that round releases what it holds in its
   teardown, before the table goes (`thread::release_abandoned`, the same call
   the round makes), so an owned result and a captured exception are not lost
   with the vector that held them.

### Who releases a result no awaiter took

Two facts answer it:

| Fact | Stamped by |
|---|---|
| the handle's death: `axle_coro_cancel` at the `Future<T>` local's exit, for a handle **every** path leaves unread | drop-insertion |
| the task door's release pair: an `SLOT_DROP_*` discriminant and the function it calls | `hir_analyses::thread_result_release` |

**The release pair.** The task settles with a `ResultDrop` decoded from the pair
its spawn passed (`axle_task_spawn_releasing`, the shape `axle_coro_create`
takes). The block carries it to wherever the task finishes and a loan carries it
home.

Codegen launches every `spawn` through `axle_task_spawn_releasing` or
`axle_coro_launch`, with the pair sema stamped on the node
(`SpawnResult::Handed { unclaimed }`):

- a release only for a target proven to hand its caller ownership of the value;
- none for one that may return an alias its holder still owns.

A spawn naming no release (that pair, or `axle_task_spawn`) leaks its owned
result, never frees it twice.

**The handle's death.** A handle any path reads (awaited, returned, passed on,
stored) is not stamped: the caller's release never runs under an owner that
survives the frame, and a handle another path abandons leaks rather than frees
twice.

| Shape | What happens to the cancel |
|---|---|
| declared copy `let h = g;` | both names hold one handle; one cancel for its owner, at an exit where no name consumed it |
| either name read | the whole alias set is settled, so no cancel under the other name (leaks, never double free) |
| assignment copy `h = g;` | given up through `g` at every exit when both names are launched in one block and only awaited ([`off-ledger.md`](../sema/transforms/drop-insertion/off-ledger.md#a-task-under-two-names)); otherwise left alone, their lifetimes being unordered |
| **only** reads are stores into a field, element or pointee | cancelled at every exit; each store clears the local (`x = 0`), so the cancel finds no row on a handed-over path |
| such a handle overwritten by a new launch | the old one is cancelled first |
| row already gone (a `.timeout` gave it up, or `0`) | skipped by the runtime: the release runs at most once |

A declared copy is released because its target dies no later than the source.

The exception an abandoned task raised is discarded with the rest of its outcome,
so sema refuses a dropped handle whose launch declares one (E0005,
`hir_checks/exceptions/exception_check/abandoned_handles.rs`).

A handle held in a slot of a `Future<T>[]` has no name to be cancelled by. The array
gives its tasks up when it is released:

```text
 let fs = [spawn a(), spawn b()];      fs │ 41 │ 42 │
 let r = await fs[0];                       │    └─ still a row: given up, `b` ends alone
                                            └────── no row any more: skipped
```

| The array | Its tasks |
|---|---|
| only waited on through its slots (`await fs[i]`, `.timeout(ms)`, `.isAlive()`, `for (f of fs)`) | given up with it |
| a slot is overwritten by a new launch | the task it held is given up first |
| a slot is copied elsewhere, returned or passed on | left alone: somebody else may await it |
| held by a field, or passed whole to `Future::all` | left alone |

The proof is the one an array of objects goes through
([`elements.md`](../sema/transforms/drop-insertion/elements.md)).

### The peeks, one per question

| Peek | Question | Records |
|---|---|---|
| `axle_coro_is_done(handle)` | *is consuming this handle free of blocking* — the machine's re-entry guard, which yields while the answer is `false` and consumes once it turns `true` | the handle it parks on (`PARK_DEP`), and only while a resume is in flight (`RESUMING`) — which is what parks the machine instead of re-resuming it each round |
| `axle_coro_is_done_by(handle, deadline)` | the same question of a wait with a deadline: ready, or out of time | the same dependency, and a wake at the deadline |
| `axle_task_is_alive(handle)` — the user verb `t.isAlive()` | *is this handle still owed a result* | nothing: it is a probe, and a machine whose body calls it has not decided to block |

What `axle_coro_is_done` answers per row:

| Row | Answer |
|---|---|
| `Done`, an expired `Timer`, a finished `Thread`, an `Offload` whose outcome is published | `true` |
| `PrimitiveWait` | takes one look (`look_at`); `true` once that look ends the wait and files the `Done` |
| `Io`, `Coro`, `Stackful`, `OnLoan`, `Handoff` | `false`: a peek drives none of them, and a `Handoff` is ready only once the drain has filed its `Done` |
| absent | `true`, see below |

An absent handle — unknown, consumed, abandoned, the running task's own, or no
table at all — is **ready** to `axle_coro_is_done`. Nothing on this thread will
ever settle it, so a guard that waited would re-poll it forever; ready is the
answer that reaches the consume, which raises the miss.

---

## `TaskTable`

`axle_runtime::task_table::TaskTable` holds the `HashMap<i64, TaskEntry>`
(reachable through `Deref`, so reads like `get` / `len` / `iter` are
unchanged) plus four secondary indices that keep the scheduler's per-round
answers O(active) rather than O(total), and two wake registries for parked
tasks. Three further fields are not scheduling indices: `abandoned` and
`released_later` (see "An abandoned task reads as consumed") and
`unstarted_threads` (threads `Thread::create` prepared and nothing has started).

| Index | Answers | Maintenance rule |
|---|---|---|
| `runnable: VecDeque<i64>` | which coroutines to resume this round | push on every `insert_coro`, `mark_runnable`, passive `park`, and every `wake_handle` of a row that is not a task; over-complete (stale / already-`running` ids skipped by `take_runnable_tasks`) |
| `runnable_stackful: VecDeque<i64>` | which stackful tasks to resume this round | push on `insert_stackful`, on a `park_stackful` whose dependency already has an answer, and on every `wake_handle` of a `Stackful` row; over-complete, drained by the carrier's own loop (`take_stackful`) |
| `timers: BTreeMap<Monotonic, Vec<i64>>` | nearest timer deadline | push on every `insert_timer`; consumed handles pruned lazily by `nearest_timer_row` |
| `waiters: HashMap<i64, Vec<i64>>` | entries parked on a dependency | pushed by `park` / `park_stackful`; drained by `wake_waiters` when the dep resolves or is removed |
| `task_deadlines: BTreeSet<(Monotonic, i64)>` | parked tasks owed a wake at a deadline — a timer they await, a `.timeout`, a timed primitive wait | filed once by `wake_at`; spent by `wake_due`; taken back by `forget_wake_at` when the wait ends first, so a wait answered early leaves nothing behind; entries whose task left the table pruned by `nearest_task_deadline` |
| `settle_watch` | parked tasks waiting on an offload or an OS thread to finish | pushed by `wake_when_settled`; spent by `wake_due` once the dependency has settled |

**Why the two wake registries exist.** A timer, an offload and a thread settle
without writing a row of this table. Re-queuing a task parked on one would
switch into it on every step to re-read an answer nothing had moved — and a
step that ran a task reports progress, so the carrier would never park.

**When they are spent.** `wake_due` runs at the head of every coroutine round
(`coro/round.rs`), and only when `owes_wakes` says either registry holds an
entry: most rounds owe none, and the clock is not read for them. It prunes
`settle_watch` in place, keeping the watches still pending.

`nearest_timer` (`task/table_wake.rs`) answers the earlier of the timer rows and the task deadlines,
which is how long an idle park may last.

`wake_waiters` returns each waiter to **the queue of its own kind**, read
off its `TaskEntry`. The two queues are drained by two different loops and
each skips what it does not recognise, so a task written into the
coroutine queue is skipped there, dropped from the queue it was written
to, and never runs again: neither a leak nor a crash, a task parked
forever.

There is **no IO index**. "Which fds fired" is answered out of band by the
OS event queue in `io_poller`, not by a table index: a pending `Io` entry
just waits in the map until the reactor takes it by the handle the poller
reported ready (`remove_io`).

Adding an entry goes through a typed `insert_*` (`insert_coro`,
`insert_stackful`, `insert_io`, `insert_timer`, `insert_plain`,
`insert_settled`, `insert_done`) or `mark_on_loan` so the indices stay
complete; `get_mut` is for callers that
flip a flag on an entry that already exists.

**Safety model: over-complete, validated on use.** Indices may hold stale
handles; the consumer re-checks the map and skips misses. What they must
never do is **miss a live entry** — a runnable coro absent from `runnable`
would hang. Push on every live transition; never rely on precise removal.

---

## `park` and waiter wakeup

When a re-entry guard at a suspension point leaves a handle in `PARK_DEP` (not
`NO_DEPENDENCY`, nor `PARKED_ON_WAIT_LIST`, the wait-list park of
[`waits-and-parking.md`](../runtime/modules/concurrency/waits-and-parking.md)):

1. `coro_round::run_one_round` calls `table.park(coro_id, dep_id)`.
2. If `dep` is a `Coro`, `Io`, `PrimitiveWait`, `Stackful`, `Handoff` or `OnLoan`
   (no passive readiness signal), `coro_id` is pushed into `waiters[dep_id]`.
3. When `dep` resolves (`insert_done` / `insert_settled` / `remove`),
   `wake_waiters(dep_id)` moves every waiter back to the runnable queue of its
   own kind.
4. A `Timer` dep also owes the coroutine its deadline (`wake_at`), and a
   `Thread` or `Offload` dep a settle watch (`wake_when_settled`): neither
   writes this table when it resolves, so the coroutine is woken by the round
   that sees the answer move, never resumed to re-read it.
5. A `Done` dep, or one already gone, is an answer: the coroutine goes
   straight back onto `runnable`.

A **stackful** task parks through `park_stackful`, and both parks classify the
dependency through one method, `TaskTable::owe_wake_on`. They differ only in the
queue a look-now goes to:

| Dependency | Owed | Look now |
|---|---|---|
| `Coro`, `Io`, `PrimitiveWait`, `Stackful`, `Handoff`, `OnLoan` | the waiter edge | — |
| `Timer` | the waiter edge *and* a deadline wake (`wake_at`) — the edge because a timer cancelled before it fires is removed, and the removal is what wakes the waiter to find it gone | — |
| `Thread`, `Offload` | the settle watch | — |
| `Done`, or absent, which the look turns into a raise | — | `runnable` for a coroutine, `runnable_stackful` for a task, and `park_stackful` answers `false` |

The answer is how the carrier tells "made progress" from "nothing can move
until something else runs".

---

## Handle counter

`handle_bind::mint_handle(owner)` is the single allocator. In one call it does
the `fetch_add` on the process-global `NEXT_SEQUENCE` **and** writes the
owner's tag into the handle's bits above `OWNER_SHIFT`, so a handle is never
observable without an owner, and `owner_of` reads it back with no table. Every
minting site in the runtime calls it; a site with no carrier to name passes
`HandleOwner::current()`.

- **The owner rides the handle.** The low `OWNER_SHIFT` (48) bits are the
  sequence, and the tag above them is 0 for `HandleOwner::Unbound` (a handle
  minted by a thread that is not a carrier) or the carrier's index plus one.
  Bit 63 stays clear, so every handle is positive. `owner_of` answers `None` for
  a value no mint produced.
- **The sequence starts at 1.** 0 is the "never spawned" sentinel a failed
  launch answers, `axle_common::abi::NO_TASK_HANDLE`: the runtime starts its
  sequence just above it, and sema writes it into a local whose handle a store gave
  to another owner, so the exit cancel finds no row.
- **It aborts rather than wrapping.** The mint aborts with a diagnostic once it
  would outgrow the bits below the tag: a silent id collision is the dangerous
  failure, not an abort.
- **Sequence numbers are never reused**, so no two handles are ever equal and a
  later mint can never hand out a handle a program still holds a copy of.

---

## See also

- [`thread-world.md`](thread-world.md) — the `spawn` path over `TaskEntry::Stackful`
- [`event-loop.md`](event-loop.md) — `TaskEntry::Coro/Done/Timer` path
- [`io-reactor.md`](io-reactor.md) — `TaskEntry::Io/Offload` path
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — the `Coro` and `Done` rows, from creation to removal
- `crates/4-runtime/axle_runtime/src/concurrency/task/table.rs` — implementation
