# Concurrency — one handle, two backings

**What.** Two ways to start concurrent work, `spawn` (a stackful task) and
`async fn` (a coroutine). Both return the same `Future<T>` handle.

**Why.** One handle type lets one vocabulary of `await`, join and timeout cover
both backings, and a handle can be stored and passed like any other value.

**How.** Both mint into one `i64` handle space. Each OS thread runs its own
cooperative event loop over the tasks it minted.

**This page covers** the handle kinds and their verbs, the per-thread execution
model and the carrier pool, which waits leave the carrier, the pipeline
position, and the diagnostics. The sub-pages (table near the end) go one level
deeper.

## The three handles

Two ways to start work share the `i64` handle space and the handle type
`Future<T>`; a third, `Thread`, has a handle of its own:

| Way to mint | Handle | Consuming verb | Peeking verb | Backed by |
|---|---|---|---|---|
| `spawn fn(args)` | `Future<T>` | `await t`, `await t.timeout(ms)` | `t.isAlive()` | a task on a pooled stack (`axle_task_*`), or a coroutine frame when the body is a state machine ([`spawn-backing.md`](spawn-backing.md)) |
| call an `async fn` | `Future<T>` | `await t`, `await t.timeout(ms)` | `t.isAlive()` | per-thread cooperative event loop (`axle_coro_*`) |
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

On expiry the handle is given up and `TimeoutException` raised. What happens to
the work depends on the backing:

| Backing | On expiry |
|---|---|
| coroutine | cancelled, unless it may be registered on a primitive's wait list or holds a lock or a read-write hold: then **abandoned** like a task, since a teardown would leave the entry on the list or the lock held by nobody alive ([`waits-and-parking.md`](../runtime/modules/concurrency/waits-and-parking.md)) |
| spawned task | **abandoned**: it cannot be stopped from outside, since it may hold a lock, so it runs on to its end, and the outcome it settles is released rather than filed ([`handle-space.md`](handle-space.md)) |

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
| the handle sequence `NEXT_SEQUENCE` | an `AtomicI64` starting at `1`, which aborts before it reaches the owner tag the handle carries above it — the tag naming which carrier owns the handle's row |
| the carrier registry | which carriers exist, each one's load, phase and inbox |
| the injector | the queue a published task crosses to another carrier on |

Beside them, the shared runtime services: the `synchronized` registry, the
offload pool and its job queue, and the per-thread mailboxes a socket close is
posted to.

The counter is global precisely so two per-thread tables can never mint the
same `i64`. A handle is consumable only on the carrier that owns its row; on
any other thread its row is absent, which raises `IllegalStateException`, never
an aliasing corruption. `HirType::is_handle_portable` (E0729) rejects a nested
`Future` payload at compile time, so the runtime miss is only a backstop.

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
- **Placement.** A `spawn` is published to the injector and a carrier other
  than its owner takes it, so a task that parks leaves that carrier free for
  the next one. A spawn from **inside** a task distributes like any other, and
  `injector::take` never hands a carrier back the task it owns — so a nested
  spawn waits for a peer's round. Two things end that wait early: an `await`
  on the task before any peer took it takes it back and runs it on the
  awaiter's carrier (`loan::take_back`), and once `RECLAIM_AFTER` has passed
  with no peer waiting, starting or claimed the owner takes it back too
  (`injector::reclaim`).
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

**A publish wakes exactly one carrier.** Around that park the carrier is marked
as waiting for work. A publish wakes the least loaded such carrier — claimed,
so the next publish of a burst picks another — by nudging its inbox, which ends
either park. The claim is spent when the carrier takes a task off the injector;
or, when it runs a task of its own table first, at that task: the claim is
given up and the wake passed to another taker, so a carrier busy with its own
work does not hold a published task for nobody.

**A `Thread::run` body is never carrier 0.** The booting thread is whatever
thread made the first frame-level spawn, and a `Thread::run` body ends with its
body, taking the tasks parked in its table with it — a block that has run never
migrates — and leaving their owners awaiting a result no thread produces. So the
body marks its thread a worker as its first statement, and a pool booted from a
worker reserves row 0 as retired and creates its full count of peers beyond it;
the worker lends its spawns as a thread outside the pool.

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

- **`spawn` of an `async fn`** is supported: the thunk drives that
  coroutine on its *own* carrier's table and reactor — the ones belonging
  to the thread the task runs on — then hands the widened result back
  through the `Future<T>`. This is the thread-per-core shape — N loops, no
  shared scheduler state. Guard:
  `tests/samples/compile_pass/concurrency/spawn_async_worker.axle`.
- **`spawn` + `await` inside an `async fn`** is supported: the `Future<T>`
  handle sits in a `__pend` slot and the re-entry consumes it through the
  same `axle_await` door. Its readiness guard keeps the machine
  parked on the handle until the task settles; the carrier's round advances
  the coroutine and the local tasks of its own table, and a task the frame
  lent to the peer reports back through this carrier's inbox. Guard:
  `async_awaits_future.axle`; the four dependency kinds braided together
  (timer, awaited spawned task, socket IO, awaited recursion) in
  `async_four_worlds.axle`.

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
| the blocking `std/net` verbs (`accept`, `connect`, a socket read or write, a name lookup), `Process.waitFor` | hands its syscall to the offload pool. The `*Async` socket verbs do not block: they park on the IO reactor ([`io-reactor.md`](io-reactor.md)). |
| a blocking file read or write | holds the carrier it runs on, and every task of that carrier with it, until the call returns |

Because `sleep` and `Process.waitFor` park the calling frame, each is declared
`@wait(parks)` and refused in an `async fn` (E0767). See
[`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md).

### Accept loops

E0721 / E0722 gate the **body of an `async fn`** only
(`crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/async_check/async_rules.rs`
builds its walker with `in_async_body: f.is_async`). A loop
containing an `await` in an ordinary function — `main` fanning in over
an array of futures, say — compiles and runs: see the two `for` loops in
`async_four_worlds.axle`.

Inside an `async fn`, `while (true) { let c = await srv.acceptAsync(); }`
does not compile (E0721). The shape the samples use instead is **awaited
recursion**: await one accept, handle it, then await a recursive call for the
next connection (`async_many_clients_one_thread.axle`).

Every open recursion level keeps its coroutine frame alive until its callee
resolves. An accept recursion with no base case therefore holds one live frame
per connection it has served, for the process lifetime.

The shipped coverage is bounded (`n = 50`). The unbounded case is not measured,
so a never-terminating recursive accept is unproven at production scale. An
accept shape inside an `async fn` whose live frames stay bounded is open work.

---

## Sub-pages

| Page | Contents |
|---|---|
| [`thread-world.md`](thread-world.md) | `spawn`, thunk ABI, `axle_task_*`, `frame_pool` |
| [`async-world.md`](async-world.md) | `async fn`, coroutine state machines, event loop, `axle_coro_*` |
| [`handle-space.md`](handle-space.md) | `TaskEntry`, per-thread `TaskTable`, the global handle counter, verb dispatch |
| [`io-reactor.md`](io-reactor.md) | `IoPollable`, `PollInterest`, `io_poller`, the `native/net/sys` socket seam, offload workers |
| [`join-all.md`](join-all.md) | `Future::all` — the storable join (`JoinCreate`, `axle_join_*`) |
| [`spawn-backing.md`](spawn-backing.md) | How a `spawn` gets a stack or a frame: the decision tree, the stack reasons, the verdict on a program |
| [`machine-clone.md`](machine-clone.md) | The second body of a spawned plain function, and a spawned `sleep` as a timer |
| [`frame-teardown.md`](frame-teardown.md) | Who releases what a coroutine frame holds, on completion, raise and cancel |
| [`coroutine-lifecycle.md`](coroutine-lifecycle.md) | One coroutine from its `async fn` call to its teardown: the frame, the round, the await, who frees what |

The sema-side transforms are under
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
and [`../sema/transforms/async-exceptions.md`](../sema/transforms/async-exceptions.md).
The codegen side is under
[`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

---

## Pipeline position

```text
source
  ↓
parser       — spawn / async fn / await / .join() / .timeout() surface
  ↓
sema         — type-check, async_lowering transform (async fn → state machine)
  ↓           async_check gates (E0721-E0726, E0767, E0769), double-await check (E0510)
HIR          — HirType::Future, HirExprKind::Spawn / CoroCreate /
  ↓             Await / AwaitTimeout / HandleIsDone / HandleIsAlive /
  ↓             JoinCreate (Future::all) / AsyncBlock (sema-rejected stub, E0701)
codegen      — spawn thunk + axle_task_spawn_releasing (stackful backing)
  ↓             axle_await (the one door) / axle_coro_create + resume fn (coroutine backing)
runtime      — axle_runtime::{thread, carrier, carrier_registry, injector,
                loan, inbox, task_table, coro_round, coro_scheduler,
                io_poller, frame_pool, stack}
                (module paths are flat via `#[path]`; the files live
                 under `src/concurrency/`)
```

---

## Diagnostics

Gating an `async fn` **body shape** (these fire only when the enclosing
function is `async`):

| Code | Trigger |
|---|---|
| E0721 | `await` or `.timeout(ms)` inside a `while` / `do-while` / `for` / `for-of` loop |
| E0722 | `await` or `.timeout(ms)` inside `defer` / `synchronized` / a `try` carrying a `finally` (a bare `try`/`catch` is allowed; a `try (r : T = …)` resource's close is a `defer`, and its own `finally`, if any, is a `try`-with-`finally`) |
| E0723 | `async fn main` |
| E0725 | Arena allocation in an `async fn` body |
| E0726 | `async fn` with no suspension point |
| E0767 | A call the `async fn` body makes in its own right reaches a plain function whose frame parks — an `await`, a `synchronized` entry, a native declared `@wait(parks)` — the shape E0721 / E0722 refuse when written inline, reached through a call at any distance, through `new T(args)`, or through a target the compiler cannot name. `spawn`'s target and an `async fn` callee are exempt. Full rule: [`../errors/codes/concurrency.md`](../errors/codes/concurrency.md) |

Gating a handle's **type or use**, in any body:

| Code | Trigger |
|---|---|
| E0728 | `await` of a non-`Future` operand, or a `.timeout(ms)` that is not an `await`'s operand |
| E0729 | `spawn` / `await` / `await t.timeout(ms)` / `Future::all` of a result type that cannot ride the `i64` handle ABI (`HirType::is_handle_portable`). A synchronous `Thread::run` / `Thread::create` entry's result never crosses a slot — the worker releases it when the entry owns it, and leaves it alone otherwise — so the gate does not apply to it; an `async fn` entry's result crosses its coroutine's own handle and is gated. Also: a launch operand that holds a `Future<T>` handle anywhere inside it (`spawn f(h)`, `Thread::run(f, h)`), because a handle is a key into the table of the carrier that minted it |
| E0719 | Wrong consumption verb (`await` on a thread handle, `.join()` on a `Future<T>` handle) |
| E0510 | Double consumption of a `Future<T>` handle — a second `await t` or `await t.timeout(ms)` (linear-use analysis) |
| E0769 | A task's handle leaves the function that launched it — returned, stored outside its locals, put in a struct, handed to a callee that keeps it — while the task borrows a local that function keeps (an argument the launch left `Lent`). Full rule: [`../errors/codes/concurrency.md`](../errors/codes/concurrency.md) |
| E0734 | A capturing closure flows into `spawn`, or is held live across an `await` |
| E0738 | `Future::all(x)` where `x` is not a `Future<T>[]` |
| E0739 | `Future::all` called with anything other than exactly one argument |
| E0701 | `async { … }` block at expression position (`HirExprKind::AsyncBlock`, unimplemented) |

**E0724 is retired.** Its wire slot stays allocated, but no site emits it. The
full statement is in [`../errors/codes/concurrency.md`](../errors/codes/concurrency.md).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Windows task switch and the activation-context stack | The switch swaps the thread's activation-context word with a stack each task owns. A task starts on an empty stack, not on the carrier's active context. Both a cancelled task's stack and a finished task's `into_stack` hand it to `RtlFreeActivationContextStack`. | `concurrency/stack/switch/activation_stack.rs`, `activation_release.rs`. |
| A thread the runtime did not create that boots the pool | It becomes carrier 0. Its teardown retires its row and drops the results posted to it; borrowed tasks parked in its table are dropped with the table. | `carrier/registry.rs` (`boot`), with a re-homing step for parked borrowed tasks, which need a block that has not run. |
| Blocking file IO | There is no async verb for regular files. A blocking read or write holds its carrier and every task on it until the call returns. | A file door on `blocker::hand_off_blocking`, the same route the socket natives use. |
| Accept shapes inside an `async fn` with bounded live frames | Awaited recursion holds one live frame per served connection for the process lifetime, and the shipped coverage stops at `n = 50`. | An accept loop the coroutine machine can express without recursion, admitted past E0721. |
