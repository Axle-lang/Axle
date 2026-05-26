# Multithreading

Patterns for running work in parallel. The Axle concurrency model
combines two primitives :

- **`spawn` / `await`** — launch an expression on a worker thread,
  block the current thread on its result.
- **`Shared<T>`** — refcounted handle that lives long enough to
  cross thread boundaries (atomic refcount, see
  [`Shared<T>` reference counting](../language/shared.md)).

Mutation of shared state goes through `synchronized` blocks or the
`std/concurrent` atomic primitives — `Shared<T>` does **not**
synchronise field access on its own. See
[`concurrency-primitives.md`](./concurrency-primitives.md) for
locks, channels, latches, and atomics.

## Fire-and-forget background work

```axle
fn heavyWork(n : i32) : i32 {
    let acc : i32 = 0;
    for (i of 0..n) {
        acc = acc + (i * i);
    }
    return acc;
}

fn main() : i32 {
    let f      : Future<i32> = spawn heavyWork(1_000_000);
    let local  : i32         = quickWork();
    let big    : i32         = await f;
    return big + local;
}
```

`spawn EXPR` immediately returns a `Future<T>` where `T` is the
expression's type. The worker thread evaluates `EXPR` ; `await` on
the calling thread parks until the worker finishes, then yields
the value.

## Parallel map — fixed worker count

```axle
use std::collections::ArrayList;

fn process(item : i32) : i32 { return item * item; }

fn main() : i32 throws IndexOutOfBoundsException {
    let inputs : ArrayList<i32> = new ArrayList<i32>();
    let i : i32 = 0;
    while (i < 16) { inputs.add(i); i = i + 1; }

    // Fan out — one Future per element.
    let futures : ArrayList<Future<i32>> = new ArrayList<Future<i32>>();
    let k : i32 = 0;
    while (k < inputs.size()) {
        futures.add(spawn process(inputs.get(k)));
        k = k + 1;
    }

    // Fan in — sum the awaited results.
    let total : i32 = 0;
    let j : i32 = 0;
    while (j < futures.size()) {
        total = total + (await futures.get(j));
        j = j + 1;
    }
    return total;
}
```

The Rust-backed runtime caps active workers at the host's logical
core count ; extra `spawn`s queue behind running ones, so spawning
1000 tasks on an 8-core box doesn't oversubscribe.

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
use std::collections::ArrayList;
use std::concurrent::Semaphore;

fn fetch(url : string) : i32 {
    // … expensive I/O …
    return url.length();
}

fn boundedFetch(sem : Shared<Semaphore>, url : string) : i32
    throws InterruptedException
{
    sem.acquire();
    defer sem.release();
    return fetch(url);
}

fn main() : i32 throws InterruptedException, IndexOutOfBoundsException {
    let urls : ArrayList<string>   = loadUrls();
    let sem  : Shared<Semaphore>   = new shared Semaphore(4);   // 4 in flight max

    let futures : ArrayList<Future<i32>> = new ArrayList<Future<i32>>();
    let i : i32 = 0;
    while (i < urls.size()) {
        futures.add(spawn boundedFetch(sem, urls.get(i)));
        i = i + 1;
    }

    let total : i32 = 0;
    let j : i32 = 0;
    while (j < futures.size()) {
        total = total + (await futures.get(j));
        j = j + 1;
    }
    return total;
}
```

The `defer sem.release()` guarantees the permit is returned even if
`fetch` throws.

## Producer–consumer

```axle
use std::concurrent::BoundedChannel;

fn producer(ch : Shared<BoundedChannel>) : void throws InterruptedException {
    for (i of 0..10) {
        ch.send(i);
    }
}

fn consumer(ch : Shared<BoundedChannel>) : i32 throws InterruptedException {
    let sum : i32 = 0;
    for (i of 0..10) {
        sum = sum + ch.receive();
    }
    return sum;
}

fn runProducer(ch : Shared<BoundedChannel>) : i32 throws InterruptedException {
    producer(ch);
    return 0;
}

fn main() : i32 throws InterruptedException {
    let ch : Shared<BoundedChannel> = new shared BoundedChannel(4);

    let fp : Future<i32> = spawn runProducer(ch);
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

fn latchedWork(latch : Shared<CountDownLatch>) : i32 {
    doSomeWork();
    latch.countDown();
    return 0;
}

fn main() : i32 throws InterruptedException {
    let workers : i32 = 3;
    let latch : Shared<CountDownLatch> = new shared CountDownLatch(workers);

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

Fix : either lock the read too, or use `AtomicInteger`.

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

### 3. Using a plain `T` across threads

```axle
class State { value : i32, /* … */ }

fn main() : i32 {
    let s : State = new State();                    // heap, not shared
    spawn worker(s);                                // can dangle !
}
```

The compiler will warn / error on heap-typed handoffs into `spawn`.
Wrap in `new shared State(…)` to get refcounted lifetime that
survives the spawn.

## See also

- [`Shared<T>` reference counting](../language/shared.md) — refcount internals
- [Concurrency primitives](./concurrency-primitives.md) — locks / channels / atomics
- [Memory model](../language/memory.md) — tier selection + arena reset rules
- [`std/concurrent` reference](../stdlib/reference/concurrent.md) — full API
- [Concept index](../concept-index.md) — every threading concept cross-linked
