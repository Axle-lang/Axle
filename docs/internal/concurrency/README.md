# Concurrency — one handle, two backings

**What.** `spawn f(x)` launches a task and gives a `Future<T>`. The task runs on
a stack of its own, or as a state machine whose locals live in a heap frame.

**Why.** Any function may wait, so a waiting task has to keep its locals
somewhere. A stack always works; a frame costs less when every wait can be cut.

**How.** The compiler picks the backing. Both mint into one `i64` handle space,
and each OS thread runs its own cooperative event loop over the tasks it minted.

**How to read it.** This page is the router of the area and holds the rules
shared by every page. Find your question below, then open one sub-page.

## Start from the question

| Question | Page |
|---|---|
| Which backing does this `spawn` get, and why a stack? | [`spawn-backing.md`](spawn-backing.md) |
| How does one spawned machine run from `spawn` to teardown? | [`coroutine-lifecycle.md`](coroutine-lifecycle.md) |
| Stackful task, thunk, frame pool, `axle_task_*` | [`thread-world.md`](thread-world.md) |
| State machines, event loop, timers, `await t.timeout` | [`event-loop.md`](event-loop.md) |
| What is in the `i64` handle, who may consume it | [`handle-space.md`](handle-space.md) |
| Sockets, the reactor, offload workers | [`io-reactor.md`](io-reactor.md) |
| `await Future::all(xs)` | [`join-all.md`](join-all.md) |
| A spawned plain function or `sleep` that becomes a machine | [`machine-clone.md`](machine-clone.md) |
| Who frees what a coroutine frame holds | [`frame-teardown.md`](frame-teardown.md) |
| Which wait holds the carrier? | [Which waits leave the carrier](#which-waits-leave-the-carrier) |
| Which code refuses a `spawn` or an `await`? | [Diagnostics](#diagnostics) |

## In the code

| Step | Where |
|---|---|
| Cut a spawned body into a machine | `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/` |
| Refuse what may not cross a launch | `crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/` |
| Lower `spawn`, `await`, `Future::all` | `crates/3-codegen/axle_codegen_lowering/src/concurrency/` |
| Run tasks, carriers, the event loop | `crates/4-runtime/axle_runtime/src/concurrency/` |
| Wait on sockets | `crates/4-runtime/axle_reactor/` |

## The handles

Every task shares the `i64` handle space and the handle type `Future<T>`. A
`Thread` has a handle of its own:

| Way to mint | Handle | Consuming verb | Peeking verb | Backed by |
|---|---|---|---|---|
| `spawn fn(args)` | `Future<T>` | `await t`, `await t.timeout(ms)` | `t.isAlive()` | a pooled-stack task (`axle_task_*`) or a coroutine frame ([which](spawn-backing.md)) |
| `spawn sleep(ms)`, a spawned native such as `spawn dnsResolve(h)`, `Future::all(xs)` | `Future<T>` | `await t`, `await t.timeout(ms)` | `t.isAlive()` | a row of the event loop, with neither a stack nor a body of the program (`axle_coro_*`) |
| `Thread` | `Thread` | `t.join()` | `t.isAlive()` | a platform thread (`axle_thread_await`) |

**One verb per handle kind.** `await` is the verb for a `Future<T>` and `.join()`
the verb for a thread. Using either on the other handle is E0719, and the
runtime raises `IllegalStateException` behind it.

**The two backings differ in execution, not in surface.** `await t` lowers to a
single call, `axle_await(handle)`. It reads the entry kind out of the handle
table and waits on whichever backing answers: the stackful task or the
coroutine engine.

- A task parks.
- A plain frame drives the loop.

Nothing in the HIR discriminates between them, so codegen has no fact to
re-derive (CONV-001).

**A `Future<T>` handle is one-shot.** E0510 covers a double consumption, by
`await t` or `await t.timeout(ms)`.

## `await t.timeout(ms)`

One method on the single `Future<T>` type, waiting on either backing:

- inside a task it parks on the handle and on the deadline at once;
- a frame drives its loop until one of them comes.

On expiry the handle is given up and `TimeoutException` raised. The wait is
given up, never the work: a task runs on to its end whatever its backing, and
the outcome it settles is released rather than filed
([`handle-space.md`](handle-space.md)). It may hold a lock, sit on a wait list or
have effects the program counts on, so nothing stops it from outside. What runs
no code of the program — a timer, a socket wait, a `Future::all` waiting for a
child — is dropped.

The runtime's timeout wait also raises `IllegalStateException` for an OS-thread
handle. User code cannot reach that case, because a `Thread` has no `.timeout`.

---

## Execution model: one event loop per thread

Each OS thread owns an **independent, lock-free event loop**. The task
registry is a `thread_local!` `LazySlot<TaskTable>`
(`concurrency/thread/tasks.rs`, `TASKS`), reached through `with_tasks` — a
plain borrow, no mutex — and the IO reactor's `Poller` and its event buffer
are thread-locals too (in `axle_reactor`, reached through
`concurrency/coro/io_poller.rs`).
So N threads pump N loops that never contend with each other.

### What is process-global

The handle and the carriers' state:

| Global | Role |
|---|---|
| the handle sequence `NEXT_SEQUENCE` | an `AtomicI64` starting at `1`; aborts before reaching the owner-carrier tag above it |
| the carrier registry | which carriers exist, each one's load, phase and inbox |
| the injector | the queue a published task crosses to another carrier on |

Beside them, the shared runtime services: the `synchronized` registry, the
offload pool and its job queue, and the per-thread mailboxes a socket close is
posted to.

**A handle is consumable only on the carrier that owns its row.**

- The counter is global so two per-thread tables never mint the same `i64`.
- On any other thread the row is absent, which raises `IllegalStateException`,
  never an aliasing corruption.
- `HirType::is_handle_portable` (E0729) rejects a nested `Future` payload at
  compile time, so the runtime miss is only a backstop.

### A task that has parked stays on the carrier it parked on

`TASKS`, the task's own binding, the reactor's queue and `READY` are all
`thread_local`. A task suspended here and resumed elsewhere would find a table
that never held it, a fault handler answering to the wrong reservation, and a
poller with none of its fds.

What does cross a carrier is the block of a task that has **not yet run**:

- a frame-level spawn hands it to the injector, and another carrier runs it
  from the start;
- a task that parks there stays there, because every primitive that can wake
  it — a timer, an armed fd, a channel — is the borrower's;
- only the result comes home, and the carrier that minted the handle owns its
  row for the whole run, so the frame that awaits it never sees the second
  thread ([`handle-space.md`](handle-space.md)).

### The carrier pool

A thread that runs tasks is a carrier. A carrier owns a task table and an inbox,
and the pool shares one injector queue through which a published task moves
from its minting carrier to a peer:

```text
 spawn f() on carrier A                   injector (one shared queue)
 ----------------------                   ---------------------------
 mint handle (owner = A)                  [ block, owner A ] ...
 publish block ────────────────────────►  wake least-loaded waiting peer B
                                                 │ nudge B's inbox
 carrier A keeps its own work                    ▼
                                          carrier B: take ── run step ── settle
                                                 │            (the handle's
 await t on A ◄── loan completion ◄── post ──────┘             row stays on A)
   parks, or takes the block back
   if no peer took it (loan::take_back)
```

- **Boot.** The first `spawn` from a frame boots the pool: the calling thread
  becomes carrier 0 — unless it is a `Thread::run` worker, below — and its peers
  are created as OS threads running `carrier::serve::serve`, the booting thread
  counted with them. A peer waits for the registry's publication before it
  arms its fault path, so a refusal there retires its published row.
- **Size.** Read from the machine by `cpu_count::carrier_count` and built once:
  `cpus - 1` clamped to between two and sixty-four, unless `AXLE_CARRIERS`
  names a positive count (honoured down to one, clamped at sixty-four).
- **Placement.** A `spawn` is published to the injector, and a carrier other
  than its owner takes it. A spawn made **inside** a task is published the same
  way, and `injector::take` never hands a carrier back the task it owns.
- **Taking a task back.** The owner runs its own task in two cases, when no peer
  has taken it: an `await` on it (`loan::take_back`), or `RECLAIM_AFTER` elapsed
  with no peer waiting, starting or claimed (`injector::reclaim`).
- **A thread outside the pool.** A `Thread::run` body spawning once the pool is
  up is no carrier, yet its `spawn` is published like any other: its handle is
  unbound, its inbox is recorded as the loan's home (`loan::lend`), and the
  peer that runs the task posts the result there. It takes nothing from the
  injector, so its task runs whether or not the body ever waits.

**The peer's idle wait** — `carrier::serve::serve` calling
`coro_scheduler::park_idle` — is one park that hears everything owed to the
carrier:

- its event queue, when an fd of a task it borrowed is armed (the kernel
  reports readiness into this thread's ready set and nowhere else);
- else its inbox, where a handoff's kick, a lent task's result, a carried wake
  and a publish all arrive.

**A publish wakes exactly one carrier.** A carrier in that park is marked as
waiting for work. A publish picks the least loaded one, claims it so the next
publish of a burst picks another, and nudges its inbox, which ends either park.

The claim ends when the carrier takes a task off the injector. A carrier that
finds a task of its own table first gives the claim up and passes the wake to
another taker, so a busy carrier never holds a published task for nobody.

**A `Thread::run` body is never carrier 0.** Its thread ends with the body and
takes its task table with it. A block that has run never migrates, so the owners
of the tasks parked there would await a result no thread produces.

The body therefore marks its thread a worker as its first statement. A pool
booted from a worker reserves row 0 as retired and creates its full count of
peers beyond it, and the worker lends its spawns as a thread outside the pool.

**A carrier 0 that ends.** Any other booting thread is carrier 0, and if it ends
its teardown retires its row before its table goes and drops the results still
posted to it; no peer posts to a retired row again. Borrowed tasks parked in
its table cannot be re-homed and are dropped with the table.

### The arena is per execution context, not per thread

One thread hosts several live contexts at once — its own frame and each task
running on it — and each takes its own arena, parked on the context while
another runs. Otherwise a task that suspends on a dependency would leave its
objects in the state the next task's frames bump into, and whichever finishes
first would rewind past the parked task's objects and run its destructors. See
[`../memory/tiers/arena.md`](../memory/tiers/arena.md).

### A `Thread` handle is joined through its own door

`Thread.join` is the stdlib native over `axle_thread_await`, because an OS
thread's progress is the platform's and not this runtime's to step. `await` on
it, and `.join()` on a `Future<T>` handle, are E0719; the runtime behind them
raises `IllegalStateException` and leaves the entry in place.

What a `Thread` entry returns is never handed to the joiner — `join` yields
nothing — so the worker releases it itself (see
[`thread-world.md`](thread-world.md)).

### The two backings compose

- **`spawn` of a function that waits** runs on its *own* carrier's table and
  reactor — the ones belonging to the thread the task runs on — then hands the
  widened result back through the `Future<T>`. This is the thread-per-core
  shape — N loops, no shared scheduler state. Guard:
  `tests/samples/compile_pass/concurrency/spawn_waiting_worker.axle`.
- **`spawn` + `await` inside a machine**: the `Future<T>`
  handle sits in a `__pend` slot and the re-entry consumes it through the
  same `axle_await` door. Its readiness guard keeps the machine
  parked on the handle until the task settles; the carrier's round advances
  the coroutine and the local tasks of its own table, and a task the frame
  lent to the peer reports back through this carrier's inbox. Guard:
  `task_awaits_a_task.axle`; the four dependency kinds braided together
  (timer, awaited spawned task, socket IO, awaited recursion) in
  `event_loop_four_waits.axle`.

### What a `spawn` costs, and where it runs

`spawn` runs on one of two backings, and the compiler picks it. A task costs a
stack out of a carrier's pool: `DEFAULT_INITIAL_COMMIT_BYTES` committed against a
`DEFAULT_RESERVED_BYTES` reservation grown on demand (by the OS on Windows, by
the runtime's fault handler on unix). A coroutine costs only its heap frame.
The choice is on [`spawn-backing.md`](spawn-backing.md); the frame's whole path
is on [`coroutine-lifecycle.md`](coroutine-lifecycle.md).

A spawn goes to the pool: any carrier but the one that spawned it, unless no
peer takes it within the reclaim grace. A task whose neighbour parks on an
awaited timer, an armed fd or a channel keeps running, and two spawns land on
two carriers when the pool has the width.

What a task does not get is a thread of its own. The tasks one carrier holds
run one after the other.

Where two spawns land is a property of the machine, so a sample that asserts it
asserts the machine. The corpus's determinism rule — assert an invariant, or
arrange the order — is [`tests/samples/README.md`](/tests/samples/README.md).

### Which waits leave the carrier

| Call | What it does |
|---|---|
| a lock, a semaphore, a latch, a channel | parks the task on the primitive |
| `sleep` | parks on a timer |
| the blocking `std/net` verbs (`accept`, `connect`, socket read or write, name lookup), `Process.waitFor` | a socket wait in a machine is watched by the event loop; everything else goes to the offload pool |
| a blocking file read or write | holds the carrier it runs on, and every task of that carrier with it, until the call returns |

The route of a blocking verb depends on the caller:

| Caller | Socket wait | Other blocking call |
|---|---|---|
| a machine | watched by the event loop ([`io-reactor.md`](io-reactor.md)) | offload pool |
| a caller with a stack | syscall handed to the offload pool | offload pool |

The table per native is in [`../stdlib/concurrent.md`](../stdlib/concurrent.md).

Each of these natives is declared `@wait(parks)`, which is how the compiler knows
that a function calling one waits. See
[`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md).

### Accept loops

An accept loop is an ordinary loop: `while (true) { let c = srv.accept();
spawn serve(c); }`. In `main` it drives the event loop between
two connections. In a spawned function each turn is a cut like any other, so the
loop waits without a stack ([`spawn-backing.md`](spawn-backing.md)).

---

## Sub-pages

| Page | Contents |
|---|---|
| [`thread-world.md`](thread-world.md) | `spawn`, thunk ABI, `axle_task_*`, `frame_pool` |
| [`event-loop.md`](event-loop.md) | The state machines, the event loop that resumes them, timers and timeouts, `axle_coro_*` |
| [`handle-space.md`](handle-space.md) | `TaskEntry`, per-thread `TaskTable`, the global handle counter, verb dispatch |
| [`io-reactor.md`](io-reactor.md) | `IoPollable`, `PollInterest`, `io_poller`, the `native/net/sys` socket seam, offload workers |
| [`join-all.md`](join-all.md) | `Future::all` — the storable join (`JoinCreate`, `axle_join_*`) |
| [`spawn-backing.md`](spawn-backing.md) | How a `spawn` gets a stack or a frame: the decision tree, the stack reasons, the verdict on a program |
| [`machine-clone.md`](machine-clone.md) | The second body of a spawned plain function, and a spawned `sleep` as a timer |
| [`frame-teardown.md`](frame-teardown.md) | Who releases what a coroutine frame holds, on completion and raise |
| [`coroutine-lifecycle.md`](coroutine-lifecycle.md) | One machine from its `spawn` to its teardown: the frame, the round, the await, who frees what |

The sema-side transforms are under
[`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md)
and [`../sema/transforms/machine-exceptions.md`](../sema/transforms/machine-exceptions.md).
The codegen side is under
[`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

---

## Pipeline position

```text
 ┌─────────┐  spawn / await / .join() / .timeout()
 │ parser  │
 └────┬────┘
      ▼
 ┌─────────┐  type check, machine_clone, machine_lowering
 │  sema   │  launch_check (E0729, E0769), double-await (E0510)
 └────┬────┘
      ▼  HirType::Future, HirExprKind::{Spawn, CoroCreate, Await,
      │  AwaitTimeout, HandleIsDone, HandleIsAlive, JoinCreate}
 ┌─────────┐  stackful: spawn thunk + axle_task_spawn_releasing
 │ codegen │  coroutine: axle_coro_create + resume fn
 └────┬────┘  both consumed by axle_await
      ▼
 ┌─────────┐  axle_runtime::{thread, carrier, carrier_registry, injector,
 │ runtime │  loan, inbox, task_table, coro_round, coro_scheduler,
 └─────────┘  io_poller, frame_pool, stack}
```

Runtime module paths are flat through `#[path]`; the files live under
`src/concurrency/`.

---

## Diagnostics

No code refuses a wait for where it stands. These gate a handle's type or use, in
any body:

| Code | Trigger |
|---|---|
| E0728 | `await` of a non-`Future` operand, or a `.timeout(ms)` that is not an `await`'s operand |
| E0729 | a result that cannot ride the `i64` handle ABI, or a launch operand holding a `Future<T>` ([below](#what-e0729-refuses)) |
| E0719 | Wrong consumption verb (`await` on a thread handle, `.join()` on a `Future<T>` handle) |
| E0510 | Double consumption of a `Future<T>` handle — a second `await t` or `await t.timeout(ms)` (linear-use analysis) |
| E0769 | a task's handle leaves its launching function while the task borrows a local kept there ([below](#what-e0769-refuses)) |
| E0734 | A capturing closure flows into `spawn`, or is held live across an `await` |
| E0738 | `Future::all(x)` where `x` is not a `Future<T>[]` |
| E0739 | `Future::all` called with anything other than exactly one argument |

E0701, E0721 to E0726 and E0767 are reserved slots that nothing emits.

### What E0729 refuses

- A `spawn`, `await`, `await t.timeout(ms)` or `Future::all` of a result type that
  cannot ride the `i64` handle ABI (`HirType::is_handle_portable`).
- A launch operand that holds a `Future<T>` handle anywhere inside it
  (`spawn f(h)`, `Thread::run(f, h)`): a handle is a key into the table of the
  carrier that minted it.

A synchronous `Thread::run` / `Thread::create` entry is exempt from the result
gate. Its result never crosses a slot: the worker releases it when the entry owns
it, and leaves it alone otherwise.

### What E0769 refuses

The handle leaves the launching function (returned, stored outside its locals, put
in a struct, handed to a callee that keeps it) while the task borrows a local that
function keeps, that is an argument the launch left `Lent`. Full rule:
[`../errors/codes/concurrency.md`](../errors/codes/concurrency.md).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Windows task switch and the activation-context stack | The switch swaps the thread's activation-context word with a stack each task owns. A task starts on an empty stack, not on the carrier's active context. Both a cancelled task's stack and a finished task's `into_stack` hand it to `RtlFreeActivationContextStack`. | `concurrency/stack/switch/activation_stack.rs`, `activation_release.rs`. |
| A thread the runtime did not create that boots the pool | It becomes carrier 0. Its teardown retires its row and drops the results posted to it; borrowed tasks parked in its table are dropped with the table. | `carrier/registry.rs` (`boot`), with a re-homing step for parked borrowed tasks, which need a block that has not run. |
| Blocking file IO | There is no awaitable verb for regular files. A blocking read or write holds its carrier and every task on it until the call returns. | A file door on `blocker::hand_off_blocking`, the same route the socket natives use. |

## See also

- [`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md): the sema transform that cuts a body.
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md): what codegen emits.
- [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md): the runtime modules.
