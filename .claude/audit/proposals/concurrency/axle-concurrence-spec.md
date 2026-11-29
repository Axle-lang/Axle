# Axle — Concurrency: complete specification

> Last review: 2026-11-29

> **Status: partly built, under other names, and different from this spec on three points.** Stackful tasks (carrier pool) and the single verb `await` exist; the handle is called `Future<T>` (not `Task<T>`), `async fn` remains, and the timeout is written `f.timeout(ms)` (not `.within`); the join of futures exists as `await all` / `Async::all` (a `Future<T[]>`). The register [`../../decisions/README.md`](../../decisions/README.md) says the code is authoritative on these three choices. `Thread` lives in `std/concurrent`, not in `std::sys`.
>
> **Not built**: generic `Chan<T>` / `Sender<T>` closed by sender counting (the channel carries only `i32`, `concurrent.axle`), `TaskGroup`, `Task::any`, cooperative cancellation observed at suspension points (§10 R3), the supervisor of case C (§15.4).
>
> Sections §1 to §13 are **settled decisions** for what is not built; §18 is what remains to be decided.

Reference document. It replaces everything that came before it on the subject.
Audience: the compiler and runtime implementation, the writing of the documentation, and code review.

**Single guiding principle:**

> One way to do a thing. When there are two, one of the two is an implementation detail that leaked into the public surface.

---

# Table of contents

1. [Settled decisions](#1-settled-decisions)
2. [The execution model](#2-the-execution-model)
3. [Vocabulary](#3-vocabulary)
4. [`spawn`](#4-spawn)
5. [`Task<T>`](#5-taskt)
6. [`TaskGroup`](#6-taskgroup)
7. [`Chan<T>` and `Sender<T>`](#7-chant-and-sendert)
8. [Synchronisation](#8-synchronisation)
9. [Raw OS threads](#9-raw-os-threads)
10. [The four rules](#10-the-four-rules)
11. [Error codes](#11-error-codes)
12. [Recipes](#12-recipes)
13. [Anti-patterns](#13-anti-patterns)
14. [Migration from 0.13.2](#14-migration-from-0132)
15. [Implementation notes](#15-implementation-notes)
16. [Language dependencies](#16-language-dependencies)
17. [Checklist](#17-checklist)
18. [Open questions](#18-open-questions)

---

# 1. Settled decisions

| Subject | Decision |
|---|---|
| Model | **Stackful tasks**. 4 KB initially, extensible. |
| Launch verb | **`spawn`** — kept, meaning widened. Not `go`, not `start`. |
| Handle type | **`Task<T>`** — the only one. `Future<T>` removed. |
| Consumption verb | **`await`** — the only one. `.join()` removed. |
| Function colour | **None.** `async fn` removed. The "may suspend" effect is inferred. |
| Timeout | **`.within(ms)`** — the only one. Returns a `Task<T>`, does not wait. |
| Ownership | A `Task<T>` is a **resource**: E0511 applies. No implicit join. |
| Groups | **`TaskGroup`**, `Closeable`, `await group`. |
| Channels | **`Chan<T>` / `Sender<T>`**, generic. Closed by **counting senders**. |
| Multiplexing | **No `select`.** `Task::any([a.recv(), b.recv()])`, guaranteed by the runtime. |
| Locks | **`synchronized (a, b)`** kept. The keyless form **removed**. |
| Cancellation | **Cooperative**, observed at suspension points. |
| OS threads | **`std::sys::Thread`** — library API, explicit, rare. No syntactic alias. |
| Keywords gained | **Zero.** |

**Accepted break:** `spawn f(x)` used to guarantee a dedicated OS thread; it now guarantees that a task which blocks freezes nobody. Existing code keeps working; what changes is the cost, not the observable behaviour. To be written in the release notes.

---

# 2. The execution model

## 2.1 Diagram

```
  TASKS (thousands; 4 KB of stack each)
  T1  T2  T3  T4  T5 … T5000
   │   │   │   │   │
   └───┴───┬───┴───┘
           │  run queue
   ┌───────┴────────┐
   │  SCHEDULER     │
   └──┬──┬──┬──┬────┘
      │  │  │  │        CARRIERS (OS threads; ~N cores;
     P1 P2 P3 P4 …       created at start-up, never per task)
      │  │  │  │
  ────┴──┴──┴──┴────    physical cores
```

A task is queued; a carrier takes it, runs it until suspension or end, then takes another.

**The number of OS threads does not depend on the number of tasks.**

## 2.2 The three cases, and why they suffice

**Case A — the task waits for the kernel.**
`sock.read(1024)` calls a non-blocking `read()`, receives `EWOULDBLOCK`, registers the fd with the reactor (epoll / kqueue / IOCP), saves the stack pointer, and gives the carrier back in about 2 µs. When the kernel signals the fd, the scheduler puts the task back in the queue and a carrier resumes it at the next instruction.

→ This is what the former "async world" did. Same reactor, same cost, same scaling.

**Case B — the task computes.**
`scanHtml(body)` never suspends and holds its carrier for 40 ms. The other carriers do other things. Four scans launched together occupy four cores.

→ This is what the former "thread world" did. Real parallelism, without `pthread_create`.

**Case C — the task blocks in opaque FFI.**
`getaddrinfo()` goes into libc and returns nothing for 200 ms. The carrier is really lost. A **supervisor** detects that a carrier has not returned control since the threshold (§15.4) while it is inside an external call, and manufactures a replacement carrier. The task gets its own carrier back when the call returns; the surplus carrier is recycled.

→ **Case C is the only reason for the former schism.** A stackless coroutine has no stack to keep, so it cannot be taken off its carrier in the middle of a call; so blocking was forbidden; so a second world was needed where it was allowed; so a second type, a second verb, a second timeout API. With a stack, case C is handled by the runtime and the schism disappears.

## 2.3 Suspension points

Exhaustive list. Any other operation does not suspend.

| Operation | Suspends |
|---|---|
| `await t` | yes |
| `ch.recv()` on an empty channel | yes |
| `s.send(v)` on a full channel | yes |
| `for (x of ch)` while waiting | yes |
| `Clock::sleep(ms)` | yes |
| any runtime I/O (socket, file, DNS, HTTP) | yes |
| `synchronized (x)` waiting for the lock | yes |
| `sem.acquire()`, `latch.wait()` | yes |
| `th.join()` on an OS `Thread` | yes |
| `ch.tryRecv()`, `s.trySend()`, `sem.tryAcquire()` | no |
| `t.isDone()`, `t.cancel()` (the request) | no |
| an `extern "C"` call | no (case C) |

## 2.4 What the developer must know

Nothing from §2.1 to §2.2. They write sequential code; an I/O is a call that may take time. They do not choose the carrier, do not count threads, do not know whether their task is on the loop or on a core.

They need to know it only in four cases, all covered by the rules of §10 and checked at compile time or documented.

---

# 3. Vocabulary

Three words. Each designates exactly one thing.

| Word | Definition |
|---|---|
| **Task** (`Task<T>`) | The unit of work. One stack, schedulable. It is `spawn`ed, it is `await`ed. |
| **Suspension** | An event: the task gives its carrier back and will be put back in the queue when its condition is ready. |
| **Carrier** | An OS thread that runs tasks. There are ~N cores, created at start-up. |

**Words banned from the documentation and from error messages:**

- *coroutine* — designated the lowering artefact (state machine, heap frame, `__state`), which no longer exists. Say "task".
- *future* — replaced by task.
- *the async world* / *the thread world* — there is only one now.
- *async fn* — no longer exists.
- *coloured* / *colouring* — the effect is inferred, never written.

**A "generator"** — a function that yields several values over time — is not a task. Axle has none; the pattern is written with a task and a channel (§12.3). If a `yield` is added one day, it desugars to exactly that, not to a fourth concept.

---
# 4. `spawn`

## 4.1 Form

```axle
spawn <call>        // expression; yields Task<T> where T is the return of the call
```

The operand must be a **function call**. `spawn x`, `spawn f`, `spawn (a+b)` are syntax errors.

```axle
let t : Task<string> = spawn http::get(url);
let u : Task<void>   = spawn logRotate(path);
```

## 4.2 Semantics

- The call **starts immediately**. There is no lazy task.
- The arguments are evaluated **in the calling task**, before the launch.
- The result is a `Task<T>`, which is a **resource** (§10, R1).
- The error set of the target function (`! IOException`) is carried by the task and raised at the `await`, not at the `spawn`.

## 4.3 What `spawn` does not do

- **It does not create an OS thread.** Ten thousand `spawn`s run on ~N carriers.
- It guarantees no placement. "On the loop" or "on a core" is not observable and must not appear in any signature or any name.

## 4.4 A call without `spawn`

An ordinary call executes and returns a value. Discarding a return value launches nothing.

```axle
http::get(url);               // executes, discards the response. Launches nothing.
spawn http::get(url);         // E0511: Task<T> not disposed.
```

The second case is a deliberate compile error: launching work without taking responsibility for it is exactly what is forbidden.

---

# 5. `Task<T>`

## 5.1 Surface

```axle
await t                    : T          // the value, or the task's exception
t.within(ms)               : Task<T>    // does not wait — composes
t.cancel()                 : Task<void> // request; awaitable for the effective stop
t.isDone()                 : bool       // probes, does not consume
```

## 5.2 Combinators

```axle
Task::all(ts     : Task<T>[]) : Task<T[]>
Task::any(ts     : Task<T>[]) : Task<T>
Task::race(ts    : Task<T>[]) : Task<T>
Task::settled(ts : Task<T>[]) : Task<Result<T>[]>
```

| | Succeeds when | Fails when | Losers |
|---|---|---|---|
| `all` | all succeed | the first fails (array order) | cancelled |
| `any` | the first that succeeds | all fail → `AggregateException` | cancelled |
| `race` | the first that **finishes**, whatever its outcome | same | cancelled |
| `settled` | always | never | none, everything is joined |

The combinators **consume** their inputs: the tasks passed are transferred and must not be disposed separately. The combinator returns a `Task<…>` which is itself a resource.

`Task::all` returns the results in **array order**, not arrival order. If several fail, the exception of the lowest index comes out, even if another failed earlier.

## 5.3 `.within(ms)`

```axle
let body = await http::get(url).within(3000);
let first = await Task::any([a, b]).within(5000);
```

`.within` returns a `Task<T>`. It **does not wait** — that is what makes it composable, and it is the correction of the current `.timeout()`, a method that waited in secret and forbade `await` in front of it (E0728).

On expiry: the underlying task receives `cancel()`, and the returned `Task` fails with `TimeoutException`. **Since cancellation is cooperative (R3), the expiry of the timeout does not guarantee the immediate stop of the work** — only that the caller stops waiting. This sentence must appear in the documentation of `.within`.

## 5.4 A task is single-use

A second `await` on the same task is E0510. A transferred task (returned, passed, added to a group) no longer belongs to the caller.

---

# 6. `TaskGroup`

## 6.1 Why

Waiting for twenty tasks must not require twenty lines, and E0511 requires each one to be disposed.

## 6.2 Surface

```axle
let g = new TaskGroup();
defer await g;                 // mandatory — otherwise E0511 on g

g.add(spawn f(x));             // transfers ownership to the group
g.count()      : i32           // how many are still running
g.cancel()     : Task<void>    // cancels all; awaitable
await g        : void          // joins all
```

- `TaskGroup` is `Closeable`: dropping it without `await` or `cancel` is E0511. The `defer await g;` is therefore on screen, on every path.
- `await g` joins everything. If a task raised, the **first exception raised in time** comes out; the others are cancelled, joined, and their exceptions are joined to the first as suppressed causes.
- Adding to a group already awaited is a run-time error (`IllegalStateException`).

## 6.3 Canonical form

```axle
let g = new TaskGroup();  defer await g;
for (u of urls) { g.add(spawn fetch(u)); }
```

Two lines of ceremony. This is the floor reachable **without closures**; with them, `await Task::all(urls.map(u => spawn fetch(u)))` fits in one (§16).

---

# 7. `Chan<T>` and `Sender<T>`

## 7.1 The problem removed

Today a channel is closed by hand, by sentinel, **one per consumer**:

```axle
for (s of 0..4) { jobs.send(-1); }     // one sentinel per worker
```

If a worker dies, one sentinel remains and a worker waits for ever. If there is one too many, a worker reads it and the next one waits for nothing. This is the most frequent bug in all channel code, and it is structural.

## 7.2 The solution: count the senders

- `new Chan<T>()` creates a channel with **zero senders**. The caller does not hold one by accident.
- `ch.sender()` makes one. A `Sender<T>` is a **resource**: E0511 guarantees that it is disposed at the end of the task holding it, **including by stack unwinding on an unexpected exception**.
- **When the last sender disappears, the channel closes.**
- `for (x of ch)` ends at that moment.

No more `close()` to write, no more sentinel, no more "one per worker", and termination is correct by construction.

The asymmetry — senders are counted, not readers — is not arbitrary: the end signal is "nobody will write any more", which is deduced from the number of senders. Several readers need no counting.

## 7.3 Surface

```axle
// construction
new Chan<T>()              // bounded, capacity 64 — the safe default
new Chan<T>(4096)          // bounded, explicit
Chan::unbounded<T>()       // no back-pressure; verbose on purpose, and greppable

// reading — Chan<T>
for (x of ch) { … }                 // until closure
ch.recv()      : Task<T>            // composable with Task::any
ch.tryRecv()   : T?                 // null if empty — never a sentinel
ch.isClosed()  : bool
ch.len()       : i32                // elements waiting
ch.sender()    : Sender<T>

// writing — Sender<T>
s.send(v)                           // suspends if full: back-pressure
s.trySend(v)   : bool               // false if full
s.clone()      : Sender<T>
s.close()                           // optional: disposal is enough
```

There is **no** `send()` on `Chan<T>` itself. Otherwise the channel would hold an implicit sender and would never close.

## 7.4 The coercion `Chan<T>` → `Sender<T>`

Passing a `Chan<T>` where a `Sender<T>` is expected makes a sender.

```axle
fn scanFile(path : string, out : Sender<Finding>) : void { … }

spawn scanFile(p, found);          // instead of: spawn scanFile(p, found.sender())
```

- Two passings produce two senders — the intended behaviour.
- The parameter type always shows `Sender<T>`, so the reader knows.
- **This is the only implicit conversion in the whole API.** If it is judged too magical, removing it only costs `.sender()` at each spawn site (§18).

## 7.5 The guarantee that replaces `select`

> **A cancelled `recv()` never consumes a value.**

It registers in the wait queue; deregistering removes it without taking anything.

Without this guarantee, `Task::any([a.recv(), b.recv()])` would lose the message of the loser, and a `select` would be needed. With it, `select` does not exist:

```axle
await Task::any([work.recv(), shutdown.recv()]);
```

It is a guarantee of the runtime, not sugar. It costs implementation work (atomic registration/deregistration in the wait queue) and it buys the removal of a keyword.

## 7.6 A timer is a channel

```axle
Chan::timer(ms)     : Chan<i64>     // one tick, then closure
Chan::ticker(ms)    : Chan<i64>     // one tick every ms, until disposal
```

Allows the periodic heartbeat without a dedicated construct:

```axle
await Task::any([job.recv(), Chan::timer(250).recv()]);
```

---

# 8. Synchronisation

## 8.1 `synchronized`

```axle
synchronized (account)   { account.balance -= x; }
synchronized (from, to)  { from.balance -= x; to.balance += x; }
```

One change, no new keyword — **several objects in the header**, taken in a canonical order chosen by the runtime (address or stable identity). The AB-BA deadlock that the documentation describes in twelve lines becomes unwritable:

```axle
// before (doc 0.13.2) — 12 lines, duplicated body, anti-deadlock comment
if (from.id < to.id) {
    synchronized (from) { synchronized (to) { /* 2 lines */ } }
} else {
    synchronized (to) { synchronized (from) { /* the same 2 */ } }
}

// after
synchronized (from, to) { from.balance -= x; to.balance += x; }
```

**Constraint: no suspension in the body** (R2, §10). Checked at compile time.

## 8.2 Atomics

```axle
Atomic<T>                    // T ∈ { i32, i64, bool, ptr }
a.get()  a.set(v)
a.add(d)                     // returns the new value
a.swap(v)                    // returns the old value
a.compareAndSet(exp, new)    : bool
```

The full CAS and `swap` exist on `AtomicI32` / `AtomicI64`; what remains is the single generic form `Atomic<T>`, which would make the per-type spelling (`incrementAndGet`, `addAndGet`) disappear in favour of `add`.

## 8.3 Rest of `std::concurrent`

| Type | Fate |
|---|---|
| `Semaphore` | kept. `acquire()` / `tryAcquire()` / `release()`. Suspends. |
| `CountDownLatch` | kept. `wait()` returns a `Task<void>` → `await latch.wait().within(ms)`. |
| `ReentrantLock` | kept for `tryLock`. `defer unlock()`. |
| `ReadWriteLock` | kept. |
| `BoundedChannel` / `UnboundedChannel` | **removed** → `Chan<T>`. |
| `Thread` (in `std::concurrent`) | **removed**; replaced by `std::sys::Thread` (§9). |

A shipped class that one cannot call costs a page of documentation and a disappointed user. With `TaskGroup` + `Chan<T>`, a pool fits in six lines.

---
# 9. Raw OS threads

## 9.1 When it is one

Four cases, and they are rare:

1. **Thread affinity required by a C library** — an OpenGL context belongs to the thread that created it; COM in STA; on macOS the event loop must be on the main thread.
2. **Thread-local storage in a C library** — if a task migrates from one carrier to another between two calls, it reads another's state.
3. **Real time** — an audio thread needs `SCHED_FIFO` and a pinned core, not a cooperative scheduler.
4. **Long, predictable blocking loop** — no point running the supervisor for eight hours; say it once.

## 9.2 Surface

```axle
use std::sys::Thread;

let th = Thread::start(renderLoop, ctx);
defer th.join();

Thread::start(f, arg,
              priority : Realtime,      // Normal | High | Realtime
              pin      : 3,             // core; -1 = free
              stack    : 256 * KB,
              name     : "audio")       : Thread
th.join()    : Task<void>               // suspends the calling task
th.isAlive() : bool
Thread::current() : ThreadId
```

## 9.3 Guarantees required from the runtime

Without these clauses, `Thread` is an island and the escape hatch is unusable. The capture of the exception at `join()` and the suspension of the calling task by `join()` exist; two clauses remain, which depend on `Sender<T>`:

**(a) A `send` from a raw thread wakes a suspended task.** A `Sender<T>` crosses the boundary.

**(b) The resources of the thread's function — including its `Sender<T>`s — are disposed by stack unwinding when an exception escapes it**, so the channels it was feeding are closed.

## 9.4 No syntactic alias

There will be no `thread f(x)`, no `spawn(os) f(x)`, no `spawn!`. Reasons:

- **The cost differs by a factor of ~2000** (4 KB against 8 MB). Two operations whose costs differ this much must look as little alike as possible.
- **`grep Thread::` must answer in one second** the question "how many OS threads does this program create?". A one-syllable alias makes the question incalculable.
- **`spawn` is a language keyword; `Thread::start` is a library function.** This is the right hierarchy — like `Mem::take` next to arrays. A keyword for the side track would invert it.
- Two lines plus an import, once or twice in a program of 5,000 lines, are not a cost. And `use std::sys::Thread` at the top of a file announces what the file does.

## 9.5 What is not an OS thread

- **CPU parallelism**: `spawn` is enough. N carriers = N cores.
- **Limiting hardware parallelism**: `Runtime::carriers(n)` at start-up.
- **Limiting logical concurrency**: `new Semaphore(n)`.

The last two are distinct and it must be said: the first limits cores, the second limits tasks in flight — useful when the constraint is the server on the other side, not the CPU.

---

# 10. The four rules

Four, against twelve error codes in 0.13.2. Each is rebuilt from a fact.

## R1 — Handles are resources

`Task<T>`, `TaskGroup`, `Sender<T>` and `Thread` must be disposed on every path. Dropping them is **E0511**, the mechanism already used for `Closeable`.

Valid dispositions of a `Task<T>`:

```axle
let v = await t;      // wait
g.add(t);             // hand over to a group
return t;             // transfer to the caller
t.cancel();           // give up
```

*Why:* without a single owner, a task is awaited twice or never, and a channel never closes.

*What it buys:*
- no orphan task is writable;
- **every join is visible** — there is always an `await` or an `add` on screen, never an implicit block at function return;
- nothing new to learn: it is the resource rule, applied to one more resource.

## R2 — No suspension inside a `synchronized`

The body of a `synchronized` cannot contain any operation from the table of §2.3 marked "suspends". Verified by propagating the effect across the call graph.

*Why:* a lock held across a suspension serialises the scheduler for the duration of an I/O — the task gives its carrier back while keeping the lock, and every other task that requests it blocks.

*This is the only part of E0722 that was right.* The `defer` and `try-finally` parts were bugs: a `defer` that cannot wait forces the closing code to be duplicated on every exit path, as seen in the echo example of the 0.13.2 documentation where `peer.close()` is written twice.

*Shape of the diagnostic:* see §11.2. It must show the **complete call chain**, because the faulty function may be three levels away.

## R3 — Cancellation is cooperative

`cancel()` sets a flag, observed **at suspension points**. A task stopped inside an opaque `extern "C"` call finishes that call before noticing.

*Why:* an opaque syscall cannot be interrupted. A thread inside `getaddrinfo` stays there to the end.

*Consequences to document, not to hide:*
- `.within(ms)` bounds **the caller's wait**, not the duration of the work;
- `Task::any` cancels the losers, but a loser blocked in a syscall still occupies its resource until the return. **This goes into the documentation of `Task::any`**, in full.
- `await t.cancel()` is the form that waits for the effective stop.

## R4 — The arguments of a `spawn` are owned or shared

*Why:* the task outlives the expression that launched it; a reference borrowed from the caller can die before it.

This is the only survival of E0729, and **it no longer has an allow-list**: there is no longer a thunk `extern "C" fn(*mut u8) -> i64` that widens the result into a machine word, so `ptr<T>`, a `Range`, a nullable, a SIMD vector all pass, provided they are owned.

---

# 11. Error codes

## 11.1 Summary

| Code | 0.13.2 | After |
|---|---|---|
| E0510 | double `.join()` / `await` | **kept** — a handle is single-use |
| E0511 | unclosed `Closeable` | **extended** to `Task`, `TaskGroup`, `Sender`, `Thread` |
| E0719 | wrong verb for the world | **removed** — one type, one verb |
| E0721 | `await` in a loop | **removed** — a stack has loops |
| E0722 | `await` in `defer` / `try-finally` / `synchronized` | **reduced** to `synchronized` only (R2) |
| E0723 | `async fn main` | **removed** — `async fn` no longer exists |
| E0725 | arena in `async fn` | **removed** — locals are on a stack |
| E0726 | `async fn` without suspension | **removed** |
| E0728 | `await` of a non-future | **removed** — `.within` returns a `Task` |
| E0729 | non-portable result | **reduced** to R4, without an allow-list |
| E0734 | capturing closure to `spawn` | **kept** while closures do not exist; to be reviewed with R4 |
| E0738 / E0739 | malformed `await all` | **removed** — they are functions |

## 11.2 Diagnostic form

**E0511 on a `Task`:**
```
E0511: the task launched here is not disposed on any path
  --> fetch.axle:31:9
   |
31 |         spawn scanFile(p, found);
   |         ^^^^^^^^^^^^^^^^^^^^^^^^ Task<void> abandoned
   |
   = a task must be awaited (`await t`), handed over (`g.add(t)`),
     transferred (`return t`) or cancelled (`t.cancel()`)
   = suggestion: `let g = new TaskGroup(); defer await g;` then
     `g.add(spawn scanFile(p, found));`
```

**E0722 under a lock** — must show the chain, that is the whole point:
```
E0722: a suspension is not permitted under `synchronized`
  --> cache.axle:41:17
   |
40 |     synchronized (cache) {
41 |         let v = fetchFromDisk(key);
   |                 ^^^^^^^^^^^^^^^^^^ may suspend
   |
   = fetchFromDisk (disk.axle:12)
       → File::read (std/io/file.axle:88)
       → suspends on the I/O
   = a lock held across a suspension serialises the scheduler
   = move the read out of the lock, or re-read under the lock afterwards
```

This is the concrete answer to "how do I see that a function suspends?": not by reading every signature, but **at the moment the fact has a consequence**, with the complete chain — which a coloured signature does not give.

---

# 12. Recipes

## 12.1 N tasks, one result each

```axle
fn fetchAll(urls : string[]) : Page[] ! IOException {
    let jobs : Task<Page>[] = [];
    for (u of urls) { jobs.push(spawn fetch(u)); }
    return await Task::all(jobs);
}
```

Ten URLs = ten tasks = **zero threads created**. The ten sockets are in flight at the same time. (In 0.13.2, `HttpClient::getAsync` queues them on a fixed pool of 4: they leave four at a time.)

## 12.2 With a global timeout and tolerance to failures

```axle
fn fetchAll(urls : string[]) : Result<Page>[] {
    let jobs : Task<Page>[] = [];
    for (u of urls) { jobs.push(spawn fetch(u).within(FETCH_MS)); }
    return await Task::settled(jobs);      // never raises
}
```

## 12.3 Flow from the task to the caller (the "generator" pattern)

```axle
fn scanFile(path : string, out : Sender<Finding>) : void {
    for (line of File::lines(path)) {
        if (isSuspicious(line)) { out.send(Finding { path: path, line: line }); }
    }
}   // `out` is disposed here — including if the function exits by exception

fn scanAll(paths : string[]) : i32 {
    let found = new Chan<Finding>();
    let g     = new TaskGroup();  defer await g;

    for (p of paths) { g.add(spawn scanFile(p, found)); }

    let n = 0;
    for (f of found) { println("${f.path}:${f.line}"); n += 1; }
    return n;
}
```

Zero `close()`, zero sentinel, zero counter. The read loop stops when the last `Sender` has disappeared. If `scanFile` raises on a file, its sender is disposed by stack unwinding, the loop continues with the others, and the exception comes out at `await g`.

## 12.4 Shared work queue (pool)

```axle
fn worker(jobs : Chan<Job>, out : Sender<Result>) : i32 {
    let done = 0;
    for (j of jobs) { out.send(run(j)); done += 1; }
    return done;
}

fn runPool(all : Job[]) : Result[] {
    let jobs    = new Chan<Job>(32);
    let results = new Chan<Result>(32);
    let pool    = new TaskGroup();  defer await pool;

    for (i of 0..4) { pool.add(spawn worker(jobs, results)); }

    {
        let tx = jobs.sender();  defer tx.close();
        for (j of all) { tx.send(j); }       // suspends if full: back-pressure
    }   // closure → the 4 workers leave their loop

    let out : Result[] = [];
    for (r of results) { out.push(r); }      // ends when the 4 workers have finished
    return out;
}
```

## 12.5 Actor — a task you talk to

```axle
fn geocoder(req : Chan<string>, out : Sender<Point>) : void {
    for (q of req) { out.send(lookup(q)); }
}

fn main() : i32 {
    let req = new Chan<string>();
    let rep = new Chan<Point>();

    let t  = spawn geocoder(req, rep);   defer await t;
    let tx = req.sender();               defer tx.close();

    tx.send("rue de la Loi 16, Bruxelles");
    let p = await rep.recv();
    println("${p.lat}, ${p.lon}");
    return 0;
}
```

The closure of `tx` ends the geocoder's loop, which disposes its sender, which closes `rep`. The shutdown chain unwinds by itself, in the right order, without orchestration.

## 12.6 Server — ten thousand connections

```axle
fn echoServer(port : i32) : void ! IOException {
    let srv = new ServerSocket(port);
    srv.bind();
    let clients = new TaskGroup();  defer await clients;

    while (srv.isOpen()) {
        clients.add(spawn session(srv.accept()));
    }
}

fn session(peer : Socket) : void ! IOException {
    defer peer.close();
    while (true) {
        let msg = peer.read(1024);
        if (msg.length == 0) { return; }
        peer.write(msg);
    }
}
```

**Not an `await`, not an `async`, not a `Future` in `session`** — and yet each `read` suspends the task, registers the fd with the reactor and gives the carrier back. Ten thousand sessions on eight carriers.

To compare with 0.13.2: `async fn` mandatory, `while` forbidden inside it (E0721) so terminal recursion, so `peer.close()` duplicated on two paths because `defer` cannot wait (E0722), plus six lines of apologetic comment.

## 12.7 Clean shutdown on signal

```axle
fn serve(port : i32, shutdown : Chan<void>) : void ! IOException {
    let srv     = new ServerSocket(port);
    let clients = new TaskGroup();  defer await clients;

    while (true) {
        let next = await Task::any([srv.accept(), shutdown.recv()]);
        if (next.isShutdown()) { break; }
        clients.add(spawn session(next.socket()));
    }
    srv.close();
}   // `await clients` lets the sessions in progress finish
```

Here the guarantee of §7.5 is essential: the losing `accept()` is cancelled without having consumed a connection.

## 12.8 Periodic heartbeat

```axle
fn progress(done : Chan<Job>, total : i32) : void {
    let seen = 0;
    let tick = Chan::ticker(250);  defer tick.close();
    while (seen < total) {
        let e = await Task::any([done.recv(), tick.recv()]);
        if (e.isJob()) { seen += 1; } else { println("  … ${seen}/${total}"); }
    }
}
```

**Never** write the atomic-counter version:

```axle
while (settled.get() < total) { Clock::sleep(250); … }   // ← DEADLOCK
```

If an unexpected error path skips the increment, the loop never ends. Termination must depend on the closure of a channel, never on an application counter.

## 12.9 Three-stage pipeline

```axle
fn pipeline(path : string) : i64 ! IOException {
    let raw    = new Chan<string>(64);
    let hashed = new Chan<i64>(64);
    let g      = new TaskGroup();  defer await g;

    g.add(spawn readLines(path, raw));        // disposes its sender → closes raw
    g.add(spawn hashLines(raw, hashed));      // ends on the closure of raw,
                                              // disposes its sender → closes hashed
    let sum = 0;
    for (h of hashed) { sum += h; }
    return sum;
}
```

Three stages, two cascading closures, no written coordination.

## 12.10 Raw OS thread + channel to the tasks

```axle
use std::sys::Thread;

fn audioMain(out : Sender<Sample>) : void {
    while (running()) { out.send(readFromDevice()); }
}

fn meterLoop() : void {
    let audio = new Chan<Sample>(4096);
    let th = Thread::start(audioMain, audio, priority: Realtime, pin: 3);
    defer th.join();

    for (s of audio) { meter.update(s); }    // an ordinary task consumes
}
```

Relies on the guarantees of §9.3 (a) and (b).

## 12.11 Limiting concurrency without limiting cores

```axle
fn crawl(urls : string[]) : Page[] {
    let permits = new Semaphore(8);          // 8 requests in flight, not 8 cores
    let jobs : Task<Page>[] = [];
    for (u of urls) { jobs.push(spawn fetchLimited(u, permits)); }
    return await Task::all(jobs);
}

fn fetchLimited(url : string, permits : Semaphore) : Page ! IOException {
    permits.acquire();
    defer permits.release();
    return fetch(url);
}
```

---

# 13. Anti-patterns

| Do not write | Why | Instead |
|---|---|---|
| `while (t.isDone() == false) { … }` | busy wait: one core at 100 % | `await t`, or `Task::any` with a ticker |
| termination on an atomic counter | an error path skips the increment → deadlock | channel closure (§12.8) |
| `for (i of 0..100) { spawn h(sem); }` for a parallelism of 8 | correct here (the tasks are light), **but was a disaster in 0.13.2** where `spawn` created 100 threads | `Semaphore` (§12.11) |
| I/O under `synchronized` | R2 — refused at compile time | move the read out of the lock |
| `Chan::unbounded` by default | unbounded growth, OOM under load | `new Chan<T>()` |
| `tryRecv()` in a loop | busy wait | `for (x of ch)` or `await ch.recv()` |
| sentinel `-1` for shutdown | confused with a legitimate value; one per worker | sender disposal |
| `.within(ms)` believing it bounds the work | R3: bounds the wait, not the work | `await t.cancel()` if the effective stop matters |
| `Thread::start` for CPU parallelism | 8 MB of stack for what `spawn` does in 4 KB | `spawn` |
| two concurrent requests to limited shared resources (apex + `www`) | the loser occupies a permit to the end (R3) | a single request, or count the cost |

---
# 14. Migration from 0.13.2

## 14.1 Correspondence table

| 0.13.2 | After |
|---|---|
| `spawn f(x)` → `Future<T>` | `spawn f(x)` → `Task<T>` — **same spelling, different cost** |
| `async fn f()` | `fn f()` |
| `f(x)` (makes a lazy `Future`) | `spawn f(x)` |
| `Future<T>` | `Task<T>` |
| `t.join()` | `await t` |
| `await f` | `await t` |
| `f.timeout(ms)` | `await t.within(ms)` |
| `HttpClient::request(u).timeoutMillis(n).get()` | `await spawn http::get(u).within(n)` |
| `latch.waitForWithTimeout(ms)` | `await latch.wait().within(ms)` |
| `await all fs` / `Async::all(fs)` | `await Task::all(ts)` |
| `t.isAlive()` | `t.isDone()` (inverted sense) |
| `readAsync` / `acceptAsync` / `getAsync` / `dnsResolveAsync` | `read` / `accept` / `http::get` / `dns::resolve` |
| `HttpClient::get(url)` (blocking) | `http::get(url)` — unchanged |
| `BoundedChannel(n)` | `new Chan<T>(n)` |
| `UnboundedChannel()` | `Chan::unbounded<T>()` |
| `ch.send(v)` | `ch.sender().send(v)` — or the coercion of §7.4 |
| `ch.receive()` | `await ch.recv()` |
| `ch.tryReceive()` (0 = empty) | `ch.tryRecv() : T?` |
| sentinel `-1` × N workers | sender disposal |
| `synchronized (a) { synchronized (b) { … } }` | `synchronized (a, b) { … }` |
| `AtomicI32.incrementAndGet()` | `Atomic<i32>.add(1)` |
| `Thread` (`std::concurrent`) | `std::sys::Thread` |

## 14.2 The sensitive point

`spawn f(x)` is written the same way and no longer guarantees a dedicated OS thread. **What mattered — a task that blocks freezes nobody — is preserved** by the supervisor (§2.2, case C).

The cases whose behaviour changes are exactly those of §9.1: thread affinity, C thread-local storage, real time. They must be migrated to `std::sys::Thread`. `grep -n "spawn " | xargs` on the functions that touch graphics, audio or COM FFI gives the list.

## 14.3 Order

**The model, then the surface. In this order, never the reverse.**

> **One cannot unify the surface without unifying the model.**

Merging `Task` and `Future` while two genuinely different engines remain does not remove the difference: **it makes it invisible**. The developer loses his last clue and the language becomes more dangerous, not less. Stackful tasks first; the single type, the single verb and the removal of the `*Async` suffix afterwards.

---

# 15. Implementation notes

## 15.1 Stacks

- Memory reference point: the cost of a task is a stack (memory committed page by page) against a heap frame for a stackless coroutine. This is the only real advantage of stackless and it must be accepted (§18).

## 15.2 Scheduler

- `Runtime::carriers(n)` to set the number of carriers (today the environment variable `AXLE_CARRIERS`).
- Local queue per carrier + work stealing, to avoid the contention of the single injection queue.
- A ready task goes first into the queue of the carrier that woke it (cache locality).

## 15.3 Reactor

Two corrections compared with the existing code:
- the offload pool for DNS and HTTP disappears: these calls become ordinary tasks, and case C is handled by the supervisor. The pool is today elastic up to a ceiling; a call beyond the ceiling waits in a queue.
- the ceiling on the kernel wait is no longer needed to re-poll passively ready dependencies (thread join, offload job): those wake explicitly.

## 15.4 Supervisor (case C)

- Each carrier publishes a progress counter and an "in an external call" flag, set when it crosses an `extern "C"` boundary.
- A supervisor thread samples (~1 ms). If a carrier has been in an external call for longer than the threshold (**default 10 ms**, configurable), it creates a replacement carrier and removes this one from the count.
- On return from the call, the original carrier goes back into the queue; the number of active carriers returns to the target, the surplus ones are recycled.
- The crossing of the boundary is **already known to the compiler**: Axle has `extern "C" from "…"`, so every boundary is named. This is a real advantage over most runtimes.

## 15.5 FFI boundary and stacks

A small stack that calls deep C overflows. At the `extern "C"` boundary, switch to a system stack (64–512 KB) drawn from a pool. The compiler knows all the sites, so the insertion is mechanical and free of false positives.

## 15.6 Cancellation

- One atomic flag per task.
- Checked on entry to each suspension point (table §2.3): if set, the point raises `CancelledException` instead of suspending.
- Unwinding runs the `defer`s, which dispose senders, locks and handles — hence the cascading closure of channels.
- `await t.cancel()` suspends until the effective termination.

## 15.7 Channel: sender counting

- Atomic sender count on the channel. `sender()` and `clone()` increment it; disposal decrements it.
- Transition 1 → 0: mark closed, wake all waiting readers.
- **Guarantee §7.5** — a cancelled `recv()` consumes nothing: the registration of the reader in the wait queue and the taking of the value must be a single atomic operation, or the deregistration must happen before any taking. This is the delicate point of the implementation, and it is what allows not having a `select`.

## 15.8 What disappears from codegen

- The state-machine lowering (`__state` in word 0, heap frame, dispatch on resume).
- The thunk `extern "C" fn(*mut u8) -> i64` and the widening of the result into a machine word — **it is what imposed the E0729 allow-list**, and so that a `Range` could not cross a `join`, which has no conceptual justification.
- The propagation of the `async` colour into signatures. The "may suspend" effect is still computed, but only to check R2.

---

# 16. Language dependencies

User generics, the `for … of` iteration protocol and closures exist. What remains of §16 is the consequence on the standard-library side: the channel carries only `i32`, and this is the direct cause of five symptoms in a chain — sentinel, `-1`, one per worker, ambiguous `tryReceive`, and the pipeline example of the documentation which sends `line.length` instead of the line because it cannot send the line.

**A large part of the disorder of concurrency is not a concurrency problem.**

## 16.1 Closures — the floor of verbosity

Without closures, the minimal ceremony is two lines:

```axle
let g = new TaskGroup();  defer await g;
for (u of urls) { g.add(spawn fetch(u)); }
```

With them:

```axle
let pages = await Task::all(urls.map(u => spawn fetch(u)));
let found = Chan::fanOut<Finding>(paths, (p, out) => scanFile(p, out));
```

**The verbosity that remains is not concurrency verbosity, it is language verbosity.** Inventing channel syntax to compensate would correct the symptom in the wrong place.

---

# 17. Checklist

To be re-checked after each change. Any "yes" answer is a regression.

- [ ] Two types for "a value later"?
- [ ] Two verbs to retrieve this value?
- [ ] Two spellings for a timeout?
- [ ] Does the name of a standard-library function reveal its execution engine?
- [ ] Does an operation have a different semantics depending on the function around it?
- [ ] Does an ordinary construct — discarding a value, forgetting parentheses — launch work or take a lock without saying so?
- [ ] Does a block happen without a word in the code saying so?
- [ ] Does an API return a sentinel that can be confused with a legitimate value?
- [ ] Does the termination of a loop depend on an application counter rather than on the closure of a channel?
- [ ] Does a shipped class raise `UnsupportedOperationException`?
- [ ] Does a restriction exist without one being able to reconstruct its reason?
- [ ] Is a guarantee promised — cancellation, parallelism, throughput — without the implementation being able to keep it?
- [ ] **Is a single type placed above two genuinely different semantics?**

---

# 18. Open questions

Points where the decision is not settled and where the implementation must come back to the design.

**(a) The coercion `Chan<T>` → `Sender<T>` (§7.4).** It is the only implicit conversion of the API. It saves one `.sender()` per spawn site. If it is judged too magical, removing it only costs that.

**Decision (audit of 2026-11-29):** the coercion is not implemented. Each spawn site writes `.sender()`. Reason: the spec's own principle is one way to do a thing, and the coercion would be a second way beside `.sender()`. Ledger §970.

**(b) The supervisor threshold (§15.4).** 10 ms is a starting point. Too low: carriers created for nothing. Too high: latency spikes. To be measured on a real mixed programme.

**Decision (audit of 2026-11-29):** 10 ms stays as the documented default. No supervisor exists yet, so nothing can measure it; the tuning is owned by the supervisor entry. Ledger §971.

**(c) The memory ceiling.** 40 MB for 10,000 tasks is acceptable for the target "a developer who did not want to learn Rust". If the target becomes "a million connections per machine", it is necessary to **keep two honestly named types** rather than a single type over two semantics — this is the last line of the checklist.

**Decision (audit of 2026-11-29):** the 40 MB figure is an unmeasured design target, not a guarantee. Measuring it, and the per-task cost of the scheduler local queues, is owned by ledger §973. The choice between one type and two stays open until that measurement exists.

**(d) An optional `suspends` annotation.** Tempting to lock a library contract: "this function will never suspend, you may call it under a lock". Risk: two dialects, one annotated and one not — exactly the inconsistency being removed. **Recommendation: do not add it at the start.** It can be added in six months; it cannot be removed once it is written into code.

**Decision (audit of 2026-11-29):** not added, as the recommendation says. The suspension effect is already inferred by the compiler (`crates/2-sema/axle_hir_facts/src/call/suspending/`), so R2 has its check without the annotation. No ledger entry: this is a decision against.

**(e) `TaskGroup` with a concurrency limit.** `new TaskGroup(max: 8)` would do the work of `Semaphore` in the common case. Tempting, but it gives two ways to limit concurrency. To be settled.

**Decision (audit of 2026-11-29):** not added. `Semaphore` (§12.11) is the one limit, to keep one way.

**(f) Task priorities.** Not treated here. If they arrive, they must be a property of the task at its launch, not a second type.

**Decision (audit of 2026-11-29):** deferred, no date. The constraint "a launch property, not a second type" is kept as the rule for when the feature is scheduled. Ledger §972.

---
