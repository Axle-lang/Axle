# Blocking waits on a stackful task

Status: **built, except the file wait** (re-checked against the tree after the
stackful-task work landed). The shape this page designed for every wait is the
one the runtime has:

- every primitive waits through `crates/4-runtime/axle_runtime/src/concurrency/wait/`
  (`latch.rs`, `lock.rs`, `rwlock.rs`, `semaphore.rs`, with the channel in
  `concurrency/channel/`): a task parks on the primitive's waiter list, a plain
  frame drives its loop;
- the owner of `synchronized` and `ReentrantLock` is the task —
  `wait::Holder` (`concurrency/wait/holder.rs`), a task handle or, outside any
  task, the thread's frame;
- the prelude `sleep(ms)` parks on a timer, and `Process.waitFor`, the blocking
  socket calls and the blocking name lookups leave the carrier through the
  worker pool (`blocker::hand_off_blocking`).

The refusal took a different form from the one designed below. `E0768` was never
minted. What exists is **E0767**: an `async fn` body that reaches a frame that
parks — a stdlib native declared `@wait(parks)`, an `await`, `synchronized` — is
refused, which is the one place a wait has neither a task to park nor a frame of
its own to drive. `Condition.waitFor` is not refused either: the trait has no
implementor, so nothing can call it.

What remains open is the file read or write, which still holds the carrier —
the ledger's `§117`. The sections below are the design as it was argued; where
a section describes the tree "today", read the status above first.

A carrier is one OS thread running several tasks
([`../runtime/modules/concurrency.md`](../../../docs/runtime/modules/concurrency.md)). A wait
that stops the thread therefore stops every task on it — and when the waiter is
one of those tasks, it stops the one that would release what is waited on. So no
wait in the language holds the thread. Each one **parks** the calling task,
**drives** the carrier's loop when the caller is not a task, or is **refused**.

Which surface a wait is written through does not enter the decision: a wait is a
wait, and the thread it is called on is what answers. A `Channel`, a `Semaphore`,
a `ReentrantLock` and `synchronized (m)` differ in what they wait *for*, not in
what they do to the thread.

---

## The three answers

`axle_await` already makes this choice for a task handle, on a single question —
`current_task().is_some()`:

| Caller | Answer | Mechanism |
|---|---|---|
| inside a task | park | the task records the dependency, switches back to the carrier frame that brought it in, and is resumed by the carrier's queue |
| not a task — a synchronous `main`, a coroutine resume | drive | the same `try_consume` loop, with `run_step` / `park_idle` standing in for the switch |
| a wait with neither answer | refuse | `E0768` at its call site — design, not minted |

The park lives in `task::side::park_on` and the drive in
`carrier::drive::drive_until_consumed`, both behind `wait_consumed`
(`crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`), and both
re-read the binding and the switch slot on every trip round the loop: a trip can
run other tasks, so the binding on the way out is not the one on the way back.

Every primitive answers the question this way on both sides of its own wait,
through one door: `wait::wait_until` (`concurrency/wait/drive.rs`) parks a task
on the primitive's `WaitList` (`task::side::park_waiting`), and drives the loop
in place for a frame that is not a task. The channel's `recv` / `send` are two
of its callers.

A standard-library wait asks the same question and must answer it the same way.
`Semaphore::acquire` used to block in `Mutex`/`Condvar::wait`; it now parks the
task on a permit (`crates/4-runtime/axle_runtime/src/concurrency/wait/semaphore.rs`),
and a task that parks is not holding the thread, so the peer that calls
`release` runs.

---

## A wake is a permission to look

A wake is never a transfer. `park_on` states the rule for the handle world and
it holds for every primitive: the dependency is re-read on the way in and again
on the way out, so a task woken by something that has since been taken, closed,
or cancelled finds its own predicate unsettled and parks again. What that buys
is that a wake may be stale, spurious, or arrive for a dependency that vanished,
and the answer is still the right one.

The corollary for a primitive is where the re-check happens: **under the
primitive's own lock, and only there.** The predicate a `receive` re-tests is
the queue and the closed flag under one `Mutex`; a re-test outside it reads a
state that another task may already have eaten. The wake brings the task back to
the carrier's queue; it does not tell that task that anything is true.

The channel is the worked example. Its receive reads the head under the lock and
only then decides: an empty queue answers `Poll::Pending`, and `wait_until`
registers the caller on `recv_waiters` before it parks. The wake is a `wake_task` on a handle the waker popped
under the same lock and acted on **after** releasing it — a wake touches the
carrier's table, and the woken task takes the channel lock again on its way back
in. A wake that finds the slot it was freed for already taken is a round that
parks again, which is the whole reason the wake carries no value.

### The lock is dropped before the switch

A parked task's frames stay on its own stack, so a `MutexGuard` alive at the
park is alive across it — and the next task on this carrier to touch the
primitive would block in the OS on a guard nobody can release, which freezes the
carrier just as surely as blocking in the primitive would. The guards the
current natives hold are released across the wait by construction
(`Condvar::wait` drops and re-takes the `Mutex`), and a park must keep that
invariant explicitly: release, park, re-take, re-test.

`wait_until` states the ordering as an entry invariant: it reaches
`park_waiting()` with the lock already released, and nothing of that thread runs
between the registration and the carrier's filing of the task back — so no wake
can find the handle naming nothing.

---

## What a primitive wait needs that a handle wait has not

The task table's waiter index is keyed by a **dependency handle** and drained
when that entry settles — the three callers of `wake_waiters`
(`crates/4-runtime/axle_runtime/src/concurrency/task/table_write.rs`). That is
the whole wake of the handle world, and it only reaches dependencies that are
rows of the table.

A standard-library primitive need not be one. Its handle can be minted by the
standard library's own registry, no row of the task table names it, and nothing
settles an entry when a permit is released. So its wait cannot ride the
dependency index, and `park_stackful`'s second arm — the one that re-queues a
task whose dependency has no settlement path — is not the shape it wants either:
a re-check each round is a task re-run at every idle park, which puts that
park's cap under the latency of every release.

The shape is the same waiter queue with the primitive as its owner: the task
parks as a **waiter of the primitive**, and the primitive's release path is what
returns it to the runnable queue. `park_waiting` is the mechanism —
`crate::settle::waiting` files the block back with no queue entry, and the
primitive makes it runnable by `crate::thread::wake_task`. What the primitive
adds is the list of task handles to wake, and the obligation that every path
which can satisfy a waiter walks it — a value queued, a permit returned, a count
reaching zero, a channel closed, a lock released.

That is what the channel built, and it is the template the rest of the table
below still owes.

### A wake that would have to reach another carrier

Everything above wakes a waiter on the waker's own thread: the tasks of one
carrier, sharing the primitives that carrier's tasks reach. That is not an
accident of the primitives but of the model — a task resumes on the carrier
running it, and the per-thread table, binding, poller and ready-set are all
thread-locals, so a wake that landed on another carrier's queue would name a
task that table never held.

Two cases put a wake at risk of crossing, and the model answers them differently.

**A task that ran on a peer carrier.** The wake never has to cross, because a
borrowed task that parks **stays in the borrower's table** — and it is not a
shortcut: what wakes a parked task is the primitive it parked on, and every one
of those a task can name was registered on the carrier it is running on.
(`crates/4-runtime/axle_runtime/src/concurrency/distribute/settle.rs` states it;
`concurrency/carrier/mod.rs` repeats it with the list — a timer, an armed fd, a
handoff slot, a channel.) Sending the block home would put a waiter edge in the
owner's table for a dependency the owner has never heard of, and the wake would
find nothing to requeue. What crosses is the **result**:
`crate::loan::post_completed` hands it to the owner carrier's inbox, and the
owner turns it into the `Done` row its own `await` waits on
(`crates/4-runtime/axle_runtime/src/concurrency/distribute/loan.rs`). The owner
keeps a marker row (`TaskEntry::OnLoan`) for the whole loan, so nothing in its
table moves while the task runs elsewhere.

So the shape this page once proposed — a **kick into the owner carrier** for the
parked task itself — is not what a task wake needs, and the loan is what carries
the one thing that does have to cross.

**A primitive shared across carriers.** This is the case the model had to
answer, and it did so in the execution model rather than in one primitive: a
wake **carries**. `crate::thread::wake_task` applies the wake when the waker's
own table holds the task, and otherwise resolves the handle through
`crate::handle_bind` and posts it to the inbox of the carrier holding the block
(`concurrency/channel/mod.rs`, "A wake carries to the carrier holding the
task"; `concurrency/carrier/mod.rs`). A send on one carrier therefore wakes a
receive parked on another, and every primitive inherits it at once. The one
handle with no route is an `Unbound` one minted off any carrier — the ledger's
`§147`.

The offload pool (`crates/4-runtime/axle_runtime/src/concurrency/coro/offload/`)
became that blocker pool: besides its coroutine client, it serves
`blocker::handoff`, whose completion kicks the submitting carrier's inbox so the
parked task is settled there.

---

## Per primitive

| Surface | What holds the wait | Task-aware form | What wakes it | Today |
|---|---|---|---|---|
| `Channel.receive` | the channel's own `recv_waiters` (`crates/4-runtime/axle_runtime/src/concurrency/channel/recv.rs`) | park | a `send` queueing a value, or `close()` / the owner's release — the end-of-stream transition | **built** |
| `Channel.send`, bounded | the channel's own `send_waiters` (`crates/4-runtime/axle_runtime/src/concurrency/channel/send.rs`) | park | a `receive` making room, or `close()` / the owner's release | **built** |
| `Semaphore.acquire` | the semaphore's waiter list (`crates/4-runtime/axle_runtime/src/concurrency/wait/semaphore.rs`) | park | `release` | **built** |
| `CountDownLatch.waitFor` | the latch's waiter list (`concurrency/wait/latch.rs`) | park | `countDown` reaching zero | **built** |
| `CountDownLatch.waitForWithTimeout` | the same list, against a monotonic deadline (`wait::wait_until_deadline`) | park against the deadline | `countDown` reaching zero, or the deadline | **built** |
| `ReentrantLock.lock` | `wait::TaskLock` (`concurrency/wait/lock.rs`) | park, owner re-keyed to the task | the outermost `unlock` | **built** |
| `ReentrantLock.tryLock` | no wait | no wait — the owner test is the task's | — | **built** |
| `ReadWriteLock.readLock` / `writeLock` | `concurrency/wait/rwlock.rs` | park | the last `readUnlock`, or the `writeUnlock` | **built** |
| `Condition.waitFor` / `waitForMillis` | nothing backs them | no implementor, so nothing to refuse | — | open |
| `synchronized (m)` | a `TaskLock` per key (`crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs`) | park, owner re-keyed to the task | the outermost `axle_mutex_unlock` | **built** |
| `Async::sleep(ms)` | already a timer future | no thread block: the passive dependency re-checks each round and the carrier parks to the deadline | the timer index | unchanged |
| `sleep(ms)` | a timer of the carrier (`wait::sleep_in_task`) | park on the timer | the deadline | **built** |
| `Process.waitFor`, a blocking socket call or name lookup | a worker of the offload pool (`blocker::hand_off_blocking`) | leave the carrier: run on a worker and hand the result back | the platform, on that worker | **built** |
| a blocking file read or write | the kernel, on the calling thread (`crates/5-stdlib/axle_stdlib/axle/io/io.axle`) | leave the carrier, as above | the platform | open — `§117` |

The last row is the class that is not a runtime wait at all: its completion is
delivered by the platform's scheduler, so no waiter queue of ours can ever be
its wake, and the only task-aware form is to take it off the carrier. Which
calls can be moved and which the move cannot carry belongs to the FFI boundary;
what this model fixes is that such a call is never lowered **on** the carrier.

`ReadWriteLock` tracks no owner — a reader count, a writer flag and the queues —
so it has no re-entrancy to re-key. Its waits park like the rest, and its
release paths are the wake.

---

## Locks: what the owner is

*Built since this section was written: the owner is `wait::Holder`
(`concurrency/wait/holder.rs`) — `Task(handle)` inside a task, `Frame(tid)`
outside one — and the two-kind word below is that enum. The argument is kept
as it was made.*

Both runtime locks keyed their owner on the **OS thread**, through one shared
identity:

```
crates/4-runtime/axle_runtime/src/concurrency/sync/platform/thread_id.rs
```

`current_tid` mints a `u64` per thread, once, never zero. The module states why
there is one source: two would be two answers to the same question, "is this the
same owner", and a lock keyed on one while released against the other is an
exclusion silently lost.

On a carrier that question is answered wrongly. Several tasks share one thread,
so a second task's `lock()` compares equal to the first task's and is admitted
as the owner's own re-entry — `ReentrantMutex::lock`'s first branch
(`crates/4-runtime/axle_runtime/src/concurrency/sync/primitives/reentrant.rs`)
and `axle_mutex_lock`'s owner test
(`crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs`) both took it. The
depth is bumped, no lock is taken, and the critical section is shared. The
release side is wrong in the same way, because the depth a task decrements is
the other task's.

**The owner is the task.** `TaskIdentity::handle()`
(`crates/4-runtime/axle_runtime/src/concurrency/task/tcb.rs`) when
`current_task().is_some()`, else the carrier's thread identity — the runtime
already asks exactly that question to choose between parking and driving, and
the owner field is the same question. The owner word must carry which kind of
identity it is beside the id: the handle counter and the thread-id counter both
start at 1, so a bare id cannot tell task 7 from thread 7, and two unrelated
owners comparing equal is the exclusion lost again in a new shape.

Three tests have to read the same word, or the fix is half a fix:

- **the re-entry test** — a task holding the lock may take it again (its own
  recursion), a peer may not;
- **the unlock test** — `axle_mutex_unlock` raises `IllegalStateException` for a
  non-owner and `ReentrantMutex::unlock` answers `false` and leaves the lock
  held; with the task as the owner these refuse *a different task*, which on a
  carrier is the case that matters;
- **`tryLock`** — it succeeds for the owner and fails for everyone else, so it
  must compare the task too; a `tryLock` that answers `true` to a peer that does
  not hold the lock breaks the contract just as loudly as a lost exclusion.

Contention is where the park enters: the slow path's block on the raw mutex
becomes a park on the lock's waiter queue, and the outermost unlock walks it.
The registry entry already outlives its owner — `refs` is what keeps a slot alive
across a waiter's park — so nothing else about the registry changes.

---

## A lock held across a park point

With the task as the owner, the hold travels with the task. The record names an
identity the runtime mints once and never reuses, and the task resumes on the
carrier that switched it in, so the identity that took the lock is the identity
that resumes and no re-validation is owed. Nothing about a resume can move
another task's hold onto the resuming one.

What a program observes while the holder is parked: `isLocked()` is true, a
peer's `tryLock()` is false, and a peer's `lock()` parks rather than re-entering.
The peer is woken by the holder's outermost unlock, whether the holder left the
lock free or released it just before it parked.

What is left is the program's own hold-and-wait: a task that parks while holding
a lock a peer on the same carrier needs, where that peer is the only one who
could let the holder resume. Nothing reports it. The runtime cannot distinguish
it from a task waiting on work that is still coming, and the carrier keeps
ticking without making progress.

---

## `synchronized` once its body may suspend

The guard spans the block: the entry takes the lock, and every exit releases it —
the normal one, a `return`, and the throwing path, because the unlock is
registered as a cleanup frame rather than emitted at the closing brace
(`crates/3-codegen/axle_codegen/src/hir_codegen/runtime/synchronized.rs`).

It is mutual exclusion, not a wait. It has no predicate, so there is nothing to
re-check when a body resumes: the re-check on the way back in belongs to the
waits, where the thing woken for may already have been taken. A guard is held or
it is not.

E0722 refuses `await` and `.timeout` inside `synchronized` in an `async fn` body,
so no async machine suspends inside its guard
(`crates/2-sema/axle_sema/src/hir_checks/concurrency/async_check.rs`), and E0767
refuses entering `synchronized` in an `async fn` at all. The gates are scoped to
`async fn` bodies; a `synchronized` block in an ordinary function is not gated,
and a task body is an ordinary function. So a task body that suspends inside a
`synchronized` block holds the lock across the park — and, with the owner being
the task, exclusion is preserved across it: the peer sees a different owner,
parks, and is woken by the block's exit. A guard keyed on the thread would let
that peer walk straight into the critical section instead — the same defect as
the one above, spanning a suspension.

---

## What refuses

*Superseded: the refusal that shipped is E0767 (an `async fn` reaching a frame
that parks), and `E0768` was never minted — see the status at the top.*

A wait that can neither park nor leave the carrier is **refused at its call
site**, never lowered to a `recv` that holds the thread. The diagnostic was to
be `SemanticError::blocking_wait_without_task` in
`crates/2-sema/axle_sema/src/error/msg/concurrency.rs`, raised as **E0768**,
with the call's own `Span`.

The one surface with no answer is `Condition.waitFor` / `waitForMillis`. The
trait declares them and nothing backs them: no implementor, no native binding
(`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle`). A condition is
also *paired* with a lock — it promises to release the lock and block in one
step — and that step is atomic only if the lock's waiters are addressable, so
that a `signal` cannot land in the gap between the release and the park. A
`waitFor` without a waiter queue under it loses the signal in that gap and parks
anyway, which is the silent freeze the refusal exists to prevent.

---

## See also

- [`README.md`](../../../docs/concurrency/README.md) — the execution model: a pool of carriers, a task placed once before it runs
- [`thread-world.md`](../../../docs/concurrency/thread-world.md) — `spawn`, `axle_task_spawn` / `axle_await`, the runtime mutex
- [`handle-space.md`](../../../docs/concurrency/handle-space.md) — `TaskEntry`, the waiter index, `park` and wakeup
- [`../codegen/runtime-interface/synchronized.md`](../../../docs/codegen/runtime-interface/synchronized.md)
  — the `synchronized` block lowering
- `crates/4-runtime/axle_runtime/src/concurrency/carrier/mod.rs` — the loop, the park, the drive
