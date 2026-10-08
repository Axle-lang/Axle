---
title: "Tasks and async"
description: "Axle's concurrency surfaces: two backings behind one handle type, Future<T> — stackful tasks (spawn) and coroutines (async fn) — plus Thread::run for a real platform thread. They differ in what the waiting work needs, a stack, a saved state machine, or a thread of its own. What each costs, and which your problem wants."
tags: ["concurrency", "tasks", "async", "spawn", "futures"]
---

# Tasks and async

Axle has **two concurrency worlds behind one handle type**, `Future<T>`, and
they differ in one thing: *what the waiting work needs while it waits.* A
`Future<T>` has exactly one consuming verb — `await` — whichever backing it
holds; the backing is a property of the handle, never a choice the consuming
site makes.

**What this page covers:** the two backings behind `Future<T>` and how to pick
between them · the third backing, `Thread` · the task world and the async
world in practice · what is refused at compile time · how the runtime runs a
task and a coroutine, and what neither can do.

- The **task world** — `spawn f(args)` → `Future<T>`. Work that blocks gets a
  **stack of its own** out of a per-thread pool, and the carrier switches
  into it by hand.
- The **async world** — `async fn` → `Future<T>`. Work that is *waiting for
  readiness* gets a **saved state machine** driven by a cooperative event
  loop, and no stack at all.

Neither of them gives the work a thread of its own: a `spawn`ed task runs on
a **carrier** — a thread of the process's small pool — and a coroutine runs on
the thread that drives its loop. The third handle, `Thread`, is the one that
owns a platform thread neatly — see
[The third backing](#the-third-backing--thread) once the two task worlds read
clearly. Read the next two paragraphs before the APIs — almost every mistake
with `spawn` comes from expecting something the model deliberately does not
do.

- **Parallelism** — two things happening *at the same instant*, on two
  physical CPU cores. Only the operating system places two streams of
  instructions on two cores.
- **Concurrency** — many things *in flight* but only one running at any
  instant, interleaved by handing control back and forth.

**Both worlds give you the second, and the task world reaches a core of its
own too.** A `spawn` is run by a **peer carrier**, another OS thread of the
pool the first spawn boots, so its body can be running at the same instant as
the frame that spawned it. The pool is sized from the machine (`cpus - 1`,
never fewer than two nor more than 64, `AXLE_CARRIERS` to say otherwise), so a thousand spawned
tasks spread over the cores rather than queueing onto one — up to that many,
after which they take turns. A coroutine never
overlaps anything: the loop that drives it is the thread that awaits it.
`Thread::run(f, args…)` is the surface that gives a call a platform thread of
its own — one per call, with no pool ceiling.

So the question these two worlds answer is not "how many cores?" but
**"what does the waiting work need?"** A call that blocks — a socket read on
a hand-written loop, a third-party library that owns its own control flow —
needs a stack of its own to sit on; that is the task world, and it is the
reason a task is a real stack rather than a saved frame. A wait that can be
expressed as *readiness* — a socket the reactor watches, a timer — needs no
stack: one thread holds a whole population of state machines and advances
each the moment its wait resolves. That is the async world.

The two also differ in how readily they give the thread back. A task yields
at an `await` it performs and at any wait the runtime owns — a channel, a
lock, a latch, a `Thread.join`, a blocking socket call, `sleep` — so a
`spawn`ed function that makes none of those runs start to finish with the
thread to itself. A coroutine yields at every suspension, which is what lets
thousands share one thread.

## The two worlds

### Task world — a stack you switch into

`spawn f(args)` mints a **stackful task**: it takes a stack out of a thread's
pool, switches into it by hand, and returns a `Future<T>` handle. The task is
run by a **carrier** — one thread of the process's small carrier pool, taken by
whichever carrier is free. The task table, the armed reactor and the fault
handler are thread-local, so nothing migrates **once a task has started**; a
task that has not started is published to the pool's injector, and any carrier
but the one that spawned it may take it. That holds however deep the `spawn` is
written: a function that spawns in a loop spreads its work over the pool rather
than piling it onto its own thread, and a task that has been published waits for
a carrier to take it — a cost bounded by a peer's loop, which is what the
distribution buys itself. When every peer is busy, the carrier that spawned the
task takes it back after a short grace and runs it itself — and an `await` on a
task no carrier has started yet takes it back at once, since the awaiting
carrier has nothing else to do until the result exists. A `spawn` from a
`Thread::run` body goes to the pool the same way, and its result comes back to
that thread.

A plain `main` (or `Thread::run` body) that calls `sleep` while tasks of its own
carrier are waiting to run keeps running them through the pause, so a loop that
sleeps between checks of a flag its tasks set does not hold those tasks back.

A task is placed once, and runs on that carrier for life. A carrier that already
holds a task tries to leave the next one of a burst to an idle peer that holds
fewer, but placement is a scheduling choice, not a promise: a crew of `spawn`ed
workers launched in one tight burst may still share carriers. A worker that
lives as long as the program, and must have a core to itself, is better written
as a `Thread::run`: it owns a platform thread instead of a share of a carrier.

A wait the runtime owns parks the task and frees the carrier, so a sibling
keeps running meanwhile: an `await`, a channel, a lock or `synchronized`, a
semaphore, a latch, a `Thread.join`, the prelude `sleep(ms)`,
`Process.waitFor`, and the `std/net` family's `accept`, `connect`, socket reads
and writes and blocking name lookups, whose syscall runs on the worker pool.

A task may also block — it has a real stack, so its frames survive the wait —
and what such a wait blocks is the *carrier*: the thread it was switched
onto, and **every task already on that thread waits with it**. That is every
wait nothing takes over: a spin loop, a poll of a flag only a sibling can set,
a blocking call into C of your own, a file read or write. Such a wait is safe
only while nothing else on the carrier has to advance before it returns.

```
    the frame, a peer carrier, one task
  ──────────────────────────────────────────────────────
  carrier 0 (the frame)            another carrier
  ─────────────────────            ──────────────────────
  let t = spawn encode(data)  ──→
        (published to the
         pool's injector)           fn encode(data) { … }
                                    (runs from its start,
                                     in parallel with the
                                     frame that spawned it)
  let r = await t  … parks
        carrier 0, watching
        its own doors …      ←────  result
  main resumes
```

`spawn` takes a **function call** — `spawn encode(data)`, never a block
`spawn { … }`. A capturing closure is rejected (**E0734**): the arguments
travel into the task explicitly, as the call's parameters.

The task keeps every argument alive for its whole run, even when the function
that launched it returns first — the shape of `return spawn work(data)`:

| Argument | What the task holds |
|---|---|
| a `Shared<T>` | its own reference: the count goes up at the launch and down when the task's call returns |
| an object, an array, a struct or a `string` you made in this function and do not use after the launch | the value itself: the task frees it when its call returns, and your function no longer does — unless the function may hand back part of it (`fn child(h : Holder) : Node { return h.n; }`), in which case it stays yours |
| a stdlib handle (`AtomicI32`, `CountDownLatch`, a channel, a lock) | the handle stays open — your function no longer closes it at its end, since any number of tasks may still be using it |
| a value passed to an `own` parameter | the called function owns it, as with any call |

An owned object or array you keep using after the launch stays yours, and is
released at the end of your function: `await` the task before then.
(`Thread::run` and `Thread::create` follow the same rules.)

The value `await` hands back is yours to keep, and is released at the end of
its scope, when the task's function returns a value it made — as for the
result of a direct call. A function returning a field of its argument hands
back an object that argument still owns: you may read it, and its owner
releases it.

**Reach for it when** the work needs a frame it can block in — a file read, a
third-party library, a call shaped as "start it, do something else, collect
it". You get a real stack for it, a handle you settle with `await`, and a core
other than the one you are on.

### Async world — a state machine the loop drives

An `async fn` body is compiled into a **coroutine state machine**. Calling
it does *nothing*: it allocates a frame and returns a `Future<T>` handle.
The body starts running only when `await` enters the **event loop** — a
scheduler on the calling thread that drives every live machine in
round-robin. When a machine hits an `await`, it **suspends**: it saves its
locals into the heap frame, yields to the scheduler, and the scheduler
picks up the next ready machine. When the awaited thing resolves (a socket,
a timer, a nested `await`), the scheduler resumes the machine where it left
off.

```
  single thread — the event loop
  ───────────────────────────────────────────────────────────
  machine A: connect to API → suspends (waiting for TCP)
    machine B: read from socket → suspends (waiting for data)
      machine C: 50ms timer → suspends
      machine C: timer fires  → resumes → done
    machine B: data arrives   → resumes → done
  machine A: TCP ready        → resumes → done
```

**Reach for it when** the work is *waiting*, not *computing*: thousands of
simultaneous connections, an HTTP fan-out, anything bounded by a socket or
a timer. A suspended coroutine costs its frame and nothing else, so ten
thousand of them on one thread is routine.

A coroutine must **never block**. One thread hosts thousands of them, so a
single blocking call freezes the lot. A task has more room — a carrier does
run one task at a time — but no immunity either: a call that holds the
carrier stalls every task on it, which is a hang the moment one of those
tasks is the thing the call is waiting for.

### Side by side

| Dimension | Task world — stackful backing (`spawn`) | Async world — coroutine backing (`async fn`) | Thread — platform-thread backing (`Thread::run`) |
|---|---|---|---|
| The unit is | a stack, taken from a pool and switched into by hand | a coroutine state machine, driven by an event loop | a real OS thread, created by the runtime |
| What it costs | 16 KiB committed resident, on a 1 MiB reserved mapping grown on demand | a heap frame, a few hundred bytes for typical locals | a platform thread — a kernel thread and its stack |
| Where it runs | a carrier — one OS thread; a `spawn`'s task on another carrier of the pool | the thread that drives the loop — one OS thread | whichever core the OS schedules it on |
| Parallel across cores? | across the pool: each carrier is a core, sized from the machine | no | yes, a thread per call |
| Blocking a call is | allowed; the call stalls this carrier — every task on it waits too, so it hangs if the call is waiting on one | **poison** — stalls every coroutine on the loop | what the thread is for; it stalls that thread alone |
| Practical ceiling | deep, bounded by the 1 MiB reservation, then a named abort | tens of thousands of live machines | bounded by the process's thread limit |
| Handle | `Future<T>` | `Future<T>` | `Thread` |
| Consume with | one verb: `await`, or `.timeout(ms)` with a deadline / `.isAlive()` (peek) | one verb: `await`, or `.timeout(ms)` with a deadline / `.isAlive()` (peek) | one verb: `.join()` / `.isAlive()` (peek) |
| Best at | keeping a blocking call in a frame of its own | interleaving thousands of waits | a hot loop or a blocking call that must not stall the carrier |

The dividing line for the two task worlds is *what holds the carrier*, not
cost and not scale. A carrier runs one task at a time, so a `spawn` is safe
exactly when no other task on that carrier has to advance before it returns.

A task that awaits another parks, and leaves its carrier to whatever else it
holds — the awaited task included. What has no way out is a call that holds
the carrier while a task on that same carrier is the thing it waits for. A
coroutine has no escape at all: it may not block *anything*, because the same
thread is hosting thousands and each one was about to be advanced.

`Thread` is the answer to the one question neither task world can answer. It
does not share the carrier, so it is not on either side of that dividing
line — see [The third backing](#the-third-backing--thread).

### Which one

| Situation | Backing |
|---|---|
| A blocking call with nothing else on the carrier waiting on it | `spawn` — stackful |
| A file read (there is no async verb for files) | `spawn` — stackful |
| A result you want to settle later, from a call that can throw | `spawn` — stackful |
| `HttpClient::getAsync` (its body is a `spawn`ed blocking exchange) | `spawn` — stackful |
| Waiting on readiness: sockets, DNS, timers | `async fn` — coroutine |
| Thousands of concurrent connections | `async fn` — coroutine |
| A core per call, rather than a share of the pool's carriers | `Thread::run(f, args…)` — a platform thread |

The two worlds **compose** in both directions — see
[Composing the two worlds](#composing-the-two-worlds).

### The third backing — `Thread`

A coroutine runs on the carrier that drives it, and a `spawn` runs on a carrier
of the pool — one of a fixed, machine-sized set. One call is bound by neither:
`Thread::run(f, args…)` creates a real platform thread, runs `f` on it, and
hands back a `Thread` handle. It is the only surface that gives a call a
thread nothing else shares. `Thread::create(f, args…)` prepares the same
thread without starting it, and the handle's `run()` starts it — for a
program that must hold the handle before the body runs. A `join()` before
`run()`, or a second `run()`, raises `IllegalStateException`. A task that
`join()`s parks until the thread is done, so its carrier keeps running the
others.

```axle
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn sumRange(lo : i32, hi : i32) : void {
    let acc : i32 = 0;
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

A `Thread` shares its handle space with `Future<T>` — both are one-word handles
into the same registry, so an `i64` handle is unambiguous — but not its
verbs. A thread is consumed by `.join()`, which waits until the body
finishes — a task parks, a plain frame blocks — and re-raises whatever it
threw. `join()` returns nothing: the body's own return value stays on the
thread and is not handed back — freed there when the body made it (a `new`
object, a built `string`, a `Shared<T>` reference), left to the caller when the
body may return a value it was passed; `.isAlive()` is the
non-consuming liveness peek. `await` on a `Thread` is **E0719**, exactly as
`.join()` on a `Future<T>` is: the wrong verb for the handle, refused at
compile time.

Two limits follow from the entry contract. The entry is a **name** —
`Thread::run(f, args…)` passes `f` and the values to call it with — never a
closure: the thread's one-word entry has nowhere to put a captured
environment (**E0001**; a call with no entry at all is **E0006**). And the handle is one-shot: a second `join()` throws
`IllegalStateException`, and dropping the handle without joining detaches the
thread — its work still happens, and only the ability to wait for it is gone.
`join()` declares that refusal (`! IllegalStateException`, as `run()` does), so
a function that joins catches it or lists it in its own `!` set — **E0005**
otherwise.

Reach for it when the work is genuinely CPU-bound for a long stretch, or must
make a blocking call that nothing else can be waiting behind. The task worlds
are the cheaper answer to every other question, and `spawn` remains what you
want for thousands of waits at once.

---

## Task world in practice

### Giving a job its own stack

```axle
fn compressFrame(index : i32) : string {
    return "jpeg:" + index;
}

fn writeFrame(encoded : string, index : i32) : void {
    println(index + ": " + encoded);
}

fn main() : i32 {
    let workers : Future<string>[4];
    for (i of 0..4) {
        workers[i] = spawn compressFrame(i);
    }

    let i : i32 = 0;
    while (i < 4) {
        let encoded : string = await workers[i];
        writeFrame(encoded, i);
        i = i + 1;
    }
    return 0;
}
```

A task is a **stack**, and that is what the shape buys: a job whose frames
are large, or whose recursion is deep, runs against its own 1 MiB reserve
instead of growing the program's stack, and a job that throws hands its
exception back through the `await`.

Each task is published to the carrier pool as it is spawned, so a peer carrier
can take it while `main` goes on spawning the next; `main` then collects the
results in order, waiting at each `await` whose task has not finished. Nothing
in `compressFrame` waits, so a task that shares a carrier with another runs to
completion before that one starts: tasks of one carrier take turns only at a
wait.

### What a spawn costs

Each `spawn` takes a stack out of the current thread's pool. The default
shape is a **1 MiB reservation** with **16 KiB committed** at the top: a
`spawn` that returns immediately costs 16 KiB of resident memory, and the
address space above it is reserved but untouched, committed by the OS on
demand as the task's frames grow down into it.

Two consequences worth knowing:

- A `spawn` is cheap next to a thread, and it is **not free**. The
  reservation is address space for as long as the task lives, and the
  committed part stays resident until the task finishes.
- The reservation is also the **ceiling**. A task's recursion that reaches
  the bottom of its 1 MiB reserve hits a guard page, and the runtime stops
  the process with a diagnostic naming the task and the reserve size —
  a real error you can read, not a write into a neighbour's memory.

The pool keeps a few idle stacks per thread and resets each to its initial
commit before handing it out again, so a tight `spawn` / `await` loop
does not pay a syscall pair per task, and a shallow task never inherits a
deep one's resident set.

### Check whether a task is still running

```axle
fn work(n : i32) : i32 {
    let acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let t : Future<i32> = spawn work(100);

    let v : i32 = await t;                 // 4950
    if (v != 4950) { return 2; }

    if (t.isAlive()) { return 3; }         // consumed → not alive
    return 0;
}
```

`.isAlive()` is a **non-consuming** peek: it does not consume the handle,
does not block, and **advances nothing** — it waits for no carrier to run the
task. It answers `true` while the task is still owed a result, and `false`
once the task has finished and once the handle has been consumed by an
`await`.

Right after a `spawn` its answer depends on whether a peer carrier has already
run the task, so it is a hint, never a synchronisation: the question it answers
well is "would an `await` return immediately?". A task a peer carrier finished
reads as finished as soon as its result has been sent back, even if the
thread asking has not run anything since. A `while (t.isAlive()) { … }`
loop that makes no wait of its own keeps its carrier busy, and a task on that
same carrier never gets the turn that would end the loop.

### Streaming from one task to another

A channel carries values between tasks, and either side may reach the queue
first: the one that finds it empty — or full, for a bounded one — waits as a
**task**, so the other stage runs and the wait ends. Two stages on one
carrier is a pipeline, not a handoff.

```axle
use std::concurrent::UnboundedChannel;

fn produce(ch : UnboundedChannel) : void ! InterruptedException {
    for (i of 0..100) { ch.send(i + 1); }
    ch.send(-1);                          // shutdown sentinel
}

fn consume(ch : UnboundedChannel) : i32 ! InterruptedException {
    let total : i32 = 0;
    let v : i32 = ch.receive();
    while (v != -1) { total = total + v; v = ch.receive(); }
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

Neither await is load-bearing. The consumer is spawned second and its first
`receive()` meets an empty queue; that wait suspends the task and hands the
carrier to the producer, so the value arrives and the wait ends. The awaits
are there to collect the results, not to make the pipeline work — swap them
and the same total comes out.

The `-1` is a protocol and not a language feature: a channel carries `i32`,
so a stream that ends has to say so with a value the payload range excludes.
That is the one thing a channel cannot carry — which is why a result of any
other type comes back through `Future<T>`.

---

## Async world in practice

### How a coroutine works

Calling an `async fn` **allocates a frame and returns immediately**. The
body starts only when `await` enters the event loop.

```axle
async fn greet(name : string) : string {
    let msg : string = "Hello, " + name;
    await Async::sleep(100);          // suspension point
    return msg + "!";
}

fn main() : i32 {
    let f : Future<string> = greet("world");   // nothing ran yet
    let s : string = await f;                  // NOW it runs
    println(s);
    return 0;
}
```

At `Async::sleep` the machine saves `msg` into its heap frame and yields.
The event loop parks until that deadline — in capped rounds, so it drives
other machines meanwhile — then resumes the machine exactly where it
left off — `msg` is still there.

The compiler splits `greet` at its one `await` into a small **state
machine**. The locals live in a heap frame that outlives every suspension;
a hidden `__state` word records where to resume:

```text
  heap frame (survives the suspension)
  ┌─────────────────────────────────────────────┐
  │  __state : 1        msg : "Hello, world"     │
  └─────────────────────────────────────────────┘
         ▲                       │
         │ resume dispatches     │ locals restored from the frame
         │ on __state            ▼
  ── state 0 ─────────────────────────────────────────────────
     msg = "Hello, " + name
     arm the 100 ms timer;  __state = 1;  yield ──► event loop
  ── event loop drives other machines meanwhile ──────────────
  ── state 1  (timer fired → scheduler resumes this machine) ──
     return msg + "!"   ──►  Done("Hello, world!")
```

A plain function keeps its locals on the call stack and unwinds when it
returns; a coroutine cannot, because it must *pause* and let the stack be
used by other machines. Moving the locals into a heap frame is what lets it
freeze and thaw — and is why a suspended coroutine costs only its frame,
not a whole thread stack.

### A thousand concurrent timers on one thread

When you `await f`, the loop drives **every** registered machine, not just
`f`. Concurrent machines make progress automatically:

```axle
async fn tick(id : i32) : i32 {
    await Async::sleep(30);          // all 1000 sleep simultaneously
    return id;
}

fn main() : i32 {
    let futures : Future<i32>[1000];
    for (i of 0..1000) {
        futures[i] = tick(i);
    }

    let sum : i32 = 0;
    for (j of 0..1000) {
        sum = sum + (await futures[j]);
    }
    return 0;                       // done in one timer period, not a thousand
}
```

When `await futures[0]` starts the loop, all 1000 machines hit
`Async::sleep` in the first few rounds. The loop parks until the timer
fires — and all 1000 complete together.

### Joining a set of futures — `await all`

Awaiting futures one by one already runs them concurrently, but you often
want the *whole set* as a single value. `await all` (sugar for
`Async::all(…)`) joins a `Future<T>[]` into one `Future<T[]>`:

```axle
async fn fetch(id : i32) : i32 {
    await Async::sleep(1);
    return id * 2;
}

fn main() : i32 {
    let futures : Future<i32>[] = [ fetch(1), fetch(2), fetch(3) ];
    let results : i32[] = await all futures;
    return results[0] + results[1] + results[2] - 12;   // 2 + 4 + 6
}
```

The results come back in **array order**, not completion order. Two
properties are worth knowing:

- The joined handle is an ordinary `Future<T[]>`. `Async::all(futures)`
  mints it without awaiting anything, so you can store it in a variable,
  pass it to another function, return it, and `await` it later — exactly
  like the handle of any `async fn`.
- If several children throw, the one with the **lowest array index** wins,
  even if another failed sooner. Every child is still driven to a terminal
  state so its resources are released; the losing outcomes are discarded.

`await all 5` or `await all` over an `i32[]` is **E0738** — the operand
must be a `Future<T>[]`. Calling `Async::all` with anything other than
that one argument is **E0739**.

### HTTP fan-in — many endpoints, one carrier

```axle
use std::net::HttpClient;

async fn check(url : string) : bool {
    try {
        let body : string = await HttpClient::getAsync(url);
        return body.length > 0;
    } catch e : IOException {
        return false;
    }
}

fn main() : i32 {
    let endpoints : string[] = [
        "https://api.service-a.com/health",
        "https://api.service-b.com/health",
        "https://api.service-c.com/health",
        "https://api.service-d.com/health",
    ];

    let checks : Future<bool>[4];
    for (i of 0..4) { checks[i] = check(endpoints[i]); }

    let healthy : i32 = 0;
    for (j of 0..4) {
        if (await checks[j]) { healthy = healthy + 1; }
    }
    println("Healthy: " + healthy + "/4");
    return 0;
}
```

What the shape buys is the handle and the frame. Each check settles on its
own `Future<bool>`, with a frame of its own, instead of four nested calls
whose failures you thread back by hand. `HttpClient::getAsync` is `spawn
blockingGet(url)` — the blocking exchange, run as a spawned task and answered
as a `Future<string>` — and each of that exchange's blocking steps parks its
task while the kernel does the work, so the four round-trips are in flight
together rather than one after the other.

The four exchanges are spawned tasks, so they are spread over the carrier pool
like any `spawn`. The kernel waits themselves run on the offload pool, which
keeps four workers and grows past them on demand — a job arrives while every
worker is busy and the pool starts another, up to a ceiling beyond which the
call queues. So the four round-trips overlap without a thread asked for one.
Putting each blocking exchange on a platform thread bounds it to no pool —
[The third backing](#the-third-backing--thread) is that surface.

**A wait that only a sibling could end is the shape to check.** A server task
waiting in `accept()` parks, so the client task on the same carrier gets its
turn and a loopback exchange across two tasks of one carrier completes. The
waits that park are the ones the runtime owns: an `await`, a channel, a lock
or `synchronized`, a semaphore, a latch, a `Thread.join`, the prelude
`sleep(ms)`, `Process.waitFor`, and the `std/net` family's `accept`,
`connect`, socket reads and writes and blocking name lookups. What the task
world cannot hand over is a wait nothing takes over — a spin loop, a poll of a
flag only a sibling can set, a blocking call into C of your own, a file read
or write: those hold the carrier, and a sibling parked behind them waits with
it.

### Files go to the task world, not the reactor

A regular file has no readiness to report — it is always "ready", and the
read blocks anyway — so there is no `File` coroutine verb. File work
belongs in the **task world**: hand each file to a `spawn`ed `Future` and
`await` the results. Each read gets a frame of its own rather than one the
caller's locals share:

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn lineCount(path : string) : i32 ! IOException, FileNotFoundException {
    let reader : BufferedReader = new BufferedReader(new FileInputStream(path));
    defer reader.close();
    let n : i32 = 0;
    let line : string = reader.readLine();
    while (!line.isEmpty()) { n = n + 1; line = reader.readLine(); }
    return n;
}

// `spawn`ing a throwing function propagates its error set to the caller,
// so `main` re-declares `! IOException, FileNotFoundException`.
fn main() : i32 ! IOException, FileNotFoundException {
    let files : string[4] = ["a.txt", "b.txt", "c.txt", "d.txt"];
    let jobs  : Future<i32>[4];
    for (i of 0..4) { jobs[i] = spawn lineCount(files[i]); }

    let total : i32 = 0;
    for (j of 0..4) { total = total + await jobs[j]; }
    return total;
}
```

**Four file reads.** Nothing in `lineCount` parks, and a read holds the
carrier it runs on while the kernel does the work: two of these tasks that
share a carrier read one after the other, and tasks spread over the pool read
side by side. `spawn` here buys a frame per file — the loop's own locals do
not have to survive a read — and a result per file at the awaits.

The async world (`async fn` / reactor) is for sockets, DNS and HTTP, where
the reactor has an fd to watch — see [Async I/O](./async-io.md).

### DNS + async connect

```axle
use std::dns::dnsResolveAsync;
use std::net::Socket;

async fn connectTo(host : string, port : i32) : Socket
    ! IOException
{
    let ip   : string = await dnsResolveAsync(host);
    let sock : Socket = new Socket(ip, port);
    await sock.connectAsync();
    return sock;
}

fn main() : i32 ! IOException {
    let sock : Socket = await connectTo("db.internal", 5432);
    await sock.writeAsync("SELECT 1");
    let reply : string = await sock.readAsync(256);
    sock.close();
    return 0;
}
```

DNS lookup, TCP handshake, write and read each suspend the coroutine and
let the event loop do other work. No thread is blocked.

### Timeouts

`.timeout(ms)` is `await` with a deadline, on either backing. If the handle
resolves in time you get its value; if the deadline hits, `TimeoutException`
is thrown and the handle is spent. What happens to the work differs with the
backing: a coroutine is cancelled, while a `spawn`ed task is never stopped —
the caller stops waiting, the task runs on to its end, and its value is
dropped. A `Thread` has no `.timeout`.

```axle
fn slowSum(n : i32) : i32 {
    let acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let f : Future<i32> = spawn slowSum(100000000);
    try {
        return f.timeout(50);              // the value, if it lands in 50 ms
    } catch e : TimeoutException {
        return -1;                         // the task runs on; nobody waits
    }
}
```

A request that carries its own deadline needs no `Future` to bound it:

```axle
use std::net::HttpClient;

fn fetchWithFallback(url : string) : string {
    try {
        // A request carries its own deadline, so nothing here waits on a
        // `Future` to bound it: `timeoutMillis` belongs to this request and
        // the verb closes it.
        return HttpClient::request(url)
            .timeoutMillis(2000)
            .get()
            .body();
    } catch e : IOException {
        return "";
    }
}
```

### Catching errors across an `await`

A bare `try`/`catch` around an `await` works exactly like around a regular
call:

```axle
use std::net::HttpClient;

async fn fetchSafe(url : string) : string {
    try {
        return await HttpClient::getAsync(url);   // the await suspends
    } catch e : IOException {       // getAsync declares `! IOException`
        return "";
    }
}
```

### Where a task's exception is checked

A spawned function or an `async fn` raises where its handle is consumed —
at the `await`, the `.timeout(ms)` or the `await all` — not where it was
launched. The compiler checks the exception there (**E0005**): a `try`
around the `await` alone covers it, and a `try` around the `spawn` covers
nothing the task raises.

```axle
use std::lang::IllegalStateException;

fn boom(v : i32) : i32 ! IllegalStateException {
    if (v > 0) { throw IllegalStateException("from the task"); }
    return v;
}

fn main() : i32 {
    let f : Future<i32> = spawn boom(1);    // nothing to catch here
    try {
        return await f;                     // the task's throw surfaces here
    } catch e : IllegalStateException {
        return 0;
    }
}
```

A handle that leaves the function — returned, passed to another function,
stored in a field — is consumed out of the function's sight, so it is the
function's own `!` set that must declare what the handle may raise:

```axle
use std::lang::IllegalStateException;

fn boom(v : i32) : i32 ! IllegalStateException {
    if (v > 0) { throw IllegalStateException("from the task"); }
    return v;
}

fn launch() : Future<i32> ! IllegalStateException {
    return spawn boom(1);                   // the caller's `await` raises it
}

fn main() : i32 ! IllegalStateException {
    return await launch();
}
```

The standard library's `…Async` functions follow the same rule: their `!`
set names what the returned handle may raise.

### Composing the two worlds

An `async fn` can `spawn` a `Future` and `await` it across a suspension.
The machine yields at the await while the task's own stack carries its work
to the end:

```axle
use std::net::HttpClient;

fn lz4Compress(data : string) : string {
    return "lz4:" + data.length;
}

fn compress(data : string) : string {
    return lz4Compress(data);        // runs as a spawned task
}

async fn processRequest(raw : string) : string ! IOException {
    let extra : string = await HttpClient::getAsync("https://config/schema");
    let worker : Future<string> = spawn compress(raw + extra);
    return await worker;             // suspends — loop keeps running
}
```

The other direction works too: `spawn` an `async fn` and the spawned task
drives that coroutine. The tasks are spread over the carrier pool like any
other `spawn`, and each one parks while its coroutine waits:

```axle
async fn crunch(n : i32) : i32 {
    await Async::sleep(0);
    return n * n;
}

fn main() : i32 {
    let jobs : Future<i32>[4];
    for (i of 0..4) {
        jobs[i] = spawn crunch(i);   // 4 tasks, 4 independent loops
    }
    let total : i32 = 0;
    for (j of 0..4) {
        total = total + await jobs[j];
    }
    return total - 14;               // 0 + 1 + 4 + 9
}
```

A loop's tasks are private to the loop that minted them, so do not hand a
`Future<T>` handle *itself* to another task — the compiler
rejects the static cases as a non-portable handle payload (**E0729**).

---

## Restrictions

These all concern the body of an `async fn`. A plain `fn` (including
`main`) may `await` / `.timeout()` freely, anywhere — those calls park the
task, or drive the event loop inline from a plain frame. That is why a `for` loop over an array of
tasks is the normal fan-in shape, and why an accept loop that must repeat
lives in a plain `fn`.

| Error | Construct (inside an `async fn` body) | Workaround |
|---|---|---|
| E0721 | `await` or `.timeout(ms)` inside a loop | Make the loop body a recursive `async fn` |
| E0722 | `await` or `.timeout(ms)` inside `defer` / `try`-`finally` / `synchronized` | Restructure; bare `try`/`catch` is fine |
| E0723 | `async fn main` | `main` is the event-loop driver — it can't itself be a coroutine |
| E0725 | Arena allocation inside `async fn` | Use heap allocation (`new`) instead |
| E0726 | `async fn` with no suspension point | Add an `await`, or drop `async` |
| E0767 | A call to a plain function whose frame parks — it awaits, enters `synchronized`, or makes a parking wait such as `sleep(ms)`, a channel `receive()` or a `lock()` — directly or through the functions it calls; a `synchronized` block in the body itself; or **any call through a function value** — a lambda or a named function held in a variable, capturing or not — since the value names no body the compiler can check | `spawn` the call and `await` the handle: the spawned task parks on its own stack. For a function value, call the function by name, or `spawn` a plain function that makes the call |

The recursive shape an accept loop needs is worth spelling out: each open
level keeps its coroutine frame alive until its callee resolves, so a
recursion with no base case holds one live frame per connection it has
served, for the lifetime of the process. Bound it.

These apply anywhere, not only inside an `async fn`:

| Error | Construct | Workaround |
|---|---|---|
| E0719 | The wrong consumption verb for the handle | A `Future<T>` is consumed with `await`; a `Thread` with `.join()`. The other verb is rejected at compile time |
| E0728 | `await` of something that is not a `Future<T>` | Drop the `await` — `.timeout(ms)` already resolves the handle |
| E0510 | A second consumption of the same `Future<T>` on every path reaching it — a second `await f` or `f.timeout(ms)`, through a copy (`let g = f;`), of the same constant element `fs[0]`, a second `await all fs` (or any element after it), or after passing `f` to a function that awaits it on every return | A handle is one-shot; `await f`, `f.timeout(ms)` and `await all fs` drain it. A second consumption on some paths only, or of a handle reached through a field or a collection, raises `IllegalStateException` at run time instead |
| E0734 | A capturing closure passed to `spawn` — directly, or in a field of an object or struct handed to it — or held live across an `await` | Pass the captured values as parameters instead. A named function or a lambda capturing nothing carries no environment and is not refused |
| E0729 | `spawn` / `await` / `t.timeout(ms)` of a function whose result can't cross the handle, or a `Future<T>` handed to `spawn` / `Thread::run` — as an argument, or inside an object (a `Shared<T>` field) passed to it | Return a *portable* result (scalar, string, any pointer, tuple or array, class instance / `Shared<T>`, stdlib handle); box anything else behind `new`. Await a handle in the task that launched it and pass the value |
| E0738 | `Async::all(x)` / `await all x` where `x` is not a `Future<T>[]` | Pass an array of `Future<T>` |
| E0739 | `Async::all` with more or fewer than one argument | `Async::all(futures)` takes exactly the array |

`spawn` of an `async fn` is **allowed** — the spawned task runs the
coroutine on its own event loop.

A result handed back through a handle — `spawn` and `await` — travels across
the task or coroutine boundary through one uniform handle, so it must be a
**portable** value. A `Thread::run` entry's result is not handed back at all,
so it is not checked — unless the entry is an `async fn`, whose result still
crosses the coroutine's own handle on the thread. Integer and float scalars, `bool` / `char`,
strings, every pointer (heap, borrow, arena, raw), struct / tuple /
fixed-array values, class instances and
`Shared<T>` references, and stdlib handles all round-trip cleanly. A few
shapes can't ride the handle — a SIMD vector, a function value, a `Range`, a
nullable wrapper, or a nested `Future<T>`. If a return type is one of
those, the compiler reports **E0729** at the launch or consumption site; wrap
the value in a struct or a small class and return that instead — a struct
value and a `new`-allocated instance both ride the handle:

```axle
struct Report {
    rows  : i32;
    bytes : i64;
}

fn analyse(path : string) : Report {
    let r : Report = Report { rows: path.length, bytes: path.length as i64 };
    return r;
}

fn main() : i32 {
    let job : Future<Report> = spawn analyse("/var/log/app.log");
    let report : Report = await job;
    return report.rows;
}
```

### Sharing state with a task

A spawned task can see the memory its spawner sees — one process, one address
space — and the other carrier touches that memory at the same instant the
spawning frame does. What may cross into the task is a **portable** value, and
the tier that survives a `spawn` site on purpose is `Shared<T>`. A `Shared<T>`
handed to a `spawn` is what makes its class cross-boundary traffic, so the
compiler counts it with atomic operations; a refcount that never reaches a
spawn site stays a plain non-atomic count. Atomicity covers the *handle*, not
the payload: the refcount is exact, the object behind it is not.

Two tasks of one carrier cannot interleave a section that makes no wait,
because a task yields to a sibling of its own carrier only at an `await` or a
wait the runtime owns (a channel, a lock, a latch, `sleep`, a blocking socket
call…). A task on another carrier is a different thread and waits for no
yield: what the spawning frame and the task it spawned both touch needs an
atomic or a lock. See
[Concurrency primitives](./concurrency-primitives.md#when-you-actually-need-a-lock)
for the case where a lock is load-bearing.

---

## Under the hood

### Task world

`spawn fn(args)` emits a private **thunk** — an
`extern "C" fn(*mut u8) -> i64` that unpacks the argument block,
calls the target, frees the block, and widens the result to `i64`.
Blocks come from a per-thread recycling pool only while the process
has spawned no thread at all — the pool is keyed by the freeing
thread, so it stays coherent only when the freeing thread is the
allocating one, which is the single-threaded case (an event-loop
thread minting and releasing coroutine frames of one shape). The first
`spawn` boots the carrier pool, so from then on blocks are freed directly
through the global allocator, and a tight `spawn` / `await` loop pays one
allocator call per spawn. The `i64` is narrowed back at the `await`
(truncated, bitcast, or pointer-cast as needed).

### Async world

An `async fn` is rewritten into a flat state machine before codegen. Its
locals move into a heap frame (word 0 is `__state`); each suspension point
becomes a numbered state; the resume function dispatches on `__state` and
returns `0` ("still running") or the widened result ("done"). Each OS
thread that drives coroutines keeps its own task registry and its own
reactor, so two loops never take a lock on each other's behalf. Exceptions
thrown inside a coroutine are captured (class + message) in a `Done` entry
and re-thrown on the consuming thread at the `await`, so a `try`/`catch`
around the `await` intercepts them naturally. When the coroutine finishes
(by any path), the runtime frees any `string` fields in the frame before
releasing it — no leaks from strings built inside an `async fn`.

The calls the async world does not answer on its own are the ones with no
readiness to wait for: a name lookup blocks for as long as a resolver takes,
and there is no fd to watch. Those run on an **offload worker pool** — four
workers kept for good, growing on demand up to a ceiling, with a worker beyond
those four retiring once it stays idle — and the loop wakes the coroutine when the job publishes its result. A hostname
`connectAsync` takes that path; an IP literal does not, because connecting
to a literal never reaches the resolver. A socket write that would block
does not: it waits on the reactor like a read. The pool is the escape hatch
for the calls the reactor has no descriptor for.

That pool is one of the places the runtime starts OS threads without a thread
asked for by name: the carrier pool a `spawn` runs on is another, and
`Thread::run` starts the one the program did ask for.

What reaches the pool is a submitted job. The stdlib's own awaits submit one,
and so do the blocking socket verbs of `std/net`: a synchronous `accept`,
`connect`, read or write parks its task and hands the syscall over, so a call
in your own Axle code that goes through `Socket` or `ServerSocket` reaches it
too, and so does `Process.waitFor`. The prelude `sleep(ms)` parks its task on
a timer instead. What does not is a blocking call no stdlib verb stands behind
— a file read or write, a call into C of your own: those hold the carrier they
were made on, and
`Thread::run` is the surface that puts one on a thread of its own instead, at
the price of a platform thread rather than a pool slot.

---

## Limitations

The boundaries below are properties of the model, not gaps waiting to be
filled. Each one is something to design around rather than something the
compiler will grow out of.

| Limit | Why it holds |
|---|---|
| A `Future<T>` handle does not leave the task, thread or loop that minted it — a nested `Future<T>` is not a portable payload (**E0729**) | the handle is a key into a per-thread table, and the key does not migrate |
| A handle is consumed once: a second `await f` or `f.timeout(ms)` is **E0510** | `await` and `.timeout(ms)` both drain the handle, so a second read has nothing left |
| A value crossing a handle must be portable — a SIMD vector, a function value, a `Range`, a nullable wrapper and a nested `Future<T>` are not | one uniform handle carries the result across the boundary |
| `.timeout(ms)` on a `spawn`ed task stops the wait, not the task | a task is never cancelled: it runs to its end and its value is dropped |
| A `Thread` has no `.timeout(ms)` | it is consumed by `.join()` alone |
| An `async fn` may not allocate in the arena (**E0725**) | its frame outlives the arena scope the allocation would have been bounded by |
| There is no async verb for regular files | a file has no readiness to report; use the task world |
| A task's recursion is bounded by its 1 MiB reservation | the reserve is the ceiling, and reaching the guard page stops the process with a diagnostic |
| The offload pool is bounded, at 256 workers | past its ceiling a blocking call queues behind the ones in flight rather than starting another worker — and a blocking socket wait holds its worker for as long as it waits, so a server keeping more idle connections than that through blocking reads stalls; an `…Async` read holds none |

The error codes an `async fn` body raises for `await` placement, and the
workarounds for each, are in [Restrictions](#restrictions).

## See also

- [Concurrency primitives](./concurrency-primitives.md) — locks, channels, atomics, and when you need them
- [Async I/O](./async-io.md) — sockets, DNS and HTTP in depth
- [`Shared<T>`](../memory/shared.md) — the tier that may cross a `spawn` site
- [`std/concurrent` reference](../stdlib/reference/concurrent.md)
