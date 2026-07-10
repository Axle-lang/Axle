---
title: "Async I/O"
description: "Non-blocking network and DNS in Axle: the *Async verbs return a Future<T> you await, with checked errors and a poll(2) / WSAPoll reactor."
tags: ["async", "futures", "io", "networking"]
---

# Async I/O

The network and DNS resources expose an `*Async` verb that returns a
`Future<T>`. From the caller's perspective the API is identical
regardless of what backs it — `await` the future, handle errors with
`try`/`catch`, compose with other futures freely.

Two mechanisms back async I/O under the hood:

- **Reactor I/O** (sockets): the socket is put in non-blocking mode;
  the event loop watches the fd with `poll(2)` / `WSAPoll` and wakes
  the coroutine the instant data arrives. **No thread is blocked.**
- **Offload workers** (DNS, HTTP): the blocking call runs on a
  dedicated worker thread; the event loop wakes the coroutine when the
  thread finishes. **One thread per in-flight operation.**

The difference matters for scale: reactor I/O handles thousands of
simultaneous connections with zero extra threads; offload workers are
fine for tens or low hundreds of concurrent DNS/HTTP operations.

File I/O has no async verb — there is no fd the reactor can watch for a
regular file, so file work belongs in the **thread world**: hand it to a
`spawn`ed `Task` and `.join()` it. See
[Multithreading § Files run on threads](./multithreading.md#files-run-on-threads-not-the-reactor).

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

`acceptAsync`, `readAsync`, and `writeAsync` integrate directly with
the event loop's reactor. Each call to `await acceptAsync()` drives the
loop, which watches the server socket's fd and every client socket's
fd at once; the moment any becomes ready the matching coroutine
advances. No thread is blocked; every client is its own coroutine.

### Socket methods

| Method | Returns | Notes |
|---|---|---|
| `connectAsync()` | `Future<void>` | TCP handshake; suspends until connected |
| `readAsync(max)` | `Future<string>` | Read up to `max` bytes |
| `writeAsync(data)` | `Future<void>` | Write all bytes; suspends until drained |
| `acceptAsync()` | `Future<Socket>` | Accept the next incoming connection |

All throw `IOException` (raised at the `await`).

### Echo server — many clients, one thread

```axle
use std::net::Socket;
use std::net::ServerSocket;

// A coroutine can't `await` in a loop (E0721), so a multi-message
// session recurses instead: handle one message, then fire the next
// round as a fresh coroutine the loop will drive. `close()` can raise
// `IOException`, so the coroutine declares it in its `!` set (the
// fire-and-forget caller never consumes the future, so nothing has to
// catch it).
async fn echoClient(peer : Socket) : void ! IOException {
    try {
        let msg : string = await peer.readAsync(1024);
        if (msg.length() == 0) {
            peer.close();          // peer hung up
            return;
        }
        await peer.writeAsync(msg);
        echoClient(peer);          // next round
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
        echoClient(peer);   // creates a Future, does NOT await it here
                            // — the loop drives it automatically
    }
}

fn main() : i32 ! IOException {
    echoServer(9000);
    return 0;
}
```

`echoClient(peer)` creates a new `Future<void>` without awaiting it.
The event loop picks it up on the next round. Thousands of clients
can be connected simultaneously; each is its own suspended coroutine,
costing only its heap frame.

---

## Files — use a thread, not the reactor

There is no `File` async verb. Concurrent file work runs in the thread
world: `spawn` a `Task` per file and `.join()` the results, so the OS
schedules the blocking reads across cores.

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
    let jobs  : Task<i32>[3];
    for (i of 0..3) { jobs[i] = spawn loadLines(paths[i]); }   // each starts now

    let total : i32 = 0;
    for (j of 0..3) { total = total + jobs[j].join(); }
    return total;
}
```

All three files are read concurrently, each on its own worker thread.
See [Files and I/O](../recipes/io-files.md) for the synchronous file
surface and [Multithreading](./multithreading.md) for the thread world.

---

## DNS

DNS lookups have no fd to watch, so they run on a worker thread:

```axle
use std::dns::dnsResolveAsync;

fn main() : i32 ! IOException {
    let hosts : string[] = [
        "api.example.com",
        "cdn.example.com",
        "db.example.com",
    ];
    // Array sizes are integer literals in Axle; size the future array to
    // the host count.
    let futures : Future<string>[3];
    for (i of 0..3) {
        futures[i] = dnsResolveAsync(hosts[i]);   // all lookups start now
    }
    // `await` inside a loop is fine here — `main` is a plain `fn`, not an
    // `async fn` (that is what E0721 restricts). Each await drives the loop.
    for (j of 0..3) {
        let ip : string = await futures[j];        // first IP, or "" on none
        Console::println(ip);
    }
    return 0;
}
```

All lookups run in parallel. Each `dnsResolveAsync` call spawns a
worker thread; the driving loop suspends until each resolves.

| Function | Returns | Notes |
|---|---|---|
| `dnsResolveAsync(host)` | `Future<string>` | First IP, or `""` on no result; `IOException` on failure (`use std::dns::dnsResolveAsync`) |

---

## HTTP

`HttpClient::getAsync` and `postAsync` run the full HTTP round-trip
(including DNS + TLS + body) on a worker thread:

```axle
use std::net::HttpClient;

// `! IOException`: minting a future with `getAsync` is itself a
// throwing call (its signature declares it), so the call sites need the
// error set; the per-future error at the `await` is handled by the `try`.
fn main() : i32 ! IOException {
    let urls : string[] = [
        "https://api.service-a.com/data",
        "https://api.service-b.com/data",
        "https://api.service-c.com/data",
    ];
    let futures : Future<string>[3];
    for (i of 0..3) {
        futures[i] = HttpClient::getAsync(urls[i]);   // all requests in flight
    }
    let ok : i32 = 0;
    for (j of 0..3) {                                 // plain fn: await-in-loop ok
        try {
            let body : string = await futures[j];
            if (body.length() > 0) { ok = ok + 1; }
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
| `HttpClient::postAsync(url, body)` | `Future<string>` | POST with body |

---

## Timeouts on any async I/O

`.timeout(ms)` works uniformly across all async I/O:

```axle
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

async fn reliableFetch(url : string) : string {
    try {
        return HttpClient::getAsync(url).timeout(3000);
    } catch e : TimeoutException {
        return "";
    } catch e : IOException {
        return "";
    }
}
```

If the deadline hits, the future is cancelled and `TimeoutException`
is thrown. The same `try`/`catch` catches both timeout and IO errors.

---

## Error handling

All async I/O errors are raised at the `await` site, so you handle
them exactly like synchronous errors:

```axle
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

Non-blocking sockets use the platform's event notification:
- **Linux/macOS**: `O_NONBLOCK` + `SOCK_NONBLOCK`; connect raises
  `EINPROGRESS`; the loop calls `poll(2)` watching for writability on
  the pending connect fd.
- **Windows**: blocking connect on a worker thread (same `Future<T>`
  semantics from the caller's perspective).

Each round the event loop calls `try_complete` on every pending IO
operation — a single non-blocking syscall attempt. Only if nothing
makes progress does it call `poll` / `WSAPoll` to park efficiently
until a fd is ready.

`poll(2)` is the key: it hands the kernel the whole list of fds the
suspended coroutines are waiting on and sleeps the *one* OS thread until
**any** of them becomes ready. One syscall watches a thousand sockets;
the thread burns no CPU while nothing is happening, then wakes and
resumes exactly the coroutines whose fds fired:

```text
  event loop (single OS thread)                fds the kernel watches
  ─────────────────────────────                ──────────────────────
  try_complete each pending op ──► none ready
  poll([fd₇, fd₉, fd₄, …])  ── sleeps ──►      fd₄ ─ socket, no data yet
        (thread parked, 0% CPU)                fd₇ ─ socket, no data yet
                                               fd₉ ─ socket ← bytes arrive!
  kernel returns: fd₉ readable  ◄──────────────┘
  resume coroutine C₉ from its saved __state
  loop again ──► poll([fd₇, fd₄, …])
```

Contrast the thread world, where a thousand blocked reads would mean a
thousand parked OS threads (a thousand stacks). Here it is one thread,
one `poll`, and a thousand cheap coroutine frames — which is why reactor
I/O scales to connection counts the thread world cannot.

### Offload workers (DNS, HTTP)

A fresh OS thread runs the blocking call and communicates the result
(success value or exception class + message) back to the event loop
via the task table. The calling coroutine suspends the instant the
offload thread is launched and resumes the instant the thread
finishes. Errors from the worker thread are raised on the consuming
thread at the `await`, so `try { await op } catch` works normally.

---

## See also

- [Multithreading and async](./multithreading.md) — two-worlds overview
- [Concurrency primitives](./concurrency-primitives.md) — locks and channels
- [`std/net` reference](../stdlib/reference/net.md) — Socket / ServerSocket / HttpClient API
- [`std/io` reference](../stdlib/reference/io.md) — File API
- [`std/net/dns` reference](../stdlib/reference/net_dns.md) — DNS functions
