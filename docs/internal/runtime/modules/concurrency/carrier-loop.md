# Concurrency — the carrier loop and the task table

**What.** What a carrier does on each turn of its loop, what the two
`extern "C"` entries a program reaches (`axle_task_spawn_releasing`,
`axle_await`) do, how a `spawn` with no stack is launched, and where a thread
keeps the rows of the tasks it owns.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/carrier/` (`step.rs`,
`spawn.rs`, `launch.rs`, `drive.rs`, `drain.rs`) and `concurrency/task/table.rs`
(with `table_wake.rs`, `table_abandon.rs`, `table_write.rs`).

The loop's phases are the same for a stackful task and for a coroutine. The
stackful half of a step is `run_one_task` below; the coroutine half is
[`coroutines-and-blocking.md`](coroutines-and-blocking.md).

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/concurrency/`) | Entry point |
|---|---|---|
| One turn of the loop | `carrier/step.rs` | `run_step`, `run_one_task` |
| Inbox drains | `carrier/drain.rs` | `wake_round`, `settle_round` |
| `spawn` with a stack | `carrier/spawn.rs` | `axle_task_spawn_releasing` |
| `spawn` without one | `carrier/launch.rs` | `axle_coro_launch` |
| `await`, timed waits, driving | `carrier/drive.rs` | `wait_consumed`, `drive_until` |
| Where an idle carrier blocks | `coro/idle_park.rs` | `park_idle` |
| Rows of a thread's tasks | `task/table.rs` | `TaskTable`, `TaskEntry` |

## On this page

- [One step runs every phase](#one-step-runs-every-phase)
  - [The three drains are skipped on an idle step](#the-three-drains-are-skipped-on-an-idle-step)
  - [Why not "skip when starved"](#why-not-skip-when-starved)
  - [A busy step still looks at the reactor](#a-busy-step-still-looks-at-the-reactor)
  - [The task half runs under the task's own scheduler state](#the-task-half-runs-under-the-tasks-own-scheduler-state)
- [`concurrency/carrier/` — the loop and its two `extern "C"` entries](#concurrencycarrier--the-loop-and-its-two-extern-c-entries)
  - [`axle_task_spawn_releasing(entry, arg, result_kind, result_dtor, reclaim) -> i64`](#axle_task_spawn_releasingentry-arg-result_kind-result_dtor-reclaim---i64)
  - [`axle_await(handle) -> i64`](#axle_awaithandle---i64)
  - [`run_one_task`](#run_one_task)
  - [`axle_coro_launch`](#axle_coro_launch)
- [`concurrency/task/table.rs` — the per-thread registry](#concurrencytasktablers--the-per-thread-registry)

## One step runs every phase

`run_step` (`concurrency/carrier/step.rs`) runs **five phases** every step,
rather than the next only when the previous found nothing:

1. the wakes peers carried here — first, since each makes runnable a task a
   peer is blocked on;
2. the handoff drain;
3. the loans come back;
4. a coroutine round;
5. one task.

```text
run_step
  │
  ├─ inbox::take_posted ─yes─► wake_round ► settle_round ► loan::settle_round
  │                                   │
  ├─ look_at_reactor_on_budget ◄──────┘   (also reached when nothing was posted)
  ├─ coro_round::run_one_round
  └─ run_one_task
        own runnable stackful ─► injector::take ─► injector::reclaim
                                 (a peer's)        (our own, unclaimed)
  any phase progressed? ─no─► the caller parks (park_idle)
```

The fifth phase takes this thread's runnable stackful task first, then a task a
peer published, and last a task of its own that no peer took within
`RECLAIM_AFTER`. An injected coroutine frame runs its first segment here.

### The three drains are skipped on an idle step

The three inbox drains run only when something was posted since the last step
(`inbox::take_posted`, the inbox's `posted` flag). An idle step is the loop's
common case, and each drain would take the inbox's lock to find its queue
empty.

No post is lost to the flag:

- a producer raises it under the inbox's lock, after its push and before its
  notify;
- the carrier clears it *before* it drains — a push after the clear raises it
  for the next step, one before it is in this step's drain;
- the park ignores the flag and tests the queues under the lock.

The flag is read with a plain load before the swap that clears it, since almost
every step finds it down. A load too early to see a raise costs one step, never
a park: the park's test under the lock finds the push and returns.

### Why not "skip when starved"

- A coroutine round that keeps reporting progress would otherwise starve the
  task queue behind it for as long as it stayed busy.
- A task that never parks would starve the drain that makes its own dependency
  runnable.

### A busy step still looks at the reactor

The idle park is the only other place readiness is harvested, and a thread reaches it only once a step makes no progress. A thread whose coroutines resolve eagerly, or whose tasks never park, makes progress every step, so a socket armed beside them would never be told it is ready.

`run_step` therefore takes a non-blocking look at the reactor every `STEPS_BETWEEN_REACTOR_LOOKS` steps while a socket is armed (`coro_scheduler::look_at_reactor_on_budget`), filling `READY` for the round's `advance_io_round`. A thread with nothing armed pays a counter update per step and one reactor query per budget.

### The task half runs under the task's own scheduler state

The task half is entered under the task's own `RESUMING` / `PARK_DEP`, carried
on its block and traded with the thread's cells at the switch (see
`concurrency/task/`).

The reason: a drive loop can be reached from inside a coroutine resume (an
`await` in a ternary arm stays inline in the machine).
A task entered under that machine's id would have its own `axle_coro_is_done`
record a park dependency for a machine that never awaited the handle.


## `concurrency/carrier/` — the loop and its two `extern "C"` entries

The carrier is what a thread becomes when it runs tasks:

- `run_step` — the five phases above, the task half entered under the task's
  own scheduler state;
- `park_idle` when none of them made progress;
- the two `extern "C"` entries the language reaches.

A peer carrier (`carrier/serve.rs`) runs the same `run_step` loop. When a step
advances nothing it takes the idle park (`park_idle`), which waits on the
carrier's inbox until at most the nearest timer.

A park is also capped at the moment a task this carrier published becomes its to
take back (`injector::own_reclaim_in`, read by `park_with_cap` in
`coro/idle_park.rs`), and never exceeds `MAX_PARK`.

### `axle_task_spawn_releasing(entry, arg, result_kind, result_dtor, reclaim) -> i64`

The task door: every `spawn` lowers to it. `result_kind` / `result_dtor` are the release pair of the task's result — an `SLOT_DROP_*` discriminant and a class destructor, the shape `axle_coro_create` takes — run on a result nobody consumes (a `.timeout` that gave up, a handle dropped unawaited).

Sema names a release only for a target proven to hand its caller ownership of the value (`SpawnResult::Handed { unclaimed }`); for any other the pair says none, and the result is left to whoever owns it. `reclaim` is what the entry calls on `arg` when the platform refuses the task, null for a launch with no argument.

`axle_task_spawn(entry, arg)` is the same spawn naming no release, whose unconsumed owned result leaks; nothing the compiler emits calls it.

In order:

1. arms this thread's stack-fault path (`arm_once`, once per thread);
2. decides where the task will run (`carrier_registry::lend_target`, in [`carrier-registry.md`](carrier-registry.md));
3. takes a stack from the per-carrier `StackPool` (`stack::pool::take_idle`);
4. mints a handle **that carries the carrier owning its row in its own bits** —
   unbound when the spawning thread is no carrier (`handle_bind::mint_handle`);
5. prepares the block, handing it the task side's resume entry, and stamps the
   release pair on it (`TaskControlBlock::set_result_release`) — the block
   carries it to wherever the task finishes, and a loan carries it home;
6. files it — in this table, or published to the injector with a marker row left
   behind (`TaskEntry::OnLoan`).

It raises `IllegalStateException` and answers `0` on four refusals:

- the platform refusing the fault handler a task stack needs;
- the platform refusing the stack;
- a stack too small for the first frame;
- a thread whose task table is being destroyed and so cannot file the block
  (the lend path and the local one alike).

Codegen polls the exception slot right after the call, so the raise lands on
the `catch` around the `spawn`.

The handle is minted once the stack is in hand, so a refused spawn spends no sequence number.

Each refusal's message is `refusal::raise(Door::Spawn, …)`'s — `spawn: the platform refused to reserve a stack` — as every refusal of this runtime is: `concurrency/refusal.rs` holds one sentence per reason and one spelling per construct, so `await`, `Future::all`, `.timeout()`, `.join()` and the rest report the same reason in the same words.

The door is the caller's to name, because a symbol can serve two constructs: `axle_await` and `axle_coro_await` both answer for `await`, and the thread launch both `Thread::run` and a created thread's `.run()` reach is handed its door by whichever called it.

### `axle_await(handle) -> i64`

The only consumption verb for a task, and a door onto
`carrier::drive::wait_consumed`, which every consuming wait shares —
`axle_coro_await` included, which lives beside it in `carrier/drive.rs`: the
choice between parking and driving is the carrier's, so neither the coroutine
engine nor the task side names the other. Two modes, discriminated on
`current_task().is_some()`:

| Frame | Mode | What happens |
|---|---|---|
| inside a task | **parks** | `park_on` (in `concurrency/task/side.rs`) records the dependency and switches back to the carrier; the task resumes where it stopped |
| nobody's task — a synchronous `main`, an OS thread's body, a coroutine resume on a thread's own frame | **drives** | `drive_until_consumed`: the same consume, with a step of the loop and `park_idle` standing in for the switch |

**Before either, an awaiter takes back a task it lent that no peer has taken**
(`loan::take_back` → `injector::withdraw`) and files it runnable in its own
table: it has nothing to do until the result exists, so waiting for a peer —
or for `RECLAIM_AFTER` — only adds latency. The trade is placement: that task
runs on the awaiter's carrier rather than spreading, while the tasks spawned
and not yet awaited still go to whichever peer takes them.

**A plain frame's `sleep` drives too** when its thread has anything the loop
could advance — it is a carrier, its table holds an unsettled row, or something
is on its way to its inbox (`carrier::frame_has_work`): `__axle_sleep` runs
`carrier::drive_until(deadline)` rather than sleeping the thread, so a `main`
that polls a flag its tasks set, between sleeps, does not hold those tasks on a
carrier with no peer to run them. A frame with nothing to run sleeps the thread.

The reason a synchronous `main` can await at all is the second row: the
carrier's context is the frame that called this function.

**No wait on a task's stack drives a loop.** A loop there would run the
carrier's other tasks *above* the waiting one, and a wait cannot return before
every frame above it has: the earliest deadline would wait for the latest, and
a task awaiting one parked beneath it would wait for ever.

So the timed wait behind `.timeout` parks too — on the handle and on its
deadline at once (`park_until`, which registers `TaskTable::wake_at` before the
switch and takes it back after) — and the carrier frame below drives both.

Two consequences:

- every loop runs on a thread's own stack;
- the one task whose block is out of the table while a verb runs is the task
  running it, so its own handle is refused with a named
  `IllegalStateException` rather than waited on.

### `run_one_task`

Takes the block **out of the table** before switching in, so the map holds only
the suspended and the settled; it refuses to run with a task already bound —
the one-binding rule in [`stackful-tasks.md`](stackful-tasks.md) — switches, clears the binding, and reads the task's
`Yield` verdict.

Every verdict then goes to `concurrency/distribute/settle.rs`, which answers the one
question the loop does not ask: *whose* row the task's handle is.

| Verdict | What `distribute/settle.rs` does |
|---|---|
| `Parked` | re-files the block against its dependency (`park_stackful`) |
| `Waiting` | re-files it with **no queue entry** |
| `Finished` | files the result and returns the stack to the pool |
| `Unrecorded` | aborts: no path in the module performed this switch-out |

`Parked`, in more detail:

- an active dependency routes the block to its waiters;
- a timer also wakes it at a deadline;
- an offload or a thread settles without writing this table, and
  `TaskTable::wake_due` re-checks it each round;
- the block goes back onto `runnable_stackful` only when the dependency already
  has an answer.

A borrowed task that parks stays in the **borrower's** table. The module header
of `distribute/settle.rs` argues why.

`Waiting` has no queue entry because the dependency is a primitive that holds
its own waiters and makes them runnable by handle. The kernel channel is one.
The block is reachable through the handle that primitive keeps, and putting it
on a queue would only have it re-test a predicate nothing had changed.

`Finished` takes the raise the task left in flight. `resume_into_task` captured
it on the task's own side of the switch, before the hand-back traded that
exception state away; the model is polled, so the throw armed the slot while the
task ran. It then returns the stack to the pool, lowers the carrier's load, and
files the result with the release its spawn named:

- `Done` in its own table, when this thread owns the row;
- the owner's inbox (`loan::post_completed`), when another thread does.

### `axle_coro_launch`

The door of a `spawn` with no stack (`carrier/launch.rs`). It mints a handle and
files the machine without running it: lent to a peer when there is one, and
otherwise runnable in this thread's table.

- **The choice of who runs it is the task door's** (`spawn::lent_as`), so a
  burst of machines spreads as a burst of tasks does.
- **A refusal runs none of the body.** It tears the frame down, which releases
  the arguments moved into it and the block handed beside it, then raises
  `IllegalStateException` and answers `0`. Two refusals exist:

  | Refusal | When |
  |---|---|
  | `FrameTooSmall` | the frame block is null, or shorter than its state word |
  | `TaskTableDestroyed` | no table and no peer queue took the frame |

- **A `FrameTooSmall` refusal is checked before any handle is minted**, so it
  spends no sequence number.
- **It counts as load.** The carrier that takes the machine holds it until it
  ends (`carrier_registry::note_finished`), as it does a stackful task.

## `concurrency/task/table.rs` — the per-thread registry

Registry of the in-flight tasks **of one thread**. The instance lives in
`thread/tasks.rs`'s `thread_local!` `TASKS`, so it is reached by a plain borrow, never
a lock.

`TaskEntry` — `Stackful` / `Thread` / `Coro` / `Done` / `Timer` / `Io` /
`PrimitiveWait` / `Offload` / `Handoff` / `OnLoan`.

`PrimitiveWait` is a machine's wait on a lock, a permit, a latch, a channel or a
thread's end. The loop never settles it: the machine's guard does
(`coro/primitive_wait.rs`).

**`OnLoan`** is the marker a carrier leaves where a lent task's block was: the
handle stays *pending* rather than absent, so an `await` on it waits and
`isAlive` answers `true`, and every non-consuming reader (`isAlive`,
`axle_coro_is_done`, `try_consume_raw`, `axle_coro_wait_until`,
`axle_coro_cancel`, `wake_handle`) has an arm for it.

Storage and indices:

- a `HashMap<i64, TaskEntry>` (the crate's seedless `hash::FxBuildHasher` over
  the dense monotonic `i64` handle);
- four secondary indices — `runnable`, `runnable_stackful`, `timers`, `waiters` —
  that let the scheduler skip the full scan on each round;
- two wake registries for parked tasks — `task_deadlines` and `settle_watch`
  (`task/table_wake.rs`) — spent by `wake_due` at the start of every coroutine
  round: a timer, an offload and a thread settle without writing a row, so a
  task parked on one is filed with no queue entry and woken when the answer
  has moved, rather than switched into on every step to re-read it;
- the abandoned handles and the outcomes their tasks settled
  (`task/table_abandon.rs`): a verb reads a row through `TaskTable::row`, which
  hides an abandoned task, and `insert_done` diverts its outcome to a release
  the round runs once the table borrow is dropped (`thread::release_abandoned`),
  and the thread's teardown runs before it destroys the table — the outcomes
  sit beside the rows, so dropping the table would free them unreleased;
- the threads `Thread::create` prepared and nothing has started yet.

**The two runnable queues are separate** because the two engines drain them
separately, and `wake_waiters` returns each waiter to **the queue of its own
kind** — a task written into the coroutine queue is skipped there and never runs
again, which is a task parked forever rather than a crash.

**Over-complete by design.** An index may hold a stale handle; the map lookup on
consumption is the correctness check, never a precise-removal invariant. The
`O(N)` → `O(active)` optimisation rides on that.

| Function | Role |
|---|---|
| `wake_handle` | the wake decision for a single handle |
| `wake_waiters` | the same for every waiter of a settled dependency — a handle whose entry is gone rides onto the over-complete queue exactly as a stale coroutine id does |
| `park_waiting` | files a suspended block back with **no queue entry at all**, for a dependency this table holds no row for: the primitive that keeps the waiter is what makes it runnable again, through `wake_handle` |
| `insert_coro`, `insert_stackful`, `insert_io`, `insert_timer`, `insert_plain` | add entries. `insert_plain` files a row with no scheduling index, such as `Offload` or `PrimitiveWait` |
| `insert_settled`, `insert_done` | transition an entry to `Done`, waking its waiters — or, for an abandoned task, hand its outcome to the deferred release |
| `park_stackful`, `park` | file a parked task, or a yielded coroutine, back against its dependency through the one classification both share (`owe_wake_on`): a waiter edge, a deadline wake, or a settle watch; queued to look now only when the dependency already has an answer |
| `take_stackful` | removes and returns the next runnable block, so it is absent from the map for as long as the carrier runs it |

**There is no IO index**: "which fds fired" is answered by `io_poller`, and the
reactor takes the entry by handle (`remove_io`).

An `Offload` is driven by `is_finished` rather than by a round; a `Handoff` is
not, which is the whole of what separates the two kinds — see
`concurrency/blocker/` in [`coroutines-and-blocking.md`](coroutines-and-blocking.md).



## See also

- [`../../../concurrency/spawn-backing.md`](../../../concurrency/spawn-backing.md): which launch door a `spawn` reaches, `axle_coro_launch` or `axle_task_spawn_releasing`.
- [`../../../concurrency/coroutine-lifecycle.md`](../../../concurrency/coroutine-lifecycle.md): a machine's run through this loop, from its first segment to its teardown.
- [`stackful-tasks.md`](stackful-tasks.md): the stack and switch a task runs on.
- [`carrier-registry.md`](carrier-registry.md): which carrier a handle belongs to, and the pool.
- [`injector-and-loans.md`](injector-and-loans.md): how a task crosses to a peer carrier.
- [`waits-and-parking.md`](waits-and-parking.md): the parks a task takes inside `park_on` and the wakes that release it.
- [`../concurrency.md`](../concurrency.md): the index.
