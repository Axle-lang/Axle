---
title: "Channels, latches, semaphores and atomics"
description: "Method reference for the value-carrying and counting primitives of std/concurrent: BoundedChannel and UnboundedChannel, CountDownLatch, Semaphore and the atomic cells, with the exception each verb declares."
tags: ["concurrency", "channels", "atomics", "semaphore", "latch"]
---

# Channels, latches, semaphores and atomics

**What.** The method reference for the primitives that carry a value from one task to another, count down to a shared point, cap a number of permits, or hold one word that tasks share. Each section gives one primitive's methods and the exception each verb declares.

**Why.** A channel, a latch, a semaphore and an atomic cell each answer a different question from a lock: where a value goes, when a count is reached, how many may run, what one word holds. Keeping their tables on one page lets a reader find a verb without reading the scheduling rules first.

**How.** Whether a verb parks the task, and which waits the scheduler owns, is decided once for all of them in [Concurrency primitives](./concurrency-primitives.md#every-wait-parks-the-task). This page only lists the verbs. Each primitive's `.axle` declaration in `std/concurrent` is the source of its signature column.

## Channels

A channel carries `i32` values.

`send` and `receive` wait when the queue is
full or empty. That wait parks the **task**, so the producer and the consumer
both make progress on one carrier.

`trySend` and `tryReceive` never wait.

| Method | `BoundedChannel` | `UnboundedChannel` | Throws |
|---|---|---|---|
| `send(v)` | parks while full | never waits | `InterruptedException` |
| `receive()` | parks while empty | parks while empty | `InterruptedException` |
| `trySend(v)` | `false` when full or closed | `false` when closed | none |
| `tryReceive()` | `0` when empty or closed | `0` when empty or closed | none |
| `close()` | ends both waits; releases a parked `send` | ends both waits | `IOException` |

### `BoundedChannel`

`spawn` takes a function call, so the producer and the consumer are named
functions. The capacity is the backpressure. A producer that outruns its
consumer eventually finds the queue full and waits there, which stops an
unbounded producer from growing the queue without limit.

```axle
use std::concurrent::BoundedChannel;

fn produce(ch : BoundedChannel) : void ! InterruptedException {
    for (i of 0..3) { ch.send(i + 1); }
}

fn consume(ch : BoundedChannel) : i32 ! InterruptedException {
    var sum : i32 = 0;
    for (i of 0..3) { sum = sum + ch.receive(); }
    return sum;
}

fn main() : i32 ! InterruptedException, IOException {
    let ch : BoundedChannel = new BoundedChannel(1);
    defer ch.close();

    let producer : Future<void> = spawn produce(ch);
    let consumer : Future<i32> = spawn consume(ch);
    await producer;
    return await consumer;                      // 6
}
```

A capacity below the number of sends does not fail. The producer parks when
the single slot is taken, and resumes as the consumer drains it. Nothing here
needs a thread of its own: a bounded channel between two tasks on one carrier
is a pipeline with backpressure.

`close()`, and the channel's release when its owner's scope ends, also
releases a `send` parked on a full queue. A producer waiting for room that no
receive will ever make would otherwise wait forever, so end of stream is an
answer to it.

### Non-blocking variants

```axle
use std::concurrent::BoundedChannel;

fn main() : i32 ! IOException {
    let ch : BoundedChannel = new BoundedChannel(1);

    if (ch.trySend(42)) {
        // value queued
    } else {
        // channel full or closed: drop, retry, or back off
    }

    let v : i32 = ch.tryReceive();             // 0 if empty or closed
    ch.close();
    return v - 42;
}
```

`trySend` answers `false` for a full channel and for a closed one alike.
`tryReceive` answers `0` for both "nothing yet" and "nothing ever".
`receive` is the verb that raises on a closed channel. Reserve `tryReceive`
for protocols where `0` is never a legitimate payload.

### `UnboundedChannel`

The same API, minus the capacity argument:

```axle
use std::concurrent::UnboundedChannel;

fn main() : i32 ! InterruptedException, IOException {
    let ch : UnboundedChannel = new UnboundedChannel();
    ch.send(1); ch.send(2); ch.send(3);        // never waits
    ch.close();
    return 0;
}
```

`send` never waits for room. That makes the unbounded variant the one to reach
for when a task is the producer. It still grows without bound, so use it only
where the producer is rate-limited elsewhere.

## `CountDownLatch`: single-shot barrier

```axle
use std::concurrent::CountDownLatch;

fn initializeWorker() : void {
    println("worker ready");
}

fn startAcceptingRequests() : void {
    println("accepting");
}

fn initWorker(ready : CountDownLatch) : i32 {
    initializeWorker();
    ready.countDown();
    return 0;
}

fn main() : i32 ! InterruptedException {
    let ready : CountDownLatch = new CountDownLatch(3);

    var workers : Future<i32>[3];
    for (w of 0..3) { workers[w] = spawn initWorker(ready); }

    for (w of 0..3) { await workers[w]; }        // park, not block
    ready.waitFor();                             // already open: returns
    startAcceptingRequests();
    return 0;
}
```

| Method | Signature | Throws | Notes |
|---|---|---|---|
| `countDown()` | `() : void` | none | decrements; at zero the latch opens |
| `waitFor()` | `() : void` | `InterruptedException` | parks the task until the count reaches zero |
| `waitForMillis(ms)` | `(i64) : void` | `InterruptedException`, `TimeoutException` | throws `TimeoutException` once the deadline passes |
| `getCount()` | `() : i32` | none | the current count |

`waitFor()` parks the calling task until the counter hits zero. The tasks that
call `countDown()` run on their own carriers meanwhile, so the latch opens in
whatever order the waits happen. The counter is single-use. To re-arm, create
a fresh latch.

## `Semaphore`: permit pool

```axle
use std::concurrent::Semaphore;

fn handleRequest(id : i32, connections : Semaphore) : i32 ! InterruptedException {
    connections.acquire();               // waits while two others hold a permit
    defer connections.release();
    sleep(5);                            // the work that needs a connection
    return id;
}

fn main() : i32 ! InterruptedException {
    let connections : Semaphore = new Semaphore(2);

    // Eight requests at once, never more than two of them on a connection.
    var batch : Future<i32>[8];
    for (i of 0..8) { batch[i] = spawn handleRequest(i, connections); }

    var served : i32 = 0;
    for (i of 0..8) { served = served + await batch[i]; }
    return served;                               // 0+1+...+7 = 28
}
```

| Method | Signature | Throws | Notes |
|---|---|---|---|
| `acquire()` | `() : void` | `InterruptedException` | parks until a permit is free |
| `tryAcquire()` | `() : bool` | none | answers at once |
| `release()` | `() : void` | none | frees one permit and wakes a parked waiter |
| `availablePermits()` | `() : i32` | none | the current count |

A permit pool caps the work in flight. A task that finds no permit parks, and
the `release()` that frees one wakes it. `tryAcquire()` is the non-waiting
form, for a caller that would rather back off than queue.

## Atomics

Where a lock protects a *section*, an atomic protects a *value*. Every
operation on it is one indivisible transition, so there is no window to widen
and no rule to remember. Reach for one when the state is one value. The
compiler emits each atomic method as a single hardware atomic at the call
site, with no call into the stdlib shim. See
[Atomic cells lower to one instruction](../optimisations/atomics.md).

Atomics also stay correct once the state is reachable from a second OS
thread, which a `spawn` on another carrier or a `Thread::run` makes it.

### `AtomicI32`: a single counter, no section

```axle
use std::concurrent::AtomicI32;

fn main() : i32 {
    let counter : AtomicI32 = new AtomicI32(0);
    counter.incrementAndGet();                 // 0 -> 1, returns the new value
    counter.addAndGet(10);                     // returns the new value (11)
    counter.decrementAndGet();                 // back to 10, returns it
    counter.set(0);
    if (counter.get() != 0) { return 1; }
    return 0;
}
```

| Method | Signature | Notes |
|---|---|---|
| `constructor(initial)` | `(i32)` | creates the cell |
| `get()` | `() : i32` | atomic load |
| `set(v)` | `(i32) : void` | atomic store |
| `getAcquire()` | `() : i32` | load with acquire ordering |
| `setRelease(v)` | `(i32) : void` | store with release ordering |
| `incrementAndGet()` | `() : i32` | adds one, returns the new value |
| `decrementAndGet()` | `() : i32` | subtracts one, returns the new value |
| `addAndGet(d)` | `(i32) : i32` | adds `d`, returns the new value |
| `compareAndSet(expected, update)` | `(i32, i32) : bool` | stores `update` only if the value equals `expected`. `true` when the swap happened |
| `compareAndSetAcqRel(expected, update)` | `(i32, i32) : bool` | `compareAndSet` with acquire-release ordering |
| `swap(v)` | `(i32) : i32` | stores `v` and returns the value it replaced |

There is no bare `increment()` or `decrement()`. The value is always returned,
so the caller never needs a separate read.

Cross-thread example:

```axle
fn bump1000(hits : AtomicI32) : i32 {
    var i : i32 = 0;
    while (i < 1000) {
        hits.incrementAndGet();
        i = i + 1;
    }
    return 0;
}

fn main() : i32 {
    let hits : AtomicI32 = new AtomicI32(0);

    let f1 : Future<i32> = spawn bump1000(hits);
    let f2 : Future<i32> = spawn bump1000(hits);

    await f1;
    await f2;
    return hits.get();                         // 2000: never less, never more
}
```

### `AtomicI64`: the same shape, 64-bit

```axle
use std::concurrent::AtomicI64;

fn totalAfterAdd() : i64 {
    let bytes : AtomicI64 = new AtomicI64(0);
    bytes.addAndGet(4096);
    return bytes.get();
}
```

The method set is identical to `AtomicI32`, with the same `get`, `set`,
`getAcquire`, `setRelease`, `incrementAndGet`, `decrementAndGet`,
`addAndGet`, `compareAndSet`, `compareAndSetAcqRel` and `swap`. Only the width
differs: `i64` arguments and results.

### `AtomicBoolean`: flag with compare-and-set

```axle
use std::concurrent::AtomicBoolean;

fn runOnceInitialization() : void {
    println("initialised");
}

fn main() : i32 {
    let started : AtomicBoolean = new AtomicBoolean(false);

    // Idempotent initialisation: only the first caller does the work.
    if (started.compareAndSet(false, true)) {
        runOnceInitialization();
    }
    return 0;
}
```

| Method | Signature | Notes |
|---|---|---|
| `get()` / `set(v)` | `() : bool` / `(bool) : void` | atomic load / store |
| `getAcquire()` / `setRelease(v)` | `() : bool` / `(bool) : void` | acquire load / release store |
| `compareAndSet(expected, update)` | `(bool, bool) : bool` | `true` if the swap fired, `false` if the current value did not match `expected` |
| `compareAndSetAcqRel(expected, update)` | `(bool, bool) : bool` | `compareAndSet` with acquire-release ordering |

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| `tryReceive()` on an empty or closed channel | Answers `0`, the same as a queued `0` | Use `receive()` to tell a closed channel apart. Reserve `tryReceive` for protocols where `0` is never a payload |
| `trySend()` on a full or closed channel | Answers `false` for both | Use `send()` if you need to wait, or check the channel's state in your protocol |
| `CountDownLatch` re-use | Single-use | Create a fresh latch |
| `UnboundedChannel` growth | Unbounded | Rate-limit the producer elsewhere, or use `BoundedChannel` for backpressure |

## See also

- [Concurrency primitives](./concurrency-primitives.md): which waits park a task, and when a lock is needed
- [Futures and `await`](./futures.md): the `await` that ends a task's wait on a `Future<T>`
- [Concurrency recipes](../recipes/concurrency.md): channels, latches and semaphores in short programs
- [Atomic cells lower to one instruction](../optimisations/atomics.md): what each atomic method emits
- [Stdlib overview](../stdlib/overview.md): the `std::concurrent` surface
