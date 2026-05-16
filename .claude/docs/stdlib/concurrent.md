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

> ⚠ `start` raises `UnsupportedOperationException` — needs Runnable callback ABI (closure + reverse-FFI). Use the built-in `spawn fn()` for real OS threads.

| Method | Signature | Throws |
|---|---|---|
| `constructor(name)` | `(string)` | — |
| `start` | `() : void` | `UnsupportedOperationException` |
| `join` | `() : void` | `InterruptedException` |
| `joinWithTimeout(millis)` | `(i64) : void` | `InterruptedException` |
| `getName` / `getId` | `() : string` / `() : i64` | — |
| `isAlive` / `isDaemon` | `() : boolean` | — |
| `setDaemon(daemon)` | `(boolean) : void` | — |

### `class ReentrantLock`

> ⚠ `lock()` is a stub — the parking_lot guard is dropped immediately because there's no per-thread bookkeeping to hold it across the FFI boundary. `isLocked()` always reads `false`.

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

> ⚠ `execute(Runnable)` raises `UnsupportedOperationException` — needs the Runnable callback ABI.

| Method | Signature | Throws |
|---|---|---|
| `constructor(core, max)` | `(i32, i32)` | — |
| `execute(task)` | `(Runnable) : void` | `UnsupportedOperationException` |
| `shutdown` | `() : void` | — |
| `waitForTermination` | `() : void` | `InterruptedException` |
| `waitForTerminationWithTimeout(millis)` | `(i64) : boolean` | `InterruptedException` |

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
