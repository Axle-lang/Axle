# Concurrency primitives

`std/concurrent` ships the building blocks for coordinated
multi-threaded code : atomic counters, locks of various flavours,
channels for message passing, and rendezvous primitives. This page
catalogs the choices with worked examples ;
[`multithreading.md`](./multithreading.md) covers how to spawn the
threads in the first place.

## When to use what

| You need to … | Reach for … |
|---|---|
| share a single int / long / bool, atomic ops only | `AtomicI32` / `AtomicI64` / `AtomicBoolean` |
| protect a multi-step read-modify-write | `synchronized (lock) { … }` |
| read often, write rarely | `ReadWriteLock` |
| pass values between threads | `BoundedChannel` / `UnboundedChannel` |
| wait until N tasks finish | `CountDownLatch` |
| cap concurrent in-flight work | `Semaphore` |
| explicit reentrant lock object | `ReentrantLock` |

## Atomic primitives

### `AtomicI32` — lock-free counter

```axle
use std::concurrent::AtomicI32;

fn main() : i32 {
    let counter : AtomicI32 = new AtomicI32(0);
    counter.increment();                       // returns the old value
    counter.addAndGet(10);                     // returns the new value (11)
    counter.decrement();                       // back to 10
    counter.set(0);
    if (counter.get() != 0) { return 1; }
    return 0;
}
```

`AtomicI32` exposes :
- `get()` / `set(v)` — atomic load / store
- `increment()` / `decrement()` — `fetch_add(±1)`, returns the new value
- `addAndGet(d)` — returns new value after adding `d`

Cross-thread example :

```axle
fn bump1000(hits : Shared<AtomicI32>) : i32 {
    let i : i32 = 0;
    while (i < 1000) { hits.increment(); i = i + 1; }
    return 0;
}

fn main() : i32 {
    let hits : Shared<AtomicI32> = new shared AtomicI32(0);

    let f1 : Future<i32> = spawn bump1000(hits);
    let f2 : Future<i32> = spawn bump1000(hits);

    await f1;
    await f2;
    return hits.get();                         // 2000 — never less, never more
}
```

### `AtomicI64` — same shape, 64-bit

```axle
use std::concurrent::AtomicI64;

let bytes : AtomicI64 = new AtomicI64(0);
bytes.addAndGet(4096);
let total : i64 = bytes.get();
```

Its single-step helpers are `incrementAndGet()` / `decrementAndGet()`
(returning the new value) — `AtomicI64` does not use `AtomicI32`'s
`increment()` / `decrement()` spelling.

### `AtomicBoolean` — flag with CAS

```axle
use std::concurrent::AtomicBoolean;

let started : AtomicBoolean = new AtomicBoolean(false);

// Idempotent init — only the first caller does the work.
if (started.compareAndSet(false, true)) {
    runOnceInitialization();
}
```

`compareAndSet(expected, update)` returns `true` if the swap fired,
`false` if the current value didn't match `expected`. Standard CAS
semantics.

## `synchronized` blocks

The simplest mutual-exclusion primitive : pass any object, take
its identity-keyed reentrant lock for the block.

```axle
class Account {
    id      : i32,
    balance : i32,
    constructor(id : i32, initial : i32) {
        this.id = id;
        this.balance = initial;
    }
}

fn transfer(from : Shared<Account>, to : Shared<Account>, amount : i32) : void {
    // Lock ordering by a stable key (the account id) avoids AB-BA
    // deadlocks : every thread takes the two locks in the same order.
    if (from.id < to.id) {
        synchronized (from) {
            synchronized (to) {
                from.balance = from.balance - amount;
                to.balance   = to.balance + amount;
            }
        }
    } else {
        synchronized (to) {
            synchronized (from) {
                from.balance = from.balance - amount;
                to.balance   = to.balance + amount;
            }
        }
    }
}
```

Properties :
- Re-entrant : a thread holding the lock can re-enter without
  deadlocking.
- Exception-safe : the lock releases even if the body throws.
- Block-scoped : no `try { lock.lock(); … } finally { lock.unlock(); }`
  boilerplate.

## `ReentrantLock` — explicit lock object

When you need `tryLock` semantics or want a lock object you can
pass around explicitly :

```axle
use std::concurrent::ReentrantLock;

fn main() : i32 {
    let lock : ReentrantLock = new ReentrantLock();

    if (lock.tryLock()) {
        defer lock.unlock();
        doProtectedWork();
    } else {
        // lock was busy — back off
    }
    return 0;
}
```

Methods :
- `lock()` — block until acquired
- `tryLock()` — non-blocking, returns `boolean`
- `unlock()` — release ; only the holder may call
- `isLocked()` — query, no synchronization (advisory)

Pair `lock()` / `tryLock()` with `defer unlock()` immediately.

## `ReadWriteLock` — multi-reader single-writer

When reads dominate writes :

```axle
use std::concurrent::ReadWriteLock;

class Cache {
    rw    : ReadWriteLock,
    data  : HashMap<string, string>,

    constructor() {
        this.rw   = new ReadWriteLock();
        this.data = new HashMap<string, string>();
    }

    fn get(key : string) : string throws NoSuchElementException {
        this.rw.readLock();
        defer this.rw.readUnlock();
        return this.data.get(key);
    }

    fn put(key : string, value : string) : void {
        this.rw.writeLock();
        defer this.rw.writeUnlock();
        this.data.put(key, value);
    }
}
```

Many readers can hold `readLock()` simultaneously ; `writeLock()`
excludes all readers and other writers. Not re-entrant across the
read/write boundary — a thread holding `readLock` must release it
before calling `writeLock`.

## Channels

`Channel`s carry `i32` values between threads. The bounded variant
applies backpressure ; the unbounded variant grows the buffer
indefinitely.

### `BoundedChannel`

`spawn` takes a function call, so the producer and consumer are named
functions :

```axle
use std::concurrent::BoundedChannel;

fn produce(ch : Shared<BoundedChannel>) : i32 throws InterruptedException {
    ch.send(1);
    ch.send(2);
    ch.send(3);                                // blocks until consumer drains
    return 0;
}

fn consume(ch : Shared<BoundedChannel>) : i32 throws InterruptedException {
    let sum : i32 = 0;
    for (i of 0..3) { sum = sum + ch.receive(); }
    return sum;
}

fn main() : i32 throws InterruptedException {
    let ch : Shared<BoundedChannel> = new shared BoundedChannel(2);

    let producer : Future<i32> = spawn produce(ch);
    let consumer : Future<i32> = spawn consume(ch);

    await producer;
    let result : i32 = await consumer;          // 6

    ch.close();
    return result;
}
```

### Non-blocking variants

```axle
let ch : BoundedChannel = new BoundedChannel(1);

if (ch.trySend(42)) {
    // value queued
} else {
    // channel full — drop, retry, or back off
}

let v : i32 = ch.tryReceive();                 // 0 if empty (sentinel)
```

`trySend` returns `false` on a full channel ; `tryReceive` returns
`0` on an empty one (it has no `Option<T>` equivalent today —
combine with a separate `isEmpty()` check if zero is a legitimate
payload).

### `UnboundedChannel`

Same API minus the capacity argument :

```axle
let ch : UnboundedChannel = new UnboundedChannel();
ch.send(1); ch.send(2); ch.send(3);            // never blocks
```

Buffer grows without bound — only use when you can prove the
producer is rate-limited elsewhere.

## `CountDownLatch` — single-shot barrier

```axle
use std::concurrent::CountDownLatch;

fn initWorker(ready : Shared<CountDownLatch>) : i32 {
    initializeWorker();
    ready.countDown();
    return 0;
}

fn main() : i32 throws InterruptedException {
    let ready : Shared<CountDownLatch> = new shared CountDownLatch(3);

    let i : i32 = 0;
    while (i < 3) {
        spawn initWorker(ready);
        i = i + 1;
    }

    ready.waitFor();                            // unblocks once all 3 fire
    startAcceptingRequests();
    return 0;
}
```

`waitFor()` blocks until the counter hits zero ;
`waitForWithTimeout(ms)` returns `false` on timeout instead of
blocking forever. The counter is single-use — re-arm with a fresh
latch.

## `Semaphore` — permit pool

Cap the number of concurrent operations :

```axle
use std::concurrent::Semaphore;

fn handleOne(connPool : Shared<Semaphore>) : i32 throws InterruptedException {
    connPool.acquire();
    defer connPool.release();
    handleRequest();
    return 0;
}

fn main() : i32 throws InterruptedException {
    let connPool : Shared<Semaphore> = new shared Semaphore(8);

    let i : i32 = 0;
    while (i < 100) {
        spawn handleOne(connPool);
        i = i + 1;
    }
    return 0;
}
```

At most 8 worker threads run `handleRequest` simultaneously ; the
rest park inside `acquire()`. `tryAcquire()` is the non-blocking
variant.

## `ThreadPoolExecutor` — managed worker pool

When you want a long-lived pool instead of one-shot `spawn`s :

```axle
use std::concurrent::ThreadPoolExecutor;
use std::concurrent::Runnable;

class HelloTask implements Runnable {
    name : string,
    constructor(name : string) { this.name = name; }
    fn run() : void {
        // print or log
    }
}

fn main() : i32 throws UnsupportedOperationException, InterruptedException {
    let pool : ThreadPoolExecutor = new ThreadPoolExecutor(4, 8);  // core, max

    let i : i32 = 0;
    while (i < 20) {
        pool.execute(new HelloTask("task-" + i));
        i = i + 1;
    }

    pool.shutdown();
    pool.waitForTermination();
    return 0;
}
```

`execute(Runnable)` queues the task ; the pool's worker threads
drain the queue. `shutdown()` stops accepting new work ;
`waitForTermination()` blocks until the queue drains.

## Choosing between `synchronized` and explicit locks

```
synchronized (X) { … }      // block-scoped, exception-safe, reentrant
ReentrantLock                // explicit, can pass around, tryLock available
ReadWriteLock                // multi-reader / single-writer
```

Default to `synchronized` — less ceremony, automatic release, and
the lock travels with the data. Reach for `ReentrantLock` when you
need `tryLock`, and `ReadWriteLock` when reads vastly outnumber
writes.

## See also

- [Multithreading basics](./multithreading.md) — `spawn` / `await`
- [`Shared<T>` reference counting](../memory/shared.md) — lifetime
- [`std/concurrent` reference](../stdlib/reference/concurrent.md) — full API
- [Concept index](../language/concept-index.md) — every concurrency primitive cross-linked
