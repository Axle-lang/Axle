# Concurrency — the two worlds

Axle exposes two typed concurrency primitives that share a single
`i64` handle space but differ in execution model and consumption verb:

| World | Mint | Handle | Consume | Backed by |
|---|---|---|---|---|
| Threads | `spawn fn(args)` | `Task<T>` | `t.join()`, `t.isAlive()` | OS thread (`axle_thread_*`) |
| Async | call an `async fn` | `Future<T>` | `await f`, `f.timeout(ms)` | per-thread cooperative event loop (`axle_coro_*`) |

The execution stack is decided by sema from the handle type and stamped
as an `AwaitRuntime` (`Thread` / `Coro`) on the `HirAwait` node; codegen
reads that stamped scalar and never re-derives it from `HirType`
(CONV-001). Both handles are one-shot: E0510 covers `join` and `await`.

---

## Execution model: one event loop per thread

Each OS thread owns an **independent, lock-free event loop**. The task
registry is a `thread_local!` `LazySlot<TaskTable>`
(`concurrency/thread/mod.rs`, `TASKS`), reached through `with_tasks` — a
plain borrow, no mutex — and the IO reactor's `Poller` / `ARMED` /
`EVENTS` are thread-locals too (`concurrency/coro/io_poller.rs`).
So N threads pump N loops that never contend with each other.

One thing *is* process-global: the handle counter `NEXT_HANDLE`
(`AtomicI64`, starts at `1`, aborts on wrap-around). It is global
precisely so two per-thread tables can never mint the same `i64`: a
handle used on the thread that did not mint it is an absent key, which
raises `IllegalStateException`, never an aliasing corruption. Handles
therefore do **not** travel between threads — and `handle_type_is_portable`
(E0729) already rejects a nested `Task` / `Future` payload at compile
time, so the runtime miss is only a backstop.

### The two worlds compose

- **`spawn` of an `async fn`** is supported: the worker thread drives
  that coroutine on its *own* table and reactor, then hands the widened
  result back through the `Task<T>`. This is the thread-per-core shape —
  N loops, no shared scheduler state. Guard:
  `tests/samples/compile_pass/concurrency/spawn_async_worker.axle`.
- **`spawn` + `.join()` inside an `async fn`** is supported: the `Task<T>`
  handle sits in a `__pend` slot and the re-entry consumes it through the
  thread-join path (`AwaitRuntime::Thread`). Guard:
  `async_joins_task.axle`; the four dependency kinds braided together
  (timer, thread join, socket IO, awaited recursion) in
  `async_four_worlds.axle`.

`spawn` costs a real OS thread with the platform-default stack (~2-8 MiB;
the size is not configurable). There is no lightweight / green-thread
abstraction spanning the two worlds.

### Accept loops

E0721 / E0722 gate the **body of an `async fn`** only
(`async_check::check` sets `in_async_body: f.is_async`). A loop
containing an `await` in an ordinary function — `main` fanning in over
an array of futures, say — compiles and runs: see the two `for` loops in
`async_four_worlds.axle`.

Inside an `async fn`, `while (true) { let c = await srv.acceptAsync(); }`
does not compile (E0721), and the shape the samples use instead is
**awaited recursion**: await one accept, handle it, then await a
recursive call for the next connection
(`async_many_clients_one_thread.axle`). Every open recursion level keeps
its coroutine frame alive until its callee resolves, so an accept
recursion with no base case holds one live frame per connection it has
served, for the process lifetime. The shipped coverage is bounded
(`n = 50`); the unbounded case is not measured, so treat a
never-terminating recursive accept as unproven at production scale.

Remaining scaling levers are listed under
[`../../roadmap/features.md`](../../roadmap/features.md) §15.4.

---

## Sub-pages

| Page | Contents |
|---|---|
| [`thread-world.md`](thread-world.md) | `spawn`, thunk ABI, `axle_thread_*`, `frame_pool` |
| [`async-world.md`](async-world.md) | `async fn`, coroutine state machines, event loop, `axle_coro_*` |
| [`handle-space.md`](handle-space.md) | `TaskEntry`, per-thread `TaskTable`, the global handle counter, verb dispatch |
| [`io-reactor.md`](io-reactor.md) | `IoPollable`, `PollInterest`, `io_poller`, `async_io_sys`, offload workers |
| [`join-all.md`](join-all.md) | `Async::all` / `await all` — the storable join (`JoinCreate`, `axle_join_*`) |

The sema-side transforms are under
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
and [`../sema/transforms/async-exceptions.md`](../sema/transforms/async-exceptions.md).
The codegen side is under
[`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

---

## Pipeline position

```
source
  ↓
parser       — spawn / async fn / await / .join() / .timeout() surface
  ↓
sema         — type-check, async_lowering transform (async fn → state machine)
  ↓           async_check gates (E0721-E0726), double-await check (E0510)
HIR          — HirType::Task / Future, HirExprKind::Spawn / CoroCreate /
  ↓             Await / AwaitTimeout / TaskIsAlive / FutureIsDone /
  ↓             JoinCreate (await all) / AsyncBlock (sema-rejected stub, E0701)
codegen      — spawn thunk + axle_thread_spawn (thread world)
  ↓             axle_coro_create + resume fn (async world)
runtime      — axle_runtime::{thread, coro, task_table, coro_round,
                coro_scheduler, io_poller, frame_pool}
                (module paths are flat via `#[path]`; the files live
                 under src/concurrency/ and src/mem/)
```

---

## Diagnostics

Gating an `async fn` **body shape** (these fire only when the enclosing
function is `async`):

| Code | Trigger |
|---|---|
| E0721 | `await` or `.timeout(ms)` inside a `while` / `do-while` / `for` / `for-of` loop |
| E0722 | `await` or `.timeout(ms)` inside `defer` / `synchronized` / a `try` carrying a `finally` / try-with-resources (a bare `try`/`catch` is allowed) |
| E0723 | `async fn main` |
| E0725 | Arena allocation in an `async fn` body |
| E0726 | `async fn` with no suspension point |

Gating a handle's **type or use**, in any body:

| Code | Trigger |
|---|---|
| E0728 | `await` of a non-`Future` operand |
| E0729 | `spawn` / `await` of a result type that cannot ride the `i64` handle ABI (`handle_type_is_portable`) |
| E0719 | Wrong consumption verb across worlds (`await` on `Task<T>`, `.join()` on `Future<T>`) |
| E0510 | Double-join / double-await (linear-use analysis) |
| E0734 | A capturing closure flows into `spawn`, or is held live across an `await` |
| E0738 | `Async::all(x)` / `await all x` where `x` is not `Future<T>[]` |
| E0739 | `Async::all` called with anything other than exactly one argument |
| E0701 | `async { … }` block at expression position (`HirExprKind::AsyncBlock`, unimplemented) |

**E0724 is retired.** Its wire slot stays allocated in
`error::code::ErrorCode`, but no site emits it: `spawn` of an `async fn`
is a supported composition (see "The two worlds compose" above), and
`async_check`'s own test asserts the code does not fire.
