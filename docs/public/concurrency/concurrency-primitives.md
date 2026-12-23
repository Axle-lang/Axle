---
title: "Concurrency primitives"
description: "Which waits park a task and which hold its carrier, what crosses from one task to another, and when a lock is actually load-bearing in Axle's task world."
tags: ["concurrency", "tasks", "mutex", "channels", "atomics"]
---

# Concurrency primitives

Two facts about how the task world is scheduled decide how much of
`std/concurrent` you need, and which of it you can block on at all. Read
those first.

> **What this page covers:** what a task yields at, and which waits park it ·
> what crosses from one task to another · the locks, and when one is needed ·
> the limits of the surface.
>
> The method table of each channel, latch, semaphore and atomic cell is on
> [Channels, latches, semaphores and atomics](./concurrency-primitive-reference.md).

See [Tasks and async](./tasks-and-async.md) for the two-worlds model and for
how to spawn a task in the first place.

## One task at a time, on one carrier

A `spawn`ed task runs on a **carrier**, a thread of the process's small
carrier pool. A carrier runs **one task at a time**. There is no timer
preemption and no time quantum: a task keeps its carrier until it gives way,
and it gives way only at a wait.

A `spawn` is filed on a carrier of the pool: the spawning carrier's own table,
or a **peer carrier**, another OS thread of the pool. The first spawn boots
the pool. A peer that takes the task runs it at the same instant as the frame
that spawned it, on two threads. A `spawn` made inside a task distributes the
same way, on the same pool. The pool is sized from the machine: `cpus - 1`,
never fewer than two and never more than 64. A program that spawns a thousand
tasks spreads them over the cores it has, instead of queueing them onto one.

A spawned task does not always get a stack. When every wait in the body is
one the compiler can cut out of it, such as `sleep`, an `await`, or a call to
a function that waits the same way, the task runs as a coroutine with a small
heap frame instead. The carrier and the rules above still apply to it.
[How a coroutine works](./coroutines.md) gives the details.

```text
  main (carrier 0)            peer carrier 1        peer carrier 2
  ─────────────────           ──────────────        ──────────────
  spawn bump(c, 250) ──────►  bump(c, 250)  ...
  spawn bump(c, 250) ───────────────────────────►   bump(c, 250)  ...
  await a ... (parks main)    runs until a wait     runs until a wait
```

The whole `Future<T>` surface is three calls:

| Call | What it does |
|---|---|
| `await t` on a `Future<T>` | waits for the task to end and yields its result. A task that awaits parks and hands its carrier back |
| `await t.timeout(ms)` on a `Future<T>` | the same wait, bounded. On expiry `TimeoutException` is thrown. A spawned task keeps running, with nobody waiting for it |
| `t.isAlive()` on a `Future<T>` | a non-consuming peek. It never parks |

The other way a task yields to a sibling is a wait on a primitive, described
below. A `Thread` is a different handle with a different verb, the blocking
`.join()`, and it is not on your carrier at all. See
[Tasks and async: the third backing](./tasks-and-async.md#the-third-backing--thread).

Between two waits, a task is alone on its carrier. No other task of that
carrier can observe a read-modify-write half-done, however many fields it
touches. That is why much code that would need a lock between real threads
needs none here, as long as all of the state runs on that one carrier.

A `spawn`, however, puts its task on another carrier of the pool. State that
the spawning frame and the spawned task both touch is genuinely shared
between two threads, and it needs an atomic or a lock.

## Every wait parks the task

A wait on a primitive of `std/concurrent` belongs to the scheduler. Each of
these suspends the **task** that made it and hands its carrier to the others,
so the sibling that will release the wait can run:

- a `receive()` on an empty channel, or a `send` on a full bounded one;
- a `lock()`, or a `synchronized` on a lock another task holds;
- an `acquire()` with no permit free;
- a `waitFor()` on a latch that is not open yet;
- a `readLock()` or `writeLock()` that has to wait;
- a `Thread.join()` on a thread that is still running.

A blocking socket call, a blocking name lookup and `Process.waitFor` do the
same. Their syscall runs on the runtime's worker pool while the task is
parked. The prelude `sleep(ms)` parks the task on a timer.

A parked task waits on the primitive's queue, not on a thread. The release
that can satisfy the wait wakes the tasks queued there, and they check again.
Releases are: a `send`, an `unlock()`, a `release()`, or a `countDown()` that
opens the latch.

A wait made **outside any task** has no stack to park. That covers `main` and
a `Thread::run` body. Such a wait queues its thread instead, and runs the
thread's event loop between two looks. The release wakes it the way it wakes
a task. The loop is also what lets the tasks of its own carrier make the
progress the wait depends on. A task that lives as long as the program is
better written as a `Thread::run`, which owns a platform thread rather than a
share of a carrier.

The non-waiting forms never wait at all: `tryAcquire`, `tryLock`, `trySend`
and `tryReceive`. An unbounded channel's `send` never has to wait either.

> **Note**: a wait ends with `InterruptedException` when the primitive is
> closed under it. A channel closed while a task waits on it ends the wait
> that way, and so does a primitive whose owner released it. The verbs that
> declare `InterruptedException` (`waitFor`, `waitForMillis`, `acquire`,
> `send`, `receive`) raise it. A permit or a count that was already available
> still wins over the closure.

Lock verbs (`lock()`, `readLock()`, `writeLock()`) declare no exception. When
the primitive is closed under them, they return without the hold. A lock with
no owner left excludes nothing.

**What still holds the carrier** is a call the runtime does not route: a
blocking file read or write, or a blocking call into C of your own. Such a
call stops every task on its carrier until it returns. A program whose
sibling task is the one whose progress would end that call stops with it.

None of these waits may be made directly from an `async fn`. Its state
machine runs on the stack of whoever resumes it, and a parked frame there
would take the machine with it (**E0767**). Reach the wait through `spawn`,
or use the `...Async` form where one exists.

## What crosses from one task to another

**Return the value and await it.** An `await` parks rather than blocks, so a
result carried back through the `Future<T>` is a handoff that works:

```axle
struct Report {
    rows  : i32;
    bytes : i64;
}

fn analyse(path : string) : Report {
    let r : Report = Report { rows: path.length, bytes: path.length };
    return r;
}

fn main() : i32 {
    let job : Future<Report> = spawn analyse("/var/log/app.log");
    let report : Report = await job;
    return report.rows;
}
```

**A channel** is the handoff that does not need the two tasks to meet. Either
side may reach the queue first. The one that finds the queue empty or full
waits **as a task**, and leaves the other to run. The two stages overlap,
which a returned value cannot express:

```axle
use std::concurrent::UnboundedChannel;

fn produce(ch : UnboundedChannel) : void ! InterruptedException {
    for (i of 0..100) { ch.send(i + 1); }
    ch.send(-1);                                  // end of stream
}

fn consume(ch : UnboundedChannel) : i32 ! InterruptedException {
    var total : i32 = 0;
    var v : i32 = ch.receive();
    while (v != -1) {
        total = total + v;
        v = ch.receive();
    }
    return total;
}

fn main() : i32 ! InterruptedException, IOException {
    let ch : UnboundedChannel = new UnboundedChannel();
    defer ch.close();

    let producer : Future<void> = spawn produce(ch);
    let consumer : Future<i32> = spawn consume(ch);
    await producer;
    return await consumer;                        // 5050
}
```

Neither await is load-bearing. The consumer is spawned second and reaches its
first `receive()` against an empty queue. That wait suspends the task rather
than the thread, so the producer runs and the value arrives. The `-1` is a
sentinel chosen by this program. It is not a language feature. A channel
carries `i32`, so a protocol that ends has to say so with a value its payload
never uses.

## When you actually need a lock

| The section you are protecting | Reach for |
|---|---|
| a section a second OS thread can reach (a `Thread::run` body, or the work of a `spawn` on another carrier) | `synchronized` or `ReentrantLock` |
| a plain read-modify-write with no wait in it (no `await`, channel, lock or `sleep`), touched only by work on one carrier | nothing: that carrier already serialises it |
| a section that itself waits | restructure it. A lock does not make it safe (see below) |

The second row is why the stdlib and the samples still write `synchronized`
around single updates. A lock taken where it is not strictly needed is a cheap
statement of an invariant. A lock dropped because it looked redundant is a
correctness argument that holds only until someone adds an `await` to the
block.

```axle
class Counter {
    pub(file) n : i32;

    constructor() {
        self.n = 0;
    }
}

fn bump(mut c : Shared<Counter>, times : i32) : void {
    for (i of 0..times) {
        synchronized (c) {
            c.n = c.n + 1;
        }
    }
}

fn main() : i32 {
    let c : Shared<Counter> = share new Counter();

    let a : Future<void> = spawn bump(mut c, 250);
    let b : Future<void> = spawn bump(mut c, 250);
    let d : Future<void> = spawn bump(mut c, 250);
    let e : Future<void> = spawn bump(mut c, 250);
    await a;
    await b;
    await d;
    await e;

    if (c.n != 1000) { return 1; }
    return 0;
}
```

## Never await inside a critical section

`synchronized` takes a lock keyed by the **object's identity**. A
`ReentrantLock` is such a lock, held as an object.

Either one is owned by the
**task** that entered it. It is re-entrant, so that task can walk straight back
in. A sibling task waits on it like any other contender.

A task that holds the lock and then reaches an `await` parks **while still
holding it**. Every task that wants the same lock waits for as long as that
await lasts. A sibling whose progress the await depends on deadlocks with it.

In an `async fn` the compiler refuses both halves. An `await` inside
`synchronized` is **E0722**, and entering `synchronized` at all is **E0767**.

Outside an `async fn` nothing refuses it, so keeping the section free of
waits is your job:

```axle
// Sketch of the placement, not a complete function: take the shared value
// under the lock, then await with the lock released.
let raw : i32 = 0;
synchronized (state) {
    raw = state.pending;          // the whole critical section
}
let rest : i32 = await other;     // the only yield, out here
```

## Choosing between `synchronized` and explicit locks

```text
synchronized (X) { ... }     block-scoped, exception-safe, reentrant
ReentrantLock                explicit object, can be passed around, tryLock
ReadWriteLock                many readers or one writer
```

Default to `synchronized`. It has less ceremony, releases automatically, and
the lock travels with the data. Reach for `ReentrantLock` when you need
`tryLock`, and for `ReadWriteLock` when reads vastly outnumber writes.
Atomics are for the single-value case, where there is no section at all.

### `synchronized` blocks

The simplest mutual-exclusion primitive. Name the object to guard, and the
block holds that object's identity-keyed, reentrant lock:

```axle
class Account {
    pub(file) id      : i32;
    pub(file) balance : i32;
    constructor(id : i32, initial : i32) {
        self.id = id;
        self.balance = initial;
    }
}

fn transfer(mut from : Shared<Account>, mut to : Shared<Account>, amount : i32) : void {
    // Lock ordering by a stable key (the account id). Every caller takes the
    // two locks in the same order, so no pair of them can deadlock.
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

Properties:

- **Re-entrant**: a task holding the lock can enter it again without deadlocking.
- **Exception-safe**: the lock releases even if the body throws.
- **Block-scoped**: no `lock()` / `try` / `finally` / `unlock()` boilerplate.

The parenthesised operand is part of the statement. `synchronized` has no
key-less form, so every critical section names the object it locks. The
object's identity is the key. Any shared object will do, which is why the
common shape locks on the very `Shared<T>` being mutated.

> **Note**: the operand must be a reference to an object. The monitor is
> keyed on the operand's *address*, so a value with no address names no
> monitor. `synchronized` on an `i32`, a `string` or an array slot is
> **E0770**. A stdlib lock class is refused too, and that is the natural
> mistake: `ReentrantLock`, `ReadWriteLock` and `Semaphore` are handles.
> `synchronized (myLock)` would key on the handle, not on the lock that
> `myLock.lock()` takes. Take those through their own `lock()`.

> **Note**: a monitor nothing can reach costs nothing. When the guarded
> object cannot leave the frame that made it (a plain local, never re-pointed,
> whose address never escapes), no other thread, task or coroutine can name
> it. The block then emits no lock at all. That is the common case of a
> defensive `synchronized` on a local. Locking on anything shared (a
> `Shared<T>`, a field, a receiver) keeps the real lock.

### `ReentrantLock`: explicit lock object

Use it when you need `tryLock` semantics, or a lock object you can pass
around explicitly:

```axle
use std::concurrent::ReentrantLock;

fn doProtectedWork() : void {
    println("in the critical section");
}

fn main() : i32 ! IllegalStateException {
    let lock : ReentrantLock = new ReentrantLock();

    if (lock.tryLock()) {
        defer lock.unlock();
        doProtectedWork();
    } else {
        // lock was busy: back off
    }
    return 0;
}
```

| Method | Signature | Throws | Notes |
|---|---|---|---|
| `lock()` | `() : void` | none | block until acquired; parks the task while another holds the lock |
| `tryLock()` | `() : bool` | none | never waits |
| `unlock()` | `() : void` | `IllegalStateException` | release one acquisition. Only the holder may call it. A task holding no acquisition gets the exception, and the lock stays with its holder |
| `isLocked()` | `() : bool` | none | a query with no synchronisation (advisory) |

Pair `lock()` or `tryLock()` with `defer unlock()` immediately. The function
that does this declares `! IllegalStateException`, like any caller of a
throwing method.

### `ReadWriteLock`: multi-reader, single writer

Use it when reads dominate writes:

```axle
use std::concurrent::ReadWriteLock;
use std::collections::HashMap;

class Cache {
    rw    : ReadWriteLock;
    data  : HashMap<i32, i32>;

    constructor() {
        self.rw   = new ReadWriteLock();
        self.data = new HashMap<i32, i32>();
    }

    pub fn lookup(self, key : i32) : i32 ! IllegalStateException {
        self.rw.readLock();
        defer self.rw.readUnlock();
        return self.data.getOrDefault(key, -1);   // -1 on a miss
    }

    pub fn store(mut self, key : i32, value : i32) : void ! IllegalStateException {
        self.rw.writeLock();
        defer self.rw.writeUnlock();
        self.data.put(key, value);
    }
}
```

> **Why `i32` keys, not `string`?** Inserting into a `HashMap` *moves* the key
> and the value into the container. A `string` parameter is only borrowed from
> the caller, so forwarding it straight into `put` would give away something
> you do not own. That is rejected as **E0504**. Scalar keys such as `i32` are
> copied, so they forward freely. See
> [`Shared<T>` and ownership](../memory/shared.md) for the moving rules.

| Method | Signature | Throws | Notes |
|---|---|---|---|
| `readLock()` | `() : void` | none | many readers may hold it at once |
| `readUnlock()` | `() : void` | `IllegalStateException` | a task holding no read lock gets the exception, and the other readers' holds stay in place |
| `writeLock()` | `() : void` | none | excludes all readers and other writers |
| `writeUnlock()` | `() : void` | `IllegalStateException` | the holder releases its write lock |
| `tryReadLock()` | `() : bool` | none | never waits |
| `tryWriteLock()` | `() : bool` | none | never waits |

Many readers can hold `readLock()` at once. `writeLock()` excludes all of them
and every other writer.

A waiting writer stops admitting new readers, so a
steady stream of readers cannot starve it. A reader that arrives after a
writer has queued waits behind that writer. A task that already holds a read
lock may take another one at once.

The lock is **not re-entrant across the read / write boundary**. A task holding
`readLock` must release it before calling `writeLock`.

Each read hold belongs to the task that took it.

The channels, the latch, the semaphore and the atomic cells each have a
section of their own on [Channels, latches, semaphores and atomics](./concurrency-primitive-reference.md),
with the verbs of each and the exception each one declares.

## Snapshot of the surface

| You need to... | Reach for... |
|---|---|
| share a single int, long or bool | `AtomicI32`, `AtomicI64`, `AtomicBoolean` |
| protect a section a second OS thread can reach | `synchronized (lock) { ... }` |
| read often, write rarely | `ReadWriteLock` |
| a lock object with `tryLock` | `ReentrantLock` |
| move values between two tasks that overlap | a channel: `BoundedChannel` for backpressure |
| move one value back to the spawner | a returned value and `await` |
| wait until a fixed set of tasks finish | their `await`s, or `CountDownLatch` when the count is produced elsewhere |
| cap work in flight | `Semaphore`: `acquire()` parks until a permit frees, `tryAcquire()` answers at once |

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| A wait outside a task (in `main`, or a `Thread::run` body) | Runs the thread's event loop between looks | It has no stack to park. Tasks on the same carrier still make progress while it waits |
| Blocking file read or write, and a blocking call into C of your own | Holds the carrier | No stdlib verb stands behind them, so nothing routes the wait to the scheduler. Put them in a `Thread::run` body, or accept that sibling tasks on the carrier stop with them |
| A section that waits, under a lock | Parks the task holding the lock | Restructure the section so the lock is released before the wait |
| A primitive released before a waiting call reaches it | Not covered by the close-wakes-waiters guarantee | Do not release a primitive while another task may still call it |
| Any of these waits inside an `async fn` | Refused (**E0767**) | The machine's frame runs on the stack of whoever resumes it, so a parked frame there takes the machine with it |

See [Every wait parks the task](#every-wait-parks-the-task) for which waits
the scheduler owns, and which still hold the carrier.

## See also

- [The task world](./tasks.md): a stack per job, and what a `spawn` costs
- [Futures and `await`](./futures.md): the handle and the verbs that consume it
- [How a coroutine works](./coroutines.md): the state machine that needs no stack
- [Channels, latches, semaphores and atomics](./concurrency-primitive-reference.md): the verb tables of the value-carrying and counting primitives
- [Concurrency recipes](../recipes/concurrency.md): locks, channels and semaphores in short programs
- [`Shared<T>` reference counting](../memory/shared.md): lifetimes
- [Stdlib overview](../stdlib/overview.md): the `std::concurrent` surface
- [Concept index](../language/concept-index.md): every concurrency primitive, cross-linked
- [Conventions: concurrency idioms](../language/conventions.md#concurrency-idioms): the `Shared<T>` plus `synchronized` baseline
