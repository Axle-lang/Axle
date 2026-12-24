---
title: "How a task waits without a stack"
description: "A spawned function that only waits at places the compiler can cut runs as a state machine: one small heap block instead of a stack. The frame, the state word, one thread driving thousands of waits, which bodies qualify, and how to rewrite one that does not."
tags: ["concurrency", "tasks", "coroutines", "spawn", "await"]
---

# How a task waits without a stack

A task that waits must keep its locals somewhere. The plain answer is a stack of
its own. When the compiler can see every place the body waits, it does better: it
cuts the body at those places, and the waiting task keeps only one small heap
block.

You never ask for it. You write a function, you `spawn` it, and the compiler
picks.

> **What this page covers:** the idea · a worked example cut into states · how
> one thread drives thousands of waits · which bodies need no stack · how to
> rewrite one that does.

## The idea

A normal function keeps its locals on the stack of the thread. While it waits,
other work must run on that thread, and that work needs the stack.

So the compiler moves the locals into a heap block, the **frame**. At a wait, the
body saves its place and returns. When the wait ends, it is called again and goes
on from the saved place.

| Word | Meaning |
|---|---|
| Frame | the heap block that holds the locals while the body is paused |
| State word | the saved place: where the next call goes on |
| Resume | one call that runs the body from its saved place to the next wait, or to its end |

## A worked example, cut into states

Each `sleep` below is a place where the body pauses. Two pauses cut it into three
pieces.

```axle
fn fetchTwice(id : i32) : i32 {
    let first : i32 = id * 10;          // state: start
    sleep(10);                          // pause 1
    let second : i32 = first + 1;       // state: after pause 1
    sleep(10);                          // pause 2
    return first + second;              // state: after pause 2, then done
}

fn main() : i32 {
    let f : Future<i32> = spawn fetchTwice(4);
    return await f - 81;                // 40 + 41 = 81
}
```

```text
  heap frame of fetchTwice(4)            one block, alive across both pauses
  ┌──────────────────────────────────────────────┐
  │ state    : where the body is paused           │
  │ id       : 4                                  │
  │ first    : 40                                 │
  │ second   : not yet set                        │
  │ wait     : the sleep the body is waiting on   │
  └──────────────────────────────────────────────┘

  start ──► run to pause 1 ──► waits at 1 ──resume──► run to pause 2
                                                          │
                              done ◄── return ◄──resume── waits at 2
```

The same function called without `spawn` is an ordinary function: `fetchTwice(4)`
sleeps on the caller's stack and returns 81.

## One thread, thousands of waits

Each carrier runs a loop. It resumes every task that is ready, each to its next
pause, then sleeps until the nearest timer or socket.

```axle
fn tick(id : i32) : i32 {
    sleep(30);                       // all 1000 sleep at once
    return id;
}

fn main() : i32 {
    var futures : Future<i32>[1000];
    for (i of 0..1000) {
        futures[i] = spawn tick(i);
    }

    var sum : i32 = 0;
    for (j of 0..1000) {
        sum = sum + (await futures[j]);
    }
    return sum - 499500;             // done in one timer period, not a thousand
}
```

A task changes hands only at a wait. One that computes without waiting keeps its
carrier until it is done.

## Which bodies need no stack

| The body… | Keeps a stack? | Why |
|---|---|---|
| calls `sleep(ms)` or `await`s a future, with `.timeout(ms)` or without, in statement position | no | the body can pause there |
| calls `dnsResolve(host)`, or `connect()` or `accept()` on a socket, in statement position | no | the network wait is one the body can pause at |
| calls a function or a class method that does only that, in statement position | no | the callee pauses in the same way |
| waits inside a loop | no | the body goes back to the head of the loop |
| waits inside a `try` that has only `catch`es | no | each part of the body runs under the same `catch`es |
| waits inside a `catch` | yes | the handler holds the exception until its end |
| waits inside a `defer`, or a `try` with a `finally` | yes | the cleanup would run at each pause |
| enters a `synchronized` block, whether or not it waits inside | yes | entering it can wait, and that wait has no form without a stack |
| calls `lock()` on a `ReentrantLock`, `acquire()` on a semaphore, receives from a channel, or reads a socket | no | the task waits without a stack until it is woken |
| waits in a ternary, a `match` arm, or on the right of `&&`, `\|\|` or `??` | no | only the branch that runs pauses |
| waits in a `match` guard | yes | the arm is still being chosen |
| waits through a trait call, a function value, a constructor or a destructor | yes | only a call that names one function can be cut |
| never waits | yes | there is nothing to cut, and the task runs straight to its end |

A body that calls one that keeps a stack keeps one too. A body that only *spawns*
such a function does not: the spawned one gets its own.

Either way the program computes the same thing. Only the cost of a waiting task
changes:

| | Without a stack | With a stack |
|---|---|---|
| While it waits | one heap block, holding only what the body keeps | a stack from the pool |
| Set by | the locals alive across a wait | the stack size the pool gives each task |

[What a stack costs](./tasks.md#what-a-stack-costs) has the figures.

### Rewrite a body so it needs none

This body waits inside a `try` that has a `finally`, so every spawn of it takes a
stack:

```axle
fn poll(ms : i64) : i32 {
    var seen : i32 = 0;
    try {
        sleep(ms);
        seen = 1;
    } finally {
        seen = seen + 1;
    }
    return seen;
}

fn main() : i32 {
    return (await spawn poll(10)) - 2;
}
```

Wait before the `try`, and it needs none:

```axle
fn poll(ms : i64) : i32 {
    var seen : i32 = 0;
    sleep(ms);
    try {
        seen = 1;
    } finally {
        seen = seen + 1;
    }
    return seen;
}

fn main() : i32 {
    return (await spawn poll(10)) - 2;
}
```

It is worth doing for a function you spawn by the thousand. For one you spawn a
few times, the stack is cheap enough.

## See also

- [Tasks](./tasks.md): `spawn`, the stack, and what may cross into a task
- [Futures and `await`](./futures.md): the handle, exceptions and timeouts
- [Tasks and threads](./tasks-and-threads.md): how to pick between a call, a task and a thread
- [Sockets, DNS and HTTP](./sockets-dns-http.md): the waits on the network
- [Concurrency recipes](../recipes/concurrency.md): short programs for the common shapes
