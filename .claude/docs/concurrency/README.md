# Concurrency — the two worlds

Axle exposes two typed concurrency primitives that share a single
`i64` handle space but differ in execution model and consumption verb:

| World | Mint | Handle | Consume | Backed by |
|---|---|---|---|---|
| Threads | `spawn fn(args)` | `Task<T>` | `t.join()`, `t.isAlive()` | OS thread (`axle_thread_*`) |
| Async | call an `async fn` | `Future<T>` | `await f`, `f.timeout(ms)` | single-threaded event loop (`axle_coro_*`) |

The execution stack is decided by sema from the handle type and stamped
as an `AwaitRuntime` (`Thread` / `Coro`) on the `HirAwait` node; codegen
reads that stamped scalar and never re-derives it from `HirType`
(CONV-001). Both handles are one-shot: E0510 covers `join` and `await`.

---

## Server-scale limits (read before building a network service)

The async world is a **single-threaded, single-process event loop** —
one global `Mutex<TaskTable>` (`axle_runtime::thread::TASKS`), one
monotonic handle counter, one round-robin scheduler. There is no
work-stealing, no per-core sharding, no M:N thread pool: `async fn`
concurrency never uses more than one CPU core, by construction, not
by an unfinished feature. Scaling an async service across cores today
means running N independent OS processes (or N `spawn`-ed threads
each pumping the same shared event loop, which only serialises them
further on the global `Mutex`) — there is no in-process multi-core
async scheduler on the roadmap in the near term.

The canonical accept loop —
`while (true) { let c = await listener.acceptAsync(); }` — does **not**
compile (E0721: `await` cannot appear inside a loop). The supported
idiom is **awaited recursion**: an `async fn` that awaits one accept,
handles it, then awaits itself again for the next connection (see
`tests/samples/compile_pass/concurrency/async_many_clients_one_thread.axle`).
Every open recursion level keeps its coroutine frame alive until its
child resolves; a server built this way with no bound on the
recursion depth (the real "forever" case) holds one live frame per
historical connection for the lifetime of the process — this has not
been validated against a long-running / unbounded workload. Treat the
recursive-accept pattern as unproven at production scale until this is
measured.

`spawn` composes with true OS threads (real parallelism, real stack
cost — no custom size, so the platform default, ~2-8 MiB), but cannot
target an `async fn` (E0724): the two worlds do not compose. There is
no lightweight-thread / green-thread abstraction that spans both.

---

## Sub-pages

| Page | Contents |
|---|---|
| [`thread-world.md`](thread-world.md) | `spawn`, thunk ABI, `axle_thread_*`, `frame_pool` |
| [`async-world.md`](async-world.md) | `async fn`, coroutine state machines, event loop, `axle_coro_*` |
| [`handle-space.md`](handle-space.md) | `TaskEntry`, `TaskTable`, shared handle counter, verb dispatch |
| [`io-reactor.md`](io-reactor.md) | `IoPollable`, `PollInterest`, `async_io_sys`, offload workers |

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
runtime      — axle_runtime::thread, coro/, task_table, frame_pool
```

---

## Structural gates (async only)

| Code | Trigger |
|---|---|
| E0721 | `await` or `.timeout(ms)` inside a loop |
| E0722 | `await` or `.timeout(ms)` inside `defer` / `synchronized` / `try`-with-`finally` (bare `try`/`catch` allowed) |
| E0723 | `async fn main` |
| E0724 | `spawn` of an `async fn` |
| E0725 | Arena allocation in an `async fn` body |
| E0726 | `async fn` with no suspension point |
| E0728 | `await` of a non-`Future` operand |
| E0729 | `spawn` / `await` of a result type that cannot ride the `i64` handle ABI |
| E0719 | Wrong consumption verb across worlds (`await` on `Task<T>`, `.join()` on `Future<T>`) |
| E0510 | Double-join / double-await (linear-use analysis) |
