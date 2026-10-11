# `std/concurrent`

> This module is the **class-based** threading toolbox (locks, channels,
> atomics, latches). The two **language-level** concurrency worlds — the
> `spawn` stackful-task world and the `async fn` coroutine world, both
> minting the one handle type `Future<T>` — are built-ins, not stdlib classes;
> they are documented below
> and in [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
> + [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

## The two built-in concurrency worlds

| Way to mint | Handle | Consume | Backed by |
|---|---|---|---|
| `spawn fn(args)` | `Future<T>` | `await t`, `t.isAlive()`, `t.timeout(ms)` | stackful task on a pooled stack (`axle_task_*`) |
| call an `async fn` | `Future<T>` | `await t`, `t.isAlive()`, `t.timeout(ms)` | cooperative event loop, one per thread (`axle_coro_*`) |
| `Thread::run(f, args…)` | `Thread` | `t.join()`, `t.isAlive()` | OS thread (`axle_thread_*`) |
| `Thread::create(f, args…)` | `Thread`, unstarted | `t.run()` starts it, then `t.join()`, `t.isAlive()` | OS thread (`axle_thread_create`, started by `start_created_thread`) |

- `async fn f(…) : T` bodies are lowered to coroutine state machines;
  calling one runs nothing until awaited. An `async fn` must contain at
  least one suspension point (`await`, `.timeout`) — else **E0726**.
- `Async::sleep(ms) : Future<void>` — the loop's base awaitable (a timer).
  The only declared member of `class Async` in `concurrent.axle`;
  `Async::all` is a compiler intrinsic with no declared signature (see
  [`../concurrency/join-all.md`](../concurrency/join-all.md), "`Async::all`
  is a compiler intrinsic, not a native").
  `Async` is a class under the surface convention
  ([`surface-convention.md`](surface-convention.md)) because it carries a
  stream: the per-thread event loop whose registered futures every call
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
- `t.timeout(ms)` — resolved → its value; expired → cancel the future
  and `throw TimeoutException`, caught by the same `try`/`catch` as any
  other async throw (the single error channel, no value-on-expiry form).
  It waits on either backing. On expiry:
  - a coroutine is cancelled;
  - a `spawn`-minted task, which owns a stack and may hold a lock, cannot be
    stopped from outside, so the handle is given up instead — the task runs on
    to its end and its outcome is released rather than handed to anyone.
- Structural gates, all scoped to an `async fn` **body**: **E0721**
  await-in-loop, **E0722** await-in-`defer` / `synchronized` /
  `try`-with-`finally` (a bare `try`/`catch` is
  **allowed**; a `try (r : T = …)` resource's close is a `defer`),
  **E0723** async `main`, **E0725** arena-in-async, and
  **E0767** for anything that would park the task driving the machine with
  the machine's frame on its stack — a `synchronized` block, or a call that
  reaches a `@wait(parks)` native or a body that waits. The same shapes are
  legal in an ordinary function.
- The two worlds compose: `spawn` may target an `async fn` (the worker
  drives it on its own loop), and an `async fn` may `spawn` a `Future<T>` and
  `await` it across a suspension. E0724 is retired.
- IO is awaitable: `Socket.connectAsync/readAsync/writeAsync`,
  `ServerSocket.acceptAsync`, `dnsResolveAsync` (see net.md). HTTP is not
  among them: `HttpClient::getAsync/postAsync` are written in Axle and
  `spawn` the exchange, so they answer a `Future<string>` you `await`.
  File IO has no async verbs — `readFileAsync`/`writeFileAsync` are not
  implemented.

## Traits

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

A `send` or `receive` on a closed channel raises `InterruptedException`, the
class both verbs declare: the wait was ended by the channel rather than
satisfied.

**"Blocking" means the task, not the thread.** Both classes are carried by the
kernel channel ([`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)):

- a `send` that finds a bounded channel full and a `receive` that finds an
  empty one suspend the **task** that made them and hand its carrier back to
  the loop, so the other tasks that carrier runs keep running while one waits;
- a frame with no task on it — the top of `main`, or a thread a native
  created — drives that loop instead, which is what `await` does from the same
  frame.

**`close()` ends both waits.** It is the end of stream a parked `receive` waits
for, and it is also what releases a `send` parked on space no receive will ever
make. The class closes its kernel when the last handle to it drops.

**Which verbs are `@wait(parks)`.** An unbounded channel's `send` never waits,
so it is the one verb here not declared `@wait(parks)`. Every other waiting
verb is, which is what makes an `async fn` calling one E0767.

**The `try` verbs flatten the answer.** `trySend` answers `false` for a full
channel and for a closed one alike, and `tryReceive` answers `0` for both
"nothing yet" and "nothing ever". A caller that needs the distinction asks
`receive`, which raises on the closed one.

## Classes

### `class Thread`

`Thread::run(f, args…)` and `Thread::create(f, args…)` are compiler intrinsics
with no declared signature; the class declares the three instance verbs. The
entry is a named function or static method, not a closure.

| Method | Signature | Throws |
|---|---|---|
| `run` | `() : void` — starts a thread `Thread::create` prepared | `IllegalStateException` (a second `run()`, or a handle that names no created thread) |
| `join` | `() : void` — `@wait(parks)`; re-raises whatever the body threw, as if thrown at the `join` | `IllegalStateException` (a second `join`, a `join` before `run()`, a handle that names no thread); the body's own class is not declared |
| `isAlive` | `() : bool` — never blocks | — |

A `Thread` is one-shot and never cancelled: dropping the handle detaches the
thread, whose work still happens.

### `class ReentrantLock`

One `axle_runtime::wait::TaskLock` per handle.

- **Explicit pairs, no RAII.** The Axle ABI exposes `lock()` / `unlock()` as
  independent operations with no guard held across the FFI boundary, which is
  why the lock is a raw one over nothing rather than a guard over a value — a
  guard cannot survive the return from the call that took it.
- **The owner is the task** that locked it (a plain frame's thread outside any
  task), so a sibling task on the same carrier waits like any contender, and a
  contended `lock()` parks the task rather than the carrier.
- **Reentrant.** The owner may `lock()` repeatedly and must `unlock()` a
  matching number of times.
- **A stray `unlock()` is refused, not obeyed.** Obeying would release a lock
  the caller never took and hand a contender a hold the real owner still
  believes it has. The refusal raises `IllegalStateException`, which `unlock`
  declares, so a caller cannot mistake it for a release.
- `isLocked()` reads the live lock state.
- `lock()` is declared `@wait(parks)`, so an `async fn` calling it is E0767.

| Method | Signature | Throws |
|---|---|---|
| `lock` | `() : void` | — |
| `unlock` | `() : void` | `IllegalStateException` |
| `tryLock` / `isLocked` | `() : bool` | — |

**A parked waiter outlives its owner's release.** The lock, latch, read/write
lock and semaphore classes register an `Arc` of their kernel primitive. A
waiting verb first tries on a borrow of it — a free lock, an open latch, a
permit left — and only a call that has to wait takes a share and parks on it
(`take_or_wait` in `crates/5-stdlib/axle_stdlib/native/concurrent/waiting.rs`), never on a reference into the handle
table: the program may release the handle while a task waits, and the share
keeps the primitive alive until that wait ends. The channels do the same with
their kernel. A handle released *before* the waiting call reaches it is not
covered: the handle is the registration's address, and nothing tells a freed
one from a live one.

**A release closes the primitive.** `__release` closes the kernel primitive
before it drops the registration's share, as the channels do: with the owner
gone, nothing would ever satisfy a wait still parked on it. The wait ends
`Closed` — unless its condition already held — and the verbs declaring
`InterruptedException` (`waitFor`, `waitForWithTimeout`, `acquire`) raise it;
`lock`, `readLock` and `writeLock` declare nothing and return without the hold.

**A null handle raises only what the verb declares.** `CountDownLatch.waitFor`
/ `waitForWithTimeout`, `Semaphore.acquire` and the channels' `send` /
`receive` raise `InterruptedException`, their declared class. `lock`,
`readLock`, `writeLock` and `countDown` declare nothing and raise nothing; the
paired `unlock` / `readUnlock` / `writeUnlock` reports the handle as
`IllegalStateException`. A raise of an undeclared class has no poll after the
call to reach and would surface at an unrelated one.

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

The three atomic classes are lowered in place: a method call is the hardware
instruction on the cell behind the handle, not a call into the native shim (sema
stamps `atomic_lowering`, codegen reads it). The native functions stay — the
constructor and the release still use them — and their wrappers are
`repr(transparent)` over the std atomic so the cell is exactly its integer. A
default-constructed object (handle `0`) answers `0` / `false`, and a store does
nothing, on both paths.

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

| Method | Signature | Throws |
|---|---|---|
| `readLock` / `writeLock` | `() : void` | — |
| `readUnlock` / `writeUnlock` | `() : void` | `IllegalStateException` — raised on a release the caller does not hold |
| `tryReadLock` / `tryWriteLock` | `() : bool` | — |

One `axle_runtime::wait::TaskRwLock` per handle. Every hold is recorded against
the task that took it (a plain frame's thread outside any task), so
`readUnlock` releases one of the caller's own read holds and is refused when it
has none — it never spends another reader's hold. Writer-preferring: a reader
arriving while a writer waits queues behind it, except a caller that already
holds a read lock, which the writer is waiting on.

### `class Semaphore`

| Method | Signature | Throws |
|---|---|---|
| `constructor(permits)` | `(i32)` | — |
| `acquire` | `() : void` | `InterruptedException` |
| `tryAcquire` | `() : bool` | — |
| `release` | `() : void` | — |
| `availablePermits` | `() : i32` | — |

**Every wait above parks the task.** `CountDownLatch.waitFor`, a
`ReadWriteLock` lock that has to wait, and `Semaphore.acquire` with no permit
are the kernel's `TaskLatch`, `TaskRwLock` and `TaskSemaphore`
(`axle_runtime::wait`): a task registers on the primitive's queue and hands its
carrier back, a frame with no task drives its loop. `waitForWithTimeout`
registers the same way and is owed a wake at its deadline too, whichever comes
first. Each waiting verb is declared `@wait(parks)`.

> ❌ Missing: `AtomicReference<T>` (generics).
