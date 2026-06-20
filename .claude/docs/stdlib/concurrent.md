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
| Async (concurrency) | call an `async fn` | `Future<T>` | `await f`, `f.timeout(ms)` | single-threaded event loop (`axle_coro_*`) |

- `async fn f(…) : T` bodies are lowered to coroutine state machines;
  calling one runs nothing until awaited. An `async fn` must contain at
  least one suspension point (`await`, `.join()`, `.timeout`) — else
  **E0726**.
- `Async::sleep(ms) : Future<void>` — the loop's base awaitable (a timer).
- `await f1; await f2; …` advances **all** in-flight futures (Promise.all
  semantics fall out for free — a thousand 30 ms sleepers finish in
  ~30 ms on one thread).
- **One error channel — exceptions.** A `throw` in an `async fn`
  re-raises at the awaiting site, and a bare `try`/`catch` (no `finally`)
  around an `await` catches it *inside* the async body — the NodeJS
  model (see `../sema/transforms/async-exceptions.md`).
- `f.timeout(ms)` — resolved → its value; expired → cancel the future
  and `throw TimeoutException`, caught by the same `try`/`catch` as any
  other async throw (the single error channel, no value-on-expiry form).
- Structural gates: **E0721** await-in-loop, **E0722** await-in-`defer` /
  `synchronized` / `try`-with-`finally` / `try`-with-resources (a bare
  `try`/`catch` is **allowed**), **E0723** async `main`, **E0724**
  spawn-of-async, **E0725** arena-in-async.
- IO is awaitable: `Socket.connectAsync/readAsync/writeAsync`,
  `ServerSocket.acceptAsync`, `readFileAsync`/`writeFileAsync`,
  `HttpClient::getAsync/postAsync`, `dnsResolveAsync` (see net.md / io.md).

## Interfaces

### `interface Runnable`

| Method | Signature |
|---|---|
| `run` | `() : void` |

### `interface Condition`

| Method | Signature | Throws |
|---|---|---|
| `waitFor` | `() : void` | `InterruptedException` |
| `waitForMillis(millis)` | `(i64) : void` | `InterruptedException` |
| `signal` / `signalAll` | `() : void` | — |

### `interface Channel extends Closeable`

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `interface Executor`

| Method | Signature | Throws |
|---|---|---|
| `execute(task : Runnable)` | `(Runnable) : void` | `UnsupportedOperationException` |

## Classes

### `class Thread`

> ⚠ The `Runnable`-callback ABI (closure boxing + reverse-FFI trampoline) is not implemented, so any method that depends on a started thread raises `UnsupportedOperationException`: `start`, `join`, `joinWithTimeout`, `isDaemon`, `setDaemon`. Only `constructor` / `getName` / `getId` / `isAlive` work. Use the built-in `spawn fn()` for real OS threads.

| Method | Signature | Throws |
|---|---|---|
| `constructor(name)` | `(string)` | — |
| `start` | `() : void` | `UnsupportedOperationException` (not implemented) |
| `join` | `() : void` | `UnsupportedOperationException` (not implemented) |
| `joinWithTimeout(millis)` | `(i64) : void` | `UnsupportedOperationException` (not implemented) |
| `getName` / `getId` | `() : string` / `() : i64` | — |
| `isAlive` | `() : bool` | — |
| `isDaemon` | `() : bool` | `UnsupportedOperationException` (not implemented) |
| `setDaemon(daemon)` | `(bool) : void` | `UnsupportedOperationException` (not implemented) |

### `class ReentrantLock`

Backed by `parking_lot`'s raw reentrant mutex. The Axle ABI exposes explicit `lock()` / `unlock()` pairs (no RAII): they are independent operations with no guard held across the FFI boundary. Reentrant — the owning thread may `lock()` repeatedly and must `unlock()` a matching number of times. `isLocked()` reads the live lock state.

| Method | Signature |
|---|---|
| `lock` / `unlock` | `() : void` |
| `tryLock` / `isLocked` | `() : bool` |

### `class UnboundedChannel implements Channel`

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `class BoundedChannel implements Channel`

| Method | Signature | Throws |
|---|---|---|
| `constructor(capacity)` | `(i32)` | — |
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `class ThreadPoolExecutor implements Executor`

> ⚠ The `Runnable`-callback ABI is not implemented, so `execute`, `waitForTermination`, and `waitForTerminationWithTimeout` all raise `UnsupportedOperationException`. Only `constructor` / `shutdown` work. Use the `spawn fn()` built-in plus a `channels`-based work queue.

| Method | Signature | Throws |
|---|---|---|
| `constructor(core, max)` | `(i32, i32)` | — |
| `execute(task)` | `(Runnable) : void` | `UnsupportedOperationException` (not implemented) |
| `shutdown` | `() : void` | — |
| `waitForTermination` | `() : void` | `UnsupportedOperationException` (not implemented) |
| `waitForTerminationWithTimeout(millis)` | `(i64) : bool` | `UnsupportedOperationException` (not implemented) |

### `class AtomicI32`

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i32)` |
| `get` | `() : i32` |
| `set(newValue)` | `(i32) : void` |
| `incrementAndGet` / `decrementAndGet` | `() : i32` |
| `addAndGet(delta)` | `(i32) : i32` |

### `class AtomicI64`

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i64)` |
| `get` | `() : i64` |
| `set(newValue)` | `(i64) : void` |
| `incrementAndGet` / `decrementAndGet` | `() : i64` |
| `addAndGet(delta)` | `(i64) : i64` |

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
