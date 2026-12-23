---
title: "How a coroutine works"
description: "What a coroutine is in Axle: a function that can pause without holding a stack. The heap frame, the state word, the timeline of an async fn call against a spawn, one thread driving many coroutines, which spawned bodies need no stack, arguments, exceptions, cancellation and what cannot be suspended."
tags: ["concurrency", "async", "coroutines", "futures", "await", "spawn"]
---

# How a coroutine works

A coroutine is a function that can pause in the middle of its body and
resume later. It keeps what it needs in a heap frame while it is paused, not
on a stack. Axle uses coroutines for `async fn` and for some `spawn`ed bodies.

> **What this page covers:** the idea of a coroutine · a worked example cut
> into states · the frame and the state word · the timeline of an `async fn`
> call against a `spawn` · what lives in the frame · how one thread drives
> many coroutines · which `spawn`ed bodies need no stack · costs · arguments ·
> exceptions · cancellation and timeout · what cannot be suspended · common
> mistakes.

## The idea

A normal function keeps its locals on the call stack. It returns, and the
stack space is reused. A function that waits cannot work that way. While it
waits, other code must run on the same thread, and that code needs the stack.

A coroutine solves this by moving its locals into a heap block, the **frame**.
When the body reaches a wait, the coroutine saves its place and returns. When
the wait ends, the loop calls it again, and it continues from the saved place
with its locals restored from the frame.

Three words cover the mechanism:

| Word | Meaning |
|---|---|
| Frame | The heap block that holds the locals while the body is paused |
| State word | The saved place in the body: where the next call continues |
| Resume | One call that runs the body from its saved place to the next wait or to its end |

## A worked example, cut into states

Each `await` of a sleep is a point where the body pauses. The body below has
two pauses, which cut it into three pieces.

```axle
async fn fetchTwice(id : i32) : i32 {
    let first : i32 = id * 10;          // state: start
    await Async::sleep(10);             // pause 1
    let second : i32 = first + 1;       // state: after pause 1
    await Async::sleep(10);             // pause 2
    return first + second;              // state: after pause 2, then done
}

fn main() : i32 {
    let f : Future<i32> = fetchTwice(4);
    return await f - 81;                // 40 + 41 = 81
}
```

The frame exists from the call until the body returns. It holds the
parameter, the locals and the handle of the sleep the body waits on:

```text
  heap frame of fetchTwice(4)            one block, alive across both pauses
  ┌──────────────────────────────────────────────┐
  │ state    : where the body is paused           │
  │ id       : 4                                  │
  │ first    : 40                                 │
  │ second   : not yet set                        │
  │ wait     : the sleep the body is waiting on   │
  └──────────────────────────────────────────────┘
```

The state word moves through the body in order:

```text
  start ──► run to pause 1 ──► waits at 1 ──resume──► run to pause 2
                                                          │
                              done ◄── return ◄──resume── waits at 2
```

| State word | The body has… | Next resume runs… |
|---|---|---|
| start | been called, nothing run yet | the first line |
| waits at 1 | paused at the first sleep | the line after the first sleep |
| waits at 2 | paused at the second sleep | the line after the second sleep |
| done | returned its value | nothing: `await` reads the value |

The state word is only a position. The values the body needs after a pause
are in the frame, so they survive the pause.

## Calling an `async fn` and spawning a function

An `async fn` call and a `spawn` both return a `Future<T>`. They differ in
when the body starts and where it runs.

```text
  call an async fn: f(x)                  spawn f(x)
  ───────────────────────────             ───────────────────────────
  the caller calls f(x)                   the caller calls spawn f(x)
          │                                        │
          ▼                                        ▼
  the body runs in the caller,            the body is queued for a carrier,
  up to its first real wait               the caller does not run it
          │                                        │
          ▼                                        ▼
  Future<T> comes back to the caller      Future<T> comes back at once
          │                                        │
          ▼                                        ▼
  the rest of the body runs when          a carrier runs the body to its
  the loop drives the frame               first wait, then on as it can
          │                                        │
          ▼                                        ▼
  await f: the loop drives it to the      await f: the caller waits until
  end and returns the value               the result is ready, then reads it
```

The two behave differently when nothing waits:

| | `async fn` call | `spawn f()` |
|---|---|---|
| When the body starts | at the call, in the caller | on a carrier, not in the caller |
| If the caller never waits | it stays at its first wait | a carrier runs it to its end anyway |
| `.timeout(ms)` on the `await` | cancels it | never stops it: the caller stops waiting |

A body that never waits has finished by the time the call returns. Its handle
is already resolved.

## What lives in the frame

The frame holds everything the body must keep across a pause:

- the parameters, which the frame takes over when they are `own` (see
  [Arguments](#arguments));
- the locals of the body;
- the handle of each wait the body is paused on;
- the values the body owns, such as a string or an object built inside it.

When the body returns or raises an exception, the frame releases what it still
holds. A cancelled frame is torn down the same way, with the exceptions listed
in [Limits](#limits--uncabled).

## One thread, many coroutines

Each thread in the process's carrier pool runs one loop. A coroutine belongs
to the loop of the thread it runs on. When the code on that thread calls
`await`, the loop resumes every coroutine that is ready. Each one runs to its
next pause and yields.

```text
  one carrier, one loop

  round 1   A runs ──► pauses      B runs ──► pauses      C runs ──► returns
  idle      nothing is ready: the loop sleeps until the nearest timer
  round 2   A's timer fires: A resumes ──► returns      B still paused
```

Coroutines switch only at a pause. A coroutine that loops on the CPU without
a wait keeps its thread, and the others on that thread wait with it.

## A spawn that needs no stack

A `spawn` of a plain function also returns a `Future<T>`, and it may run with
or without a stack of its own. Nothing in the source chooses. The compiler
decides from the body.

- **No stack, a coroutine.** The body waits only at places the compiler can
  cut at: a `sleep`, an `await`, or a call to a function that waits in the
  same way. The spawn then costs one heap frame while the body waits.
- **A stack.** The body waits anywhere else. The spawn takes a stack from the
  thread's pool for the life of the task.

### What keeps a stack and what does not

| The body… | Keeps a stack? | Why |
|---|---|---|
| calls `sleep(ms)` or `await`s a future, in statement position | no | a place the body can pause at |
| calls a plain function that does only that, in statement position | no | the callee pauses in the same way |
| waits inside a loop | yes | the body cannot be cut inside a loop |
| takes a lock, or receives from a channel, and waits | yes | the wait is not a cut point |
| waits in a ternary arm, or on the right of `&&` or `||` | yes | the wait is inside a value |
| uses `.timeout(ms)` inside the body | yes | the deadline wait is not cut |
| waits through a method, a trait call, a function value, a constructor or a destructor | yes | only a call that names one function can be cut |
| never waits | yes | there is no wait to cut at, and the task runs straight to its end |

A body that calls a waiting body with a stack also keeps a stack. A body that
only spawns such a body does not. The spawn gets its own stack.

### Rewrite a body so it needs none

Move the loop out of the spawned body, and let the caller do the waiting. The
spawned function then waits once, at a cut point.

This body waits inside a loop, so every spawn of it takes a stack:

```axle
fn poll(ms : i64) : i32 {
    var seen : i32 = 0;
    while (seen < 3) {
        sleep(ms);
        seen = seen + 1;
    }
    return seen;
}

fn main() : i32 {
    let f : Future<i32> = spawn poll(10);
    return await f;
}
```

This version spawns one short body per pause, and the loop stays in `main`. Each
spawn is a coroutine:

```axle
fn napOnce(ms : i64) : i32 {
    sleep(ms);
    return 1;
}

fn main() : i32 {
    var total : i32 = 0;
    for (i of 0..3) {
        total = total + await spawn napOnce(10);
    }
    return total - 3;
}
```

## What it costs

| | A coroutine | A task with a stack |
|---|---|---|
| While it waits | one heap frame, holding only what the body keeps | a stack from the thread's pool |
| While it runs | the stack of the thread running the loop | its own stack |
| Set-up | a frame built at the call | a stack taken from the pool, reused by later tasks |
| Size | set by what the body keeps across a pause | set by the stack size the pool gives each task |

A coroutine is cheap to keep, because a waiting one holds only its frame. A
task is cheap next to a thread, but the reserved stack is address space for as
long as the task lives.

## Arguments

An argument is one of two things:

| Parameter | What the callee does with it |
|---|---|
| `own` | the callee's frame releases it, when the frame ends |
| plain | the callee borrows it |

For a plain parameter, the caller keeps the object:

- After `await f(o)`, the caller may use `o` again, lend it to a second task,
  and release it once.
- After `spawn f(o)`, the same holds. The task releases nothing the caller
  still needs.

Do not keep a future in a variable and read a borrowed argument after the
call. Call with `await` or `spawn` instead, so the caller keeps the object.

```axle
class Obj {
    pub v : i32;
    constructor(v : i32) {
        self.v = v;
    }
}

async fn read(o : Obj) : i32 {
    await Async::sleep(1);
    return o.v;
}

fn main() : i32 {
    let o : Obj = new Obj(5);
    let r : i32 = await read(o);
    return r + o.v - 10;
}
```

## Exceptions

A coroutine or a task raises its exception where its handle is consumed, not
where it was launched.

- A `try` around the `await` catches the throw.
- A `try` around the `spawn` catches nothing the body raises.

```axle
use std::lang::IllegalStateException;

fn boom(v : i32) : i32 ! IllegalStateException {
    if (v > 0) {
        throw IllegalStateException("from the task");
    }
    return v;
}

fn launch() : Future<i32> ! IllegalStateException {
    return spawn boom(1);
}

fn main() : i32 ! IllegalStateException {
    return await launch();
}
```

A handle that is dropped without being consumed loses its exception. If the
function of the handle declares an exception, the compiler refuses the
program with **E0005**. A spawned function that declares no exception may be
left to run on its own.

## Cancellation and timeout

`await f.timeout(ms)` waits for the handle, and stops waiting at the deadline.
What happens to the work depends on what was launched.

| Handle | At the deadline |
|---|---|
| a coroutine made by an `async fn` call | the coroutine is cancelled: its frame is torn down |
| a coroutine that holds a lock, or may be on a wait list | the caller stops waiting; the coroutine runs to its end and its value is dropped |
| a `spawn`ed task, with or without a stack | the caller stops waiting; the task runs to its end and its value is dropped |

A task cannot be stopped from outside. A lock that a coroutine holds across a
wait would stay held by nobody, so such a coroutine is not torn down either.

```axle
async fn slow() : i32 {
    await Async::sleep(1000);
    return 1;
}

fn main() : i32 {
    let f : Future<i32> = slow();
    try {
        return await f.timeout(10);
    } catch e : TimeoutException {
        return -1;
    }
}
```

A handle dropped without being consumed follows the same split: a coroutine is
torn down, and a task runs to its end. Its exception is lost, as described in
[Exceptions](#exceptions).

## What cannot be suspended

The compiler refuses these shapes inside an `async fn` body. Each refusal
names its code.

| Code | Refused shape | Fix |
|---|---|---|
| **E0721** | `await`, or `.timeout(ms)`, inside a loop | put the loop in a plain function and `spawn` it, or await before the loop |
| **E0722** | `await` inside `defer`, inside a `try` with a `finally`, or inside `synchronized` | await before the block, then pass the value in |
| **E0723** | `async fn main` | keep `main` plain and call the `async fn` from it with `await` |
| **E0725** | an arena allocation | allocate with `new` |
| **E0726** | an `async fn` whose body has no `await` | add the `await`, or make the function plain |
| **E0767** | a direct call to a function that waits (for example `sleep(ms)`), entering `synchronized`, a constructor or destructor that waits, or a call through a function value | use the `Async::` form and `await` it, or `spawn` the plain function |

A bare `try` with a `catch` and no `finally` is allowed around an `await`.

## Common mistakes

- **Calling `sleep(ms)` inside an `async fn`.** `sleep` waits for the thread,
  so the compiler refuses it with **E0767**. Write `await Async::sleep(ms)`.
- **Expecting a `catch` around the `spawn`.** The exception is raised at the
  `await`. Put the `try` around the `await`.
- **Dropping a handle.** A `spawn f();` statement on a function that declares
  an exception is **E0005**. Await the handle, or catch inside the function.
- **Awaiting a handle twice.** A `Future<T>` is one-shot. The second `await`
  is **E0510**. Keep the value of the first.
- **Writing `.timeout(ms)` without `await`.** The deadline needs the word that
  waits, as in `await f.timeout(ms)`. Otherwise the compiler refuses with
  **E0728**.
- **Passing a `Future<T>` to another task.** Refused with **E0729**. Await the
  handle where it was made, and pass the value.

## Limits / Uncabled

| Item | State | Detail / workaround |
|---|---|---|
| A loop with a wait inside an `async fn` body | Refused (**E0721**) | Put the loop in a plain function and `spawn` it, or await the handles from a plain `fn` |
| Cancelling a spawned task from outside | Not provided | A task is never stopped. `.timeout(ms)` only stops the wait. Let the task finish on its own deadline |
| Handing a `Future<T>` handle to another task | Refused (**E0729**) | Pass the value, or launch the work from the task that will consume the handle |
| Awaiting the same handle twice | Refused (**E0510**) | Each handle is one-shot. Await it once and keep the value |
| `async fn main` | Refused (**E0723**) | `main` is plain. It drives the loop with `await` |
| Arena allocation in an `async fn` | Refused (**E0725**) | Allocate with `new` |

## See also

- [The async world](./async.md): the `async fn` tour, with `Future::all`,
  HTTP fan-in, DNS and timeouts
- [Futures and `await`](./futures.md): the one handle type, its one verb and
  its rules
- [The task world](./tasks.md): the stackful backing, and the cost of a stack
- [Tasks and async](./tasks-and-async.md): how to pick between a task, a
  coroutine and a thread
- [Concurrency recipes](../recipes/concurrency.md): short programs
  for the common shapes
- [Async I/O](./async-io.md): sockets, DNS and HTTP
