# `std/concurrent`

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
| `trySend(value)` | `(i32) : boolean` | — |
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
| `isAlive` | `() : boolean` | — |
| `isDaemon` | `() : boolean` | `UnsupportedOperationException` (not implemented) |
| `setDaemon(daemon)` | `(boolean) : void` | `UnsupportedOperationException` (not implemented) |

### `class ReentrantLock`

Backed by `parking_lot`'s raw reentrant mutex. The Axle ABI exposes explicit `lock()` / `unlock()` pairs (no RAII): they are independent operations with no guard held across the FFI boundary. Reentrant — the owning thread may `lock()` repeatedly and must `unlock()` a matching number of times. `isLocked()` reads the live lock state.

| Method | Signature |
|---|---|
| `lock` / `unlock` | `() : void` |
| `tryLock` / `isLocked` | `() : boolean` |

### `class UnboundedChannel implements Channel`

| Method | Signature | Throws |
|---|---|---|
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : boolean` | — |
| `tryReceive` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

### `class BoundedChannel implements Channel`

| Method | Signature | Throws |
|---|---|---|
| `constructor(capacity)` | `(i32)` | — |
| `send(value)` | `(i32) : void` | `InterruptedException` |
| `receive` | `() : i32` | `InterruptedException` |
| `trySend(value)` | `(i32) : boolean` | — |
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
| `waitForTerminationWithTimeout(millis)` | `(i64) : boolean` | `UnsupportedOperationException` (not implemented) |

### `class AtomicInteger`

| Method | Signature |
|---|---|
| `constructor(initial)` | `(i32)` |
| `get` | `() : i32` |
| `set(newValue)` | `(i32) : void` |
| `increment` / `decrement` | `() : i32` |
| `addAndGet(delta)` | `(i32) : i32` |

### `class AtomicLong`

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
| `constructor(initial)` | `(boolean)` |
| `get` | `() : boolean` |
| `set(newValue)` | `(boolean) : void` |
| `compareAndSet(expected, update)` | `(boolean, boolean) : boolean` |

### `class CountDownLatch`

| Method | Signature | Throws |
|---|---|---|
| `constructor(count)` | `(i32)` | — |
| `countDown` | `() : void` | — |
| `waitFor` | `() : void` | `InterruptedException` |
| `waitForWithTimeout(millis)` | `(i64) : boolean` | `InterruptedException` |
| `getCount` | `() : i32` | — |

### `class ReadWriteLock`

| Method | Signature |
|---|---|
| `readLock` / `readUnlock` | `() : void` |
| `writeLock` / `writeUnlock` | `() : void` |
| `tryReadLock` / `tryWriteLock` | `() : boolean` |

### `class Semaphore`

| Method | Signature | Throws |
|---|---|---|
| `constructor(permits)` | `(i32)` | — |
| `acquire` | `() : void` | `InterruptedException` |
| `tryAcquire` | `() : boolean` | — |
| `release` | `() : void` | — |
| `availablePermits` | `() : i32` | — |

> ❌ Missing: `class Executors` factory, `AtomicReference<T>` (generics), real `Thread.start(Runnable)`.
