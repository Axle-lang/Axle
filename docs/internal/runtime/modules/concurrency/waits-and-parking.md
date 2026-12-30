# Concurrency — waits, parking, channels and wakes

**What.** Which waits park a task rather than hold its thread, how a wait is
registered and released, what a channel does on a full or an empty queue, how
an inbox is drained, and where a wake for a task on another thread goes.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/wait/`,
`concurrency/channel/`, `concurrency/inbox/`, `concurrency/thread/wake.rs`,
`concurrency/task/side.rs`.

A wait here is two things, chosen by the frame that makes it: a task parks, a
plain frame drives its thread's loop. A wake is a permission to look again,
never a transfer of the value.

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/concurrency/`) | Entry point |
|---|---|---|
| Leaving a task's stack | `task/side.rs` | `park_on`, `park_until`, `park_waiting` |
| Waiting on a predicate | `wait/drive.rs` | `wait_until`, `poll_or_park` |
| The channel | `channel/` | `state.rs`, `recv.rs`, `send.rs` |
| Waking a task on any thread | `thread/wake.rs` | `wake_task_homed` |
| What a thread is owed | `inbox/mailbox.rs` | `CarrierInbox`, `has_outstanding` |

## On this page

- [`concurrency/task/side.rs` — the routes that leave a task's stack](#concurrencytasksiders--the-routes-that-leave-a-tasks-stack)
- [`concurrency/channel/` — the kernel channel a task waits on](#concurrencychannel--the-kernel-channel-a-task-waits-on)
  - [Birth and closing](#birth-and-closing)
  - [Capacity is a channel-wide fact, not a rendezvous](#capacity-is-a-channel-wide-fact-not-a-rendezvous)
  - [The two verbs that do not wait answer the same questions, flattened](#the-two-verbs-that-do-not-wait-answer-the-same-questions-flattened)
  - [The waiter queues are non-consuming, and the value moves at the return of `recv`](#the-waiter-queues-are-non-consuming-and-the-value-moves-at-the-return-of-recv)
  - [`state.rs` — the one lock](#staters--the-one-lock)
  - [`recv.rs` and `send.rs` — the two resume paths](#recvrs-and-sendrs--the-two-resume-paths)
  - [A wake finds the thread that parked the task](#a-wake-finds-the-thread-that-parked-the-task)
- [The wake door: `wake_task_homed`](#the-wake-door-wake_task_homed)
- [`concurrency/thread/wake.rs` — where a wake goes](#concurrencythreadwakers--where-a-wake-goes)
- [`concurrency/inbox/` — one lock for every queue](#concurrencyinbox--one-lock-for-every-queue)
  - [A late wake still lands, and the drain is idempotent](#a-late-wake-still-lands-and-the-drain-is-idempotent)
- [`concurrency/wait/` — waiting without holding the thread](#concurrencywait--waiting-without-holding-the-thread)

## `concurrency/task/side.rs` — the routes that leave a task's stack

The frame a task runs on is not the frame its carrier runs on, and this module is
the half that runs there.

| Entry | Role |
|---|---|
| `resume_into_task` | the entry every task's stack begins at — `Stack::prepare_resume` lays a frame that calls it, so it is reached the way a C function is. It runs the body off the block parked in that frame, records the result in `YIELD`, and hands back. |
| `park_on` | the suspension every consuming wait takes inside a task (`wait_consumed`, under `axle_await` and `axle_coro_await` alike): records the dependency, switches back to the carrier, and re-checks on the way back in, because a wake is a permission to look and never a transfer. |
| `park_until` | the same wait bounded by a deadline — `axle_coro_wait_until` from a task: registers `TaskTable::wake_at(deadline)` before the switch and parks on the handle, so whichever comes first makes it runnable; takes the wake back when the wait ends; consumes nothing. |
| `park_waiting` | the one a wait on a primitive that keeps its own waiters takes — the caller has already registered this task with whatever will wake it, so the carrier files the block back with no queue entry, and the task re-reads the predicate it registered under when it runs. |
| `suspend` | the single place that reads the binding and the carrier frame, parks this context's arena on the one control is handed to, and switches. Every route above goes through it. |

**Every route here parks; the carrier frame below is what drives** — the reason
is under `axle_await` in [`carrier-loop.md`](carrier-loop.md) (no wait on a task's stack drives a loop).

**Entry invariant.** A frame running on a task's stack, with this thread's
carrier frame recorded in `SWITCHER`. A null one is control handed to nothing,
which each route refuses with a diagnostic.

`SWITCHER`, `YIELD` and the `Yield` verdict type are declared here, not in the
carrier's step that writes the first and reads the second: the carrier names
the task side to run a task, and a task side that named the carrier back for
its own cells would close a cycle between the two.

**Neither suspension returns** — a task that returned would land on the resume
trampoline's `ud2`, because there is nothing above it to return to.

**`suspend` reads the binding and the carrier frame on each call**, rather than
taking them from its caller: passing the block back to the table between two
parks reconstructs it and mints a new capability to the same address, so a
pointer kept from before that is a pointer the reconstruction invalidated.

Every route parks the live arena on the context it hands control to *before* the
switch (`hand_arena_back`), which is the ordering the carrier's side of the
handoff relies on; the slot's layout is `mem/arena/slot.rs`.

## `concurrency/channel/` — the kernel channel a task waits on

The primitive a user-facing channel is built on, and the reason it exists is the
one thing a task must never do: **block the thread it shares**.

A channel that parked the OS thread on a `Condvar` would be right for two
threads and wrong for two tasks of one carrier. Here a receive with nothing to
take suspends the calling task and hands control back to its carrier, and a
send that finds a full queue does the same until a receive frees a slot; a plain
frame drives its thread's loop instead.

### Birth and closing

`Channel::unbounded()` and `Channel::bounded(capacity)` build an open channel. `Channel::close()` sets `closed` once — the only transition that matters is the one into it — and wakes every waiter on both lists, because nothing else ever will: a receive that then finds the queue empty answers end of stream, and a parked send answers closed. `close` is idempotent.

The stdlib's channel classes close their kernel when the last handle to it drops, so a channel nobody can send on any more ends the receives parked on it.

### Capacity is a channel-wide fact, not a rendezvous

`bounded(capacity)` reads a capacity of zero as one. A true rendezvous — a send
completing only once a receiver has taken the value — is a different
synchronisation contract, and answering it anyway fails worse than granting the
slot: a silent deadlock, or every send refused for room the channel in fact has.

`try_send` at capacity answers *full* and never *closed*: the two are opposite
advice to the caller, one saying to come back and the other never to.

### The two verbs that do not wait answer the same questions, flattened

A non-blocking receive still tells an empty queue from a dead channel and takes
the value at the head when one is there, and its pop is a pop: it frees the slot
a parked send waits for and wakes one.

The waiting verbs' answer types are split rather than shared — `SendOutcome` for
the verb that waits for room, `SendAttempt` for the one that does not — because
*full* is a step in the waiting verb's resume path and never an answer to its
caller, so a single type would force it to carry a variant it cannot produce.

### The waiter queues are non-consuming, and the value moves at the return of `recv`

**A wake makes a waiter *ready*:** it carries no value, and the woken task goes
back onto its carrier's runnable queue and re-tests the channel under its lock
when it runs.

What that buys: **no value is ever reserved for a task** — the value a woken
receive takes is the one it finds at the head when it runs, so no two receives
can be handed the same value, and a value never waits on a task that stopped
waiting. The lists are FIFO (`wait::WaitList`), so the longest-parked waiter is
the one a release wakes first.

The sending side follows the rule in the same direction: a task parked with a
full queue holds its own value in its frame, and the wake that releases it
carries nothing — the woken send re-tests, finds room and queues the value
itself.

### `state.rs` — the one lock

Holds the whole of what a receive and a send decide on:

- the values sent and not yet taken;
- the waiters for one (`recv_waiters`) — a task by its handle, a plain frame
  by its thread's inbox;
- the waiters for room (`send_waiters`);

beside it, the `closed` flag that answers whether an empty queue is momentary or
final, and the capacity.

Every release path goes through **the one lock** — a send publishing a value, a
receive popping one, and `close`.

- A receive parked on an empty queue has to hear end of stream, and a send parked
  on a full one has to hear that too, since the two are the same transition:
  `close` owes the two wakes alike.
- A pop is the other direction, freeing the one slot that releases a parked send,
  and it wakes exactly one such waiter per value taken, whether it was a waiting
  receive or a non-blocking one.

The waiters are taken out from under the lock and woken after it is released: a
wake touches the carrier's table, and the woken tasks take this lock again on
their way back in.

### `recv.rs` and `send.rs` — the two resume paths

Both are `wait::wait_until` over the channel's lock: each trip re-tests the
predicate under the lock and parks again when it does not hold. Which of parking
and driving a call takes is decided by the frame that makes it, exactly as
`await` does: a task registers on the list and parks through
`task_side::park_waiting`, and a frame with no task binding — a synchronous
`main`, a `Thread::run` body — registers its thread's inbox on the list and runs
this thread's loop between two looks, parking on that inbox, which the release
nudges.

The waiter is registered under the same lock the other side takes to queue its
value and collect its waiters, so a wake cannot land between the test and the
registration; and the switch follows immediately, so nothing of this thread runs
between the registration and the carrier's filing of the block back.

### A wake finds the thread that parked the task

The task table is thread-local, so a wake runs against the *waking* thread's table: a send or a receive made on another thread misses the row of a task parked on this one. The miss is **posted** rather than dropped: the waiter in the channel's queue is `Waiter::Handle { handle, home }`, and `home` is the inbox of the thread that parked the task, taken when it registered.

`wake_task_homed` applies the wake locally when the row is here and otherwise posts it to `home`, whose drain makes the task runnable once it has switched out and its row exists. The section on the wake module below walks it.

The channel itself is shareable; the handle of the task parked on it is not
something the channel ever hands out, so the route only ever carries a wake for
a task that registered itself.

**A thread outside the pool is reached like any carrier.** A task such a thread
took back from the injector, or filed in its own table, parks in that thread's
table, and its waiter names that thread's inbox, so a release from a carrier
posts there. Nothing is looked up by handle: no owner tag could name that thread,
which is why a route keyed on the handle's owner tag cannot deliver the wake.

**A borrowed task is covered by the same route.** A task of carrier 0's running
on carrier 1 that sends on a channel whose receiver is parked in carrier 0's
table spends its wake against carrier 1's table, finds no row, and posts to the
inbox the receiver's waiter named. What the loan path does not do is widen that
reach — a loan carries a block and a result, never a handle a program could name.


## The wake door: `wake_task_homed`

`wake_task_homed(handle, home)` is **the one door** that makes a waiting task
runnable. Every primitive's release and a channel's close go through it.

It is published from this module and routed by `thread/wake.rs`, below.

## `concurrency/thread/wake.rs` — where a wake goes

A primitive a task parks on is released by whichever thread runs the code that
releases it, and the table a task parks in is the one holding its **block** — the
borrower's, when the task was handed to a peer before it ever ran, or the
awaiter's, when it took the task back. A miss in this thread's own table is
therefore not a failed wake but a wake owed elsewhere.

- **The waiter names the thread.** A task registering on a `WaitList` records the
  inbox of the thread it is parked on (`Waiter::Handle { handle, home }`,
  `inbox::current_inbox()` at registration). A block that has run never moves, so
  the inbox is right for as long as the wait lasts, and nothing is looked up at
  wake time.
- **The local table is tried first, and it is the whole function most of the
  time.** Waking a task this thread is running — the case every channel send,
  every timer and every handoff reaches — is a row in `TASKS`.
- **A miss posts to `home`.** `CarrierInbox::post_wake` queues the handle and
  nudges the inbox; the owning thread's `wake_round` applies it. A post that
  lands while the task has not yet switched out is applied by the next step,
  after `settle::waiting` has filed the row, because nothing on that thread
  drains between the registration and the switch.
- **A dead home is harmless.** A thread that ended (a carrier 0 that returned, a
  `Thread::run` body that finished) leaves an inbox the waiter's `Arc` keeps
  alive; the post is queued there and never drained, and the task went with its
  table.


## `concurrency/inbox/` — one lock for every queue

| File | Holds |
|---|---|
| `mailbox.rs` | `CarrierInbox`: the queues, the counters and the producers' and carrier's doors on them |
| `slot.rs` | this thread's one inbox, and the `install` a spawned carrier takes |
| `notifier_wait.rs` | the two waits on an inbox: its condvar, and the event queue's notifier |
| `messages.rs` | what a peer posts beside a bare handle — `Loan`, which the loan round reads and does not define |
| `park.rs` | `take_posted`, `has_outstanding`, `park_in_reactor`, `park_on_inbox`, `park_on_inbox_until` (a deadline park, its last coarse tick slept precisely) — what a thread asks of its own inbox before it parks |

It names none of its users: the worker pool, the loan round, the registry, the
thread world and the carrier all reach it. It reaches only the locks, the
sleep, the exception capture a `Loan` carries and the event-queue notifier it
parks on.

`CarrierInbox` holds **every** queue behind one lock — the kicked handles, the
loans a peer posted, the wakes a peer carried here — beside the `look_again`
flag a nudge raises and, while a park waits on the event queue, that queue's
notifier. Outside the lock sit one `Condvar`, the `posted` flag a step reads
before draining (see [`carrier-loop.md`](carrier-loop.md)), and five counters:

| Counter | Counts |
|---|---|
| `outstanding` | handoffs in flight |
| `lent` | tasks of this carrier's a peer is running |
| `wake_pending` | wakes a peer carried here and the drain has not taken |
| `waiting` | waits of this thread registered on a primitive — a plain frame's, or a parked task's |
| `threads_running` | OS threads this thread filed whose body has not ended |

**One lock for the queues is the point rather than an economy**: a park tests
this thread's whole inbox for emptiness, so queues behind separate locks would
let a result land between the test of one and the park on another. Any counter
being non-zero is the same question to a park — is there something under way
elsewhere whose completion arrives here — which is what `has_outstanding`
answers to `park_with_cap`.

**The inbox is created once per thread, on first use.** The registry routes a
result to the inbox it names, so a carrier must drain that one:

- a peer calls `install` with the inbox the registry built for it, as its first
  statement;
- the booting carrier adopts it when it has none yet.

`install` adopts its argument only on a thread that has no inbox. On one that
already has, the argument is **not** adopted and any other copy of it is
drained by nobody — which is why a peer installs before anything on its thread
can build one. The `Arc` is cloned into a job, never moved out of the slot.

### A late wake still lands, and the drain is idempotent

A kick that arrives after the park returned is not lost — the handle stays queued and the next round's drain takes it — because the park keeps its `MAX_PARK` ceiling and its caller re-checks readiness whatever woke it. The inverse, a notify nobody was parked for, costs the same bounded wakeup.

The push and the notify happen under the inbox's own lock, so a wake cannot slip between a carrier finding the queue empty and its committing to the park.


## `concurrency/wait/` — waiting without holding the thread

The one mechanism every blocking primitive of the runtime is built on. A carrier
runs many tasks on one thread, so a wait that blocks the thread — an OS mutex, a
condition variable — stops every task sharing it, the one that would end the
wait included. A wait here is two things, chosen by the frame that makes it,
exactly as `await` is:

- **a task** registers its handle on the primitive's `WaitList` (FIFO) and
  parks; the release that can satisfy it wakes the handle through
  `thread::wake_task_homed`, and the task re-tests on resume. A wake is a permission
  to look, never a transfer.
- **a plain frame** — `main`, a `Thread::run` body — has no stack to park, so it
  registers its thread's inbox (`Waiter::Frame`) on the same list and runs its
  thread's loop between two looks at the predicate, parking on that inbox. The
  release wakes the entry by nudging the inbox, so a frame sees a release as it
  happens; `waiting` on the inbox keeps the park on the inbox rather than on a
  tick — and counts a parked task's wait the same way.
- **a coroutine** has neither a stack to park nor a loop to run: its resume
  calls `poll_or_park`, which looks once and, on not-yet, registers the
  coroutine's handle (`Waiter::Handle`, the same entry a task makes) and tells
  the resume to yield parked on the list (`PARKED_ON_WAIT_LIST` in `PARK_DEP`).
  The release wakes the handle, and the next resume calls the door again, which
  takes the entry off the list once the primitive is ready.

The coroutine's wait is the task's loop cut across resumes:

```text
  resume ──► poll_or_park ──► ready ──► entry removed, value
                 │
                 └─► not yet ──► entry pushed, yield
                                     │
  round files the yield ◄────────────┘
     row: Listing::Listed, counted on the inbox
                                     │
  release ──► Waiter::Handle woken ──► row runnable ──► resume
```

Two facts on the coroutine's row carry the wait between resumes:

| Field | Set when | Cleared when | Read by |
|---|---|---|---|
| `owed_wake: WhileRunning` | a wake reaches the row while its machine runs | the settle that files the resume | the settle, which makes the row runnable whatever the resume answered |
| `listing: Listed` | the settle files a yield parked on a list | the settle of a resume that yields or ends without that park | the cancel doors, which abandon the row; its count, which keeps the idle park on the inbox |

`Listed` means *may be* registered. A wake pops the entry without telling the
row, so the row stays `Listed` until the resume that follows looks again — the
side a cancel must err on.

**A wake to a running machine is kept on its row.** The runnable queue is
drained with every running machine skipped, and a round nested in a resume (an
inline await) drains it while the outer batch is still out. A wake pushed for a
running machine could be thrown away there before the outer settle, and a
machine parked on a list would sleep with its release spent.

**A cancel never takes an entry off a list.** A coroutine nobody waits on is
abandoned, not torn down
([`coroutines-and-blocking.md`](coroutines-and-blocking.md)), so the release that
wakes it finds it alive.

**Every wait-list primitive has a `poll_*` form**, the door a state machine's
resume calls. From a coroutine it registers and answers `Poll::Pending`, and
the resume yields to call it again once a release wakes it. From any other
frame it waits in place, as the blocking verb does, so the form is correct
wherever it is called.

The `Suspend form` column names what the runtime offers. A program reaches one only
when the standard library declares its twin; a verb without one keeps its caller on a
stack, and the frame-form journal says so
([`spawn-backing.md`](../../../concurrency/spawn-backing.md)).

| Primitive | Blocking verb | Suspend form | Woken by |
|---|---|---|---|
| `TaskSemaphore` | `acquire` | `poll_acquire` | `release`, `close` |
| `TaskLatch` | `wait` | `poll_wait` | the count-down that reaches zero, `close` |
| `TaskLock` | `lock` | `poll_lock` | `unlock`, `close` |
| `TaskRwLock` | `read`, `write` | `poll_read`, `poll_write` | the release that admits it, `close` |
| `Channel` | `recv`, `send` | `poll_recv`, `poll_send` | a send or a receive that makes room, `close` |

A suspend form does not spin: the carrier a resume runs on is the one the
other machines of its thread need. `poll_send` keeps its value while it
waits, so the value is still the caller's to offer again.

| File | What it is |
|---|---|
| `drive.rs` | `wait_until` / `wait_until_deadline` over a primitive's `Mutex`, its predicate and the list a waiter registers on; `wait_until_spinning`, the locks' bounded spin before that wait; `poll_or_park`, a coroutine's look-and-register |
| `closed.rs` | `Closed`, the answer of a wait whose primitive was released, `Openness`, a primitive's open/shut state, and `or_closed`, the one rule that a satisfied wait outranks the closure |
| `../coro/holder.rs` | `Holder`: who holds or waits — a spawned coroutine or a task by its handle, a called one as its caller, a plain frame by its thread |
| `list.rs` | `WaitList` and the `wake` / `wake_all` that release it after the lock is dropped |
| `lock.rs` | `TaskLock` — re-entrant, task-owned; what `synchronized` and `ReentrantLock` are |
| `rwlock.rs`, `semaphore.rs`, `latch.rs` | `TaskRwLock`, `TaskSemaphore`, `TaskLatch` |

**A `WaitList` is FIFO, each waiter at most once, and constant time amortised.**

- The order makes a release that wakes one waiter fair.
- The uniqueness keeps a waiter that parks, is woken, finds the primitive taken
  and parks again from queueing twice — and later spending a release's one wake
  on itself.
- The queue keeps arrival order, and a map gives each registered waiter the
  ticket of its one live entry. Leaving removes the map entry and leaves the
  queue entry behind, superseded: skipped by whatever takes from the queue, and
  swept once the superseded entries outnumber the live ones, so each sweep is
  paid for by the removals that made it necessary.

**A wait looks before it waits.** `wait_until` polls once before it builds a
waiter identity, so a primitive that answers at once — a free lock, an open
latch, a queued value — costs one critical section and never touches the
frame's inbox. The natives of `std/concurrent` go one step further: they try
on a borrow of the registered primitive and take the `Arc` share a parked wait
needs only when the try fails
(`crates/5-stdlib/axle_stdlib/native/concurrent/waiting.rs`).

**The locks spin briefly, then park; a release frees, it does not hand over.** `TaskLock` and `TaskRwLock` record the thread a hold was taken on.

A refused acquirer whose holder took its hold on another thread looks again a few times, with doubling pauses (`wait_until_spinning`), before it registers and parks: a short section on another carrier ends sooner than a park plus a cross-thread wake, and an acquirer that never parked is owed no wake.

A holder on the acquirer's own thread cannot run while it spins, so that case parks at once. A release frees the lock and wakes the longest waiter, which looks again; handing the lock to it instead would keep the lock idle for the whole cross-thread wake, and a contended loop would pay that latency once per acquisition.

**`TaskRwLock` wakes only who can proceed.** Readers and writers wait on two lists. The last reader out wakes one writer — a reader only waits while a writer holds or is in line, so a writer is the one that can go. A writer's release wakes the next writer in line if there is one, and otherwise every waiting reader at once.

Waking everyone on every release would re-park all but one of them each time, a cost that grows with the number of waiters.

Each read hold is recorded against its `Holder`. A `read_unlock` from a holder
with no read hold is refused, rather than spending another reader's hold and
letting a writer in beside it. A holder that already reads takes another read
hold past a writer in line, which would otherwise wait on that very hold.

The writers in line are a set of holders, not a count. A coroutine looks
again at every resume, and each look must find the place it already holds
rather than take a second one; a look that answers — the hold, or the close —
takes the writer out of line.

**Ownership is the task's or the coroutine's, not the thread's.** Keying a
lock's owner on the thread would make two tasks of one carrier the same owner,
so the second would walk into a critical section the first is parked in.

Two spawned coroutines of one thread are the same case. A coroutine reaches a primitive
through every verb that does not wait — `tryLock`, `unlock`, `tryAcquire` — and
keeps what it took across an `await`, so it is `Holder::Coro`, by its handle,
read off `RESUMING`. The coroutine comes first: its first segment runs on its
caller's stack, a task's included, and what it takes there is its own.

**A called coroutine is not a holder.** A function that waits is a coroutine of its own when its caller is one, and it is still one task's work: it re-enters the lock its caller holds, and releases it for its caller. `axle_coro_create` records the calling frame's holder (`CoroOrigin::Called`), and `Holder::current` answers that one while the callee runs.

A chain of calls therefore acts as the one `spawn`, task or frame it started from.

A machine that ends holding a lock leaves it held by nobody.

A timed wait registers on the primitive from either frame, and the predicate and the deadline are read in one critical section, so "ran out of time" is never answered to a wait a release had already satisfied. A frame parks for at most its deadline.

A task is owed a wake at the deadline as well (`TaskTable::wake_at`, registered before the switch like the list entry), so whichever comes first — the release or the deadline — makes it runnable.

**Nothing polls.** A task's wait is counted on its thread's inbox for as long as it is parked (`CarrierInbox::waiting`, held across the park beside the list registration), exactly as a frame's is: `has_outstanding` is then true, the thread's idle park picks the inbox door, and the wake `wake_task_homed` posts to the waiter's home ends the park at once.

That includes a thread join from a task no carrier owns (`HandleOwner::Unbound`, `ThreadHandle::wait_finished`) — a thread outside the pool that has taken its task back and parks it on a list. A wait whose park did not listen on the inbox would sleep the idle park's tick before it saw the post, which is the cost the count removes.

**A primitive closes when its owner lets go.** `TaskLock`, `TaskRwLock`,
`TaskSemaphore` and `TaskLatch` each carry a `closed` flag and a `close()` shaped
like `Channel::close`: set once under the lock, every list drained, the wakes
issued with the lock released, idempotent.

A wait answers `Result<_, Closed>`, and the predicate says *satisfied first*. A
wait whose condition holds is answered even on a closed primitive, so a closure
takes nothing away. One that is not satisfied answers `Closed` instead of
registering again.

A write waiter that leaves the line without the lock gives its place back, or the
readers it was stopping would stay stopped.

The stdlib's `__release` closes before it drops the registration's share
(`native/concurrent/{latch,locks}.rs`). A task parked on the primitive holds a
share of its own, so the release frees nothing under it. With its owner gone,
nothing would ever satisfy it.

The verbs declaring `InterruptedException` (`waitFor`, `waitForMillis`,
`acquire`) raise it on `Closed`. `lock`, `readLock` and `writeLock` declare
nothing and return without the hold.



## See also

- [`stackful-tasks.md`](stackful-tasks.md): the stack a parked task leaves and returns to.
- [`carrier-loop.md`](carrier-loop.md): `run_one_task`, which files a task back after `Parked` or `Waiting`.
- [`threads-and-locks.md`](threads-and-locks.md): the `synchronized` registry and the platform locks beneath the waits.
- [`injector-and-loans.md`](injector-and-loans.md): the loan home a parked borrowed task posts its wake to.
- [`../concurrency.md`](../concurrency.md): the index.
