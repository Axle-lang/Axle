# Multithreading

Patterns for running work in parallel. The Axle concurrency model
combines two primitives :

- **`spawn` / `await`** — launch an expression on a worker thread,
  block the current thread on its result.
- **`Shared<T>`** — refcounted handle that lives long enough to
  cross thread boundaries (atomic refcount, see
  [`Shared<T>` reference counting](../memory/shared.md)). Any
  object handed into a `spawn` call is promoted to the refcounted
  tier automatically ; writing `Shared<T>` in a signature documents
  that the object is meant to cross threads.

Mutation of shared state goes through `synchronized` blocks or the
`std/concurrent` atomic primitives — `Shared<T>` does **not**
synchronise field access on its own. See
[`concurrency-primitives.md`](./concurrency-primitives.md) for
locks, channels, latches, and atomics.

## Background work with a Future

```axle
fn heavyWork(n : i32) : i32 {
    let acc : i32 = 0;
    for (i of 0..n) {
        acc = acc + (i * i);
    }
    return acc;
}

fn quickWork() : i32 { return 1; }

fn main() : i32 {
    let f      : Future<i32> = spawn heavyWork(1_000_000);
    let local  : i32         = quickWork();
    let big    : i32         = await f;
    return big + local;
}
```

`spawn f(args)` immediately returns a `Future<T>` where `T` is the
call's return type. The spawn target is always a direct call — a
free function, a method on a receiver (`spawn obj.work()`), or a
constructor (`spawn new Worker(…)`) ; built-ins and lambdas are not
spawnable. `await` is a prefix operator : `await f` parks the
calling thread until the worker finishes, then yields the value.

## Parallel map — fixed worker count

```axle
use std::collections::ArrayList;

fn process(item : i32) : i32 { return item * item; }

fn main() : i32 throws IndexOutOfBoundsException {
    let inputs : ArrayList<i32> = new ArrayList<i32>();
    let i : i32 = 0;
    while (i < 16) { inputs.add(i); i = i + 1; }

    // Fan out — one Future per element.
    let futures : Future<i32>[16];
    for (k of 0..16) {
        futures[k] = spawn process(inputs.get(k));
    }

    // Fan in — sum the awaited results.
    let total : i32 = 0;
    for (j of 0..16) {
        total = total + (await futures[j]);
    }
    return total;
}
```

The futures live in a fixed-size array (`Future<i32>[16]`) — the
size is a compile-time constant, and `Future<T>` is not a valid
element type for the generic collections.

Each `spawn` launches a dedicated OS thread, so this fan-out runs
16 workers at once. For large inputs, bound the fan-out yourself —
batch the work, or gate the workers with a semaphore (below).

## Shared mutable state — the standard pattern

```axle
class Counter {
    value : i32,
    constructor() { this.value = 0; }
    fn bump() : void { this.value = this.value + 1; }
    fn read() : i32 { return this.value; }
}

fn worker(c : Shared<Counter>) : i32 {
    synchronized (c) { c.bump(); }
    return 0;
}

fn main() : i32 {
    let c : Shared<Counter> = new shared Counter();

    let f1 : Future<i32> = spawn worker(c);
    let f2 : Future<i32> = spawn worker(c);

    await f1;
    await f2;
    return c.read();                // 2
}
```

`synchronized (X) { … }` :
- locks the per-pointer mutex keyed on `X`'s **identity** (not its
  fields).
- runs the body holding the lock.
- releases on **every** exit — fall-through, `break`, `continue`,
  `return`, or uncaught throw.
- is **re-entrant** : if the same thread takes the lock twice (e.g.
  through a recursive call), the second `synchronized` doesn't
  deadlock against itself.

The convention is to lock on the same `Shared<T>` you mutate. The
lock travels with the data.

## Shared read-only state — no lock needed

```axle
class Config {
    host  : string,
    port  : i32,
    constructor(host : string, port : i32) {
        this.host = host;
        this.port = port;
    }
}

fn worker(cfg : Shared<Config>) : i32 {
    // Reading immutable fields — no synchronization required.
    connect(cfg.host, cfg.port);
    return 0;
}

fn main() : i32 {
    let cfg : Shared<Config> = new shared Config("api.example.com", 443);

    let f1 : Future<i32> = spawn worker(cfg);
    let f2 : Future<i32> = spawn worker(cfg);

    await f1;
    await f2;
    return 0;
}
```

If you never write to a field after construction, threads can read
it concurrently without a lock. The `Shared<T>` refcount keeps the
object alive across both spawns.

## Bounded parallelism with a semaphore

When you want at most N tasks running concurrently (e.g. to cap
file handles or HTTP connections) :

```axle
use std::concurrent::Semaphore;

fn fetch(url : string) : i32 {
    // … expensive I/O …
    return url.length();
}

fn boundedFetch(sem : Semaphore, url : string) : i32
    throws InterruptedException
{
    sem.acquire();
    defer sem.release();
    return fetch(url);
}

fn main() : i32 throws InterruptedException {
    let urls : string[] = ["alpha", "beta", "gamma", "delta",
                           "epsilon", "zeta", "eta", "theta"];
    let sem  : Semaphore = new Semaphore(4);   // 4 in flight max

    let futures : Future<i32>[8];
    for (i of 0..8) {
        futures[i] = spawn boundedFetch(sem, urls[i]);
    }

    let total : i32 = 0;
    for (j of 0..8) {
        total = total + (await futures[j]);
    }
    return total;
}
```

The `defer sem.release()` guarantees the permit is returned even if
`fetch` throws.

## Producer–consumer

```axle
use std::concurrent::BoundedChannel;

fn producer(ch : BoundedChannel) : i32 throws InterruptedException {
    for (i of 0..10) {
        ch.send(i);
    }
    return 0;
}

fn consumer(ch : BoundedChannel) : i32 throws InterruptedException {
    let sum : i32 = 0;
    for (i of 0..10) {
        sum = sum + ch.receive();
    }
    return sum;
}

fn main() : i32 throws InterruptedException {
    let ch : BoundedChannel = new BoundedChannel(4);

    let fp : Future<i32> = spawn producer(ch);
    let fc : Future<i32> = spawn consumer(ch);

    await fp;
    return await fc;                    // 0+1+…+9 = 45
}
```

`BoundedChannel(N)` blocks the sender when the queue is full and
the receiver when it's empty. For unbounded buffering use
`UnboundedChannel`.

## Wait-for-completion with a latch

`CountDownLatch` is a single-shot barrier — waiters block until the
counter hits zero, then proceed forever after :

```axle
use std::concurrent::CountDownLatch;

fn latchedWork(latch : CountDownLatch) : i32 {
    doSomeWork();
    latch.countDown();
    return 0;
}

fn main() : i32 throws InterruptedException {
    let workers : i32 = 3;
    let latch : CountDownLatch = new CountDownLatch(workers);

    let i : i32 = 0;
    while (i < workers) {
        spawn latchedWork(latch);
        i = i + 1;
    }

    latch.waitFor();                    // unblocks when all 3 have countDown'd
    return 0;
}
```

Compare with awaiting N futures : a latch lets the main thread
proceed without holding references to every future. Useful when
the workers fire-and-forget (e.g. write to a shared log).

## Common pitfalls

### 1. Forgetting to lock the read side

```axle
// BUG: writer locks but reader doesn't — data race on `counter.value`.
synchronized (counter) { counter.bump(); }
let now : i32 = counter.read();                 // unsynchronized read!
```

Fix : either lock the read too, or use `AtomicI32`.

### 2. Holding a lock across `await`

```axle
// BUG: holds the lock while the worker thread tries to take it too.
fn readUnderLock(state : Shared<State>) : i32 {
    synchronized (state) { return state.read(); }
}

synchronized (state) {
    let f : Future<i32> = spawn readUnderLock(state);   // deadlocks here
    let v : i32 = await f;
}
```

The lock is reentrant **per thread** — the worker thread is a
different thread, so it blocks on `synchronized (state)` while the
awaiter is already holding the lock. Solution : release before
`await`, or restructure so the worker doesn't need the same lock.

### 3. Awaiting the same future twice

```axle
let f : Future<i32> = spawn work();
let a : i32 = await f;
let b : i32 = await f;                          // E0510: Future already awaited
```

A `Future<T>` is single-use : the first `await` consumes the handle
and joins the worker. The compiler rejects a second `await` of the
same binding (E0510) — even when the two `await`s sit in different
branches of an `if` / `else`.

## See also

- [`Shared<T>` reference counting](../memory/shared.md) — refcount internals
- [Concurrency primitives](./concurrency-primitives.md) — locks / channels / atomics
- [Memory model](../memory/memory.md) — tier selection + arena reset rules
- [`std/concurrent` reference](../stdlib/reference/concurrent.md) — full API
- [Concept index](../language/concept-index.md) — every threading concept cross-linked
