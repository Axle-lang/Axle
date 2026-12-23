---
title: "Concurrency recipes"
description: "Short, checked Axle programs for the concurrency jobs most programs need: run jobs and join them, time out a wait, share or hand over an object, pass values through a channel, and run CPU work on a thread."
tags: ["concurrency", "recipes", "spawn", "async", "futures", "channels", "threads"]
---

# Concurrency recipes

Each recipe is one job, a complete program, and two sentences on why it is
written that way. Every program here compiles and prints the value its
comment shows. The concepts behind them are in
[Futures and `await`](../concurrency/futures.md) and
[How a coroutine works](../concurrency/coroutines.md).

> **What this page covers:** the common concurrency jobs, one recipe each ·
> which handle to pick for each job · the limits a recipe cannot get around.

## Which recipe do I want

| I want to… | Recipe |
|---|---|
| run a few jobs and add their results | [Run jobs and sum the results](#run-jobs-and-sum-the-results) |
| run one job per element and collect every result | [Fan out and join with Future::all](#fan-out-and-join-with-futureall) |
| run a timer beside other work | [A timer beside other work](#a-timer-beside-other-work) |
| stop waiting after a deadline | [A deadline](#a-deadline) |
| run thousands of tasks that mostly wait | [Many waiting tasks](#many-waiting-tasks) |
| let two tasks read one object | [Lend one object to two tasks](#lend-one-object-to-two-tasks) |
| give an object to a task for good | [Hand an object over with own](#hand-an-object-over-with-own) |
| handle an exception raised in a task | [Catch a task's exception](#catch-a-tasks-exception) |
| pass values from one task to another | [Producer and consumer over a channel](#producer-and-consumer-over-a-channel) |
| allow only N jobs at once | [At most N jobs at once](#at-most-n-jobs-at-once) |
| run CPU-heavy work on its own thread | [A CPU job on a thread](#a-cpu-job-on-a-thread) |

## Run jobs and sum the results

```axle
fn square(x : i32) : i32 {
    return x * x;
}

fn main() : i32 {
    let a : Future<i32> = spawn square(2);
    let b : Future<i32> = spawn square(3);
    let c : Future<i32> = spawn square(4);
    let total : i32 = await a + await b + await c;
    println(total.toString());                       // 29
    return 0;
}
```

`spawn` starts each call as a task and returns a `Future<i32>` at once. `await`
takes each result, so the three jobs can run side by side while `main` waits.

## Fan out and join with Future::all

```axle
async fn doubled(x : i32) : i32 {
    await Async::sleep(1);
    return x * 2;
}

fn main() : i32 {
    let jobs : Future<i32>[] = [ doubled(3), doubled(4), doubled(5) ];
    let results : i32[] = await Future::all(jobs);
    println(results[0].toString());                  // 6
    println(results[2].toString());                  // 10
    return 0;
}
```

Calling an `async fn` runs its body up to the first wait and returns a handle.
`Future::all` joins an array of handles into one handle, and its `await` gives
the results in the order of the array.

## A timer beside other work

```axle
fn tally(n : i32) : i32 {
    var acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let ticks : Future<void> = spawn sleep(50);      // a 50 ms timer, no stack
    let sum : Future<i32> = spawn tally(1000);       // runs beside the timer
    let total : i32 = await sum;
    await ticks;
    println(total.toString());                       // 499500
    return 0;
}
```

`spawn sleep(ms)` is a timer: its `Future<void>` settles when the delay ends,
and it runs no body, so it costs no stack. Awaiting it is how a program waits
for the time to pass, after its other work is done.

## A deadline

```axle
use std::lang::TimeoutException;

async fn slowAnswer() : i32 {
    await Async::sleep(60000);
    return 42;
}

fn main() : i32 {
    try {
        let v : i32 = await slowAnswer().timeout(50);
        println(v.toString());
    } catch e : TimeoutException {
        println("too slow");                         // the deadline passed
    }
    return 0;
}
```

`await f.timeout(ms)` waits for the result or for the deadline, whichever comes
first. On expiry it throws `TimeoutException`, and an `async fn` is cancelled;
a spawned task keeps running, and nobody waits for its value.

## Many waiting tasks

```axle
async fn tick(i : i32) : i32 {
    await Async::sleep(30);
    return i;
}

fn main() : i32 {
    var futures : Future<i32>[5000];
    for (i of 0..5000) {
        futures[i] = tick(i);
    }
    var sum : i32 = 0;
    for (j of 0..5000) {
        sum = sum + await futures[j];
    }
    println(sum.toString());                         // 12497500
    return 0;
}
```

Each waiting `async fn` is a small heap frame, and the event loop of the
thread drives all of them, so 5000 timers wait together and not one after the
other. The `await` in the second loop finds most of them already done.

## Lend one object to two tasks

```axle
class Config {
    pub width : i32;

    constructor(width : i32) {
        self.width = width;
    }
}

fn area(c : Config, height : i32) : i32 {
    return c.width * height;
}

fn main() : i32 {
    let cfg : Config = new Config(6);
    let a : Future<i32> = spawn area(cfg, 2);
    let b : Future<i32> = spawn area(cfg, 3);
    let total : i32 = await a + await b;
    println((total + cfg.width).toString());         // 36, cfg is still ours
    return 0;
}
```

A plain parameter of a spawned function is a loan: the task reads the object,
and the caller may use it again after the wait. Lend a value the tasks only
read; a field that two tasks write needs a lock or an atomic.

## Hand an object over with own

```axle
class Job {
    pub id : i32;

    constructor(id : i32) {
        self.id = id;
    }
}

fn run(own job : Job) : i32 {
    return job.id * 10;
}

fn main() : i32 {
    let f : Future<i32> = spawn run(new Job(4));
    println((await f).toString());                   // 40
    return 0;
}
```

An `own` parameter takes the object: the task releases it when it ends. The
caller does not touch the object after the launch, and a new object is made
for the call here.

## Catch a task's exception

```axle
fn boom(v : i32) : i32 ! ArithmeticException {
    if (v > 0) {
        throw ArithmeticException("from the task");
    }
    return v;
}

fn main() : i32 {
    try {
        let f : Future<i32> = spawn boom(1);
        println((await f).toString());
    } catch e : ArithmeticException {
        println("caught");                           // the task's exception
    }
    return 0;
}
```

An exception raised in a task surfaces at the `await` of its handle, not at the
`spawn`. The `try` therefore goes around the `await`, and a task whose handle is
never awaited loses its exception, which the compiler refuses.

## Producer and consumer over a channel

```axle
use std::concurrent::UnboundedChannel;

fn produce(ch : UnboundedChannel) : void ! InterruptedException {
    for (i of 1..6) {
        ch.send(i);
    }
    ch.send(-1);                                     // end marker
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

fn main() : i32 ! InterruptedException {
    let ch : UnboundedChannel = new UnboundedChannel();
    let producer : Future<void> = spawn produce(ch);
    let consumer : Future<i32> = spawn consume(ch);
    await producer;
    println((await consumer).toString());            // 15
    return 0;
}
```

`receive` waits while the channel is empty, and that wait parks the consuming
task, so the producer runs on. The end marker tells the consumer when to stop
reading.

## At most N jobs at once

```axle
use std::concurrent::Semaphore;

fn job(gate : Semaphore, id : i32) : i32 ! InterruptedException {
    gate.acquire();
    let done : i32 = id * 2;                         // the guarded work
    gate.release();
    return done;
}

fn main() : i32 ! InterruptedException {
    let gate : Semaphore = new Semaphore(2);         // two permits: two jobs at once
    let a : Future<i32> = spawn job(gate, 1);
    let b : Future<i32> = spawn job(gate, 2);
    let c : Future<i32> = spawn job(gate, 3);
    println((await a + await b + await c).toString()); // 12
    return 0;
}
```

A `Semaphore` holds a count of permits. `acquire` takes one, or parks the task
until a sibling calls `release`, so the number of jobs inside the guarded work
never exceeds the count.

## A CPU job on a thread

```axle
use std::concurrent::AtomicI32;
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn checksum(n : i32, out : AtomicI32) : void {
    var acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    out.set(acc);
}

fn main() : i32 ! IllegalStateException {
    let out : AtomicI32 = new AtomicI32(0);
    let t : Thread = Thread::run(checksum, 1000, out);   // a platform thread
    t.join();
    println(out.get().toString());                   // 499500
    return 0;
}
```

`Thread::run` starts a platform thread that runs a named function, and `join`
waits for it to end. A thread returns no value, so the result goes into a shared
`AtomicI32`, and a thread that runs a long CPU loop keeps its own core.

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| Cancelling a spawned task from outside | Not provided | The task runs to its end. `.timeout(ms)` stops only the wait |
| A value returned by `Thread::run` | Not provided | Write the result to an `AtomicI32`, or send it through a channel |
| Awaiting one handle twice | Refused (**E0510**) | Keep the value of the first `await` |
| `.timeout(ms)` without `await` | Refused (**E0728**) | Write `await t.timeout(ms)` |
| Handing a `Future<T>` handle to another task | Refused (**E0729**) | Pass a value, or create the future inside the task |
| A field two tasks write, with no lock | Compiles, and races | Guard it with `synchronized`, a lock or an atomic |

## See also

- [Futures and `await`](../concurrency/futures.md): the handle and its one verb
- [How a coroutine works](../concurrency/coroutines.md): what an `async fn` costs
- [Tasks and async](../concurrency/tasks-and-async.md): the two worlds and the `Thread` backing
- [Async I/O](../concurrency/async-io.md): sockets, DNS and HTTP as futures
- [Concurrency primitives](../concurrency/concurrency-primitives.md): locks, channels, semaphores and latches
- [Recipes](./README.md): the other task-oriented pages
