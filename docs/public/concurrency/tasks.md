---
title: "Tasks: a stack or a saved state per job"
description: "spawn f(args) starts a task and hands back a Future<T>. The task runs on a stack the runtime owns, or as a saved state when its waits can be cut. What each backing costs, how to peek at a task, how two tasks stream values, and what may cross into a task."
tags: ["concurrency", "tasks", "spawn", "futures"]
---

# Tasks: a stack or a saved state per job

`spawn f(args)` runs a function call as a **task**. It hands back a
`Future<T>` that you `await` for the result. The task runs on a carrier of
the process's pool, and it needs either a stack of its own or only a small
saved state, depending on how its body waits.

> **What this page covers:** the two backings of `spawn` and how the compiler
> picks one · what each costs · how to peek at a task · how two tasks stream
> values · what may cross into a task.
>
> The handle, its verbs and its errors are on [Futures and `await`](./futures.md).
> To pick between a call, a task and a thread, read
> [Tasks and threads](./tasks-and-threads.md).

## Giving a job its own work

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

Each `spawn` is published to the carrier pool as it is made. A peer carrier
can take it while `main` goes on spawning the next. `main` then collects the
results in order, waiting at each `await` whose task has not finished.

Nothing in `compressFrame` waits. A task that shares a carrier with another
therefore runs to completion before that other one starts. Tasks of one
carrier take turns only at a wait.

A job that throws hands its exception back through the `await`. See
[Exceptions at the `await`](./futures.md#exceptions-at-the-await).

## The two backings of `spawn`

The source spells one form, `spawn f(args)`. The compiler gives the task one
of two backings, and the program cannot choose between them.

| Backing | The task holds | Chosen when |
|---|---|---|
| **Stack** | a stack from the pool, switched into by hand | the body waits in a place the compiler cannot cut, or does not wait at all |
| **Saved state** | one small heap block that holds its locals and where it stopped | every wait in the body can be cut: `sleep`, `await`, or a call to a function that waits the same way |

The rule behind the table:

1. Look at each wait in the body, and at each call the body makes.
2. If every wait is a cut point, the task is a saved state.
3. Otherwise the task takes a stack.

```text
  spawn f(args)
        │
        ▼
  does every wait in f sit at a point the compiler can cut?
        │
   ┌────┴──────────────────────────┐
   │ yes                           │ no, or f never waits
   ▼                               ▼
  SAVED STATE                     STACK
  one small heap block            a pooled stack
  while the task waits            16 KiB committed on
  no stack at all                 a 1 MiB reservation
```

Which bodies qualify, and how to rewrite one that does not, is on
[How a task waits without a stack](./coroutines.md#which-bodies-need-no-stack).

## What a stack costs

A stack-backed task reserves address space for as long as it lives.

| Property | Value | Consequence |
|---|---|---|
| Reserved address space | 1 MiB | the ceiling for the task's recursion |
| Committed at the top | 16 KiB | the resident cost of a task that has just started |
| Growth | by the OS, on demand | pages are committed as the frames grow down into them |

Two consequences matter:

- A stack is cheaper than a thread, but it is not free. The reservation stays
  for as long as the task lives.
- The reservation is the ceiling. A recursion that reaches the bottom of the
  1 MiB reserve hits a guard page. The runtime then stops the process with a
  diagnostic that names the task and the reserve size.

The pool keeps a few idle stacks per thread, and it resets each one to its
initial commit before handing it out again. A tight `spawn` / `await` loop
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

A saved-state task has no stack to size. Its cost is the heap block, which is
the size of the locals it keeps across its waits.

## Peek at whether a task is still running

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
does not block, and it advances nothing.

| Situation | Answer |
|---|---|
| the task is still owed a result | `true` |
| the task has finished, but its result is not consumed | `false` |
| the handle has been consumed by an `await` | `false` |

Right after a `spawn`, the answer depends on whether a peer carrier has already
run the task. So `.isAlive()` is a **hint**, never a synchronisation. The
question it answers well is "would an `await` return immediately?"

> **Attention**: a `while (t.isAlive()) { ... }` loop that makes no wait of its
> own keeps its carrier busy. A task on that same carrier never gets the turn
> that would end the loop. Put a wait in the loop body, such as `sleep(ms)` or an
> `await` on something, so that the carrier can run its siblings.

## Streaming from one task to another

A channel carries values between tasks.

Either side may reach the queue first. The one that finds the queue empty (or
full, for a bounded channel) waits as a **task**, so the other stage runs and
the wait ends.

Two stages on one carrier form a pipeline, not a handoff. Each stage runs
until it has to wait, and the carrier switches between them at those waits.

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

The awaits collect the results. They do not make the pipeline work. Swap them
and the same total comes out.

The `-1` is a protocol that this program chose. It is not a language feature.
A channel carries `i32`, so a stream that ends has to say so with a value that
the payload never uses. This is the one thing a channel cannot carry for you.

A result of any other type comes back through `Future<T>`, as described in
[Futures and `await`](./futures.md).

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
parameter that is not `own`, or `self`. The same goes for every part of it, however
you reach it: `b.cell`, `b.get()` when it returns that field, `cells[0]`, or a local
holding one of those. The caller releases it whatever the task is doing. Three fixes,
and the error names them:

```axle
// Copied: the task owns the object `clone()` returns.
fn start(b : Box) : Future<i64> { return spawn read(b.get().clone()); }

// Held by count: the task keeps its own reference.
fn start(h : Shared<Holder>) : Future<i64> { return spawn read(h); }

// Handed over: the task is the only owner and frees it when its call returns.
fn start(own h : Holder) : Future<i64> { return spawn read(h); }
```

These lines are fragments: `Box`, `Holder` and `read` come from your program, and
`clone()` is a method you write on the class, or that `@derive(Clone)` writes for you.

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
| Task recursion deeper than the reserve | Aborts the process | The 1 MiB reserve is the ceiling for a stack-backed task. Bound the recursion, or move the deep work to a `Thread::run` body |
| `while (t.isAlive())` with no wait in the body | Starves the carrier | Put a wait in the loop, or `await` the handle |
| A borrowed object (a non-`own` parameter, `self`), or a part of one, handed to a `spawn`, `Thread::run` or `Thread::create` | Refused (**E0509**) | Pass a `clone()`, take the parameter `own`, or hold it as a `Shared<T>` |
| Capturing closure as the task body | Refused (**E0734**) | Pass the captured values as parameters |

## See also

- [Futures and `await`](./futures.md): the handle, its verbs, timeouts, exceptions and the errors
- [How a task waits without a stack](./coroutines.md): the saved state, step by step
- [Tasks and threads](./tasks-and-threads.md): how to pick between a call, a task and a thread
- [Concurrency recipes](../recipes/concurrency.md): complete programs that use `spawn`
- [Concurrency primitives](./concurrency-primitives.md): locks, channels, atomics
- [Sockets, DNS and HTTP](./sockets-dns-http.md): the waits on the network
