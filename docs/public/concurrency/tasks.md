---
title: "The task world: a stack per job"
description: "`spawn f(args)` mints a stackful task on a stack the runtime owns and hands back a Future<T>. What a spawn costs, how to read its result and peek at its liveness, how to stream from one task to another, and what may cross into it."
tags: ["concurrency", "tasks", "spawn", "futures"]
---

# The task world: a stack per job

`spawn f(args)` runs a function call as a **task**. The task gets a stack the
runtime owns, unless the compiler can run its body
[without one](#a-body-that-only-waits-needs-no-stack), and `spawn` hands back a
`Future<T>` that you `await` for the result.

> **What this page covers:** what a spawn gives a job · what it costs · how
> to read its result and check whether it is still running · how two tasks
> stream values · what may cross into a task.

## Giving a job its own stack

```axle
fn compressFrame(index : i32) : string {
    return "jpeg:" + index;
}

fn writeFrame(encoded : string, index : i32) : void {
    println("frame " + index + ": " + encoded);
}

fn main() : i32 {
    var workers : Future<string>[4];
    for (i of 0..4) {
        workers[i] = spawn compressFrame(i);
    }

    var i : i32 = 0;
    while (i < 4) {
        let encoded : string = await workers[i];
        writeFrame(encoded, i);
        i = i + 1;
    }
    return 0;
}
```

A task is a **stack**, and that is what the shape buys. A job whose frames are
large, or whose recursion is deep, runs against its own reserve instead of
growing the program's stack. A job that throws hands its exception back through
the `await`.

Each task is published to the carrier pool as it is spawned. A peer carrier can
take it while `main` goes on spawning the next. `main` then collects the results
in order, waiting at each `await` whose task has not finished.

Nothing in `compressFrame` waits. A task that shares a carrier with another
therefore runs to completion before that other one starts. Tasks of one carrier
take turns only at a wait.

## What a spawn costs

Each `spawn` of a body that needs one takes a stack from the current thread's pool. The default shape is:

| Property | Value | Consequence |
|---|---|---|
| Reserved address space | 1 MiB | the ceiling for the task's recursion |
| Committed at the top | 16 KiB | the resident cost of a task that has just started |
| Growth | by the OS, on demand | pages are committed as the frames grow down into them |

Two consequences matter:

- A `spawn` is cheap next to a thread, but it is **not free**. The reservation
  is address space for as long as the task lives. The committed part stays
  resident until the task finishes.
- The reservation is also the **ceiling**. A recursion that reaches the bottom
  of the 1 MiB reserve hits a guard page. The runtime then stops the process
  with a diagnostic that names the task and the reserve size. That is a real
  error you can read, not a write into a neighbour's memory.

The pool keeps a few idle stacks per thread. It resets each one to its initial
commit before handing it out again. A tight `spawn` / `await` loop therefore
does not pay a syscall pair per task, and a shallow task never inherits a deep
task's resident set.

```text
  a stack reservation (1 MiB, grows downward)

  high address
  ┌───────────────────────────────┐
  │  committed top (16 KiB)       │  ◄── frames of the task live here
  ├───────────────────────────────┤
  │  reserved, not yet committed  │  ◄── committed on demand as the stack grows
  │                               │
  ├───────────────────────────────┤
  │  guard page (never committed) │  ◄── touching it aborts with a diagnostic
  └───────────────────────────────┘
  low address
```

### A body that only waits needs no stack

A task that spends its life in `sleep`, or in an `await`, holds a stack only to
remember where it was. When the compiler can cut the body at its waits, it runs
the task as a saved state instead. The task then costs one small heap block
while it waits, so a program can hold a hundred thousand of them.

```axle
fn nap(ms : i64) : i32 {
    sleep(ms);
    return 1;
}

fn main() : i32 {
    let naps : Future<i32>[] = new Future<i32>[1000];
    for (i of 0..1000) {
        naps[i] = spawn nap(50);
    }
    var woken : i32 = 0;
    for (i of 0..1000) {
        woken = woken + await naps[i];
    }
    return woken - 1000;
}
```

Nothing in the source asks for it, and nothing but the memory tells the two
apart. A body keeps its stack when it waits on something the compiler cannot
cut at: a lock, a channel, a wait inside a loop, or `.timeout(ms)`.

## Check whether a task is still running

```axle
fn work(n : i32) : i32 {
    var acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let t : Future<i32> = spawn work(100);

    let v : i32 = await t;                 // 4950
    if (v != 4950) { return 2; }

    if (t.isAlive()) { return 3; }         // consumed, so not alive
    return 0;
}
```

`.isAlive()` is a **non-consuming** peek. It does not consume the handle, it
does not block, and it advances nothing. It waits for no carrier to run the
task.

| Situation | Answer |
|---|---|
| the task is still owed a result | `true` |
| the task has finished, but its result is not consumed | `false` |
| the handle has been consumed by an `await` | `false` |

Right after a `spawn`, the answer depends on whether a peer carrier has already
run the task. So `.isAlive()` is a **hint**, never a synchronisation. The
question it answers well is "would an `await` return immediately?" A task that a
peer carrier has finished reads as finished as soon as its result has been sent
back, even if the asking thread has not run anything since.

> **Attention**: a `while (t.isAlive()) { ... }` loop that makes no wait of its
> own keeps its carrier busy. A task on that same carrier never gets the turn
> that would end the loop. Put a wait in the loop body, such as `sleep(ms)` or an
> `await` on something, so that the carrier can run its siblings.

## Streaming from one task to another

A channel carries values between tasks.

Either side may reach the queue first.
The one that finds the queue empty (or full, for a bounded channel) waits as a
**task**, so the other stage runs and the wait ends.

Two stages on one carrier
form a pipeline, not a handoff.

```text
  producer task                  channel                  consumer task
  ─────────────                  ───────                  ─────────────
  send(1) ──────────────────────► [1]
  send(2) ──────────────────────► [1, 2]
                                                  ◄──── receive() → 1
  send(-1) ─────────────────────► [2, -1]
                                                  ◄──── receive() → 2
                                                  ◄──── receive() → -1  (stop)
```

```axle
use std::concurrent::UnboundedChannel;

fn produce(ch : UnboundedChannel) : void ! InterruptedException {
    for (i of 0..100) { ch.send(i + 1); }
    ch.send(-1);                          // shutdown sentinel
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
    return await consumer;                // 5050
}
```

Neither `await` is load-bearing. The consumer is spawned second, and its first
`receive()` meets an empty queue. That wait suspends the task and hands the
carrier to the producer, so the value arrives and the wait ends.

The awaits
collect the results. They do not make the pipeline work. Swap them and the same
total comes out.

The `-1` is a protocol that this program chose. It is not a language feature.

A
channel carries `i32`, so a stream that ends has to say so with a value that the
payload never uses. This is the one thing a channel cannot carry for you.

A
result of any other type comes back through `Future<T>`.

## What may cross into a task

A spawned task sees the same memory as the frame that spawned it. The arguments
travel in explicitly, as the call's parameters. The compiler checks each one.

| Argument | What the task holds |
|---|---|
| a `Shared<T>` | its own reference. The count goes up at the launch and down when the task's call returns |
| an object, array, struct or `string` you made in this function and do not use after the launch | the value itself. The task frees it when its call returns, so your function does not |
| an `own` parameter of your function whose only use is the launch | the value itself. The task frees it when its call returns |
| a stdlib handle (`AtomicI32`, `CountDownLatch`, a channel, a lock) | the handle stays open, because any number of tasks may still use it |
| a value passed to an `own` parameter | the called function owns it, as with any call |

A value your function keeps using after the launch stays yours, and is released
at the end of your function. Await the task before then.

An object your function only **borrows** cannot be launched (**E0509**): a
parameter that is not `own`, a field of `self` or of such a parameter, or a local
bound to one. The caller releases it whatever the task is doing. Two fixes, and
the error names both:

```axle
// Held by count: the task keeps its own reference.
fn start(h : Shared<Holder>) : Future<i64> { return spawn read(h); }

// Handed over: the task is the only owner and frees it when its call returns.
fn start(own h : Holder) : Future<i64> { return spawn read(h); }
```

An `own` parameter is handed over when the launch is its only appearance in the
function and is not inside a loop. Used again, it stays with your function, which
then never frees it: a leak, never a second release.

The rule is the same for `Thread::run` and `Thread::create`. A scalar, a
`string`, a struct value and a stdlib handle are copied or counted, and are not
refused.

`spawn` takes a **function call**, such as `spawn encode(data)`. It does not
take a block. `spawn sleep(ms)` is a timer: a `Future<void>` to await later, or
beside other work. A capturing closure is rejected (**E0734**). An argument that
takes the address of a local of the launching frame (`&local`) is refused as
well (**E0509**).

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| Cancelling a task from outside | Not provided | A task may hold a lock, so it cannot be stopped. `.timeout(ms)` gives up the handle, and the task runs on to its end |
| Task recursion deeper than the reserve | Aborts the process | The 1 MiB reserve is the ceiling. Bound the recursion, or move the deep work to a `Thread::run` body |
| `while (t.isAlive())` with no wait in the body | Starves the carrier | Put a wait in the loop, or `await` the handle |
| A borrowed object (a non-`own` parameter, a field of `self`) handed to a `spawn`, `Thread::run` or `Thread::create` | Refused (**E0509**) | Take the parameter `own`, or hold it as a `Shared<T>` |
| Capturing closure as the task body | Refused (**E0734**) | Pass the captured values as parameters |

## See also

- [Tasks and async](./tasks-and-async.md): the model behind the three backings, and how to pick one
- [The async world](./async.md): the coroutine backing, for waits that are readiness
- [Concurrency primitives](./concurrency-primitives.md): locks, channels, atomics
- [Async I/O](./async-io.md): sockets, DNS and HTTP
