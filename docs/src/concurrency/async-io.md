---
title: "Async I/O"
description: "Non-blocking sockets, DNS and HTTP in Axle: the *Async verbs answer a Future<T> you await, driven by an epoll / kqueue / IOCP reactor on one thread — and the two verbs that hand that same Future<T> to a spawned task instead."
tags: ["async", "futures", "io", "networking", "sockets"]
---

# Async I/O

The network and DNS resources expose an `*Async` verb that returns a
`Future<T>`. From the caller's perspective the API is identical regardless
of what backs it — `await` the handle, handle errors with `try`/`catch`,
compose with other `Future<T>` handles freely.

**What this page covers:** the sockets, DNS and HTTP async verbs · what backs
each one · timeouts and error handling across an `await` · the two things the
reactor cannot do (files, and the `async fn` restrictions) · the runtime
mechanism under both.

Two mechanisms back async I/O under the hood, and neither blocks a thread:

- **Reactor I/O** (sockets). The socket is put in non-blocking mode and its
  fd is registered with the OS event queue — epoll on Linux, kqueue on
  macOS/BSD, IOCP on Windows. The event loop wakes the coroutine the instant
  that fd is reported ready.
- **Offload workers** (DNS, a hostname `connectAsync`). No fd exists that
  the reactor could watch, so the
  blocking call is queued to a pool of OS worker threads; the
  event loop wakes the coroutine when the job publishes its result.

The difference matters for scale: reactor I/O handles thousands of
simultaneous connections with zero extra threads and no thread parked;
offload work runs its jobs on a pool that keeps a few workers and grows past
them on demand, so a burst of DNS lookups drains in waves — each wave a
worker — rather than one at a time.

HTTP is its own case: `HttpClient::getAsync` / `postAsync` are written
in Axle and run the blocking round-trip as a spawned task with `spawn`,
answering the same `Future<string>` (see [HTTP](#http) below).

File I/O has no async verb — there is no fd the reactor can watch for a
regular file, so file work belongs in the **task world**: hand it to a
spawned task and `await` it. See
[Tasks and async § Files go to the task world](./multithreading.md#files-go-to-the-task-world-not-the-reactor).

---

## Sockets

```axle
use std::net::Socket;
use std::net::ServerSocket;

// The accept loop lives in a PLAIN `fn`: an `await` inside a loop is
// only restricted in an `async fn` (E0721). Here each `await
// acceptAsync()` drives the event loop, which in turn advances every
// in-flight client coroutine — so the loop is the event-loop driver.
fn serve(port : i32) : void ! IOException {
    let srv : ServerSocket = new ServerSocket(port);
    srv.bind();
    while (true) {
        let peer : Socket = await srv.acceptAsync();  // drives the loop
        handleClient(peer);                           // fire-and-forget coroutine
    }
}

fn buildResponse(req : string) : string {
    return "HTTP/1.1 200 OK\r\nContent-Length: " + req.length + "\r\n\r\n" + req;
}

async fn handleClient(peer : Socket) : void ! IOException {
    let req  : string = await peer.readAsync(4096);
    let resp : string = buildResponse(req);
    await peer.writeAsync(resp);
    peer.close();
}

fn main() : i32 ! IOException {
    serve(8080);
    return 0;
}
```

`acceptAsync`, `readAsync` and `writeAsync` integrate directly with the
event loop's reactor. Each call to `await acceptAsync()` drives the loop,
which watches the server socket's fd and every client socket's fd at once;
the moment any becomes ready the matching coroutine advances. No thread is
blocked; every client is its own coroutine, costing its heap frame.

### Socket methods

| Method | Returns | Notes |
|---|---|---|
| `connectAsync()` | `Future<void>` | TCP handshake; suspends until connected. An IP literal registers one IO wait; a **hostname** resolves and connects on an offload worker |
| `readAsync(max)` | `Future<string>` | Read up to `max` bytes |
| `writeAsync(data)` | `Future<void>` | Write all bytes; suspends until drained |
| `acceptAsync()` | `Future<Socket>` | Accept the next incoming connection |

All throw `IOException`, raised at the `await`.

### Echo server — many clients, one thread

Inside an `async fn` an `await` may not sit in a loop (**E0721**), so a
multi-message session recurses instead: handle one message, then fire the
next round as a fresh coroutine the loop will drive. `close()` can raise
`IOException`, so the coroutine declares it in its `!` set — the
fire-and-forget caller never consumes the handle, so nothing has to catch
it.

The same restriction has a second half: an `async fn` body cannot **call** a
function whose frame parks (**E0767**) — one that reaches an `await`, or a
wait on a channel, a lock, a latch, a semaphore, a `Thread.join`, a blocking
socket call, a blocking name lookup, the prelude `sleep(ms)` or
`Process.waitFor`. Such a callee parks the stack it runs
on, and inside a state machine that stack is the machine's, with no
suspension point between them. Entering `synchronized` is the same wait and
the same refusal; the `…Async` verbs (`acceptAsync`, `readAsync`,
`dnsResolveAsync`, …) are the forms a machine awaits instead.
Distance makes no difference: the reach is closed over the frame edges, so
however many plain calls sit between the machine and the suspension, the
refusal holds. A constructor is reached the same way — `new
T(args)` runs the constructor's body on the `async` frame, so building an
object whose constructor reaches an `await` is refused too, with the same
**E0767**. So is a call target the compiler cannot name — through a function
value, or into a body that lives in another compilation unit. Nothing
establishes that such a callee does not park, and a machine may not share
its stack with a body it cannot vouch for. Reach such a function — or such a
construction — through `spawn`, whose task owns its own frame, or keep it out
of the `async` body; a plain caller such as the `echoServer` loop below is
unaffected, which is why a server's accept loop lives in a plain `fn`.

```axle
use std::net::Socket;
use std::net::ServerSocket;

async fn echoClient(peer : Socket) : void ! IOException {
    try {
        let msg : string = await peer.readAsync(1024);
        if (msg.length == 0) {
            peer.close();          // peer hung up
            return;
        }
        await peer.writeAsync(msg);
        echoClient(peer);          // next round — its own machine
    } catch e : IOException {
        peer.close();              // connection error — clean up
    }
}

// Plain `fn` accept loop (await-in-loop is legal outside an `async fn`).
fn echoServer(port : i32) : void ! IOException {
    let srv : ServerSocket = new ServerSocket(port);
    srv.bind();
    while (true) {
        let peer : Socket = await srv.acceptAsync();
        echoClient(peer);   // registers a coroutine, does NOT await it here
                            // — the loop drives it automatically
    }
}

fn main() : i32 ! IOException {
    echoServer(9000);
    return 0;
}
```

`echoClient(peer)` creates a new `Future<void>` without awaiting it. The
event loop picks it up on the next round. Thousands of clients can be
connected simultaneously; each is its own suspended coroutine, costing only
its heap frame.

One thing to watch in the recursive shape: every open recursion level keeps
its coroutine frame alive until its callee resolves, so a session that
never reaches its base case holds one frame per connection for the life of
the process. The recursion above terminates when the peer hangs up or
errors; a shape that does not is unbounded growth.

---

## Files — use a task, not the reactor

There is no `File` async verb. A regular file is not a socket: it has no
readiness to report, so there is no fd the reactor could watch and no coroutine
to await. File work therefore runs in the task world — `spawn` a `Future` per
file and `await` the results.

**Three file reads.** The read blocks in the kernel, and it is made on the
carrier, so the task that made it holds that thread until the read returns:
two of these tasks that share a carrier read one after the other, and tasks
the pool spread over several carriers read side by side. `spawn` buys each
read a frame of its own while it waits; overlap is a property of the pool's
placement, not a promise. Overlap for sockets is the reactor, which has an fd
to watch.

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn loadLines(path : string) : i32 ! IOException, FileNotFoundException {
    let reader : BufferedReader = new BufferedReader(new FileInputStream(path));
    defer reader.close();
    let n : i32 = 0;
    let line : string = reader.readLine();
    while (!line.isEmpty()) { n = n + 1; line = reader.readLine(); }
    return n;
}

// `spawn`ing a throwing function carries its error set to the caller,
// so `main` re-declares `! IOException, FileNotFoundException`.
fn main() : i32 ! IOException, FileNotFoundException {
    let paths : string[3] = ["a.txt", "b.txt", "c.txt"];
    let jobs  : Future<i32>[3];
    for (i of 0..3) { jobs[i] = spawn loadLines(paths[i]); }   // three tasks filed

    let total : i32 = 0;
    for (j of 0..3) { total = total + await jobs[j]; }
    return total;
}
```

What the shape buys is where the work happens, not how fast it is: each
`loadLines` runs in a frame the caller's locals do not have to survive, and
the awaits report one number per file. See
[Files and I/O](../recipes/io-files.md) for the synchronous file surface and
[Tasks and async](./multithreading.md) for the task world.

---

## DNS

A name lookup blocks for as long as a resolver takes and has no fd the
reactor could watch, so it runs on the offload pool:

```axle
use std::dns::dnsResolveAsync;

fn main() : i32 ! IOException {
    let hosts : string[] = [
        "api.example.com",
        "cdn.example.com",
        "db.example.com",
    ];
    // Array sizes are integer literals in Axle; size the handle array to
    // the host count.
    let lookups : Future<string>[3];
    for (i of 0..3) {
        lookups[i] = dnsResolveAsync(hosts[i]);   // all lookups queued now
    }
    // `await` inside a loop is fine here — `main` is a plain `fn`, not an
    // `async fn` (that is what E0721 restricts). Each await drives the loop.
    for (j of 0..3) {
        let ip : string = await lookups[j];        // first IP, or "" on none
        println(ip);
    }
    return 0;
}
```

All three lookups are submitted before the first is awaited, so they drain
as the pool's workers free up. The pool keeps four workers for good and starts
another when a job arrives while every one is busy, so the lookups overlap up
to that ceiling rather than four at a time. The driving loop is parked, not
spinning, the whole time.

| Function | Returns | Notes |
|---|---|---|
| `dnsResolveAsync(host)` | `Future<string>` | First IP, or `""` on no result; `IOException` on failure (`use std::dns::dnsResolveAsync`) |

---

## HTTP

`HttpClient::getAsync` and `postAsync` run the full HTTP round-trip —
connect, request, response — as a **spawned task**, and answer a
`Future<string>` you `await`:

```axle
use std::net::HttpClient;

// `! IOException`: starting the work with `getAsync` is itself a
// throwing call (its signature declares it), so the call sites need the
// error set; the per-request error at the `await` is handled by the `try`.
fn main() : i32 ! IOException {
    let urls : string[] = [
        "https://api.service-a.com/data",
        "https://api.service-b.com/data",
        "https://api.service-c.com/data",
    ];
    let pending : Future<string>[3];
    for (i of 0..3) {
        pending[i] = HttpClient::getAsync(urls[i]);   // all three filed as tasks
    }
    let ok : i32 = 0;
    for (j of 0..3) {
        try {
            let body : string = await pending[j];
            if (body.length > 0) { ok = ok + 1; }
        } catch e : IOException {
            // skip the failed endpoint
        }
    }
    return ok;
}
```

| Method | Returns | Notes |
|---|---|---|
| `HttpClient::getAsync(url)` | `Future<string>` | GET; body as string |
| `HttpClient::getAsync(url, opts)` | `Future<string>` | GET under a `RequestOptions` record |
| `HttpClient::postAsync(url, body)` | `Future<string>` | POST with body |
| `HttpClient::postAsync(url, body, opts)` | `Future<string>` | POST under a `RequestOptions` record |

A `Future<T>`, but a **stackful-backed** one, because these are ordinary static
functions whose body is `spawn blockingGet(url)`: the same blocking exchange
the synchronous path runs, filed as a task rather than called inline.

**Three requests.** The exchange never awaits, but each of its blocking steps —
the connect, the reads, the writes — leaves the carrier and parks the task while
the kernel works, so the three round-trips overlap: while one task waits on the
kernel, its carrier runs whatever else it holds. What the `Future<T>` buys on
top of that is the handle: the three are filed before the first is awaited, so
the calling code reads as "start three, settle three" instead of three nested
calls, and each response is released where it is consumed.

What it does not buy is a core each, as a guarantee. The three are handed to the
carrier pool and taken by whichever carriers are free, so on a machine with cores
to spare each is parsed on a thread of its own — but they are the pool's work, and
a fourth and a fifth exchange share those threads with these. The waits run one
level lower still: the blocking steps go to the offload pool, which grows past
its core workers on demand up to a ceiling, and a call past that ceiling queues.
A program whose wall-clock is dominated by HTTP *processing* rather than
round-trips wants a thread it did not have to share — put
each exchange on a platform thread of its own with `Thread::run(f, args…)`,
`.join()` the handles, and hand each body back through a channel or a
`Shared<T>` (a `Thread` returns no value). See
[The third backing](./multithreading.md#the-third-backing--thread).

Both `http://` and `https://` are served. TLS verifies the server against a
trust store compiled into the runtime, so a program that connects on one
machine connects on all of them; a certificate the store does not vouch for
raises `IOException` naming the reason.

---

## Timeouts on any async I/O

`.timeout(ms)` works on every `Future<T>` on this page, whichever backing it
holds. What expiry does to the work differs: a coroutine-backed handle (every
`*Async` socket and DNS verb) is cancelled, while a stackful-backed one
(`HttpClient::getAsync` / `postAsync`) only stops being waited for — the
spawned exchange runs on to its own end, and its body is dropped:

```axle
use std::net::HttpClient;
use std::dns::dnsResolveAsync;

async fn reliableResolve(host : string) : string {
    try {
        // `.timeout(ms)` IS the await-with-deadline — no extra `await`.
        return dnsResolveAsync(host).timeout(5000);
    } catch e : TimeoutException {
        return "";
    } catch e : IOException {
        return "";            // the lookup itself can fail, too
    }
}

// HTTP carries its own deadline, on the request rather than on the
// wait: a `.timeout(ms)` on `getAsync`'s handle stops the wait but leaves the
// exchange running, while the request deadline ends the exchange itself — it
// bounds a peer that accepts and then says nothing.
fn reliableFetch(url : string) : string {
    try {
        return HttpClient::request(url)
            .timeoutMillis(3000)
            .get()
            .body();
    } catch e : IOException {
        return "";
    }
}
```

If the deadline hits, `TimeoutException` is thrown and the handle is spent;
a coroutine is cancelled, a spawned task runs on. The same `try`/`catch`
catches both timeout and IO errors. For HTTP, the request deadline rides the
request and surfaces as `IOException`.

---

## Error handling

All async I/O errors are raised at the `await`, so you
handle them exactly like synchronous errors:

```axle
use std::net::HttpClient;

async fn safeGet(url : string) : string {
    try {
        return await HttpClient::getAsync(url);
    } catch e : IOException {
        return "error: " + e.message;
    }
}
```

You can also let the error propagate up by declaring it in the `!`
error set on the `async fn` — the caller's `await` will re-throw it.

---

## Under the hood

### Reactor I/O (sockets)

Non-blocking sockets use the platform's event notification — epoll on
Linux, kqueue on macOS and the BSDs, IOCP on Windows:

- **Unix**: the fd is put in non-blocking mode and registered with the
  event queue — a connect that would block reports `EINPROGRESS`, and the
  fd is then watched for writability.
- **Windows**: the same handle-based registration, against the platform's
  own completion queue. From the caller's side the `Future<T>` is
  identical; the difference is one line in the reactor's platform seam.

The fd is registered with the OS event queue **once, as a oneshot**, keyed
by the handle itself. A round of the event loop then attempts only the
handles the kernel actually reported ready — not a rescan of every pending
operation. An attempt that comes back `WouldBlock` re-arms its oneshot; one
that completes releases the key it was waiting on, and the handle's
registration goes with its last key — several futures may wait on one handle,
and a ready handle names all of them.

The event queue is the key: it holds the interest set inside the kernel and
sleeps the OS thread until **any** registered fd becomes ready, then returns
just the ready ones. One wait watches a thousand sockets; the thread burns
no CPU while nothing is happening, then wakes and resumes exactly the
coroutines whose fds fired:

```text
  event loop (one OS thread)                   kernel interest set
  ──────────────────────────                   ───────────────────
  attempt the fds reported ready ──► none left
  wait(timeout)             ── sleeps ──►      fd₄ ─ socket, no data yet
        (thread parked, no CPU burned)         fd₇ ─ socket, no data yet
                                               fd₉ ─ socket ← bytes arrive!
  kernel returns: [handle₉]     ◄──────────────┘
  attempt handle₉ → complete, disarm fd₉
  resume coroutine C₉ from its saved __state
  loop again ──► wait(timeout)
```

The wait is bounded by the nearest pending timer deadline and, failing
that, by a short ceiling — so a timer never oversleeps and a
passively-ready dependency (a task await, a queued offload job) is
re-checked promptly even though no fd will ever fire for it.

Contrast the task world, where a thousand blocked reads would be a thousand
stacks with pages committed for each — and, a blocking call having no fd to wait
on, a thousand of them would fill the offload pool's workers and queue behind
them. Here it is one thread, one kernel wait, and a thousand cheap coroutine
frames — which is why reactor I/O scales to connection counts a stack-per-wait
cannot.

Each OS thread that drives coroutines has **its own** event queue and its
own task table, so two loops never contend.

### Offload workers

A pool of OS worker threads drains a shared job
queue; a worker runs the blocking call and publishes the result (success
value or exception class + message) into the job's slot, which the event
loop polls. The pool keeps a few workers for good and starts another when a
job arrives while every one is busy, up to a ceiling; past that ceiling a call
waits its turn. A worker is reused across jobs — it is not one thread per
operation — and a worker beyond the four it keeps retires once it stays idle. The
calling coroutine suspends the instant the job is submitted and resumes
once the slot is filled. Errors from the worker are raised on the consuming
thread at the `await`, so `try { await op } catch` works normally.

The task world shares this pool. A blocking socket call made from a stackful
task — a synchronous `connect`, `accept`, read or write — is queued to the same
worker pool and parks the task while it runs, which is what keeps a carrier
free to run the tasks that share its thread. The two worlds therefore compete
for the same slots, and the bound above is the one that applies to both.

The runtime's own blocking submits are what reach this pool, made by the
stdlib's awaits — a name lookup, a hostname `connectAsync` — by the blocking
socket verbs above, and by `Process.waitFor`. An ordinary blocking call in your
own Axle code — a file read or write, a call into C — is not submitted; it
holds the carrier it was made on.

The pool is started on the first offload and never torn down, so a program
that never offloads pays for no worker at all. Its four core workers stay for
the life of the process; the ones it starts beyond them retire once they stay
idle.

---

## Limitations

| Limit | Why it holds |
|---|---|
| There is no async verb for a regular file | a file has no readiness to report — nothing the reactor could watch |
| `.timeout(ms)` on `HttpClient::getAsync` / `postAsync` stops the wait, not the exchange | their handle is a spawned task, and a task is never cancelled; the request's own deadline is what ends the exchange |
| Inside an `async fn`, `await` may not sit in a loop (**E0721**) or in `defer` / `try`-`finally` / `synchronized` (**E0722**) | the machine has no suspension point there; a plain `fn` is unrestricted |
| Inside an `async fn`, a call that reaches a parking callee — an `await`, a lock, a latch, a channel, a `Thread.join`, a blocking socket call or name lookup, `sleep(ms)`, `Process.waitFor` — is refused (**E0767**) | such a callee parks the stack it runs on, which is the machine's own |
| A recursive coroutine session holds one live frame per open level | the frame outlives every suspension, so a recursion with no base case grows without bound |
| The offload pool holds at most 256 workers, and a blocking socket wait holds one for as long as it waits | a blocking `accept()` with no client, or a blocking read from a peer that says nothing, keeps its worker; past 256 of them every later blocking call — a write that would unblock a peer included — queues behind waits that may never end. A server keeping more idle connections than that through blocking reads stalls: give each connection a `readAsync`, which waits on the reactor and holds no worker |

The `async fn` placement errors and their workarounds are tabulated in
[Tasks and async — Restrictions](./multithreading.md#restrictions).

## See also

- [Tasks and async](./multithreading.md) — the two-worlds overview
- [Concurrency primitives](./concurrency-primitives.md) — locks and channels
- [`std/net` reference](../stdlib/reference/net.md) — Socket / ServerSocket / HttpClient API
- [`std/io` reference](../stdlib/reference/io.md) — File API
- [`std/net/dns` reference](../stdlib/reference/net_dns.md) — DNS functions
