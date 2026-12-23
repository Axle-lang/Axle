---
title: "Futures and await"
description: "Future<T> is the one handle for a result that is not ready yet. How to get one, the verbs that consume it, what await does in a task, an async fn and main, how to join a set with Future::all, how exceptions and timeouts reach it, and who owns the arguments it holds."
tags: ["concurrency", "futures", "await", "async", "spawn", "timeout"]
---

# Futures and `await`

A `Future<T>` is a handle to a result that may not exist yet. You get one
from a call to an `async fn`, from `spawn`, or from a stdlib `...Async`
verb. You consume it once, with `await`.

> **What this page covers:** how a future is made · its life from start to
> consumption · every verb on the handle · what `await` does in each kind of
> function · storing, returning and joining futures · exceptions, timeouts
> and arguments · the diagnostics you will meet, with their fixes.

For the two backings behind the handle, read [Tasks and async](./tasks-and-async.md).
For the stackful side in depth, read [The task world](./tasks.md). For the
suspending side, read [The async world](./async.md) and
[Coroutines](./coroutines.md).

## What a future is

A `Future<T>` is a one-word handle. It names an entry in a table that the
thread which made it keeps. The result is `T`, and it waits in that table
until someone consumes the handle.

Three rules follow from that:

| Rule | What it means for you |
|---|---|
| One consumption | `await f` drains the handle. A second `await f` is a compile error (**E0510**). |
| Same thread | A handle is answered by the thread that minted it. Passing it to a `spawn` or a `Thread::run` is refused (**E0729**). If a handle is consumed on a thread that does not own its row, the runtime raises `IllegalStateException`; the compiler does not check that path. |
| Portable results | The result type must cross the handle. Numbers, `bool`, `char`, `string`, pointers, classes, tuples, arrays, `Shared<T>` and stdlib handles do. A SIMD vector, a function value, a `Range`, a nullable or another `Future<T>` do not. |

A `Future<T>` may be returned from a function, stored in a variable or in an
array, and passed to another function. What it may not do is cross a `spawn`
or a `Thread::run` boundary.

## The ways to get one

| You write | You get | The body runs |
|---|---|---|
| `f(args)`, where `f` is an `async fn` | `Future<T>` | at once, in the caller, up to its first wait |
| `spawn f(args)`, `f` a plain function | `Future<T>` | in a task, on a carrier of the pool |
| `spawn sleep(ms)` | `Future<void>` | nowhere: it is a timer |
| `Async::sleep(ms)` | `Future<void>` | nowhere: it is a timer on the event loop |
| `Future::all(futures)` | `Future<T[]>` | nothing new: the children are the futures you already have |
| a stdlib verb ending in `Async`, such as `HttpClient::getAsync(url)`, `dnsResolveAsync(host)` or `sock.readAsync(n)` | `Future<T>` | in the runtime, as the verb's own work |

The first call, `greet("world")`, runs its body at once. The `spawn` form does
not run anything at the launch. Both give back the same type.

```axle
async fn greet(name : string) : string {
    let msg : string = "Hello, " + name;
    await Async::sleep(100);
    return msg + "!";
}

fn work(n : i32) : i32 {
    return n * 2;
}

fn main() : i32 {
    let a : Future<string> = greet("world");   // runs up to its sleep, then returns
    let b : Future<i32> = spawn work(21);      // runs on a carrier
    let s : string = await a;
    let v : i32 = await b;
    println(s);
    return v - 42;
}
```

## The life of a future

A future is running, then settled, then consumed by an `await`. A handle nobody
reads to the end is abandoned instead.

```text
  ┌─────────┐ the work ends  ┌─────────┐   await f    ┌──────────┐
  │ running │ ─────────────► │ settled │ ───────────► │ consumed │
  └────┬────┘                └────┬────┘              └──────────┘
       │                          │
       │ the handle is dropped,   │ the handle is dropped
       │ or its deadline passes   │
       ▼                          ▼
  ┌──────────────────────────────────┐
  │            abandoned             │
  └──────────────────────────────────┘
```

| Abandoned while running | What becomes of the work |
|---|---|
| the call of an `async fn` | cancelled, and what it owns is released |
| a `spawn` | it runs to its end, then its result is released |

Abandoned is not a state a program can wait for. It only means nobody will
read the result. If the function that declares the handle also declares an
exception, the loss is refused at compile time (see
[Exceptions](#exceptions-at-the-await)).

## Verbs on the handle

| Verb | What it does | Consumes? |
|---|---|---|
| `await f` | waits until `f` settles, then returns its value or re-raises its exception | yes |
| `await f.timeout(ms)` | waits at most `ms` milliseconds, then returns the value or throws `TimeoutException` | yes |
| `f.isAlive()` | `true` while the work is still owed a result; `false` once it has settled or been consumed | no |

Three misuses are refused by the compiler:

| Written | Refused by | Fix |
|---|---|---|
| `f.timeout(50)` with no `await` | **E0728** | write `await f.timeout(50)` |
| `f.join()` | **E0719** | a future is consumed with `await` |
| `await` on a value that is not a future | **E0728** | drop the `await`, the value is already there |

`isAlive()` is a peek. It never waits, and it does not consume the handle.
It answers "would an `await` return at once?", and right after a `spawn`
the answer depends on which carrier has run the task so far.

```axle
fn work(n : i32) : i32 {
    var acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let t : Future<i32> = spawn work(100);
    let v : i32 = await t;              // 4950, the handle is consumed here
    if (t.isAlive()) { return 3; }      // consumed, so not alive
    return v - 4950;
}
```

## What `await` does, by where it is written

`await` always means "wait for this handle". What the waiting costs depends
on the function that holds the `await`.

| Where the `await` is | What happens while it waits |
|---|---|
| inside a task (a plain function run by `spawn`) | the task parks. Its carrier runs the other tasks of the same carrier. |
| inside an `async fn` | the machine saves its locals and yields. The loop of the awaiting thread drives other machines. |
| inside a plain function that is not a task, such as `main` or a `Thread::run` body | the function drives the event loop itself, until the handle settles or nothing can advance. |

A plain function may `await` anywhere. An `async fn` may `await` in its body,
but not in a loop, a `defer`, a `synchronized` block or a `try` with a
`finally`. See [Restrictions](./tasks-and-async.md#restrictions).

The word `await` means the same thing in each frame. Only the frame around it
changes how the wait is carried out.

```axle
async fn inner(n : i32) : i32 {
    await Async::sleep(1);
    return n + 1;
}

fn outer(n : i32) : i32 {
    let f : Future<i32> = inner(n);     // a plain frame, not a task: it drives the loop
    return await f;
}

fn main() : i32 {
    let t : Future<i32> = spawn outer(1);   // outer runs as a task
    return await t - 2;
}
```

## Calling an `async fn` starts it

Calling an `async fn` runs its body in the caller, up to the first `await`
that has to wait. Then the call returns the handle. A body that never waits
finishes inside the call, and its handle is already settled when it returns.

```text
  caller                          async fn body
  ──────                          ─────────────
  let f = greet("world");  ─────► let msg = "Hello, world";
                                  await Async::sleep(100);   ── suspends
  ◄───── returns f
  ... the caller goes on ...
  let s = await f;         ─────► (the loop resumes the body)
                                  return msg + "!";           ── settles
  ◄───── s = "Hello, world!"
```

A `spawn` differs here. Nothing of its body runs at the launch. The body starts
when a carrier takes it.

## Storing, returning and passing a future

A future is an ordinary value. The rules are the same wherever it goes.

```axle
async fn slow(n : i32) : i32 {
    await Async::sleep(1);
    return n * 10;
}

fn start(n : i32) : Future<i32> {
    return slow(n);                     // returned: the caller awaits it
}

fn finish(f : Future<i32>) : i32 {
    return await f;                     // passed in: this function awaits it
}

fn main() : i32 {
    let f : Future<i32> = start(4);     // stored
    return finish(f) - 40;
}
```

When a handle leaves the function that made it, the function must say what
the handle may throw. See [Exceptions](#exceptions-at-the-await).

### Arrays of futures

An array of futures is a row of handles. Each element is consumed once.

```axle
async fn step(n : i32) : i32 {
    await Async::sleep(1);
    return n * 10;
}

fn main() : i32 {
    var fs : Future<i32>[3];
    for (i of 0..3) {
        fs[i] = step(i);
    }
    var total : i32 = 0;
    for (i of 0..3) {
        total = total + await fs[i];    // each element consumed once
    }
    return total - 30;
}
```

Awaiting the same element twice is **E0510**. A loop that awaits an outer
handle is also **E0510**, because the second iteration awaits the same handle.

## Joining with `Future::all`

`Future::all(futures)` joins an array of futures into one `Future<T[]>`. The
result array holds the values in **array order**, not the order they finished.

```axle
async fn fetch(id : i32) : i32 {
    await Async::sleep(1);
    return id * 2;
}

fn main() : i32 {
    let futures : Future<i32>[] = [ fetch(1), fetch(2), fetch(3) ];
    let results : i32[] = await Future::all(futures);
    return results[0] + results[1] + results[2] - 12;   // 2 + 4 + 6
}
```

Three properties matter:

| Property | Meaning |
|---|---|
| Storable | `Future::all(futures)` mints the joined handle without waiting. Store it, pass it, return it, and `await` it later. |
| Array order | If several children throw, the child with the **lowest index** decides the outcome, even if another failed first. |
| Every child settles | Each child runs to its end. Values that a failed join discards are released. |

`Future::all` takes exactly one argument, the array (**E0739**). Its argument
must be a `Future<T>[]` (**E0738**).

The joined handle is one-shot like any other. Awaiting it twice is **E0510**.

```axle
// Each await consumes the joined handle once: write the second read from the first.
async fn fetch(id : i32) : i32 {
    await Async::sleep(1);
    return id;
}

fn main() : i32 {
    let futures : Future<i32>[] = [ fetch(1), fetch(2) ];
    let all : Future<i32[]> = Future::all(futures);
    let a : i32[] = await all;
    return a[0] + a[1] - 3;
}
```

## Exceptions at the `await`

An exception raised by a future surfaces at the place where the future is
consumed. It does not surface where the work was launched.

```axle
use std::lang::IllegalStateException;

fn boom(v : i32) : i32 ! IllegalStateException {
    if (v > 0) {
        throw IllegalStateException("from the task");
    }
    return v;
}

fn main() : i32 {
    let f : Future<i32> = spawn boom(1);
    try {
        return await f;                 // the exception surfaces here
    } catch e : IllegalStateException {
        return 0;
    }
}
```

The rules that follow from this:

| Situation | What the compiler does |
|---|---|
| a `try` around the `await` | catches the callee's exception |
| a `try` around the `spawn` only | catches nothing the callee raises (the launch does not raise) |
| a handle returned, passed on or stored | the function must declare the callee's exception in its `!` set, or it is **E0005** |
| a handle that dies unread, in a function whose callee declares an exception | **E0005**, because the runtime discards the exception of an abandoned task |
| a handle that dies unread, in a callee that declares nothing | allowed: a background job that cannot throw needs no `await` |

An `async fn` that throws behaves the same way. Its exception surfaces at the
`await` that consumes it.

## Timeouts

`await f.timeout(ms)` waits at most `ms` milliseconds. If the handle settles
in time, you get its value. If the deadline passes, `TimeoutException` is
thrown and the handle is spent.

```axle
fn slowSum(n : i32) : i32 {
    var acc : i32 = 0;
    for (i of 0..n) { acc = acc + i; }
    return acc;
}

fn main() : i32 {
    let f : Future<i32> = spawn slowSum(100000000);
    try {
        return await f.timeout(50);     // the value, if it lands in 50 ms
    } catch e : TimeoutException {
        return -1;                      // the work runs on, nobody waits for it
    }
}
```

The deadline stops the wait. What happens to the work depends on its backing:

| Backing | On expiry |
|---|---|
| `async fn` call (coroutine) | cancelled: its frame is torn down and its owned values released. If it holds a lock, it runs on to its release instead. |
| `spawn` (task) | never stopped. It runs to its end, and its result is released. |
| `Thread::run` | not provided: a `Thread` has no `.timeout`. |

A `spawn`ed task may hold a lock, so nothing stops it from outside. Make the task itself finish on a deadline, for example by
waiting on a channel with its own timeout.

## Who owns the arguments

A launch hands the callee its arguments. Who releases each argument depends on
what you pass and how you launch.

### What the work holds

| You pass | The task or coroutine holds |
|---|---|
| an `own` parameter of your function, used only by the launch | the value. It releases it when the work ends. |
| a fresh temporary, such as `new T(...)` | the value. It releases it when the work ends. |
| a `Shared<T>` | its own count. The count drops when the work ends. |
| a stdlib handle, such as a channel or a lock | the handle stays open, since others may use it. |
| a value you keep using after the launch | nothing: it stays yours, released when your function ends. Await the work before then. |
| a plain parameter you only borrow | refused by `spawn` and `Thread::run` (**E0509**). Take it `own`, or hold it as `Shared<T>`. |

### Which form launches it

| Form | Who keeps a borrowed object |
|---|---|
| `await f(o)` | you do. You may read `o` after the `await`, lend it again, and it is released once. |
| `spawn f(o)` | as the table above says: the work holds what it takes. |
| `let g = f(o);`, then `await g` later | the future takes `o` over. Do not read `o` between the call and the `await`, or after it. |
| `return f(o)`, or passing the future on | the same as `let g`: the future takes `o` over. |

The last row is a trap. The compiler accepts this program, and it reads a
released object:

```axle
class Obj {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}

async fn read(o : Obj) : i32 {
    await Async::sleep(1);
    return o.v;
}

fn main() : i32 {
    let o : Obj = new Obj(5);
    let f : Future<i32> = read(o);      // the future takes o over
    let r : i32 = await f;
    return r + o.v;                     // reads o after the frame released it
}
```

The safe spelling is `await read(o)`, where you keep `o` and can read it
after the `await`.

A future returned from a function must not borrow that function's own
parameters. Take the parameter `own`:

```axle
class Obj {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}

async fn read(o : Obj) : i32 {
    await Async::sleep(1);
    return o.v;
}

fn start(own o : Obj) : Future<i32> {
    return spawn read(o);               // the task owns o
}

fn main() : i32 {
    let f : Future<i32> = start(new Obj(5));
    return await f - 5;
}
```

Without `own`, the same `return spawn read(o);` is **E0769**, because the
handle would outlive the value it borrows.

## Diagnostics

| Code | Meaning | Fix |
|---|---|---|
| **E0001** | `spawn` of something that is not a call, or a `Thread::run` entry that is a closure | `spawn` a named function with arguments; pass captured values as parameters |
| **E0005** | a handle's exception is not consumed or declared: it is consumed in a function that neither catches nor declares it; it leaves its function undeclared; or it dies unread | `await` it inside `try ... catch`, add `! X` to the function, or catch inside the callee |
| **E0006** | `timeout` with no argument or with two, `isAlive` with an argument, or `Thread::run` with no entry | `await f.timeout(ms)`, `f.isAlive()`, `Thread::run(f, args...)` |
| **E0509** | a borrowed object handed to `spawn` or `Thread::run`, or `&local` passed to a launch | take the parameter `own`, hold it as `Shared<T>`, or pass a value |
| **E0510** | a second consumption of the same handle on every path: `await f` twice, a copy consumed too, the same element twice, a loop that awaits an outer handle | bind the result once: `let v = await f;` and reuse `v` |
| **E0713** | `spawn` of a target that is not a direct function or method call, such as a lambda or an imported name | spawn a named function with its arguments |
| **E0719** | `join()` on a future, or `await` on a `Thread` | `await` a future, `.join()` a thread |
| **E0721** | `await` or `.timeout(ms)` inside a loop in an `async fn` | move the loop into a plain function and `spawn` it, or make the loop body a recursive `async fn` |
| **E0722** | `await` inside `defer`, `synchronized`, or a `try` with a `finally`, in an `async fn` | hoist the `await` out, or use a bare `try`/`catch` |
| **E0723** | `async fn main` | make `main` plain and `await` inside it |
| **E0725** | an arena allocation in an `async fn` | allocate with `new` |
| **E0726** | `async fn` with no `await` in it | add an `await`, or drop `async` |
| **E0728** | `.timeout(ms)` with no `await`, or `await` on a value that is not a future | write `await f.timeout(ms)`, or drop the `await` |
| **E0729** | a result type that cannot cross the handle, or a `Future<T>` passed to `spawn` or `Thread::run` | return a class or struct that wraps the value; await the handle in the task that launched it |
| **E0734** | a capturing closure passed to `spawn`, or an object holding one | pass the captured values as parameters |
| **E0738** | `Future::all(x)` where `x` is not a `Future<T>[]` | pass an array of futures |
| **E0739** | `Future::all` with other than one argument | call it as `Future::all(futures)` |
| **E0767** | an `async fn` calls a plain function that waits (`sleep`, a lock, a channel, a `synchronized` block), or any call through a function value | use `await Async::sleep(ms)` and the `...Async` form, `spawn` the call and `await` it, or move the call into a plain function |
| **E0769** | a task borrows a value, and its handle leaves the function or is not awaited on every path | take the parameter `own`, or `await` the handle before returning |

The code ranges and what each family means are in
[Reading compiler errors](../errors/errors.md).

## Common mistakes

| Mistake | Why it fails or misbehaves | Do this |
|---|---|---|
| `f.timeout(50)` without `await` | **E0728**: nothing waits | `await f.timeout(50)` |
| `await f` written twice | **E0510**: the handle is spent | `let v = await f;` once |
| `spawn job(x);` as a statement, when `job` declares an exception | **E0005**: the exception would be lost | `await` the handle, or catch inside `job` |
| `try { spawn job(); } catch ...` | the `try` covers the launch, which raises nothing | put the `try` around the `await` |
| `spawn work(o)` with `o` a borrowed parameter | **E0509** | take `o` as `own`, or hold it as `Shared<T>` |
| `let f = read(o);` and then reading `o` | the future owns `o` once it is stored | use `await read(o)` |
| `await spawn f(2) - 1` | **E0001**: `spawn` takes the whole `f(2) - 1` | `(await spawn f(2)) - 1`, or bind the handle first |
| `await all xs` | a parse error: there is no such form | `await Future::all(xs)` |
| `while (t.isAlive()) { }` with no wait in the body | the carrier never runs the task it waits for | put `sleep(ms)` or an `await` in the loop |
| `sleep(ms)` inside an `async fn` | **E0767**: `sleep` parks the thread | `await Async::sleep(ms)` |
| `await` inside a `while` in an `async fn` | **E0721** | move the loop to a plain function |

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| Sending a future to another task or thread | Refused (**E0729**) | Await in the task that launched it, and pass the value |
| Cancelling a spawned task from outside | Not provided | A task is never stopped. `.timeout(ms)` only stops the wait |
| `.timeout(ms)` on a `Thread` | Not provided | Bound the work through a channel or a future |
| A future stored and then read through its argument | Accepted, and it reads a released object | Use `await f(o)`, and do not read `o` after storing the call |
| A handle consumed on some paths only | Not refused at compile time | The runtime raises `IllegalStateException` on a second consumption |

## See also

- [Tasks and async](./tasks-and-async.md): the two backings behind the handle, and how to pick one
- [The task world](./tasks.md): `spawn`, the stack or the saved state it runs on, and channels
- [The async world](./async.md): `async fn`, `Future::all`, timeouts and exceptions across an `await`
- [Coroutines](./coroutines.md): how an `async fn` becomes a state machine the loop drives
- [Concurrency recipes](../recipes/concurrency.md): complete programs that use these verbs
- [Concurrency primitives](./concurrency-primitives.md): locks, channels and atomics for the work a future runs
- [Async I/O](./async-io.md): the `...Async` verbs on sockets, DNS and HTTP
- [Reading compiler errors](../errors/errors.md): every code in the table above, with its message
