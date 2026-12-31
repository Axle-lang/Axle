---
title: "Tasks and threads"
description: "Axle runs work beside its caller in two ways: spawn starts a task on the process's pool and hands back a Future<T>, Thread::run starts a platform thread and hands back a Thread. What each costs, which one your problem wants, and what the compiler refuses."
tags: ["concurrency", "tasks", "threads", "spawn", "futures"]
---

# Tasks and threads

Any function may wait, and its caller chooses how to run it:

| You write | What happens | You get |
|---|---|---|
| `f(x)` | the caller waits for `f` to finish | its result |
| `spawn f(x)` | `f` runs as a **task**, beside the caller | a `Future<T>` |
| `Thread::run(f, x)` | `f` runs on a **platform thread** of its own | a `Thread` |

A function is written once. Nothing in its declaration says that it waits, and
nothing changes in the functions that call it.

> **What this page covers:** what a task and a thread are · how to pick · what
> holds a carrier · what the compiler refuses · how the runtime runs both.
> The rest has a page each: [Tasks](./tasks.md), [Futures and `await`](./futures.md),
> [How a task waits without a stack](./coroutines.md), and complete programs in
> the [concurrency recipes](../recipes/concurrency.md).

## A task

`spawn f(args)` starts a task. A **carrier** runs it: one thread of a small pool
sized from the machine. The task and the function that spawned it can therefore
run at the same instant, on two cores.

```axle
fn encode(data : string) : i32 {
    return data.length * 2;
}

fn main() : i32 {
    let job : Future<i32> = spawn encode("abc");   // runs on another carrier
    return await job - 6;                          // waits for the result
}
```

While a task waits, it gives its carrier back, and the carrier runs the next
one. A thousand waiting tasks share a handful of threads.

The pool holds one carrier per processor less one, never fewer than two and
never more than 64. The environment variable `AXLE_CARRIERS` overrides that
count.

A task runs to its end whether or not anything awaits it.

## A thread

`Thread::run(f, args...)` creates a platform thread, runs `f` on it, and hands
back a `Thread`. Nothing else shares that thread.

| Call | What it does |
|---|---|
| `Thread::run(f, args...)` | creates a platform thread, starts `f` on it, returns the `Thread` |
| `Thread::create(f, args...)` | creates the thread without starting it |
| `t.run()` | starts a thread that `create` prepared |
| `t.join()` | waits until the body finishes, then re-raises whatever it threw |
| `t.isAlive()` | `true` while the body runs. Never waits |

```axle
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn sumRange(lo : i32, hi : i32) : void {
    var acc : i32 = 0;
    for (i of lo..hi) { acc = acc + i; }
    println(acc);
}

fn main() : void ! IllegalStateException {
    let a : Thread = Thread::run(sumRange, 0, 50);
    let b : Thread = Thread::run(sumRange, 50, 100);
    a.join();
    b.join();
}
```

- `join()` returns nothing. A value the body returns stays on the thread and is
  released there.
- `join()` before `run()`, a second `run()` and a second `join()` each raise
  `IllegalStateException`. A function that joins catches it or declares it.
- Dropping the handle detaches the thread. Its work still happens.
- A thread prepared by `Thread::create` and never run gives back its arguments
  when its handle is dropped.
- The entry is a **name**: a function or a static method, never a closure
  (**E0001**).

## Which one

| Situation | Use |
|---|---|
| the caller needs the result now | a plain call |
| several waits that can overlap: requests, timers, connections | `spawn` |
| a computation to share over the cores | `spawn`, one task per share |
| a file read | `spawn` |
| a loop that lives as long as the program and wants a core to itself | `Thread::run` |
| a call into C of your own that blocks for a long time | `Thread::run` |

| | Task | Thread |
|---|---|---|
| Costs | one small heap block when its waits can be cut, else a stack from a pool | a platform thread and its stack |
| Runs on | a carrier, shared with other tasks | a thread nothing shares |
| How many | thousands | bounded by the system's thread limit |
| Handle | `Future<T>`, consumed by `await` | `Thread`, consumed by `.join()` |
| Deadline on the wait | `await t.timeout(ms)` | none |

## What holds a carrier

A wait the runtime knows **parks** the task: the carrier moves on to the others.
These are `await`, `sleep(ms)`, a channel, a lock or `synchronized`, a
semaphore, a latch, `Thread.join`, `Process.waitFor`, and the accepts,
connections, reads, writes and name lookups of `std::net` and `std::dns`.

Everything else **holds** the carrier until it returns:

- a computation;
- a loop that polls a flag without a `sleep` or an `await` in it;
- a file read or write;
- a blocking call into C of your own.

Every task already placed on that carrier waits with it. That is safe as long as
the call does not wait for one of them.

A plain `main`, or the body of a `Thread::run`, is no task. When it waits, it
runs the tasks of its own thread in the meantime.

## Restrictions

| Error | Construct | Workaround |
|---|---|---|
| **E0719** | the wrong verb for the handle | a `Future<T>` is consumed with `await`, a `Thread` with `.join()` |
| **E0728** | `await` on something that is not a `Future<T>`, or `.timeout(ms)` written without `await` | drop the `await` of a value that is already there; write `await t.timeout(ms)` |
| **E0510** | a second consumption of the same `Future<T>` on every path reaching it | keep the value of the first `await` |
| **E0734** | a capturing closure passed to `spawn`, directly or inside an object | pass the captured values as parameters |
| **E0729** | a result that cannot cross the handle, or a `Future<T>` handed to `spawn` or `Thread::run` | wrap the result in a class or a struct; await a handle in the task that launched it |
| **E0738** | `Future::all(x)` where `x` is not a `Future<T>[]` | pass an array of futures |
| **E0739** | `Future::all` with more or fewer than one argument | `Future::all(futures)` takes the array alone |

A result crosses the handle when it is a number, a `bool`, a `char`, a string, a
pointer, a struct, a tuple, a fixed array, a class instance, a `Shared<T>` or a
stdlib handle. A SIMD vector, a function value, a `Range`, a nullable or another
`Future<T>` cannot (**E0729**).

```axle
struct Report {
    rows  : i32;
    bytes : i64;
}

fn analyse(path : string) : Report {
    return Report { rows: path.length, bytes: path.length };
}

fn main() : i32 {
    let job : Future<Report> = spawn analyse("/var/log/app.log");
    let report : Report = await job;
    return report.rows;
}
```

## Sharing state with a task

The process has one address space, and another carrier touches it at the same
instant as you. What a task may be handed is listed in
[What may cross into a task](./tasks.md#what-may-cross-into-a-task).

`Shared<T>` is the tier meant for it. Its count is atomic as soon as the value
crosses a `spawn`. That covers the *handle*, not the object behind it: two tasks
that write the same field need an atomic or a lock. See
[When you actually need a lock](./concurrency-primitives.md#when-you-actually-need-a-lock).

## Under the hood

A task that has not started waits in an injector every carrier can take from, so
a loop that spawns spreads its work over the pool. When every peer is busy, the
spawning carrier takes the task back. An `await` on a task no carrier has
started runs it at once.

Once started, a task stays on its carrier for life. Placement is a scheduling
choice, not a promise: two workers spawned together may share a carrier.

Calls that have no readiness to watch, such as a name lookup, run on a second
pool, the **offload pool**. It keeps four workers, grows on demand up to 256, and
a worker beyond the four retires once idle. The task is parked meanwhile.

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| A `Future<T>` handle leaving the task or thread that minted it | Refused (**E0729**) | The handle is a key into a per-thread table. Pass the value |
| Stopping a task from outside | Not provided | A task may hold a lock. `.timeout(ms)` only stops the wait. Give the work a deadline of its own |
| `.timeout(ms)` on a `Thread` | Not provided | Bound the work through a channel or a `Future` |
| A regular file's read, or an `https://` request, that parks its task | Not provided | It holds the carrier. See [who does the waiting](./sockets-dns-http.md#who-does-the-waiting) |
| A task's recursion | Bounded by its 1 MiB reservation | Reaching the end stops the process with a diagnostic |
| The offload pool | Bounded at 256 workers | Past it, a blocking call queues. A server that keeps more idle connections than that serves each in a spawned function that needs no stack, whose reads hold no worker |

## See also

- [Tasks](./tasks.md): `spawn` in full, and what each task costs
- [Futures and `await`](./futures.md): the handle, its verbs, timeouts and exceptions
- [How a task waits without a stack](./coroutines.md): the saved state, step by step
- [Concurrency primitives](./concurrency-primitives.md): locks, channels, atomics
- [Sockets, DNS and HTTP](./sockets-dns-http.md): the waits on the network
- [Concurrency recipes](../recipes/concurrency.md): complete programs
- [`Shared<T>`](../memory/shared.md): the tier that crosses a `spawn`
