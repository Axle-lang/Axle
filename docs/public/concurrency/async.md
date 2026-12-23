---
title: "The async world — a state machine the loop drives"
description: "An `async fn` becomes a coroutine the cooperative event loop drives, so thousands of waits share one thread. How a coroutine works, a thousand timers on one thread, `Async::all`, HTTP fan-in, DNS, timeouts, and where an exception surfaces."
tags: ["concurrency", "async", "futures", "await", "reactor"]
---

# The async world: a state machine the loop drives

An `async fn` is a coroutine. The compiler splits its body at each `await`
into a small state machine. The cooperative event loop of the awaiting
thread drives that machine, so thousands of pending waits share one OS
thread.

## How a coroutine works

Calling an `async fn` **starts its work**. The body runs in the caller, up to
the first `await` that has to wait, and the call then returns the handle. A body
that never waits has finished by then, and its handle is already resolved. The
rest of a body that did wait runs when the thread next enters the event loop.

This is where it differs from `spawn`. Both hand back the same `Future<T>`,
but the two behave differently:

| | `async fn` (coroutine) | `spawn f()` (task) |
|---|---|---|
| Starts running | at the call, in the caller, up to its first wait | at once, on a carrier |
| If the thread never enters the loop | stops at its first wait | runs to its end anyway |
| Frame | heap frame, moved by the state machine | its own stack, or a heap frame when [the body can do without](./tasks.md#a-body-that-only-waits-needs-no-stack) |
| Cancelled by `.timeout(ms)` | yes, unless it holds a lock: then it runs on to its `unlock` | no: the caller stops waiting |

```axle
async fn greet(name : string) : string {
    let msg : string = "Hello, " + name;
    await Async::sleep(100);          // suspension point
    return msg + "!";
}

fn main() : i32 {
    let f : Future<string> = greet("world");   // ran up to the sleep, then returned
    let s : string = await f;                  // the loop drives it to the end
    println(s);
    return 0;
}
```

At `Async::sleep` the machine saves `msg` into its heap frame and yields.

The
event loop then parks until that deadline. It parks in capped rounds, so it
keeps driving other machines in the meantime.

When the deadline passes, the
machine resumes exactly where it stopped, and `msg` is still there.

The compiler splits `greet` at its one `await` into a state machine. The
locals live in a heap frame that outlives every suspension. A hidden state
word records where to resume:

```text
  heap frame (survives the suspension)
  ┌──────────────────────────────────────────────┐
  │  __state : 1        msg : "Hello, world"     │
  └──────────────────────────────────────────────┘
         ▲                       │
         │ resume dispatches     │ locals restored from the frame
         │ on __state            ▼
  ── state 0 ───────────────────────────────────────────────────
     msg = "Hello, " + name
     arm the 100 ms timer;  __state = 1;  yield ──► event loop
  ── event loop drives other machines meanwhile ───────────────
  ── state 1  (timer fired, scheduler resumes this machine) ──
     return msg + "!"   ──►  Done("Hello, world!")
```

A plain function keeps its locals on the call stack and unwinds when it
returns. A coroutine cannot do that, because it must pause and let the stack
be used by other machines. Moving the locals into a heap frame is what lets
it freeze and thaw. It is also why a suspended coroutine costs only its
frame, not a whole thread stack.

## A thousand concurrent timers on one thread

When you `await f`, the loop drives **every** registered machine, not only
`f`. Concurrent machines make progress together:

```axle
async fn tick(id : i32) : i32 {
    await Async::sleep(30);          // all 1000 sleep at once
    return id;
}

fn main() : i32 {
    var futures : Future<i32>[1000];
    for (i of 0..1000) {
        futures[i] = tick(i);
    }

    var sum : i32 = 0;
    for (j of 0..1000) {
        sum = sum + (await futures[j]);
    }
    return 0;                        // done in one timer period, not a thousand
}
```

When `await futures[0]` starts the loop, all 1000 machines reach
`Async::sleep` within the first few rounds. The loop parks until the timer
fires, and all 1000 complete together.

## Joining a set of futures: `Async::all`

Awaiting futures one by one already runs them concurrently. Often, though,
you want the whole set as a single value. `Async::all(futures)` joins a
`Future<T>[]` into one `Future<T[]>`:

```axle
async fn fetch(id : i32) : i32 {
    await Async::sleep(1);
    return id * 2;
}

fn main() : i32 {
    let futures : Future<i32>[] = [ fetch(1), fetch(2), fetch(3) ];
    let results : i32[] = await Async::all(futures);
    return results[0] + results[1] + results[2] - 12;   // 2 + 4 + 6
}
```

The results come back in **array order**, not completion order. Two
properties matter:

- The joined handle is an ordinary `Future<T[]>`. `Async::all(futures)` mints
  it without awaiting anything. You can store it, pass it to another function,
  return it, and `await` it later, exactly like the handle of any `async fn`.
- If several children throw, the one with the **lowest array index** wins,
  even when another failed sooner. Every child is still driven to a terminal
  state so its resources are released. The losing outcomes are discarded.

`Async::all` over an operand that is not a `Future<T>[]` (for example an
`i32[]`) is **E0738**. Calling `Async::all` with anything other than that
single argument is **E0739**.

## HTTP fan-in: many endpoints, one carrier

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

    var checks : Future<bool>[4];
    for (i of 0..4) { checks[i] = check(endpoints[i]); }

    var healthy : i32 = 0;
    for (j of 0..4) {
        if (await checks[j]) { healthy = healthy + 1; }
    }
    println("Healthy: " + healthy + "/4");
    return 0;
}
```

What this shape buys is the handle and the frame. Each check settles on its
own `Future<bool>`, with a frame of its own. You do not thread four nested
calls and their failures back by hand.

`HttpClient::getAsync` is
`spawn blockingGet(url)`: the blocking exchange, run as a spawned task and
answered as a `Future<string>`. Each of that exchange's blocking steps parks
its task while the kernel does the work, so the four round-trips are in
flight together.

The four exchanges are spawned tasks, so the carrier pool spreads them like
any other `spawn`. The kernel waits run on the offload pool.

That pool keeps
four workers and grows past them on demand: when a job arrives while every
worker is busy, it starts another, up to a ceiling beyond which calls queue.
The four round-trips therefore overlap.

For a platform thread per exchange,
see [The third backing](./tasks-and-async.md#the-third-backing--thread).

**A wait that only a sibling could end is the shape to check.** A task that
parks (in `accept()`, on a channel, on an `await`) gives its carrier back, so
the other tasks on that carrier can run. A task that holds its carrier does
not.

Holding waits are spin loops, polls of a flag that only a sibling can
set, blocking calls into C that you wrote, and file reads or writes. A
sibling queued behind one of them waits with it.

## Files go to the task world, not the reactor

A regular file has no readiness to report. It is always "ready", and the read
blocks anyway. There is therefore no `File` coroutine verb. File work belongs
in the **task world**: hand each file to a `spawn`ed `Future` and `await` the
results. Each read then gets a frame of its own, not one the caller's locals
share.

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn lineCount(path : string) : i32 ! IOException, FileNotFoundException {
    let reader : BufferedReader = new BufferedReader(new FileInputStream(path));
    defer reader.close();
    var n : i32 = 0;
    while (reader.hasMoreLines()) {
        reader.readLine();
        n = n + 1;
    }
    return n;
}

// `spawn`ing a throwing function propagates its error set to the caller,
// so `main` re-declares `! IOException, FileNotFoundException`.
fn main() : i32 ! IOException, FileNotFoundException {
    let files : string[4] = ["a.txt", "b.txt", "c.txt", "d.txt"];
    var jobs : Future<i32>[4];
    for (i of 0..4) { jobs[i] = spawn lineCount(files[i]); }

    var total : i32 = 0;
    for (j of 0..4) { total = total + await jobs[j]; }
    return total;
}
```

> **Note**: `readLine()` answers `""` at end of file, and also for a blank
> line. Loop on `hasMoreLines()`, as above. A loop on `!line.isEmpty()` would
> stop at the first blank line.

**Four file reads.** Nothing in `lineCount` parks. A read holds the carrier it
runs on while the kernel does the work. Two of these tasks that share a
carrier therefore read one after the other, and tasks spread over the pool
read side by side. `spawn` here buys a frame per file, so the loop's own
locals do not have to survive a read. Each result is delivered at its await.

The async world (`async fn` with the reactor) is for sockets, DNS and HTTP,
where the reactor has an fd to watch. See [Async I/O](./async-io.md).

## DNS and async connect

```axle
use std::dns::dnsResolveAsync;
use std::net::Socket;

async fn connectTo(host : string, port : i32) : Socket ! IOException {
    let ip   : string = await dnsResolveAsync(host);
    let sock : Socket = new Socket(ip, port);
    await sock.connectAsync();
    return sock;
}

fn main() : i32 ! IOException, IllegalArgumentException {
    let sock : Socket = await connectTo("db.internal", 5432);
    await sock.writeAsync("SELECT 1");
    let reply : string = await sock.readAsync(256);
    sock.close();
    return 0;
}
```

The DNS lookup, the TCP handshake, the write and the read each suspend the
coroutine and let the event loop do other work. No thread is blocked.

## Timeouts

`await h.timeout(ms)` is `await` with a deadline, on either backing: `.timeout(ms)`
bounds the wait and `await` is the word that waits. Written without `await`,
it is refused (**E0728**). If the handle resolves in time, you get its value. If the deadline passes, `TimeoutException`
is thrown and the handle is spent. The work itself differs by backing: a
coroutine is cancelled, while a `spawn`ed task is never stopped. The caller
stops waiting, the task runs to its end, and its value is dropped. A coroutine
that holds a lock — taken with `tryLock` and kept across an `await` — is
treated like a task: cancelling it would leave the lock held forever, so it runs
on to its `unlock` and its value is dropped.

```axle
fn slowSum(n : i32) : i32 {
    var acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let f : Future<i32> = spawn slowSum(100000000);
    try {
        return await f.timeout(50);        // the value, if it lands in 50 ms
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
        // The request carries its own deadline. `timeoutMillis` belongs to
        // this request, and the verb closes it.
        return HttpClient::request(url)
            .timeoutMillis(2000)
            .get()
            .body();
    } catch e : IOException {
        return "";
    }
}
```

## Catching errors across an `await`

A `try` / `catch` around an `await` works exactly like one around a regular
call:

```axle
use std::net::HttpClient;

async fn fetchSafe(url : string) : string {
    try {
        return await HttpClient::getAsync(url);   // the await suspends
    } catch e : IOException {                     // getAsync declares `! IOException`
        return "";
    }
}
```

## Where a task's exception is checked

A spawned function or an `async fn` raises where its handle is consumed: at
the `await`, at `.timeout(ms)`, or in `Async::all`. It does not raise where it
was launched. The compiler checks the exception at the consuming site, and an
unhandled one is **E0005**. A `try` around the `await` alone covers the
task's throw. A `try` around the `spawn` covers nothing the task raises.

```axle
use std::lang::IllegalStateException;

fn boom(v : i32) : i32 ! IllegalStateException {
    if (v > 0) {
        throw IllegalStateException("from the task");
    }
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

A handle that dies without being consumed loses the exception. `spawn boom(1);`
as a statement, or a `let` the function never reads on some path, abandons the
task, and the runtime discards whatever it raised. The compiler refuses it with
**E0005** whenever the task's function declares an exception, whatever the
caller catches or declares. A task whose function declares nothing is free to
run unattended, so a background job that cannot throw needs no ceremony. A job
that can throw catches inside its body, or its handle is awaited.

A handle that leaves the function (returned, passed to another function,
stored in a field) is consumed out of the function's sight. The function's own
`!` set must therefore declare what the handle may raise:

```axle
use std::lang::IllegalStateException;

fn boom(v : i32) : i32 ! IllegalStateException {
    if (v > 0) {
        throw IllegalStateException("from the task");
    }
    return v;
}

fn launch() : Future<i32> ! IllegalStateException {
    return spawn boom(1);                   // the caller's `await` raises it
}

fn main() : i32 ! IllegalStateException {
    return await launch();
}
```

The standard library's `...Async` functions follow the same rule. Their `!`
set names what the returned handle may raise.

## Composing the two worlds

An `async fn` can `spawn` a `Future` and `await` it across a suspension. The
machine yields at the await, while the task's own stack carries its work to
the end:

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
    return await worker;             // suspends; the loop keeps running
}
```

The other direction works too. You can `spawn` an `async fn`. The spawned task
then drives that coroutine on its own carrier's loop and hands the result back
through the `Future<T>`. The tasks are spread over the carrier pool like any
other `spawn`:

```axle
async fn crunch(n : i32) : i32 {
    await Async::sleep(0);
    return n * n;
}

fn main() : i32 {
    var jobs : Future<i32>[4];
    for (i of 0..4) {
        jobs[i] = spawn crunch(i);   // 4 tasks, 4 independent loops
    }
    var total : i32 = 0;
    for (j of 0..4) {
        total = total + await jobs[j];
    }
    return total - 14;               // 0 + 1 + 4 + 9
}
```

A loop's tasks are private to the loop that minted them. Do not hand a
`Future<T>` handle *itself* to another task. The compiler rejects the static
cases as a non-portable handle payload (**E0729**).

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| `.timeout(ms)` on a `Thread` | Not provided | A `Thread` returns no value and has no deadline. Bound the work through a channel or a `Future` |
| Cancelling a spawned task from outside | Not provided | A task is never stopped. `.timeout(ms)` only stops the wait. Make the task itself finish on a deadline |
| Handing a `Future<T>` handle itself to another task | Refused (**E0729**) | Spawn a function that creates the future inside the task, or pass a value instead of the handle |
| Awaiting the same handle twice | Refused (**E0510**) | Each handle is one-shot. Await it once and keep the value |
| `Async::all` over a non-future array | Refused (**E0738**) | The operand must be a `Future<T>[]` |

## See also

- [Tasks and async](./tasks-and-async.md): the model behind the three backings, and how to pick one
- [The task world](./tasks.md): the stackful backing, for a call that blocks
- [Async I/O](./async-io.md): sockets, DNS and HTTP in depth
- [Concurrency primitives](./concurrency-primitives.md): locks, channels, atomics, and when you need them
