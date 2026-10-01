# `std/concurrent`

> This module is the **class-based** threading toolbox (locks, channels,
> atomics, latches). The two **language-level** concurrency worlds — the
> `spawn`/`Task<T>` OS-thread world and the `async`/`Future<T>` event-loop
> world — are built-ins, not stdlib classes; they are documented below
> and in [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
> + [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

## The two built-in concurrency worlds

| World | Mint | Handle | Consume | Backed by |
|---|---|---|---|---|
| Threads (parallelism) | `spawn fn(args)` | `Task<T>` | `t.join()`, `t.isAlive()` | OS thread (`axle_thread_*`) |
| Async (concurrency) | call an `async fn` | `Future<T>` | `await f`, `f.timeout(ms)` | cooperative event loop, one per thread (`axle_coro_*`) |

- `async fn f(…) : T` bodies are lowered to coroutine state machines;
  calling one runs nothing until awaited. An `async fn` must contain at
  least one suspension point (`await`, `.join()`, `.timeout`) — else
  **E0726**.
- `Async::sleep(ms) : Future<void>` — the loop's base awaitable (a timer).
  The only declared member of `class Async` in `concurrent.axle`;
  `Async::all` is a compiler intrinsic with no declared signature (see
  [`../concurrency/join-all.md`](../concurrency/join-all.md) §4.2).
  `Async` is a class under the surface convention
  ([`surface-convention.md`](surface-convention.md)) because it carries a
  stream: the per-thread executor whose registered futures every call
  advances. A call demonstrably reaching that one loop is what the class
  buys.
- `await f1; await f2; …` advances **all** in-flight futures registered on
  this thread (Promise.all semantics fall out for free — a thousand sleepers
  of the same duration finish in the time of one, on a single thread).
- `Async::all(futures)` / `await all futures` joins a `Future<T>[]` into
  one storable `Future<T[]>`; wait-for-all, and the first exception **by
  array index** wins.
- **One error channel — exceptions.** A `throw` in an `async fn`
  re-raises at the awaiting site, and a bare `try`/`catch` (no `finally`)
  around an `await` catches it *inside* the async body — the NodeJS
  model (see `../sema/transforms/async-exceptions.md`).
- `f.timeout(ms)` — resolved → its value; expired → cancel the future
  and `throw TimeoutException`, caught by the same `try`/`catch` as any
  other async throw (the single error channel, no value-on-expiry form).
- Structural gates, all scoped to an `async fn` **body**: **E0721**
  await-in-loop, **E0722** await-in-`defer` / `synchronized` /
  `try`-with-`finally` / `try`-with-resources (a bare `try`/`catch` is
  **allowed**), **E0723** async `main`, **E0725** arena-in-async. The same
  `await`-in-a-loop shape is legal in an ordinary function.
- The two worlds compose: `spawn` may target an `async fn` (the worker
  drives it on its own loop), and an `async fn` may `spawn` a `Task<T>` and
  `.join()` it across a suspension. E0724 is retired.
- IO is awaitable: `Socket.connectAsync/readAsync/writeAsync`,
  `ServerSocket.acceptAsync`, `dnsResolveAsync` (see net.md). HTTP is not
  among them: `HttpClient::getAsync/postAsync` are written in Axle and
  `spawn` the exchange, so they answer a `Task<string>` you `join()`.
  File IO has no async verbs — `readFileAsync`/`writeFileAsync` are not
  implemented.

## Traits

### `trait Runnable`

| Method | Signature |
|---|---|
| `run` | `() : void` |

### `trait Condition`

| Method | Signature | Throws |
|---|---|---|
| `waitFor` | `() : void` | `InterruptedException` |
| `waitForMillis(millis)` | `(i64) : void` | `InterruptedException` |
| `signal` / `signalAll` | `() : void` | — |

### `trait Channel : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `trait Executor`

| Method | Signature | Throws |
|---|---|---|
| `execute(task : Runnable)` | `(Runnable) : void` | `UnsupportedOperationException` |

## Classes

### `class Thread`

> ⚠ The `Runnable`-callback ABI (closure boxing + reverse-FFI trampoline) is not implemented, so `start` throws `UnsupportedOperationException` and a `Thread` never runs. Use the built-in `spawn fn()` for real OS threads.

A pure Axle class: `name`, `id` and `daemon` fields. Every method other than
`start` answers for a thread that has not started:
- `join` / `joinWithTimeout` return at once;
- `isAlive` is `false`;
- `setDaemon` records the flag that `isDaemon` reads back.

`getId` comes from `__nextThreadId`, the one native `threads.rs` keeps, since
a process-wide counter is mutable global state. Guard:
`compile_pass/stdlib/concurrent/thread_start_and_execute_refuse.axle`.

| Method | Signature | Throws |
|---|---|---|
| `constructor(name)` | `(string)` | — |
| `start` | `() : void` | `UnsupportedOperationException` |
| `join` | `() : void` | `InterruptedException` |
| `joinWithTimeout(millis)` | `(i64) : void` | `InterruptedException` |
| `getName` / `getId` | `() : string` / `() : i64` | — |
| `isAlive` | `() : bool` | — |
| `isDaemon` | `() : bool` | — |
| `setDaemon(daemon)` | `(bool) : void` | — |

### `class ReentrantLock`

One `axle_runtime::sync::ReentrantMutex` per handle. The Axle ABI exposes explicit `lock()` / `unlock()` pairs (no RAII): they are independent operations with no guard held across the FFI boundary, which is why the runtime offers a *raw* re-entrant lock over nothing rather than a guard over a value — a guard cannot survive the return from the call that took it. Reentrant — the owning thread may `lock()` repeatedly and must `unlock()` a matching number of times. An `unlock()` from a thread that holds nothing is **refused**, not obeyed: obeying would release a lock that thread never took and hand a contender a hold the real owner still believes it has. `isLocked()` reads the live lock state.

| Method | Signature |
|---|---|
| `lock` / `unlock` | `() : void` |
| `tryLock` / `isLocked` | `() : bool` |

### `class UnboundedChannel : Channel`

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `class BoundedChannel : Channel`

| Method | Signature | Throws |
|---|---|---|
| `constructor(capacity)` | `(i32)` | — |
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `class ThreadPoolExecutor : Executor`

> ⚠ The `Runnable`-callback ABI is not implemented, so `execute` throws `UnsupportedOperationException`. Use the `spawn fn()` built-in plus a `channels`-based work queue.

A pure Axle class with no field. Since no task is ever accepted, the pool
holds no worker and is always drained: `shutdown` has nothing to stop,
`waitForTermination` returns at once, and `waitForTerminationWithTimeout`
answers `true`.

| Method | Signature | Throws |
|---|---|---|
| `constructor(core, max)` | `(i32, i32)` | — |
| `execute(task)` | `(Runnable) : void` | `UnsupportedOperationException` |
| `shutdown` | `() : void` | — |
| `waitForTermination` | `() : void` | `InterruptedException` |
| `waitForTerminationWithTimeout(millis)` | `(i64) : bool` | `InterruptedException` |

### `class AtomicI32`

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i32)` |
| `get` | `() : i32` |
| `set(newValue)` | `(i32) : void` |
| `incrementAndGet` / `decrementAndGet` | `() : i32` |
| `addAndGet(delta)` | `(i32) : i32` |
| `compareAndSet(expected, update)` | `(i32, i32) : bool` |
| `swap(newValue)` | `(i32) : i32` |

### `class AtomicI64`

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i64)` |
| `get` | `() : i64` |
| `set(newValue)` | `(i64) : void` |
| `incrementAndGet` / `decrementAndGet` | `() : i64` |
| `addAndGet(delta)` | `(i64) : i64` |
| `compareAndSet(expected, update)` | `(i64, i64) : bool` |
| `swap(newValue)` | `(i64) : i64` |

### `class AtomicBoolean`

| Method | Signature |
|---|---|
| `constructor(initial)` | `(bool)` |
| `get` | `() : bool` |
| `set(newValue)` | `(bool) : void` |
| `compareAndSet(expected, update)` | `(bool, bool) : bool` |

### `class CountDownLatch`

| Method | Signature | Throws |
|---|---|---|
| `constructor(count)` | `(i32)` | — |
| `countDown` | `() : void` | — |
| `waitFor` | `() : void` | `InterruptedException` |
| `waitForWithTimeout(millis)` | `(i64) : bool` | `InterruptedException` |
| `getCount` | `() : i32` | — |

### `class ReadWriteLock`

| Method | Signature |
|---|---|
| `readLock` / `readUnlock` | `() : void` |
| `writeLock` / `writeUnlock` | `() : void` |
| `tryReadLock` / `tryWriteLock` | `() : bool` |

### `class Semaphore`

| Method | Signature | Throws |
|---|---|---|
| `constructor(permits)` | `(i32)` | — |
| `acquire` | `() : void` | `InterruptedException` |
| `tryAcquire` | `() : bool` | — |
| `release` | `() : void` | — |
| `availablePermits` | `() : i32` | — |

> ❌ Missing: `class Executors` factory, `AtomicReference<T>` (generics), real `Thread.start(Runnable)`.
