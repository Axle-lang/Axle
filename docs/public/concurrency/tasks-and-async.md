---
title: "Tasks and async"
description: "Axle's concurrency surfaces: two backings behind one handle type, Future<T> — stackful tasks (spawn) and coroutines (async fn) — plus Thread::run for a real platform thread. They differ in what the waiting work needs, a stack, a saved state machine, or a thread of its own. What each costs, and which your problem wants."
tags: ["concurrency", "tasks", "async", "spawn", "futures"]
---

# Tasks and async

Axle has **two concurrency worlds behind one handle type**, `Future<T>`. They
differ in one thing: *what the waiting work needs while it waits.* A
`Future<T>` has exactly one consuming verb, `await`, whichever backing it
holds. The backing is a property of the handle. The consuming site never
chooses it.

> **What this page covers:** the two backings behind `Future<T>` and how to
> pick between them · the third backing, `Thread` · what the compiler refuses ·
> how the runtime runs a task and a coroutine, and what neither can do.
> Each backing in a full program has its own page:
> [The task world](./tasks.md) and [The async world](./async.md). The handle
> itself is on [Futures and `await`](./futures.md), the coroutine on
> [Coroutines](./coroutines.md), and complete programs are in the
> [concurrency recipes](../recipes/concurrency.md).

## Two worlds

- **The task world**: `spawn f(args)` gives `Future<T>`. The task runs either
  on **a stack of its own**, taken from a per-thread pool, or as a **saved
  state** when its waits can be cut. The compiler picks; see
  [the two backings of `spawn`](#the-two-backings-of-spawn).
- **The async world**: `async fn` gives `Future<T>`. Work that is *waiting for
  readiness* gets a **saved state machine**, driven by a cooperative event loop,
  and no stack at all.

Neither world gives the work a thread of its own. A `spawn`ed task runs on a
**carrier**, a thread of the process's small pool. A coroutine runs on the
thread that drives its loop. The third handle, `Thread`, owns a platform thread
outright. See [the third backing](#the-third-backing--thread).

Read the next two paragraphs before the APIs. Almost every mistake with `spawn`
comes from expecting something the model deliberately does not do.

- **Parallelism** is two things happening *at the same instant*, on two physical
  CPU cores. Only the operating system places two streams of instructions on two
  cores.
- **Concurrency** is many things *in flight*, with only one running at any
  instant, interleaved by handing control back and forth.

**The task world does reach a core of its own.** A `spawn` runs on a **peer
carrier**, another OS thread of the pool that the first spawn boots. Its body
can therefore run at the same instant as the frame that spawned it.

The pool is
sized from the machine: `cpus - 1`, never fewer than two and never more than 64.
The environment variable `AXLE_CARRIERS` overrides that count. A thousand
spawned tasks spread over the cores, up to the pool's size. Past that, they take
turns.

A coroutine never overlaps anything. The loop that drives it is the thread that
awaits it. `Thread::run(f, args...)` is the surface that gives one call a
platform thread of its own, one per call, with no pool ceiling.

The arguments of a `Thread::run` or a `spawn` outlive the call that made them,
so each object must be a `Shared<T>` or passed `own`. One the launching function
only borrows is refused (**E0509**, see [Tasks](./tasks.md#what-may-cross-into-a-task)).

So the question these worlds answer is not "how many cores?" It is **"what does
the waiting work need?"**

- A call that blocks needs a stack of its own to sit on. A socket read in a
  hand-written loop, or a third-party library that owns its own control flow,
  are examples. That is the task world on a stack. It is why such a task is a
  real stack rather than a saved frame.
- A wait that can be expressed as *readiness* needs no stack. A socket the
  reactor watches, or a timer, is an example. One thread holds a whole population
  of state machines and advances each the moment its wait resolves. That is the
  async world.

The two also differ in how readily they give the thread back.

- A task yields at an `await` it performs, and at any wait the runtime owns: a
  channel, a lock, a latch, a `Thread.join`, a blocking socket call, `sleep`. A
  `spawn`ed function that makes none of those runs from start to finish with the
  thread to itself.
- A coroutine yields at every suspension. That is what lets thousands of them
  share one thread.

## The two worlds in detail

### Task world: a stack or a saved state

`spawn f(args)` mints a **task**. A **carrier**, one thread of the carrier
pool, runs it, and the call returns a `Future<T>` handle. Whichever carrier is
free takes it.

A task whose waits the compiler cannot cut takes a stack from the thread's pool
and switches into it by hand. A task whose waits it can cut runs as a saved
state, with no stack. The two backings are below.

#### The two backings of `spawn`

| | Stack | Saved state |
|---|---|---|
| Chosen when | a wait sits where the compiler cannot cut it (a lock, a channel, a wait in a loop, a wait in a ternary arm, a `.timeout(ms)`, a wait through a method or a function value), or the body never waits | every wait is a cut point: `sleep`, `await`, or a call to a function that waits the same way |
| While it waits | its stack stays, with the task's frames on it | a small heap block holds its locals |
| Cost | a 16 KiB committed top on a 1 MiB reservation | the heap block, sized by its locals |
| Blocks the carrier | yes, if the wait is a blocking call the carrier cannot park | no: it parks, and the carrier runs its siblings |

Full detail, with a walk-through of each shape, is in
[The task world](./tasks.md#the-two-backings-of-spawn).

The task runs whether or not anything awaits it. That is the one place where
`spawn` and a call to an `async fn` differ. Both hand back the same
`Future<T>`, but a coroutine waits for a driver. See [The async world](./async.md).

Each carrier owns its task table, its inbox and its fault handler. Nothing
migrates **once a task has started**.

A task that has not started yet is
published to the pool's shared injector, and any carrier other than the spawner
may take it. This holds however deep the `spawn` is written. A function that
spawns in a loop spreads its work over the pool rather than piling it onto its
own thread.

A published task waits until a carrier takes it. That cost is bounded by how
often a peer's loop runs, and it is what the distribution buys. When every peer
is busy, the spawning carrier takes the task back after a short grace period and
runs it itself.

An `await` on a task that no carrier has started yet takes it
back at once. The awaiting carrier has nothing else to do until the result
exists. A `spawn` from a `Thread::run` body goes to the pool the same way, and
its result comes back to that thread.

A plain `main`, or a `Thread::run` body, that calls `sleep` while tasks of its
own carrier are waiting to run keeps running them through the pause. A loop
that sleeps between checks of a flag its tasks set therefore does not hold those
tasks back.

A task is placed once and runs on that carrier for life. A carrier that already
holds a task tries to leave the next task of a burst to an idle peer that holds
fewer. Placement is a scheduling choice, not a promise.

A crew of `spawn`ed
workers launched in one tight burst may still share carriers. A worker that
lives as long as the program, and must have a core to itself, is better written
as a `Thread::run`. It then owns a platform thread rather than a share of a
carrier.

A wait the runtime owns parks the task and frees the carrier, so a sibling keeps
running meanwhile. These waits are: an `await`, a channel, a lock or
`synchronized`, a semaphore, a latch, a `Thread.join`, the prelude `sleep(ms)`,
`Process.waitFor`, and the `std/net` family's `accept`, `connect`, socket reads
and writes, and blocking name lookups. The syscall of those last ones runs on the
worker pool.

A stack-backed task may also block. Its frames survive the wait.

But
what such a wait blocks is the **carrier**, the thread the task was switched
onto. **Every task already on that thread waits with it.**

That covers every
wait that nothing takes over: a spin loop, a poll of a flag that only a sibling
can set, a blocking call into C of your own, a file read or write. Such a wait
is safe only while nothing else on the carrier has to advance before it returns.

```text
  the frame, a peer carrier, one task
  ──────────────────────────────────────────────────────
  carrier 0 (the frame)            another carrier
  ─────────────────────            ──────────────────────
  let t = spawn encode(data)  ──►
        (published to the
         pool's injector)           fn encode(data) { ... }
                                    (runs from its start,
                                     in parallel with the
                                     frame that spawned it)
  let r = await t  ... parks
        carrier 0, watching
        its own doors ...    ◄────  result
  main resumes
```

`spawn` takes a **function call**, such as `spawn encode(data)`. It does not
take a block, `spawn { ... }`. A capturing closure is rejected (**E0734**). The
arguments travel into the task explicitly, as the call's parameters.

A task keeps every argument alive for its whole run, even when the function that
launched it returns first. That is the shape of `return spawn work(data)`:

| Argument | What the task holds |
|---|---|
| a `Shared<T>` | its own reference. The count goes up at the launch, and down when the task's call returns |
| an object, array, struct or `string` made in this function and not used after the launch | the value itself. The task frees it when its call returns, so your function does not. The exception is a function that may hand back part of it (`fn child(h : Holder) : Node { return h.n; }`). In that case it stays yours |
| a stdlib handle (`AtomicI32`, `CountDownLatch`, a channel, a lock) | the handle stays open. Your function does not close it at its end, since any number of tasks may still use it |
| a value passed to an `own` parameter | the called function owns it, as with any call |

An owned object or array that you keep using after the launch stays yours. It is
released at the end of your function, so `await` the task before then.
`Thread::run` and `Thread::create` follow the same rules.

The value that `await` hands back is yours to keep. It is released at the end of
its scope, when the task's function returns a value it made, as for the result
of a direct call. A function that returns a field of its argument hands back an
object that the argument still owns. You may read it, and its owner releases it.

**Reach for it when** the work needs a frame it can block in. Examples are a
file read, a third-party library, or a call shaped as "start it, do something
else, collect it". You get a stack for it, a handle you settle with
`await`, and a core other than the one you are on.

### Async world: a state machine the loop drives

An `async fn` body compiles to a **coroutine state machine**. Calling it runs
the body in the caller up to the first `await` that has to wait, then returns a
`Future<T>`. The rest of the body runs when an `await` enters the **event loop**.
That loop is a scheduler on the calling thread, and it drives every live machine
in round-robin.

When a machine reaches an `await`, it **suspends**. It saves its locals into the
heap frame and yields to the scheduler, which picks up the next ready machine.
When the awaited thing resolves (a socket, a timer, a nested `await`), the
scheduler resumes the machine where it left off.

```text
  single thread: the event loop
  ───────────────────────────────────────────────────────────
  machine A: connect to API ...       suspends (waiting for TCP)
    machine B: read from socket ...   suspends (waiting for data)
      machine C: 50 ms timer ...      suspends
      machine C: timer fires          resumes, done
    machine B: data arrives           resumes, done
  machine A: TCP ready                resumes, done
```

**Reach for it when** the work is *waiting*, not *computing*. Examples are
thousands of simultaneous connections, an HTTP fan-out, or anything bounded by a
socket or a timer. A suspended coroutine costs its frame and nothing else. So
ten thousand of them on one thread is routine.

A coroutine must **never block**. One thread hosts many of them, so one blocking
call freezes all of them.

A task has more room, since a carrier runs one task at
a time. It has no immunity, though. A call that holds the carrier stalls every
task on it. That becomes a hang the moment one of those tasks is the thing the
call is waiting for.

### Side by side

| Dimension | Task world (`spawn`) | Async world (`async fn`) | Thread (`Thread::run`) |
|---|---|---|---|
| The unit is | a stack from a pool, switched into by hand; or a saved state when the body needs no stack | a coroutine state machine, driven by an event loop | a real OS thread, created by the runtime |
| What it costs | a stack (a 16 KiB committed top on a 1 MiB reservation, grown on demand), or a small heap block when there is no stack | a heap frame sized to its locals | a platform thread, with its kernel thread and stack |
| Where it runs | a carrier (one OS thread). A `spawn`'s task runs on another carrier of the pool | the thread that drives the loop | whichever core the OS schedules it on |
| Parallel across cores? | yes, across the pool. Each carrier is a core, sized from the machine | no | yes, one thread per call |
| Blocking a call is | allowed. The call stalls this carrier, so every task on it waits too. It hangs if the call waits on one of them | **poison**: it stalls every coroutine on the loop | what the thread is for. It stalls that thread alone |
| Practical ceiling | deep, bounded by the 1 MiB reservation, then a named abort | bounded by memory, since each machine costs its frame | bounded by the process's thread limit |
| Handle | `Future<T>` | `Future<T>` | `Thread` |
| Consume with | `await`, or `.timeout(ms)` for a deadline, or `.isAlive()` as a peek | `await`, or `.timeout(ms)` for a deadline, or `.isAlive()` as a peek | `.join()`, or `.isAlive()` as a peek |
| Best at | keeping a blocking call in a frame of its own | interleaving thousands of waits | a hot loop, or a blocking call that must not stall a carrier |

The dividing line between the two task-style worlds is *what holds the carrier*.
It is not cost, and it is not scale. A carrier runs one task at a time. A
`spawn` is therefore safe exactly when no other task on that carrier has to
advance before it returns.

A task that awaits another parks, and leaves its carrier to whatever else it
holds. That includes the awaited task.

What has no way out is a call that holds
the carrier while another task on that same carrier is the thing it waits for.

A coroutine has no escape at all. It may not block anything, because the same
thread is hosting many coroutines, and each of them is waiting to be advanced.

`Thread` answers the question that neither task world can answer. It does not
share the carrier, so it is on neither side of that dividing line. See
[the third backing](#the-third-backing--thread).

### Which one

| Situation | Backing |
|---|---|
| A blocking call with nothing else on the carrier waiting on it | `spawn` (a stack, when its body needs one) |
| A file read (there is no async verb for files) | `spawn` (a stack, when its body needs one) |
| A result you want to settle later, from a call that can throw | `spawn` (a stack, when its body needs one) |
| `HttpClient::getAsync` (its body is a `spawn`ed blocking exchange) | `spawn` (a stack, when its body needs one) |
| Waiting on readiness: sockets, DNS, timers | `async fn`, coroutine |
| Thousands of concurrent connections | `async fn`, coroutine |
| A core per call, rather than a share of the pool's carriers | `Thread::run(f, args...)`, platform thread |

The two worlds **compose** in both directions. See
[Composing the two worlds](./async.md#composing-the-two-worlds).

## The third backing — `Thread`

A coroutine runs on the carrier that drives it. A `spawn` runs on a carrier of
the pool, one of a fixed, machine-sized set. One call is bound by neither.
`Thread::run(f, args...)` creates a real platform thread, runs `f` on it, and
hands back a `Thread` handle. It is the only surface that gives a call a thread
that nothing else shares.

| Call | What it does |
|---|---|
| `Thread::run(f, args...)` | creates a platform thread, starts `f` on it, returns the `Thread` |
| `Thread::create(f, args...)` | creates the thread without starting it |
| `t.run()` | starts a thread that `create` prepared. For a program that must hold the handle before the body runs |
| `t.join()` | waits until the body finishes, then re-raises whatever it threw |
| `t.isAlive()` | `true` while the body runs. Never blocks |

A `join()` before `run()` raises `IllegalStateException`, and so does a second
`run()`. A task that `join()`s parks until the thread is done, so its carrier
keeps running the others.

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

A `Thread` shares its handle space with `Future<T>`. Both are one-word handles
into the same registry, so an `i64` handle is unambiguous.

Their verbs differ,
though. A thread is consumed by `.join()`. That call waits until the body
finishes (a task parks, a plain frame blocks) and re-raises whatever the body
threw.

`join()` returns nothing. The body's own return value stays on the thread. It is
freed there when the body made it (a `new` object, a built `string`, a
`Shared<T>` reference). It is left to the caller when the body may return a value
it was passed.

`.isAlive()` is the non-consuming liveness peek.

`await` on a `Thread` is **E0719**, and `.join()` on a `Future<T>` is also
**E0719**. Each is the wrong verb for the handle, refused at compile time.

> **Note**: the entry of `Thread::run` is a **name**, a named function or a
> static method, and never a closure. The thread's one-word entry has nowhere to
> put a captured environment. A closure entry is **E0001**. A call with no entry
> at all is **E0006**.

The handle is one-shot. A second `join()` throws `IllegalStateException`.

Dropping
the handle without joining detaches the thread. Its work still happens, but the
ability to wait for it is gone.

`join()` declares that refusal
(`! IllegalStateException`, as `run()` does). A function that joins must
therefore catch it or list it in its own `!` set. Otherwise the compiler reports
**E0005**.

Reach for `Thread::run` when the work is genuinely CPU-bound for a long stretch,
or when it must make a blocking call that nothing else can be waiting behind. The
task worlds are the cheaper answer to every other question. `spawn` remains the
right tool for thousands of waits at once.

## Restrictions

These restrictions concern the body of an `async fn`.

A plain `fn`, including
`main`, may `await` and `.timeout()` freely, anywhere. Those calls park the task,
or drive the event loop inline from a plain frame.

That is why a `for` loop over
an array of tasks is the normal fan-in shape, and why an accept loop that must
repeat lives in a plain `fn`.

| Error | Construct (inside an `async fn` body) | Workaround |
|---|---|---|
| **E0721** | `await` or `.timeout(ms)` inside a loop | make the loop body a recursive `async fn` |
| **E0722** | `await` or `.timeout(ms)` inside `defer`, a `try` with a `finally`, or `synchronized` | restructure. A bare `try` / `catch` is fine |
| **E0723** | `async fn main` | `main` is the event-loop driver. It cannot itself be a coroutine |
| **E0725** | arena allocation inside an `async fn` | use heap allocation (`new`) instead |
| **E0726** | an `async fn` with no suspension point | add an `await`, or drop `async` |
| **E0767** | a call to a plain function whose frame parks (it awaits, enters `synchronized`, or makes a parking wait such as `sleep(ms)`, a channel `receive()` or a `lock()`), directly or through the functions it calls. Also a `synchronized` block in the body itself, and **any call through a function value** (a lambda, or a named function held in a variable, capturing or not), since the value names no body the compiler can check | `spawn` the call and `await` the handle. The spawned task parks on its own stack. For a function value, call the function by name, or `spawn` a plain function that makes the call |

The recursive shape an accept loop needs is worth spelling out. Each open level
keeps its coroutine frame alive until its callee resolves. A recursion with no
base case therefore holds one live frame per connection it has served, for the
lifetime of the process. Bound it.

These restrictions apply anywhere, not only inside an `async fn`:

| Error | Construct | Workaround |
|---|---|---|
| **E0719** | the wrong consuming verb for the handle | a `Future<T>` is consumed with `await`. A `Thread` is consumed with `.join()` |
| **E0728** | `await` on something that is not a `Future<T>`, or `.timeout(ms)` written without `await` | drop the `await` of a resolved value; write `await t.timeout(ms)` |
| **E0510** | a second consumption of the same `Future<T>` on every path reaching it. Examples: a second `await f` or `await f.timeout(ms)`, a copy (`let g = f;`), the same constant element `fs[0]` twice, a second `await Future::all(fs)`, or passing `f` to a function that awaits it on every return | a handle is one-shot. `await f`, `await f.timeout(ms)` and `await Future::all(fs)` each drain it. A second consumption on only some paths, or of a handle reached through a field or a collection, raises `IllegalStateException` at run time instead |
| **E0734** | a capturing closure passed to `spawn`, directly or in a field of an object or struct handed to it, or held live across an `await` | pass the captured values as parameters. A named function, or a lambda that captures nothing, carries no environment and is not refused |
| **E0729** | `spawn`, `await` or `await t.timeout(ms)` of a function whose result cannot cross the handle, or a `Future<T>` handed to `spawn` or `Thread::run`, as an argument or inside an object (a `Shared<T>` field) passed to it | return a *portable* result (scalar, string, any pointer, tuple or array, class instance or `Shared<T>`, stdlib handle). Box anything else behind `new`. Await a handle in the task that launched it, and pass the value |
| **E0738** | `Future::all(x)` where `x` is not a `Future<T>[]` | pass an array of `Future<T>` |
| **E0739** | `Future::all` with more or fewer than one argument | `Future::all(futures)` takes exactly the array |

`spawn` of an `async fn` is **allowed**. The spawned task runs the coroutine on
its own event loop.

A result handed back through a handle (by `spawn` and `await`) crosses the task
or coroutine boundary through one uniform handle, so it must be a **portable**
value. A `Thread::run` entry's result is not handed back at all, so it is not
checked. The exception is an entry that is an `async fn`, whose result still
crosses the coroutine's own handle on the thread.

Integer and float scalars, `bool` and `char`, strings, every pointer (heap,
borrow, arena, raw), struct, tuple and fixed-array values, class instances,
`Shared<T>` references and stdlib handles all round-trip cleanly. A few shapes
cannot ride the handle: a SIMD vector, a function value, a `Range`, a nullable
wrapper, or a nested `Future<T>`. If a return type is one of those, the compiler
reports **E0729** at the launch or the consumption site. Wrap the value in a
struct or a small class, and return that instead. A struct value and a
`new`-allocated instance both ride the handle:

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

## Sharing state with a task

A spawned task sees the memory that its spawner sees. The process has one
address space, and the other carrier touches that memory at the same instant as
the spawning frame. What may cross into the task is a **portable** value. The
tier that survives a `spawn` site on purpose is `Shared<T>`.

A `Shared<T>` handed to a `spawn` marks its class as cross-boundary traffic. The
compiler then counts its references with atomic operations. A refcount that never
reaches a spawn site stays a plain, non-atomic count. Atomicity covers the
*handle*, not the payload. The refcount is exact, but the object behind it is
not protected by it.

Two tasks of one carrier cannot interleave a section that makes no wait. A task
yields to a sibling on its own carrier only at an `await`, or at a wait the
runtime owns: a channel, a lock, a latch, `sleep`, a blocking socket call. A
task on another carrier is a different thread, and it yields to nothing on the
spawner's behalf. What the spawning frame and the task it spawned both touch
therefore needs an atomic or a lock. See
[Concurrency primitives](./concurrency-primitives.md#when-you-actually-need-a-lock)
for the case where a lock is load-bearing.

---

## Under the hood

### Task world

`spawn fn(args)` emits a private **thunk**. The thunk is an
`extern "C" fn(*mut u8) -> i64` that unpacks the argument block, calls the target,
frees the block, and widens the result to `i64`. The `await` narrows the `i64`
back to the result type (truncation, bitcast or pointer cast, as needed).

The first `spawn` boots the carrier pool. From then on, a tight `spawn` / `await`
loop pays one allocator call per spawn for the argument block.

A task that takes a saved state is launched through the coroutine door instead,
and no stack is taken from the pool for it.

### Async world

An `async fn` is rewritten into a flat state machine before codegen. Its locals
move into a heap frame, where word 0 is `__state`. Each suspension point becomes a
numbered state. The resume function dispatches on `__state`, and returns `0`
("still running") or the widened result ("done").

Each OS thread that drives coroutines keeps its own task registry and its own
reactor. Two loops therefore never take a lock on each other's behalf. An
exception thrown inside a coroutine is captured (class and message) in a `Done`
entry. It is re-thrown on the consuming thread at the `await`, so a `try` / `catch`
around the `await` intercepts it. When the coroutine finishes by any path, the
runtime frees the `string` fields in its frame before releasing it.

Some calls the async world cannot answer on its own, because they have no
readiness to wait for. A name lookup blocks for as long as a resolver takes, and
there is no fd to watch. Those calls run on an **offload worker pool**. The pool
keeps four workers for good. It grows on demand up to a ceiling of 256, and a
worker beyond the four retires once it has stayed idle. The event loop wakes the
coroutine when the job publishes its result.

A hostname `connectAsync` takes that path. An IP literal does not, because
connecting to a literal never reaches the resolver. A socket write that would
block does not take it either. That write waits on the reactor, the same as a
read. The pool is the escape hatch for calls the reactor has no descriptor for.

The runtime starts OS threads in two places without a thread asked for by name.
The carrier pool that a `spawn` runs on is one. The offload pool is the other.
`Thread::run` starts the thread that the program did ask for.

What reaches the offload pool is a submitted job. The stdlib's own awaits submit
one, and so do the blocking socket verbs of `std/net`. A synchronous `accept`,
`connect`, read or write parks its task and hands the syscall over. A call in
your own Axle code that goes through `Socket` or `ServerSocket` therefore reaches
the pool too. So does `Process.waitFor`. The prelude `sleep(ms)` parks its task on
a timer instead.

What does not reach the pool is a blocking call with no stdlib verb standing
behind it: a file read or write, or a call into C of your own. Those hold the
carrier they were made on. `Thread::run` is the surface that puts one on a thread
of its own, at the price of a platform thread instead of a pool slot.

---

## Limits / Uncabled

These boundaries are properties of the model, not gaps waiting to be filled. Each
is something to design around, not something the compiler will grow out of.

| Feature | State | Detail / workaround |
|---|---|---|
| A `Future<T>` handle leaving the task, thread or loop that minted it | Not portable (**E0729**) | The handle is a key into a per-thread table, and the key does not migrate. A nested `Future<T>` is refused for the same reason |
| Consuming a handle twice | Refused (**E0510**) | `await` and `.timeout(ms)` both drain the handle |
| Non-portable result types (SIMD vector, function value, `Range`, nullable wrapper, nested `Future<T>`) | Refused (**E0729**) | Wrap the value in a struct or a class |
| `.timeout(ms)` on a `spawn`ed task | Stops the wait, not the task | A task is never cancelled. It runs to its end, and its value is dropped |
| `.timeout(ms)` on a `Thread` | Not provided | A `Thread` is consumed by `.join()` alone |
| Arena allocation in an `async fn` | Refused (**E0725**) | The frame outlives the arena scope the allocation would have been bounded by |
| Async verb for a regular file | Not provided | A file has no readiness to report. Use the task world |
| A task's recursion | Bounded by its 1 MiB reservation | The reserve is the ceiling. Reaching the guard page stops the process with a diagnostic |
| The offload pool | Bounded at 256 workers | Past the ceiling, a blocking call queues behind the ones in flight. A blocking socket wait holds its worker for as long as it waits. A server that keeps more idle connections than that through blocking reads stalls. An `...Async` read holds no worker |

The error codes an `async fn` body raises for `await` placement, and the
workarounds for each, are in [Restrictions](#restrictions).

## See also

- [Futures and `await`](./futures.md): the handle, its verbs, timeouts, exceptions and the errors
- [Coroutines](./coroutines.md): how an `async fn` becomes a state machine the loop drives
- [Concurrency recipes](../recipes/concurrency.md): complete programs for each backing
- [Concurrency primitives](./concurrency-primitives.md): locks, channels, atomics, and when you need them
- [Async I/O](./async-io.md): sockets, DNS and HTTP in depth
- [`Shared<T>`](../memory/shared.md): the tier that may cross a `spawn` site
- [Stdlib overview](../stdlib/overview.md): the `std::concurrent` surface
