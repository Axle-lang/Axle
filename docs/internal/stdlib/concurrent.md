# `std/concurrent`

**What it is.** The class-based threading toolbox: locks, channels, atomic counters, latches, semaphores and the waiting verbs. **Why it matters.** A waiting verb parks the calling **task** rather than blocking the thread, so other work on the same carrier keeps running. **How to use it.** Pick the class for the shape of your sharing, then read the `@wait(parks)` note on each verb you call.

```axle
use std::concurrent::AtomicI32;

fn tally() : void {
    let hits : AtomicI32 = new AtomicI32(0);
    hits.incrementAndGet();
    let seen : i32 = hits.get();
}
```

> This module is the **class-based** threading toolbox (locks, channels,
> atomics, latches). The two **language-level** concurrency worlds (the
> `spawn` world and the `async fn` coroutine world, both minting the one
> handle type `Future<T>`) are built-ins, not stdlib classes. A `spawn`
> gets a stack or a state-machine frame by itself; the compiler picks.
> They are documented below and in [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
> and [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

## How a class reaches the runtime

Every class here is **handle-backed**. It carries one field, `handle : i64`, which is the address of a boxed Rust value widened to `i64`, with `0` for none. `Thread` is the exception: its handle is a key in the task table of the thread that started it. A method call passes the handle as `self` to the native binding named `__axle_stdlib_concurrent_<Class>_<method>`.

```text
  axle:    lock.lock()
              │  handle : i64  (address of the boxed Rust value)
              ▼
  native:  __axle_stdlib_concurrent_ReentrantLock_lock(handle)
              │  parks the calling task while the lock is held elsewhere
              ▼
  runtime: axle_runtime::wait::TaskLock
```

The atomic classes are the exception to the native hop: they are lowered in place (see the atomic section below).

## The two built-in concurrency worlds

| Way to mint | Handle | Consume | Backed by |
|---|---|---|---|
| `spawn fn(args)` | `Future<T>` | `await t`, `t.isAlive()`, `await t.timeout(ms)` | a state machine with a heap frame and no stack (`axle_coro_launch`), or a stackful task on a pooled stack (`axle_task_*`), chosen by the compiler |
| call an `async fn` | `Future<T>` | `await t`, `t.isAlive()`, `await t.timeout(ms)` | cooperative event loop, one per thread (`axle_coro_*`) |
| `Thread::run(f, args…)` | `Thread` | `t.join()`, `t.isAlive()` | OS thread (`axle_thread_*`) |
| `Thread::create(f, args…)` | `Thread`, unstarted | `t.run()` starts it, then `t.join()`, `t.isAlive()` | OS thread (`axle_thread_create`, started by `start_created_thread`) |

- `async fn f(…) : T` bodies are lowered to coroutine state machines.
  Calling one runs its body at once, in the caller, up to its first wait that
  has to wait; then the handle comes back. `await` finishes it. An `async fn`
  must contain at
  least one suspension point (`await`, `.timeout`), or the compiler reports **E0726**.
- `Async::sleep(ms) : Future<void>` is the event loop's base awaitable, a timer. `Future::all` is a compiler intrinsic with no declared signature (see [`../concurrency/join-all.md`](../concurrency/join-all.md), "`Future::all` is a compiler intrinsic, not a native"). `Async` is a class under the [surface convention](surface-convention.md), because it carries a stream: the per-thread event loop whose registered futures every call advances.
- `await f1; await f2; …` advances **all** in-flight futures registered on this thread. A thousand sleepers of the same duration finish in the time of one, on a single thread.
- `Future::all(futures)` joins a `Future<T>[]` into one storable `Future<T[]>`. It waits for all of them, and the first exception **by array index** wins.
- **One error channel: exceptions.** A `throw` in an `async fn` re-raises at the awaiting site. A bare `try` / `catch` (no `finally`) around an `await` catches it *inside* the async body (see `../sema/transforms/async-exceptions.md`).
- `await t.timeout(ms)` resolves to the value when the future finishes in time. On expiry it cancels the future and throws `TimeoutException`, which the same `try` / `catch` catches as any other async throw. It waits on either backing. On expiry:
  - a called coroutine is cancelled, unless it is parked on a list or holds a
    lock; then the handle is given up instead, and the coroutine runs on to
    its end;
  - a `spawn`ed task, with a stack or without one, is never cancelled. The
    handle is given up: the task runs on to its end, and its outcome is
    released rather than handed to anyone.
- **Structural gates**, all scoped to an `async fn` **body**:

  | Code | Refuses |
  |---|---|
  | **E0721** | `await` inside a loop |
  | **E0722** | `await` inside a `defer`, a `synchronized` block, or a `try` with a `finally`. A bare `try` / `catch` is allowed, and a `try (r : T = …)` resource's close is a `defer` |
  | **E0723** | an `async main` |
  | **E0725** | an arena inside an `async fn` |
  | **E0767** | anything that would park the task driving the machine while the machine's frame is on the stack: a `synchronized` block, or a call that reaches a `@wait(parks)` native or a body that waits |

  The same shapes are legal in an ordinary function.
- The two worlds compose. `spawn` may target an `async fn` (the worker drives it on its own loop), and an `async fn` may `spawn` a `Future<T>` and `await` it across a suspension.
- IO is awaitable: `Socket.connectAsync` / `readAsync` / `writeAsync`, `ServerSocket.acceptAsync` and `dnsResolveAsync` (see [`net.md`](net.md)). `HttpClient::getAsync` and `postAsync` are written in Axle and `spawn` the exchange, so they answer a `Future<string>` that you `await`. File IO has no async verbs (see the Limits table).

## Traits

### `trait Condition`

A wait-and-notify contract: a task parks in `waitFor` until another task signals.

| Method | Signature | Throws |
|---|---|---|
| `waitFor` | `() : void` | `InterruptedException` |
| `waitForMillis(millis)` | `(i64) : void` | `InterruptedException`, `TimeoutException` |
| `signal` / `signalAll` | `() : void` | — |

No class in the stdlib opts into `Condition` yet (see Limits).

### `trait Channel : Closeable`

A message queue carrying `i32` values. `send` and `receive` wait. `trySend` and `tryReceive` never do.

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

A `send` or `receive` on a closed channel raises `InterruptedException`, the class both verbs declare. The wait ended because the channel closed, not because it was satisfied.

**"Blocking" means the task, not the thread.** Both channel classes are carried by the kernel channel (see [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)):

- a `send` that finds a bounded channel full, and a `receive` that finds an empty one, suspend the **task** that made them and hand its carrier back to the loop. The other tasks that carrier runs keep running while one waits;
- a frame with no task on it (the top of `main`, or a thread a native created) drives that loop instead, which is what `await` does from the same frame.

**`close()` ends both waits.** It is the end of stream that a parked `receive` waits for. It also releases a `send` parked on space that no receive will ever make. The class closes its kernel when the last handle to it drops.

**Which verbs are `@wait(parks)`.** An unbounded channel's `send` never waits, so it is the one verb here not declared `@wait(parks)`. Every other waiting verb is declared so, which is what makes an `async fn` that calls one fail with E0767.

**What a machine makes of each one.** A state machine has no stack to park, so it waits on a parking native only through a suspend form. The one list is `axle_common::abi::suspend_form::PARKING_NATIVES`: each `@wait(parks)` native of the stdlib has a row, with its form or the reason it has none.

| Form | Natives |
|---|---|
| `AwaitTwin`: await the `Future` twin, same arguments | `sleep` → `Async.sleep`, `dnsResolve` → `dnsResolveAsync`, `Socket.connect` → `Socket.connectAsync`, `ServerSocket.accept` → `ServerSocket.acceptAsync` |
| none, `PollNotExposed`: the runtime has a poll, no stdlib door names it | the lock, read-write lock, semaphore, latch and channel verbs |
| none, `DeadlineNotPolled` | `CountDownLatch.waitForMillis` |
| none, `BufferHeldAcrossTheWait` | `streamReadInto`, `streamWriteFrom` |
| none, `NoTwin` | `dnsResolveAny`, both `isReachable`, `Socket.connectWithin`, `InetAddress.getByName`, `Process.waitFor` |
| none, `SettleNotAwaitable`: the row settles through the carrier's watch, and no expression awaits it | `Thread.join` |

A caller of a native with no form keeps a stack of its own ([`spawn-backing.md`](../concurrency/spawn-backing.md#step-1-the-frame-form)). A test reads the embedded metadata and holds the table to it: a new parking native, or a twin whose parameters or result drift, goes red.

**The `try` verbs flatten the answer.** `trySend` answers `false` for a full channel and for a closed one alike. `tryReceive` answers `0` for both "nothing yet" and "nothing ever". A caller that needs the distinction calls `receive`, which raises on the closed one.

## Classes

### `class Async`

The static facade of the async world. It holds no handle.

| Member | Signature | Notes |
|---|---|---|
| `sleep(ms)` | `(i64) : Future<void>` | a timer on the event loop; `await` parks the coroutine, not the thread |

`Future::all` is not declared here; it is the intrinsic described above.

### `class Thread`

`Thread::run(f, args…)` and `Thread::create(f, args…)` are compiler intrinsics with no declared signature. The class declares the three instance verbs. The entry is a named function or static method, not a closure.

| Method | Signature | Throws |
|---|---|---|
| `run` | `() : void`, starts a thread that `Thread::create` prepared | `IllegalStateException`: a second `run()`, or a handle that names no created thread |
| `join` | `() : void`, `@wait(parks)`; re-raises whatever the body threw, as if thrown at the `join` | `IllegalStateException`: a second `join`, a `join` before `run()`, or a handle that names no thread. The body's own exception class is not declared |
| `isAlive` | `() : bool`, never blocks | — |

A `Thread` is one-shot and never cancelled. Dropping the handle detaches the thread, whose work still happens. Only the ability to wait for it is lost.

### `class ReentrantLock`

One `axle_runtime::wait::TaskLock` per handle.

- **Explicit pairs, no RAII.** The Axle ABI exposes `lock()` and `unlock()` as independent operations. No guard is held across the FFI boundary, because a guard cannot survive the return from the call that took it.
- **The owner is the task** that locked it (a plain frame's thread, outside any task). A sibling task on the same carrier waits like any contender, and a contended `lock()` parks the task rather than the carrier.
- **Reentrant.** The owner may `lock()` repeatedly, and must `unlock()` a matching number of times.
- **A stray `unlock()` is refused, not obeyed.** Obeying it would release a lock the caller never took, and hand a contender a hold the real owner still believes it has. The refusal raises `IllegalStateException`, which `unlock` declares.
- `isLocked()` reads the live lock state.

| Method | Signature | Throws |
|---|---|---|
| `lock` | `() : void`, `@wait(parks)` | — |
| `unlock` | `() : void` | `IllegalStateException` |
| `tryLock` / `isLocked` | `() : bool` | — |

```axle
use std::concurrent::ReentrantLock;

fn guarded(lock : ReentrantLock) : void {
    lock.lock();
    // critical section
    lock.unlock();
}
```

**A parked waiter outlives its owner's release.** The lock, latch, read/write lock and semaphore classes register an `Arc` of their kernel primitive. A waiting verb first tries on a borrow of it: a free lock, an open latch, a permit left.

Only a call that has to wait takes a share and parks on it (`take_or_wait` in `crates/5-stdlib/axle_stdlib/native/concurrent/waiting.rs`). It never parks on a reference into the handle table.

The program may release the handle while a task waits, and the share keeps the primitive alive until that wait ends. The channels do the same with their kernel.

A handle released *before* the waiting call reaches it is not covered: the handle is the registration's address, and nothing tells a freed one from a live one.

**A release closes the primitive.** `__release` closes the kernel primitive before it drops the registration's share, as the channels do. With the owner gone, nothing would ever satisfy a wait still parked on it.

The wait ends `Closed`, unless its condition already held. The verbs that declare `InterruptedException` (`waitFor`, `waitForMillis`, `acquire`) raise it. `lock`, `readLock` and `writeLock` declare nothing, and return without the hold.

**A null handle raises only what the verb declares.**

- `CountDownLatch.waitFor` and `waitForMillis`, `Semaphore.acquire`, and the channels' `send` and `receive` raise `InterruptedException`, their declared class.
- `lock`, `readLock`, `writeLock` and `countDown` declare nothing and raise nothing.
- The paired `unlock`, `readUnlock` and `writeUnlock` report the handle as `IllegalStateException`.

A raise of an undeclared class has no poll after the call to reach, so it would surface at an unrelated call.

### `class UnboundedChannel : Channel`

A queue with no capacity bound. `send` never waits, because it never meets a full queue.

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32`, `@wait(parks)` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `class BoundedChannel : Channel`

A queue holding at most `capacity` values. A `send` into a full queue parks the producer, which is the back-pressure. A capacity below one is read as one, because a channel that buffers nothing would need a sender and a receiver to meet inside one call.

| Method | Signature | Throws |
|---|---|---|
| `constructor(capacity)` | `(i32)` | — |
| `send(value)` | `(i32) : void`, `@wait(parks)` | `InterruptedException` |
| `receive` | `() : i32`, `@wait(parks)` | `InterruptedException` |
| `trySend(value)` | `(i32) : bool` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### Atomic cells

`AtomicI32`, `AtomicI64` and `AtomicBoolean` each hold their value in a boxed cell. Their common methods are **lowered in place**: `get`, `set`, the counter steps, `compareAndSet` and `swap` become one hardware atomic on the cell's address. Sema stamps `atomic_lowering` on the native stub of each of those methods, and codegen reads the stamp. The ordered `getAcquire`, `setRelease` and `compareAndSetAcqRel` variants are lowered in place too, with the `Acquire`, `Release` and `AcquireRelease` orderings (`axle_hir_core`'s `tables/atomics.rs` lists every symbol).

The native constructor and release still use the native functions, and their wrappers are `repr(transparent)` over the standard atomic, so the cell is exactly its integer.

> **Unverified:** on the native path a default-constructed cell (handle `0`) answers `false` (a test in `native/concurrent/atomics.rs`); the store on handle `0` was not traced.

### `class AtomicI32`

A 32-bit counter. A reader and a writer on different threads observe one indivisible transition.

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i32)` |
| `get` | `() : i32` |
| `set(newValue)` | `(i32) : void` |
| `incrementAndGet` / `decrementAndGet` | `() : i32` |
| `addAndGet(delta)` | `(i32) : i32` |
| `compareAndSet(expected, update)` | `(i32, i32) : bool` |
| `swap(newValue)` | `(i32) : i32`, returns the value it replaced |
| `getAcquire` | `() : i32`, acquire ordering |
| `setRelease(newValue)` | `(i32) : void`, release ordering |
| `compareAndSetAcqRel(expected, update)` | `(i32, i32) : bool`, acquire-release ordering |

### `class AtomicI64`

The 64-bit counter, with the same methods as `AtomicI32`, over `i64`.

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i64)` |
| `get` | `() : i64` |
| `set(newValue)` | `(i64) : void` |
| `incrementAndGet` / `decrementAndGet` | `() : i64` |
| `addAndGet(delta)` | `(i64) : i64` |
| `compareAndSet(expected, update)` | `(i64, i64) : bool` |
| `swap(newValue)` | `(i64) : i64`, returns the value it replaced |
| `getAcquire` | `() : i64`, acquire ordering |
| `setRelease(newValue)` | `(i64) : void`, release ordering |
| `compareAndSetAcqRel(expected, update)` | `(i64, i64) : bool`, acquire-release ordering |

### `class AtomicBoolean`

A flag with atomic load, store and compare-and-swap.

| Method | Signature |
|---|---|
| `constructor(initial)` | `(bool)` |
| `get` | `() : bool` |
| `set(newValue)` | `(bool) : void` |
| `compareAndSet(expected, update)` | `(bool, bool) : bool` |
| `getAcquire` | `() : bool`, acquire ordering |
| `setRelease(newValue)` | `(bool) : void`, release ordering |
| `compareAndSetAcqRel(expected, update)` | `(bool, bool) : bool`, acquire-release ordering |

### `class CountDownLatch`

A single-shot barrier. It starts at a count, `countDown()` lowers it, and waiters are released when it reaches zero. A count at or below zero is already open: a negative count asks for no count-downs at all, the same reading `Semaphore` gives a negative permit count, and `countDown` past zero leaves the count at zero.

| Method | Signature | Throws |
|---|---|---|
| `constructor(count)` | `(i32)` | — |
| `countDown` | `() : void` | — |
| `waitFor` | `() : void`, `@wait(parks)` | `InterruptedException` |
| `waitForMillis(millis)` | `(i64) : void`, `@wait(parks)`; an expired deadline throws | `InterruptedException`, `TimeoutException` |
| `getCount` | `() : i32` | — |

### `class ReadWriteLock`

Readers share the lock, and the writer holds it exclusively. A reader that arrives while a writer waits queues behind it. A contended acquire parks the task. Each hold is recorded against the task that took it, so `readUnlock` releases one of the caller's own read holds and is refused when it has none. It never spends another reader's hold.

| Method | Signature | Throws |
|---|---|---|
| `readLock` / `writeLock` | `() : void`, `@wait(parks)` | — |
| `readUnlock` / `writeUnlock` | `() : void` | `IllegalStateException`, when the caller does not hold the lock |
| `tryReadLock` / `tryWriteLock` | `() : bool` | — |

A caller that already holds a read lock takes another at once.

### `class Semaphore`

A counting permit pool. `acquire` waits while no permit is free.

| Method | Signature | Throws |
|---|---|---|
| `constructor(permits)` | `(i32)` | — |
| `acquire` | `() : void`, `@wait(parks)` | `InterruptedException` |
| `tryAcquire` | `() : bool` | — |
| `release` | `() : void` | — |
| `availablePermits` | `() : i32`, a snapshot | — |

**Every wait above parks the task.** `CountDownLatch.waitFor`, a `ReadWriteLock` lock that has to wait, and `Semaphore.acquire` with no permit are the kernel's `TaskLatch`, `TaskRwLock` and `TaskSemaphore` (`axle_runtime::wait`).

A task registers on the primitive's queue and hands its carrier back. A frame with no task drives its loop instead.

`waitForMillis` registers the same way, and is owed a wake at its deadline too, whichever comes first.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `AtomicReference<T>` | Not provided: it needs generic classes over a handle type. | `axle/concurrent/concurrent.axle`, once a generic atomic cell has a native pair. |
| `trait Condition` | Declared with `waitFor`, `waitForMillis`, `signal`, `signalAll`. No class opts into it, so there is no `Condition` value to obtain. | A class that declares it, declared in `axle/concurrent/concurrent.axle`, with a native pair in `native/concurrent/`. |
| `readFileAsync` / `writeFileAsync` | Not implemented: the file IO surface has no async verbs. | The file module of `axle_stdlib`, beside the reactor-backed socket verbs. |

## See also

- [`../concurrency/async-world.md`](../concurrency/async-world.md) — the two worlds behind `Future<T>` and how a `spawn` picks its backing.
- [`../concurrency/spawn-backing.md`](../concurrency/spawn-backing.md) — the frame-or-stack choice for a `spawn`.
- [`../concurrency/coroutine-lifecycle.md`](../concurrency/coroutine-lifecycle.md) — one coroutine from its call to its teardown.
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — how the verbs and the launches are lowered.
- [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md) — the runtime index for the carriers, tasks and waits.
