# Concurrency — coroutines, the reactor park and blocking offload

**What.** How a coroutine's state machine is resumed, how readiness from the
reactor and the idle park reach a thread, and how a blocking call leaves the
carrier for a worker thread while its task parks.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/coro/` (the round, the
scheduler and its park, the IO poller, the offload pool and its gate),
`concurrency/blocker/` (the handoff door) and `concurrency/carrier/drain.rs`
(`settle_round`).

A coroutine is the backing of a machine. It is resumed by the thread's round,
not by a carrier switch, and it has no stack to park. It waits on a primitive
through that primitive's `poll_*` form
([`waits-and-parking.md`](waits-and-parking.md)); a body with a wait that has no
such form keeps a stack
([`spawn-backing.md`](../../../concurrency/spawn-backing.md)).

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/concurrency/`) | Entry point |
|---|---|---|
| One resume of every runnable machine | `coro/round.rs` | `run_one_round`, `start_one` |
| A wait on a lock, latch, channel | `coro/primitive_wait.rs` | `register_wait`, `PrimitiveWait` |
| Where the idle thread blocks | `coro/idle_park.rs` | `park_idle`, `ParkSignals::door` |
| A blocking call leaving the carrier | `blocker/handoff.rs` | `hand_off_blocking` |
| The worker pool | `coro/offload/pool.rs` | `submit_handoff` |
| The result coming back | `carrier/drain.rs` | `settle_round` |

## On this page

- [The coroutine backing](#the-coroutine-backing)
  - [What a coroutine block holds](#what-a-coroutine-block-holds)
  - [A cancel gives up the wait, never the work](#a-cancel-gives-up-the-wait-never-the-work)
  - [`coro/io_poller.rs` declares the reactor rather than holding it](#coroio_pollerrs-declares-the-reactor-rather-than-holding-it)
  - [`coro/scheduler.rs` — the reactor step and the park](#coroschedulerrs--the-reactor-step-and-the-park)
- [`concurrency/blocker/` — a task handing a blocking call to a worker](#concurrencyblocker--a-task-handing-a-blocking-call-to-a-worker)
  - [The door answers by value](#the-door-answers-by-value)
  - [Only the carrier touches the task table](#only-the-carrier-touches-the-task-table)
  - [The round](#the-round)
  - [One pool, two submit doors](#one-pool-two-submit-doors)

## The coroutine backing

Files: `concurrency/coro/`, `concurrency/coro/scheduler.rs` and `scheduler/`,
`concurrency/coro/idle_park.rs`, `concurrency/coro/round.rs`,
`concurrency/coro/io_poller.rs`.

One cooperative **event loop per thread**, split into focused sub-modules.

| Module | Holds |
|---|---|
| `coro/types.rs` | `CoroTask`, `CoroFrame`, `CoroOrigin`, `SlotDrop`, `THREAD_POLL_TICK`; see [below](#what-a-coroutine-block-holds) |
| `coro/round.rs` | the round: every runnable machine resumed once, and `start_one`, the first resume of one just called or taken off the injector |
| `coro/settlement.rs` | what a resume's outcome becomes: a parked row, a `Done` row, a borrowed result posted home, a frame torn down |
| `concurrency/result_drop.rs` | `ResultDrop` — how a discarded value is released (a resolved handle's result, a join's element), decoded once from the ABI discriminant a coroutine, task, join element or inbox loan carries |
| `coro/io.rs` | `IoPollable` trait (`interest` / `try_complete`), `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` (stdlib entry points for non-blocking socket ops) |
| `coro/offload/outcome.rs` | `OffloadOutcome` and the write-once `OffloadSlot` a worker publishes into |
| `coro/offload/job.rs` | one job and where its outcome goes: it runs, a full queue refuses it, or it is skipped because nobody waits for it ([`limits.md`](limits.md)) |
| `coro/offload/pool.rs` | the **elastic** pool draining one job queue, libuv-style: `OFFLOAD_POOL_SIZE` workers kept for good, one more started when a job finds none idle, up to `OFFLOAD_POOL_MAX`, and a grown worker idle for `IDLE_RETIRE` leaving. A worker is reused across jobs and drains its exception slot around each one — and it names no process-wide state, so a test drives its own instance |
| `coro/offload/gate.rs` | the first-call gate, a `sync::PublishOnce`: `pool()` starts, `started_pool()` only peeks, without a lock |
| `coro/offload/mod.rs` | `register_offload`, `submit_handoff` (the second submit door), `has_pending`, `wait_for_completion` |
| `coro/consume.rs` | what a wait asks of a handle — `consume_or_raise`, `try_consume` / `try_consume_raw` — and `axle_coro_cancel` (runs the handle's `ResultDrop`, or abandons a live task). The waits themselves are the carrier's: `wait_consumed` (a task parks, a frame with no task drives this thread's carrier step until `handle` resolves), behind `axle_coro_await`, and `axle_coro_wait_until` (behind `.timeout`: a task parks on the handle and the deadline, a frame drives the same step deadline-bounded; only an OS-thread handle raises) live in `carrier/drive.rs` |
| `coro/join.rs` | the `Future::all` collector over a set of child tasks (`axle_join_begin` / `_step` / `_count` / `_results` / `_finish`; wait-for-ALL, raise-first-by-array-order) |
| `wait/sleep.rs` | `sleep_in_task`, the one task-side sleep — a timer awaited, which the program's own `sleep` (`ffi::__axle_sleep`) reaches |
| `coro/create.rs` | `axle_coro_create(resume, frame, size, frame_drops, frame_drop_count, result_kind, result_dtor)` (registers a state machine, ownership of the frame transfers to the table), `axle_timer_create`, `axle_deadline` (the instant `ms` from now), `axle_coro_is_done_by` (the same peek, also over once its deadline has passed) and `axle_coro_is_done` (non-driving peek; an absent handle — unknown, consumed, abandoned, the running task's own, or no table — answers ready so the consume raises; records a `PARK_DEP` when seen not ready during a resume) |

**What a coroutine can wait on.** A handle — a timer, another coroutine or
task, an OS thread, an offload, a socket — through the peek and the park on
its dependency, woken by what the dependency owes it, never re-read each
round. Every wait-list primitive, through its `poll_*` form
([`waits-and-parking.md`](waits-and-parking.md)). A `synchronized` key has no
such form: a coroutine that contends one waits in place.

### What a coroutine block holds

`CoroTask` keeps two things:

| Field type | What it says |
|---|---|
| `CoroFrame` | the resume function, the frame the block owns, and the arguments handed to it |
| `CoroOrigin` | how it began: called, or launched by a `spawn` |

`SlotDrop` says how one frame slot is released at teardown: a value, an array,
or a join's collector. The rest of what the block reads is declared beside its
owner and re-exported by `coro/types.rs`, so the block never names the
coroutine engine: `ResultDrop` (`concurrency/result_drop.rs`), `StashedException`
(`exception/stash.rs`), and the `RESUMING` and `PARK_DEP` cells
(`concurrency/resume_cells.rs`), which a stack switch parks with its context
through `task/context_state.rs`.

### A cancel gives up the wait, never the work

`axle_coro_cancel` abandons a coroutine as it abandons a stackful task
(`TaskTable::abandon`): the handle reads as consumed, the machine runs on to its
end, and `insert_done` diverts its outcome to a release. The row stays, so a
cancel issued while the round holds the machine — a sibling's `.timeout`
expiring in the same batch — needs no second rule.

A `Future::all` waiting for a child is dropped instead
(`CoroTask::is_waiting_join`). It runs no code of the program, and keeping it
would hold the values it collected until its slowest child ends. Its children are
given up in turn, by the same verb. One the round is running is abandoned like
any machine.

### `coro/io_poller.rs` declares the reactor rather than holding it

The `extern "C"` entry points of
[`axle_reactor`](/crates/4-runtime/axle_reactor/README.md), which owns
the thread-local persistent `Poller` from the `polling` crate (epoll / kqueue /
event ports / IOCP behind one API) and answers `arm` / `rearm` / `disarm_key` /
`disarm` / `wait_ready` over oneshot registrations keyed by the handle. A handle
is one registration carrying a set of waiter keys: `disarm_key` releases one
waiter and `disarm` the whole handle, which is what the last key's release
leaves.

The stdlib socket seam (`native/net/sys/sock.rs`) never names the reactor. It
reaches the two C entries this module exports — their spellings in
`axle_common::abi::io_symbol` — because a registration belongs to the carrier
that armed it, and a socket can be dropped or closed from any thread:

- `axle_io_release_socket`, from `Sock::drop` before the descriptor closes, so
  a registration never outlives the handle it names. It drops the dropping
  thread's registration alone — a pending IO future holds its own share of the
  `Sock`, so the last drop happens on the carrier that settles it — and deletes
  every close notice still naming the socket from every thread's mailbox, and
  its closed mark, so neither can be read as the close of the next socket to
  take the number;
- `axle_io_abandon_socket`, from a `close()` that leaves the descriptor to
  futures still holding it: the socket is marked closed and posted to every
  event-loop thread's mailbox (`coro/io_abandon.rs`) and each one's wait is
  ended, and each thread's next `wait_ready` drops its own registration on that
  socket and answers the keys it held as ready, without blocking. A thread that
  arms the socket before it has a mailbox reads the mark when its mailbox is
  minted, so the close is not lost to it. The round attempts those futures,
  which find the socket closed and settle with the raise their awaiters catch.
  The full mechanism is in
  [`../../../concurrency/io-reactor.md`](../../../concurrency/io-reactor.md).

The queue is a crate of its own because `polling` reaches `std`: across a C
boundary it is invisible to this crate's dependency graph, and the archive weighs
nothing in a program that names no `axle_reactor_*` symbol.

**`arm` and `rearm` answer `Armed::{Watching, Unwatched}` rather than nothing**:
readiness is the only thing that ever attempts a pending IO operation again, so
an fd no queue watches is an operation no round can advance, and every caller
settles it as a raise instead of parking on it.

### `coro/scheduler.rs` — the reactor step and the park

`scheduler.rs` is wiring over `scheduler/`: `reactor_advance.rs` owns `advance_io_round` and the orphan settlement, `capture.rs` owns `settle_io` and `capture_pending`, `registration.rs` `register_ready`, `look_budget.rs` the budgeted look, and `messages.rs` the wording of the three IO raises.

The park — `park_idle` / `park_idle_until`, capped by `MAX_PARK` = 50 ms — is its child `coro/idle_park.rs`, re-exported from it. The coroutine resume engine (`run_one_round`) lives in `coro/round.rs`.

The park has no fd to watch when the pending work is a timer, a thread join, an
offload or a handoff, so it **picks the wake that fits** — the first row that
holds, a pure decision (`ParkSignals::door`) unit-tested apart from any park:

| Outstanding | Park on |
|---|---|
| an armed fd | the event queue — and anything posted to the inbox ends that wait too, through the queue's notifier |
| a handoff, a lent task, a carried wake, a frame registered on a primitive, an OS thread this thread filed | the carrier's own inbox |
| an offload | the pool's process-wide completion `Condvar` |
| nothing of the above, on a carrier of the pool | the carrier's own inbox, which a publish nudges |
| none | a plain sleep to the nearest deadline |

**The notifier.** A thread blocked in the kernel's event queue cannot hear a condvar, so `CarrierInbox::park_in_reactor` installs a clone of the queue's `Arc<Poller>` (`axle_reactor_notifier`, held as `io_poller::ReactorNotifier`) in the inbox's state under its lock, only after finding nothing arrived.

Every producer (`nudge`, `kick`, `post_loan`, `post_wake`, a thread's end) notifies it while it is installed, still under the lock; a notify sent before the wait blocks makes it return at once. It is dropped when the park ends, so no notifier outlives the queue it names.

The inbox wins when both are outstanding — its kick is what wakes *this* thread
for its own work, where a completion reaches a condvar shared by the whole
process — and the offload it passes over is not stranded by the choice: it is
re-checked at the `MAX_PARK` cap like everything else there.

Either way the tick stretches from the short `THREAD_POLL_TICK` to `MAX_PARK`, on
the argument that the wait has a real wakeup behind it.

**A park that ends at a deadline is served at the clock's resolution.** When the park's length is a deadline something is owed — a timer of this table, a task's own wake, a bounded wait's cap — rather than a tick, a reclaim or the ceiling (`ParkEnd::Deadline`), the inbox door goes through `inbox::park_on_inbox_until`.

Where a condition variable's timeout is served at the scheduler's tick (`COARSE_WAIT`: Windows), the park waits on the inbox until one tick short of the deadline and sleeps the last tick on the high-resolution sleep, after a look at the inbox.

A post landing inside that last tick waits at most the tick — the bounded price of a task's `sleep(1)` lasting a millisecond rather than a scheduler period. Where the wait is already precise, `COARSE_WAIT` is zero and every park stays on the inbox.

A throwing machine's in-flight exception is captured into `Done { exception }`
and re-stashed via `__axle_throw` when its awaiter consumes the handle.


## `concurrency/blocker/` — a task handing a blocking call to a worker

A blocking call with no readiness fd a `poll(2)` could subscribe to — a name
lookup, a synchronous network round trip — cannot run on a carrier: it would park
the whole thread and with it every task sharing it. Such a call goes to the
offload pool, the submitting task parks, and the carrier keeps running its other
tasks until the work is done.

- `blocker/handoff.rs` is the door (`submit`, `hand_off_blocking`), and all the
  folder holds: nothing below it names it.
- `concurrency/inbox/` is where the completion lands — a module of its own,
  below everything that posts to it or drains it.
- `concurrency/carrier/drain.rs` is the carrier's side: `settle_round` turns a
  kick into a settled row, `wake_round` applies a wake a peer carried here.

Two doors submit to the pool: the coroutine client (`register_offload`) and `submit_handoff`, which is what `hand_off_blocking` reaches. The coroutine path is the first.

The second is what `axle_stdlib`'s blocking natives call, so an accept, a connect, a read or a write, a name lookup or a `Process.waitFor` leaves the carrier rather than parking it — every one goes through one helper (`native/net/blocking.rs`) so a new one cannot route differently by accident.

### The door answers by value

`hand_off_blocking` (`blocker/handoff.rs`) is the one door, `pub` for
`axle_stdlib`'s natives to reach with their values already in hand — a socket
pair, a resolved address — and it answers them back by value rather than
widened into a handle.

The closure runs in the calling frame, with no handoff filed, only when the
thread has no task bound and an empty task table (`may_run_in_place`). Anywhere
else it goes to the pool.

A generic `T` has no reading on a call that raised, so the door answers
`Option<T>`: **`None` is a claim about the caller's exception slot — the pair is
armed** — and `Some(value)` is the only way a value comes back. Two cases reach
it: a closure that raised (a raise arms the worker's slot and returns, so a value
exists and is simply not the answer) and a closure that panicked (the worker
funnels the unwind into an error outcome so the pool survives and the caller
still reads a diagnostic).

The value itself rides a cell beside the outcome on both paths, never the outcome's widened result: an error outcome is what the consume path raises from, and it drops the result and its release on the floor — a value parked there would leak. One allocation per blocking call, against the syscall the call wraps.

The in-place arm asks `axle_has_exception` rather than answering the value it already holds, so the two paths answer the same question, and it reads the slot without consuming it — the caller's own poll still finds the pair.

The exception crosses as a `(class, message)` pair lifted off the worker's own
slot, armed on the carrier by the drain, and read by
the poll the boundary's caller makes after the call — which is why the raised
case hands a value back rather than unwinding through the Rust frame.

**A Rust caller decides what the armed pair becomes.** `None` says the slot is
armed; it does not say the caller must leave it alone. The stdlib helper has
two doors over it:

| Door | Does with `None` | For a native whose surface… |
|---|---|---|
| `offload` | maps it to `AxleError::AlreadyRaised`, which the shim's raising helper leaves alone, so the armed pair reaches the caller's own post-call poll | declares the raise |
| `call_or` | answers a fallback value, and takes the armed raise off the slot and frees it | declares none — a raise left armed would be polled by the next unrelated call that does poll, and caught as its own |

### Only the carrier touches the task table

A worker runs a closure and publishes an outcome; it never reaches into a table, never names a handle it was not given, and never wakes a task. What it does instead is push the handle onto the submitting carrier's inbox and notify it — the one thing the two threads share — and the carrier's own `settle_round` turns each kick into a settled row.

The table is thread-local, so this is not a style: a worker writing to it would be writing to its own.

A carrier id and a registry exist, and one lookup: a task of this carrier's may
be running on a peer (`concurrency/carrier/registry.rs`, see [`carrier-registry.md`](carrier-registry.md)), and the result
then has to find its way back to the inbox the carrier drains.

Who touches a table:

- the owner is still the only writer of its own rows — a borrower posts a result
  on the owner's inbox and touches nothing else;
- the registry exists so a result can *name* a carrier, never so a task can move;
- a parked borrowed task stays where it parked, because everything that can wake
  it is the borrower's; see `concurrency/distribute/settle.rs`.

### The round

```text
task (carrier)                                   worker thread
  hand_off_blocking(work)
    │ submit: note_submitted, file Handoff row
    ├──────────── job(inbox, handle) ───────────► run work
    │ park the task                                │ publish into OffloadSlot
    ▼                                              │ kick the inbox
  carrier runs other tasks ◄───────────────────────┘
    │ settle_round: read the slot, insert_settled ► wake_waiters
    ▼
  the task resumes and reads the value or the armed raise
```

1. `submit(work)` counts the handoff on the inbox (`note_submitted`), files
   `TaskEntry::Handoff { slot }` on the submitting thread, and hands the pool a
   job carrying the inbox clone and the handle.
2. The count and the row both land before the job reaches the pool: a kick for
   a row nobody filed is a result dropped on the floor, and a kick counted after
   the job was handed over could leave the counter permanently non-zero — not a
   lost pass, but every later park of that carrier paying the long ceiling for a
   handoff already settled.
3. The worker publishes into the slot and *then* kicks, the same order the pool's
   broadcast keeps, so a woken carrier always has an outcome to read.

`settle_round` (`carrier/drain.rs`) drains the inbox and, per kicked handle, reads the published
outcome and files it through `insert_settled` — the same single-acquisition
settle the IO round uses, and the same call that runs `wake_waiters`, so the
parked task is made runnable by the settle itself. A handle that is not a
`Handoff` row (consumed or cancelled while the job ran) is dropped from the queue
and counted as settled all the same.


### One pool, two submit doors

`pool.rs` carries a second submit door, and `job.rs` a `Completion` enum naming where a
finished job's outcome goes:

- the coroutine client publishes and broadcasts the process-wide condvar;
- a handoff publishes and kicks one carrier's inbox.

Only the broadcast kind moves `in_flight`, since that counter is what
`has_pending` reads to decide whether a park on the *completion condvar* can pay
off, and a kick never notifies it. Lazy start and the first-call gate apply to
both doors alike.



## See also

- [`../../../concurrency/coroutine-lifecycle.md`](../../../concurrency/coroutine-lifecycle.md): one coroutine from its source to its teardown, runtime steps included.
- [`../../../concurrency/spawn-backing.md`](../../../concurrency/spawn-backing.md): why a `spawn` lands on a frame with no stack, and when it takes a stack.
- [`carrier-loop.md`](carrier-loop.md): the step that runs `run_one_round` as its coroutine phase.
- [`waits-and-parking.md`](waits-and-parking.md): the inbox a worker's completion lands on, and the waits a coroutine must not take.
- [`limits.md`](limits.md): the offload pool's cap and the blocking-call limits.
- [`../../../concurrency/io-reactor.md`](../../../concurrency/io-reactor.md): the reactor's full mechanism.
- [`../concurrency.md`](../concurrency.md): the index.
