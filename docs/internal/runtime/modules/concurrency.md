# Concurrency — tasks, carriers, waits and threads

**What.** How the runtime runs the two concurrency backings behind `Future<T>`, on
a per-thread cooperative event loop:

- a **coroutine** is a state machine and its heap frame. It backs an `async fn`,
  and a `spawn` whose body waits only where the compiler cut it;
- a **stackful task** has a reserved stack the OS grows, switched to by hand. It
  backs a `spawn` whose body holds a wait inside a segment, and every other
  `spawn` that needs a stack.

Which backing a `spawn` gets is decided by the compiler, not written in the
source: [`../../concurrency/spawn-backing.md`](../../concurrency/spawn-backing.md).
The life of one coroutine, from its source to its teardown, is in
[`../../concurrency/coroutine-lifecycle.md`](../../concurrency/coroutine-lifecycle.md).

It also covers the OS threads behind `Thread`, the carrier pool that spreads tasks
over threads, and the waits that park a task without holding its thread.

**Why it is split.** Each question has its own page. Each page names the code it
describes and the invariant it rests on.

**How to read it.** Both backings mint into one `i64` handle space and are consumed
by one door, `axle_await`. Every handle is minted by `handle_bind::mint_handle`
from one process-wide sequence. Read the diagram for the shape of a task's life, then
open the page for the question you have.

```text
spawn f()  ─▶ axle_task_spawn_releasing ─▶ handle minted, stack taken, block prepared
                │
                ▼ filed in this thread's table, or published to the injector
                │   (a peer carrier takes it, or the owner reclaims it)
                ▼
run_one_task ─▶ switch in ─▶ the task runs on its own stack
                │                 ▲
                │ park_on(h)      │ wake_task_homed(h): runnable again
                ▼                 │ (a channel, a lock, a timer, or an await of h)
              parked ─────────────┘
                │
                ▼ the body returns
              Finished ─▶ result filed under the handle (a Done row, or a loan home)
                │
await h ─▶ axle_await ─▶ wait_consumed ─▶ Done: the result is taken, h is consumed
                │
                └─ inside a task: park_on(h). On a plain frame: drive the carrier loop.
```

A `spawn` with no stack takes the same road with a frame in place of the stack:

```text
spawn f()  ─▶ axle_coro_launch ─▶ handle minted, frame lent or filed as runnable
                │
                ▼ a carrier takes it (its own launch, or one from the injector)
first segment ─▶ the machine runs on the carrier's stack and returns at its wait
                │                 ▲
                │ registered      │ the future it waits on is settled
                ▼                 │
              suspended ──────────┘
                │
                ▼ the body returns
              settled ─▶ frame torn down, launch's reclaim run, result filed under h
```

## The pages

| Page | What it answers |
|---|---|
| [`carrier-loop.md`](concurrency/carrier-loop.md) | What one step of a carrier does, the two `extern "C"` entries (`axle_task_spawn_releasing`, `axle_await`), and the per-thread task table |
| [`stackful-tasks.md`](concurrency/stackful-tasks.md) | How a task owns a stack, is switched to and from by hand, grows and faults, and what the switch does not carry |
| [`carrier-registry.md`](concurrency/carrier-registry.md) | Which carriers exist, which one a handle belongs to, how the pool boots, and what a `Thread::run` body or a carrier 0 that ends does |
| [`injector-and-loans.md`](concurrency/injector-and-loans.md) | How a task crosses to a peer carrier, how a publish wakes the one carrier it is for, and how a borrowed result returns |
| [`coroutines-and-blocking.md`](concurrency/coroutines-and-blocking.md) | The coroutine engine, the reactor and its idle park, and the offload path that takes a blocking call off a carrier |
| [`waits-and-parking.md`](concurrency/waits-and-parking.md) | Which waits park a task, the `WaitList` and the locks built on it, the channel, the inbox, and where a wake goes |
| [`threads-and-locks.md`](concurrency/threads-and-locks.md) | The OS thread behind `Thread`, the `synchronized` registry, the platform locks, the thread teardown order and the lazy statics |
| [`limits.md`](concurrency/limits.md) | The run-time limits a program can meet, and the pieces of the design with no route in the code yet |

## Landing map

| Path | Owns | Enter through |
|---|---|---|
| `concurrency/carrier/` | the loop (`step.rs`), the spawn entries (`spawn.rs` with a stack, `launch.rs` without), every consuming wait on a handle (`drive.rs`), the inbox drains a step runs (`drain.rs`) | `run_step`, `axle_task_spawn_releasing` (a `spawn` with a stack) / `axle_task_spawn`, `axle_coro_launch` (a `spawn` without), `axle_await`, `axle_coro_await`, `axle_coro_wait_for`, `settle_round`, `wake_round` |
| `concurrency/carrier/id.rs` | which carrier — the leaf id every other carrier module names one by | `CarrierId` |
| `concurrency/carrier/registry.rs` | which carriers exist, which is the asking thread, and each one's inbox | `boot`, `lend_target`, `PeerBody`, `inbox_of` |
| `concurrency/carrier/load.rs` | each carrier's load and phase, and the placement decisions read from them (child of the registry) | `wake_a_taker`, `defers`, `a_peer_may_take`, `waiting_for_work`, `retire` |
| `concurrency/carrier/serve.rs` | the loop a peer carrier runs (`carrier::serve`), handed to the registry by the first spawn | `serve` |
| `concurrency/carrier/deference.rs` | which carrier a published task is for, and when one steps aside (pure, unit-tested) | `least_loaded_taker`, `defers`, `PeerLoad`, `CarrierPhase`, `AtomicPhase::claim` |
| `concurrency/task/handle_bind.rs` | handle minting with the owner encoded in the handle's bits | `mint_handle`, `owner_of` |
| `concurrency/distribute/injector/` | the queue a task crosses on | publish / take, owner-skip, the last look before an idle park |
| `concurrency/distribute/loan.rs` | lending a task and settling what comes back (the `Loan` message itself is the inbox's) | `lend`, `post_completed`, `settle_round`, `discard_unsettled` |
| `concurrency/distribute/settle.rs` | *whose* row a task's handle is | one arm per `Yield` verdict |
| `concurrency/shard.rs` | the Fibonacci shard index, shared by the loan-home and mutex tables | `shard::index` |
| `concurrency/stack/` | reserve, commit, grow, switch, classify a fault; the switch's register record `TaskContext` (`switch/context.rs`); each carrier's idle stacks, the thread-local that holds them and the process-wide overflow pool between them (`pool.rs`) | `block.rs`, `grow.rs`, `pool.rs` (`take_idle`, `give_back`, `teardown`), `switch/` |
| `concurrency/task/` | `tcb::CURRENT`, the one task this thread is running (`TaskContext` re-exported beside it); `fault.rs`, which answers the fault path for that task | the binding the fault path reads |
| `concurrency/task/side.rs` | the routes that leave a task's stack, and the cells they hand back through (`SWITCHER`, the `YIELD` verdict and its `Yield` type) | `resume_into_task`, `park_on`, `park_until`, `park_waiting`, `suspend` |
| `concurrency/task/context_state.rs` | the state a context owns besides its registers and arena — exceptions, profiler frames, the scheduler's `RESUMING` / `PARK_DEP` — as the one value both sides of a switch trade | `ContextState::trade` |
| `concurrency/task/table.rs` | the per-thread registry of in-flight tasks | `TaskEntry`, the four secondary indices |
| `concurrency/task/table_wake.rs` | the wakes a parked task is owed by something that writes no row — a deadline, a timer, an offload or a thread finishing | `wake_at`, `wake_when_settled`, `wake_due` |
| `concurrency/task/table_abandon.rs` | a task whose awaiter stopped waiting: hidden from every verb, its outcome released rather than filed | `abandon`, `row`, `take_released_later` |
| `concurrency/channel/` | the kernel channel a task waits on | `state.rs`, `recv.rs`, `send.rs` |
| `concurrency/coro/` | the coroutine backing | `axle_coro_create`, `_cancel`, timers, offload, join |
| `concurrency/coro/scheduler.rs` (wiring) and `scheduler/` | the reactor step (`reactor_advance.rs`), completion capture (`capture.rs`), registration of a ready future (`registration.rs`), the budgeted reactor look (`look_budget.rs`), the IO raise wording (`messages.rs`), and through `idle_park.rs` the park | `advance_io_round`, `settle_io`, `park_idle`, `MAX_PARK` |
| `concurrency/coro/round.rs` | the coroutine resume engine | `run_one_round` |
| `concurrency/coro/settlement.rs` | what becomes of a machine a round resumed: its row filed, its result sent home, or what a cancel left behind released | `ResumeOutcome`, `Settled` |
| `concurrency/coro/io_poller.rs` | the reactor's `extern "C"` surface into `axle_reactor`, and the two C entries the stdlib socket seam reaches instead | `arm` / `rearm` / `disarm_key` / `wait_ready`, `axle_io_release_socket`, `axle_io_abandon_socket` |
| `concurrency/coro/io_abandon.rs` (child of `io_poller`) | a socket closed on another thread: per-thread mailboxes, the keys each thread armed by socket, the closed marks a thread's first mailbox reads, and the purge that keeps a notice or a mark from outliving its descriptor | `post_abandoned`, `take_abandoned_keys`, `purge_retired` |
| `concurrency/blocker/` | handing a blocking call to a worker — the handoff door alone (`handoff.rs`) | `submit`, `hand_off_blocking` |
| `concurrency/inbox/` | the per-carrier inbox every post lands on (`mailbox.rs`), this thread's slot holding it (`slot.rs`), the waits on it (`notifier_wait.rs`), the messages it carries besides a bare handle (`messages.rs`), and what a thread asks of it before it parks (`park.rs`) — below everything that posts or drains | `CarrierInbox`, `current_inbox`, `Loan`, `take_posted`, `has_outstanding`, `park_in_reactor`, `park_on_inbox` |
| `concurrency/refusal.rs` | every refusal a program's own call earns as an `IllegalStateException` (a wait, join, spawn or lock the runtime cannot honour), worded once as `<door>: <reason>`, the door being the construct the program wrote (`await`, `.join()`, `spawn`…) and never the runtime symbol behind it — a leaf above `marshal` | `refusal::raise`, `refusal::message`, `Door`, `Refusal` |
| `concurrency/resume_cells.rs` | the scheduler's `RESUMING` / `PARK_DEP` cells — a leaf, so the task block that trades them names no coroutine module | `RESUMING`, `PARK_DEP` |
| `concurrency/wait/` | the wait every blocking primitive is built on: a task parks on a `WaitList`, a plain frame registers its inbox there and drives its loop | `wait_until`, `Holder`, `TaskLock`, `TaskSemaphore`, `TaskLatch`, `TaskRwLock` |
| `concurrency/thread/` | the OS thread behind `Thread::run` / `Thread::create` (`os_pair.rs`), `TASKS` (`tasks.rs`), the single-threaded latch (`spawn_latch.rs`) | `axle_thread_spawn`, `axle_thread_create`, `axle_thread_await`, `start_created_thread`, `with_tasks`, `mark_threads_spawned` |
| `concurrency/thread/os_thread.rs` (+ `os_sys_windows.rs`, `os_sys_unix.rs`) | the one seam to the platform's thread API — a leaf of the crate | `os_thread::spawn`, `spawn_then`, `JoinHandle` |
| `concurrency/thread/finish.rs` (`thread_finish`) | an OS thread as the task table files it: the join handle plus what its end owes a waiting frame and the thread that filed it | `ThreadHandle` |
| `concurrency/thread/wake.rs` | where a wake goes when this thread's table could not apply it | `wake_task_homed` |
| `concurrency/thread/spawn_args.rs` | the block that crosses the boundary | `axle_spawn_args_alloc` / `_free` |
| `concurrency/synchronized.rs` + `synchronized/{registry,entries}.rs` | the `synchronized` registry (shards, spares, debug balance counters) and its three C entries: one task-owned `TaskLock` per object | `axle_mutex_lock` / `_unlock` / `_destroy` |
| `concurrency/sync/` | the platform locks the runtime's own state is guarded by, the one-shot, and the first-use gate | `Mutex`, `RwLock`, `Condvar`, `oneshot`, `PublishOnce` |
| `exception/context.rs` | the exception state a switch parks with the leaving context | `ContextExceptions`, `swap` |


## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`memory.md`](memory.md) — `frame_pool`, which backs spawn-args and coroutine frames
- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md) — the arena the context carries on `ctx_extra`
- [`ffi-and-exceptions.md`](ffi-and-exceptions.md) — how a throwing machine's exception is stashed and re-raised
- [`../../concurrency/`](../../concurrency/) — the two-worlds model these implement
