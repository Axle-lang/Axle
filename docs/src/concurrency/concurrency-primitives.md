---
title: "Concurrency primitives"
description: "Atomics, locks, channels and rendezvous primitives for Axle — what each one does, and the sharper question of which waits park a task and which hold its carrier."
tags: ["concurrency", "tasks", "mutex", "channels", "atomics"]
---

# Concurrency primitives

`std/concurrent` ships atomics, locks, channels, and rendezvous primitives.
Two facts about how the task world is scheduled decide how much of it you
need — and which of it you can block on at all — so read those first.

**What this page covers:** what a task yields at, and which waits park it ·
what crosses from one task to another · atomics, locks, channels and the
rendezvous primitives · when a lock is actually load-bearing · the limits of
the surface.

See [Tasks and async](./tasks-and-async.md) for the two-worlds model and how
to spawn a task in the first place.

## One task at a time, on one carrier

A `spawn`ed task runs on a **carrier** — a thread of the process's small
carrier pool — and a carrier runs **one task at a time**. There is no timer
preemption and no quantum: a task keeps its carrier until it gives way, and it
gives way at a wait.

A `spawn` is filed on a **peer carrier** — another OS thread of the pool, which
the first spawn boots — so the task and the frame that spawned it run at the
same instant on two threads. A `spawn` made inside a task distributes too, on
the same pool. The pool is sized from the machine (`cpus - 1`, never fewer than
two nor more than 64), so a program that spawns a thousand tasks spreads them over the cores it
has rather than queueing them onto one.

| Call | What it does |
|---|---|
| `await t` on a `Future<T>` | waits for the task's end and yields the result; a task that awaits parks and hands the carrier back |
| `t.timeout(ms)` on a `Future<T>` | the same wait, bounded: `TimeoutException` on expiry, and a spawned task runs on with nobody waiting for it |
| `t.isAlive()` on a `Future<T>` | a non-consuming peek; never parks |

That is the whole `Future<T>` surface. The other way a task yields to a
sibling is a wait on a primitive, below. A `Thread` is a different handle with a different verb —
the blocking `.join()` — and it is not on your carrier at all; see
[Tasks and async → The third backing](./tasks-and-async.md#the-third-backing--thread).

So between two waits, a task is alone on its carrier: no other task of that
carrier can see a read-modify-write half-done, however many fields it touches.
That is why a great deal of code that would need a lock against real threads
needs none here — as long as everything touching the state runs on the one
carrier. A `spawn` puts its task on another carrier of the pool, so state the
frame and its spawned task both touch is genuinely shared between two threads
and needs an atomic or a lock.

## Every wait parks the task

A wait on a primitive of `std/concurrent` belongs to the scheduler. A
`receive()` on an empty channel, a `send` on a full bounded one, a `lock()` or
a `synchronized` on a lock another task holds, an `acquire()` with no permit
free, a `waitFor()` on an unopened latch, a `readLock()` / `writeLock()` that
has to wait, a `Thread.join()` on a thread still running — each suspends the
**task** that made it and hands its carrier to the others, so the sibling that
will release the wait gets to run. A blocking socket call, a blocking name
lookup and `Process.waitFor` do the same: the syscall runs on the runtime's
worker pool while the task is parked. The prelude `sleep(ms)` parks the task
on a timer.

What a task parks on is not a thread but the primitive's queue: the release
that can satisfy the wait — a `send`, an `unlock()`, a `release()`, a
`countDown()` that opens the latch — wakes the tasks queued there, which look
again. A wait made outside any task (`main`, or a `Thread::run` body) has no
stack to park, so it queues its thread instead and runs the thread's loop between
two looks: the release wakes it the way it wakes a task, and the loop is what lets
the tasks of its own carrier make the progress it waits for. A task that lives as
long as the program is better written as a `Thread::run`, which owns a platform
thread rather than a share of a carrier.

`tryAcquire`, `tryLock`, `trySend` and `tryReceive` never wait at all, and an
unbounded channel's `send` never has to.

A channel closed while a task waits on it ends the wait with
`InterruptedException`, the class `send` and `receive` declare.

Releasing a primitive a task is still waiting on ends that wait the same way: a
`CountDownLatch`, a `Semaphore`, a `ReentrantLock` or a `ReadWriteLock` whose
handle goes out of scope closes, and the tasks parked on it are raised
`InterruptedException` — a wait nobody is left to satisfy is not a wait. The one
exception is the lock verbs: `lock()`, `readLock()` and `writeLock()` declare no
exception, so they return without the hold, a lock with no owner left excluding
nothing. A permit or a count that was already available still wins over the
closure.

**What still holds the carrier** is a call the runtime does not route: a
blocking file read or write, or a blocking call into C of your own. Such a call
stops every task on its carrier until it returns, so a program where a sibling
task is the one whose progress would end it stops with it.

None of these waits may be made directly from an `async fn`: its state machine
runs on the stack of whoever resumes it, and a parked frame there would take
the machine with it (**E0767**). Reach the wait through `spawn`, or use the
`…Async` form where there is one.

## What crosses from one task to another

**Return the value and await it.** An `await` parks rather than blocks, so a
result carried back through the `Future<T>` is the handoff that works:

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

A `Channel` is the handoff that does not need the two tasks to meet: either
side may reach the queue first, and the one that finds it empty or full
waits **as a task**, leaving the other to run. The two stages genuinely
overlap, which a returned value cannot express:

```axle
use std::concurrent::UnboundedChannel;

fn produce(ch : UnboundedChannel) : void ! InterruptedException {
    for (i of 0..100) { ch.send(i + 1); }
    ch.send(-1);                                  // end of stream
}

fn consume(ch : UnboundedChannel) : i32 ! InterruptedException {
    let total : i32 = 0;
    let v : i32 = ch.receive();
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

Neither await is load-bearing. The consumer is spawned second and reaches
its first `receive()` against an empty queue, and that wait suspends the
task rather than the thread, so the producer runs and the value arrives.
The `-1` is the shutdown sentinel and not a language feature: a channel
carries `i32`, so a protocol that ends has to say so with a value the
payload range excludes.

## When you actually need a lock

| … | Reach for |
|---|---|
| a section a second OS thread can reach — a `Thread::run` body, or a `spawn`'s carrier | `synchronized` / `ReentrantLock` |
| a plain read-modify-write with no wait in it (no `await`, no channel, lock or `sleep`), touched only by work on one carrier | nothing — that carrier already serialises it |
| a section that itself waits | restructure it; a lock does not save it (next section) |

The second row is why the stdlib and the samples still write `synchronized`
around single updates. A lock taken where it is not strictly needed is a
cheap statement of an invariant; a lock dropped because it looked redundant
is a correctness proof that survives only until someone adds an `await` to
the block.

```axle
class Counter {
    pub(file) n : i32;

    constructor() {
        self.n = 0;
    }
}

fn bump(c : Shared<Counter>, times : i32) : void {
    for (i of 0..times) {
        synchronized (c) {
            c.n = c.n + 1;
        }
    }
}

fn main() : i32 {
    let c : Shared<Counter> = new shared Counter();

    let a : Future<void> = spawn bump(c, 250);
    let b : Future<void> = spawn bump(c, 250);
    let d : Future<void> = spawn bump(c, 250);
    let e : Future<void> = spawn bump(c, 250);
    await a;
    await b;
    await d;
    await e;

    if (c.n != 1000) { return 1; }
    if (c.n <= 0) { return 2; }
    return 0;
}
```

## Never await inside a critical section

`synchronized` takes a lock keyed by the **object's identity**, and a
`ReentrantLock` is such a lock held as an object. Either one is owned by the
**task** that entered it — re-entrant, so that task walks straight back in, and
a sibling task on the same carrier waits like any other contender.

A task that holds the lock and then reaches an `await` parks *holding it*:
every task that wants the same lock waits for as long as the await lasts, and
a sibling whose progress the await depends on deadlocks with it. In an
`async fn` the compiler refuses both halves — **E0722** for an `await` inside
`synchronized`, **E0767** for entering `synchronized` at all. Outside an
`async fn` nothing does, so it is yours to keep:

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

```
synchronized (X) { … }      // block-scoped, exception-safe, reentrant
ReentrantLock               // explicit, can pass around, tryLock available
ReadWriteLock               // multi-reader / single-writer
```

Default to `synchronized` — less ceremony, automatic release, and the lock
travels with the data. Reach for `ReentrantLock` when you need `tryLock`,
and `ReadWriteLock` when reads vastly outnumber writes. Atomics are for the
single-value case where there is no section at all.

## Atomic primitives

### `AtomicI32` — a single counter, no section

```axle
use std::concurrent::AtomicI32;

fn main() : i32 {
    let counter : AtomicI32 = new AtomicI32(0);
    counter.incrementAndGet();                 // 0 → 1, returns the new value
    counter.addAndGet(10);                     // returns the new value (11)
    counter.decrementAndGet();                 // back to 10, returns it
    counter.set(0);
    if (counter.get() != 0) { return 1; }
    return 0;
}
```

Where a lock protects a *section*, an atomic protects a *value*: every
operation on it is a single indivisible transition, so there is no window to
widen and no rule to remember. Reach for one when the state really is one
counter — and note the count itself is not what makes it useful here; the
carrier already serialises the section while everything touching it stays on
that carrier. It is the shape that stays correct once the state is reachable
from a second OS thread, which is what a frame-level `spawn` or a
`Thread::run` makes it.

`AtomicI32` exposes:
- `get()` / `set(v)` — atomic load / store
- `incrementAndGet()` / `decrementAndGet()` — add / subtract one, each
  returning the new value (there is no bare `increment()` / `decrement()`;
  the value is always returned so the caller never needs a separate read)
- `addAndGet(d)` — returns the new value after adding `d`
- `compareAndSet(expected, update) : bool` — stores `update` only if the
  value currently equals `expected`; `true` when the swap happened
- `swap(newValue)` — stores `newValue` and returns the value it replaced

Each of those is a **single hardware instruction** in the compiled
program, emitted at the call site with no call into the standard
library's shim. What that guarantees — and what it deliberately does
not change — is on
[Atomic cells lower to one instruction](../optimisations/atomics.md).

Cross-thread example :

```axle
fn bump1000(hits : AtomicI32) : i32 {
    let i : i32 = 0;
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
    return hits.get();                         // 2000 — never less, never more
}
```

### `AtomicI64` — same shape, 64-bit

```axle
use std::concurrent::AtomicI64;

fn totalAfterAdd() : i64 {
    let bytes : AtomicI64 = new AtomicI64(0);
    bytes.addAndGet(4096);
    return bytes.get();
}
```

Identical method set to `AtomicI32` — `get()` / `set(v)` /
`incrementAndGet()` / `decrementAndGet()` / `addAndGet(d)` /
`compareAndSet(expected, update)` / `swap(newValue)` — only the width differs
(64-bit values, `i64` arguments and results).

### `AtomicBoolean` — flag with CAS

```axle
use std::concurrent::AtomicBoolean;

fn runOnceInitialization() : void {
    println("initialised");
}

fn main() : i32 {
    let started : AtomicBoolean = new AtomicBoolean(false);

    // Idempotent init — only the first caller does the work.
    if (started.compareAndSet(false, true)) {
        runOnceInitialization();
    }
    return 0;
}
```

`compareAndSet(expected, update)` returns `true` if the swap fired,
`false` if the current value didn't match `expected`. Standard CAS
semantics.

## `synchronized` blocks

The simplest mutual-exclusion primitive: name the object to guard, take
its identity-keyed reentrant lock for the block.

```axle
class Account {
    pub(file) id      : i32;
    pub(file) balance : i32;
    constructor(id : i32, initial : i32) {
        self.id = id;
        self.balance = initial;
    }
}

fn transfer(from : Shared<Account>, to : Shared<Account>, amount : i32) : void {
    // Lock ordering by a stable key (the account id) — every caller takes
    // the two locks in the same order, so no pair of them can deadlock.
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
- Re-entrant: a task holding the lock can re-enter without deadlocking.
- Exception-safe: the lock releases even if the body throws.
- Block-scoped: no `try { lock.lock(); … } finally { lock.unlock(); }`
  boilerplate.

The parenthesised object is part of the statement: `synchronized` has no
key-less form, so every critical section names the object it locks. That
object's identity is the key — any shared object will do, which is why the
common shape locks on the very `Shared<T>` being mutated.

**The operand must be a reference to an object.** The monitor is keyed on the
operand's *address*, so a value with no address names none — `synchronized`
on an `i32`, a `string`, or an array slot is **E0770**. A stdlib lock class is
refused too, and that one is the natural mistake: `ReentrantLock`,
`ReadWriteLock` and `Semaphore` are handles, so `synchronized (myLock)` would
key on the handle rather than on the lock `myLock.lock()` takes. Take those
through their own `lock()`.

**A monitor nothing can reach is free.** When the guarded object cannot leave
the frame that made it — a plain local, never re-pointed, whose address never
escapes — the compiler proves no other thread, task or coroutine can name it,
and the block emits no lock at all. That is the common case for a defensive
`synchronized` on a local, and it costs nothing. Locking on anything shared
(`Shared<T>`, a field, a receiver) keeps the real lock, as it must.

## `ReentrantLock` — explicit lock object

When you need `tryLock` semantics or want a lock object you can pass around
explicitly:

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
        // lock was busy — back off
    }
    return 0;
}
```

Methods:
- `lock()` — block until acquired
- `tryLock()` — non-blocking, returns `bool`
- `unlock() : void ! IllegalStateException` — release one acquisition; only
  the holder may call, and a call from a task that holds no acquisition
  throws `IllegalStateException` while the lock stays with its holder
- `isLocked()` — query, no synchronization (advisory)

Pair `lock()` / `tryLock()` with `defer unlock()` immediately; the function
that does declares `! IllegalStateException`, like every caller of a throwing
method. `lock()` parks a task while another holds the lock, and `tryLock()`
never waits at all.

`ReadWriteLock.readUnlock()` and `writeUnlock()` are refused the same way:
both declare `! IllegalStateException` and throw when the caller holds no
such acquisition.

## `ReadWriteLock` — multi-reader single-writer

When reads dominate writes:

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

> **Why `i32` keys, not `string`?** Inserting into a `HashMap` *moves* the
> key and value into the container. A `string` parameter is only borrowed
> from the caller, so forwarding it straight into `put` would try to give
> away something you don't own (rejected as **E0504**). Scalar keys like
> `i32` are copied, so they forward freely — see
> [`Shared<T>` and ownership](../memory/shared.md) for the moving rules.

Many readers can hold `readLock()` simultaneously; `writeLock()` excludes
all readers and other writers. A reader arriving while a writer waits queues
behind the writer, so a steady stream of readers cannot starve it; a task that
already holds a read lock may take another at once. Not re-entrant across the
read/write boundary — a task holding `readLock` must release it before calling
`writeLock`.

Each read hold belongs to the task that took it: `readUnlock()` from a task
holding no read lock throws `IllegalStateException` and leaves the other
readers' holds — and the exclusion they give against a writer — in place.

## Channels

A `Channel` carries `i32` values. `send` / `receive` wait when the queue is
full or empty, and that wait parks the **task**, so the producer and the
consumer make progress on one carrier. `trySend` / `tryReceive` never wait.

### `BoundedChannel`

`spawn` takes a function call, so the producer and consumer are named
functions. The capacity is the backpressure: a producer that outruns its
consumer eventually finds the queue full and waits there, which is what
keeps an unbounded producer from growing the queue without limit.

```axle
use std::concurrent::BoundedChannel;

fn produce(ch : BoundedChannel) : void ! InterruptedException {
    for (i of 0..3) { ch.send(i + 1); }
}

fn consume(ch : BoundedChannel) : i32 ! InterruptedException {
    let sum : i32 = 0;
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

A capacity below the number of sends does not fail: the producer parks when
the one slot is taken and resumes as the consumer drains it. Nothing here
needs a thread of its own — a bounded channel between two tasks on one carrier
is a pipeline with backpressure.

`close()`, and the channel's release when its owner's scope ends, is also
what releases a `send` parked on a full queue: a producer waiting for room that no receive
will ever make would otherwise wait forever, so end of stream is an answer
to it rather than a wait.

### Non-blocking variants

```axle
use std::concurrent::BoundedChannel;

fn main() : i32 ! IOException {
    let ch : BoundedChannel = new BoundedChannel(1);

    if (ch.trySend(42)) {
        // value queued
    } else {
        // channel full or closed — drop, retry, or back off
    }

    let v : i32 = ch.tryReceive();             // 0 if empty or closed
    ch.close();
    return v - 42;
}
```

`trySend` returns `false` on a full or closed channel; `tryReceive` returns
`0` when there is nothing to hand over. That sentinel is indistinguishable
from a queued zero, so reserve `tryReceive` for protocols where `0` is never
a legitimate payload.

### `UnboundedChannel`

Same API minus the capacity argument:

```axle
use std::concurrent::UnboundedChannel;

fn main() : i32 ! InterruptedException, IOException {
    let ch : UnboundedChannel = new UnboundedChannel();
    ch.send(1); ch.send(2); ch.send(3);        // never blocks
    ch.close();
    return 0;
}
```

`send` never waits for room, which makes the unbounded variant the one to
reach for when a task is the producer. It still grows without bound, so only
use it where the producer is rate-limited elsewhere.

## `CountDownLatch` — single-shot barrier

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

    let workers : Future<i32>[3];
    for (w of 0..3) { workers[w] = spawn initWorker(ready); }

    for (w of 0..3) { await workers[w]; }        // park, not block
    ready.waitFor();                             // already open — returns
    startAcceptingRequests();
    return 0;
}
```

`waitFor()` parks the calling task until the counter hits zero; the tasks that
`countDown()` run on their carriers meanwhile, so the latch opens whatever
order the waits happen in. `waitForWithTimeout(ms)` answers `false` on timeout
instead of waiting forever. The counter is single-use — re-arm with a fresh
latch.

## `Semaphore` — permit pool

```axle
use std::concurrent::Semaphore;

fn handleRequest(id : i32) : i32 {
    println("served");
    return id;
}

fn main() : i32 ! InterruptedException {
    let connPool : Semaphore = new Semaphore(8);

    let batch : Future<i32>[8];
    for (i of 0..8) { batch[i] = spawn handleRequest(i); }

    let served : i32 = 0;
    for (i of 0..8) { served = served + await batch[i]; }

    // Eight permits, eight tasks already settled: no acquire() ever waits.
    if (connPool.tryAcquire()) {
        connPool.release();
    }
    return served;                               // 0+1+…+7 = 28
}
```

The permit pool's use is capping work in flight, and `acquire()` is how it does
that: a task that finds no permit parks, and the `release()` that frees one
wakes it. `tryAcquire()` is the non-waiting form — it answers `false` at once —
for a caller that would rather back off than queue.

## Snapshot of the surface

| You need to … | Reach for … |
|---|---|
| share a single int / long / bool | `AtomicI32` / `AtomicI64` / `AtomicBoolean` |
| protect a section a second OS thread can reach | `synchronized (lock) { … }` |
| read often, write rarely | `ReadWriteLock` |
| a lock object with `tryLock` | `ReentrantLock` |
| move values between two tasks that overlap | `Channel` — `BoundedChannel` for backpressure |
| move one value back to the spawner | a returned value and `await` |
| wait until a fixed set of tasks finish | their `await`s; `CountDownLatch` when the count is produced elsewhere |
| cap work in flight | `Semaphore` — `acquire()` parks until a permit frees, `tryAcquire()` answers at once |

---

## Limitations

| Limit | Why it holds |
|---|---|
| A wait made outside a task — in `main`, or in a `Thread::run` body — has no stack to park on | it runs its thread's event loop between two looks instead, which is what lets the tasks of that carrier make progress |
| A blocking file read or write, and a blocking call into C of your own, hold the carrier | no stdlib verb stands behind them, so nothing routes the wait to the scheduler |
| A lock does not rescue a section that waits | the task parks holding it; restructure the section instead |
| `tryReceive()` answers `0`, which is indistinguishable from a queued `0` | the channel's payload is `i32`; reserve `tryReceive` for protocols where `0` is never a payload |
| `CountDownLatch` is single-use | re-arm it with a fresh latch |
| `UnboundedChannel` grows without bound | rate-limit the producer elsewhere, or use the bounded variant for back-pressure |
| None of these waits may be made directly from an `async fn` (**E0767**) | its frame runs on the stack of whoever resumes it, and a parked frame there takes the machine with it |

See [Every wait parks the task](#every-wait-parks-the-task) for which waits the
scheduler owns and which still hold the carrier.

## See also

- [The task world](./tasks.md) — a stack per job, and what a `spawn` costs
- [`Shared<T>` reference counting](../memory/shared.md) — lifetime
- [`std/concurrent` reference](../stdlib/reference/concurrent.md) — full API
- [Concept index](../language/concept-index.md) — every concurrency primitive cross-linked
- [Conventions → Concurrency idioms](../language/conventions.md#concurrency-idioms) — the `Shared<T>` + `synchronized` baseline
