---
title: "Sockets, DNS and HTTP"
description: "Waiting on sockets, DNS and HTTP in Axle: ordinary calls that park their task, who does the waiting for each of them (the event loop, a worker, or the thread itself), deadlines, and errors at the await."
tags: ["networking", "sockets", "dns", "http", "futures"]
---

# Sockets, DNS and HTTP

You wait on the network with ordinary calls: `peer.read(4096)`,
`dnsResolve(host)`, `client.get(url)`. The call returns when the answer is
there. To have several waits under way at once, `spawn` the functions that make
them, then `await` each `Future<T>`.

> **What this page covers:** who does the waiting for each call · sockets, DNS
> and HTTP, with a program for each · why files are different · deadlines · errors
> at the `await` · what the runtime does underneath.

## Who does the waiting

While a call waits, something has to notice that the answer came. It is one of
three, and it decides how many waits a program can hold at once.

| Who waits | How | What it holds |
|---|---|---|
| The **event loop** | it asks the system to be told when the socket is ready | no thread, whatever the number of sockets |
| A **worker** | a thread of a second pool makes the blocking call | one worker per wait, 256 at most |
| The **carrier** | the thread that runs your task blocks in the call | every other task on that thread |

With the first two, your task is parked and its carrier runs other tasks. With
the third, nothing else runs on that carrier until the call returns.

Which one you get depends on the call, and on whether the function that makes it
[needs a stack](./coroutines.md#which-bodies-need-no-stack):

| The call | In a spawned function that needs no stack | On a stack |
|---|---|---|
| `accept()`, `read()`, `write()` | event loop | worker |
| `connect()` to an address such as `"10.0.0.4"` | event loop | worker |
| `connect()` to a name, `connectWithin(ms)` | worker | worker |
| `read()`, `write()` after `setTimeoutMillis(ms)` | worker | worker |
| `dnsResolve(host)`, `dnsResolveAny(host)` | worker | worker |
| an `http://` request | worker | worker |
| an `https://` request | carrier | carrier |
| a read or a write on a pipe or a terminal | worker | worker |
| a read or a write on a regular file | carrier | carrier |

`main` runs on a stack, and so does whatever it calls without `spawn`. A server
that keeps many quiet connections therefore serves each one in a spawned function
that needs no stack.

```text
  event loop                           worker
  ──────────                           ──────
  the socket is non-blocking           nothing the system can watch,
        │                              or a deadline to count
        ▼                                      │
  registered with the system                   ▼
  (epoll / kqueue / IOCP)              the call is queued to the pool
        │                              and a worker blocks in it
        ▼                                      │
  the socket is ready                          ▼
        │                              the worker publishes the result
        ▼                                      │
  the task goes on                             ▼
                                       the task goes on
```

---

## Sockets

```axle
use std::net::Socket;
use std::net::ServerSocket;

fn serve(port : i32) : void ! IOException {
    let srv : ServerSocket = new ServerSocket(port);
    srv.bind();
    while (true) {
        let peer : Socket = srv.accept();
        spawn handleClient(peer);                     // one task per client
    }
}

fn buildResponse(req : string) : string {
    return "HTTP/1.1 200 OK\r\nContent-Length: " + req.length + "\r\n\r\n" + req;
}

// Nobody awaits a client's task, so what it raised would be lost: it catches its
// own failures and declares nothing.
fn hangUp(peer : Socket) : void {
    try {
        peer.close();
    } catch e : IOException {
        // the peer is already gone
    }
}

fn handleClient(peer : Socket) : void {
    try {
        let req  : string = peer.read(4096);
        let resp : string = buildResponse(req);
        peer.write(resp);
        hangUp(peer);
    } catch e : IOException | IllegalArgumentException {
        hangUp(peer);
    }
}

fn main() : i32 ! IOException {
    serve(8080);
    return 0;
}
```

Each client is a task of its own. `handleClient` needs no stack, so its `read` and
`write` wait on the event loop: a quiet client holds no thread, only
[one small heap block](./coroutines.md).

`serve` is called by `main`, on a stack, so its `accept` holds one worker. There is
one listener, so that is one worker for the whole server.

### Socket methods

| Method | Returns | Throws | Notes |
|---|---|---|---|
| `connect()` | `void` | `IOException` | Waits until connected. A name is resolved first |
| `read(max)` | `string` | `IOException`, `IllegalArgumentException` | Reads up to `max` bytes (1 MiB at most); `""` means the peer closed. Received bytes holding a NUL are refused with `IllegalArgumentException` rather than copied; use `readBytes` for binary data |
| `write(data)` | `void` | `IOException` | Waits until the system took every byte |
| `ServerSocket.accept()` | `Socket` | `IOException` | Waits for the next connection |

A `close()` from another task ends a waiting call with an `IOException`. A
socket that was never connected raises it at once. `close()` can raise
`IOException` too, which is why the program above closes in a `try`.

The rest of the surface (streams, addresses) is in the
[stdlib overview](../stdlib/overview.md).

### Echo server: a session that loops

A session that answers many messages is a loop in a spawned function:

```axle
use std::net::Socket;
use std::net::ServerSocket;

fn hangUp(peer : Socket) : void {
    try {
        peer.close();
    } catch e : IOException {
        // the peer is already gone
    }
}

// Declares nothing: nobody awaits this task, so it answers for its own
// failures.
fn echoClient(peer : Socket) : void {
    try {
        var msg : string = peer.read(1024);
        while (msg.length > 0) {
            peer.write(msg);
            msg = peer.read(1024);
        }
    } catch e : IOException | IllegalArgumentException {
        // connection error: fall through to the close
    }
    hangUp(peer);
}

fn echoServer(port : i32) : void ! IOException {
    let srv : ServerSocket = new ServerSocket(port);
    srv.bind();
    while (true) {
        let peer : Socket = srv.accept();
        spawn echoClient(peer);
    }
}

fn main() : i32 ! IOException {
    echoServer(9000);
    return 0;
}
```

A session spends its life waiting. A loop that waits needs no stack either, so a
silent client costs what the body keeps, `peer` and `msg`, and no thread.

---

## DNS

The system's resolver only knows how to block, so a lookup always takes a worker.
Your task is parked meanwhile. `spawn` the lookups to have several under way:

```axle
use std::dns::dnsResolve;

fn main() : i32 ! IOException {
    let hosts : string[] = [
        "api.example.com",
        "cdn.example.com",
        "db.example.com",
    ];
    var lookups : Future<string>[3];
    for (i of 0..3) {
        lookups[i] = spawn dnsResolve(hosts[i]);
    }
    for (j of 0..3) {
        let ip : string = await lookups[j];   // first address, or "" when there is none
        println(ip);
    }
    return 0;
}
```

The three lookups overlap, one worker each. The pool keeps four workers and adds
one when a call finds them all busy, up to 256.

| Function | Returns | Throws | Notes |
|---|---|---|---|
| `dnsResolve(host)` | `string` | `IOException` | First address, or `""` when the name has none |
| `dnsResolveAny(host)` | `bool` | none | Whether the name resolves at all |

---

## HTTP

A request is an ordinary call that answers an `HttpResponse`. To run several at
once, `spawn` a function that makes one:

```axle
use std::net::HttpClient;

fn fetch(url : string) : string ! IOException {
    return new HttpClient().get(url).body();
}

fn main() : i32 {
    let urls : string[] = [
        "http://service-a.internal/data",
        "http://service-b.internal/data",
        "http://service-c.internal/data",
    ];
    var pending : Future<string>[3];
    for (i of 0..3) {
        pending[i] = spawn fetch(urls[i]);
    }
    var ok : i32 = 0;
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

`fetch` answers the body, not the response: the response owns its buffer, and it is
released inside the task that made the request.

The three round-trips overlap. Each task is parked while its request connects,
sends and reads, and a worker does the waiting.

**`https://` holds the carrier.** The encrypted connection waits on the thread that
runs your task, so two `https://` requests on one carrier run one after the other,
and nothing else runs there meanwhile. When that matters, give the exchange a
thread of its own with `Thread::run(f, args...)` and hand the result back through a
channel. See [Tasks and threads](./tasks-and-threads.md#a-thread).

**Certificates.** The server is checked against a trust store compiled into the
program, not the one of the machine: a program that connects here connects
everywhere. A certificate the store does not vouch for raises `IOException` with
the reason.

---

## Files are different

A regular file has nobody to wait for: the disk answers. So a read or a write on it
runs in place, on the carrier, because handing it to a worker would cost more than
the call.

A pipe, a FIFO or a terminal is not like that. It answers when somebody writes, and
that may be another of your tasks, so a worker does the waiting. Opening a FIFO still
holds the carrier until the other end is opened.

To read several files, `spawn` one task per file. The reads run side by side when the pool puts
the tasks on different carriers, and one after the other when two share one. Do
not count on the overlap.

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn loadLines(path : string) : i32 ! IOException, FileNotFoundException {
    let reader : BufferedReader = new BufferedReader(new FileInputStream(path));
    defer reader.close();
    var n : i32 = 0;
    while (reader.hasMoreLines()) {
        reader.readLine();
        n = n + 1;
    }
    return n;
}

// What `loadLines` raises arrives at the `await`, so `main` declares it too.
fn main() : i32 ! IOException, FileNotFoundException {
    let paths : string[3] = ["a.txt", "b.txt", "c.txt"];
    var jobs : Future<i32>[3];
    for (i of 0..3) { jobs[i] = spawn loadLines(paths[i]); }

    var total : i32 = 0;
    for (j of 0..3) { total = total + await jobs[j]; }
    return total;
}
```

> **Note**: `readLine()` answers `""` at the end of the file and for a blank line,
> and raises `IOException` when the read fails. Loop on `hasMoreLines()`, as above,
> and not on the length of the line.

See [Files and I/O](../recipes/io-files.md) for the rest of the file surface.

---

## Timeouts

There are two deadlines, and they do not stop the same thing.

- `.timeout(ms)` on a handle stops **your wait**. The work runs on to its own end,
  and its result is dropped.
- A deadline set on the socket or the request stops **the work**.

| To stop | Set |
|---|---|
| A connect | `socket.connectWithin(ms)` |
| A read or a write | `socket.setTimeoutMillis(ms)`, set after connecting |
| An `accept()` | `close()` the listener from another task |
| An HTTP request | `HttpRequest.timeoutMillis(ms)` |

```axle
use std::net::HttpClient;
use std::dns::dnsResolve;

fn reliableResolve(host : string) : string {
    try {
        let lookup : Future<string> = spawn dnsResolve(host);
        return await lookup.timeout(5000);
    } catch e : TimeoutException {
        return "";
    } catch e : IOException {
        return "";            // the lookup itself can fail, too
    }
}

// The deadline is the request's own, so a server that accepts and then says
// nothing does not hold it.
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

The two do not raise the same exception. A `.timeout(ms)` that expires raises
`TimeoutException`, and the handle is spent. A socket or a request that runs out of
time raises `IOException`.

---

## Error handling

What a spawned function raises arrives at the `await` of its handle:

```axle
use std::net::HttpClient;

fn fetch(url : string) : string ! IOException {
    return new HttpClient().get(url).body();
}

fn safeGet(url : string) : string {
    try {
        let pending : Future<string> = spawn fetch(url);
        return await pending;
    } catch e : IOException {
        return "error: " + e.message;
    }
}
```

A function that does not catch it declares it in its `!` set, as any other call
would ask.

---

## Under the hood

### The event loop

Each carrier has its own loop and its own event queue: epoll on Linux, kqueue on
macOS and the BSDs, IOCP on Windows. Two loops share nothing.

A call first tries its operation. When the socket is not ready, it registers the
socket with the queue and parks the task. The loop runs the other tasks, and when
none is left to run it asks the system to sleep until a socket is ready.

```text
  event loop (one per carrier)                 the system
  ────────────────────────────                 ──────────
  no task left to run
  wait(until the next timer) ── sleeps ──►     socket 4 : no data yet
        (no CPU used)                          socket 7 : no data yet
                                               socket 9 : bytes arrive
  answer: [socket 9]     ◄─────────────────────┘
  try the read of socket 9: complete
  the task that waited on it goes on
  loop again
```

The system names only the sockets that are ready, so a loop that watches a
thousand of them does work for the few that moved. Several tasks may wait on one
socket: each is told.

The sleep ends at the nearest timer, and after a short time in any case, because
the result of a worker or of another task comes through no socket.

### The workers

A worker takes a call from the queue, blocks in it, and publishes the result: a
value, or an exception. The exception is raised in the task that waits, so `try` /
`catch` around the call works as usual.

| Parameter | Value | Meaning |
|---|---|---|
| Kept workers | 4 | they stay for the life of the process |
| Most workers | 256 | one is added when a call finds every worker busy, up to this bound |
| Idle time | 10 s | a worker beyond the four that stays idle this long leaves |

Past 256, a call waits for a worker to be free. The pool starts with the first call
that needs it, so a program that never does pays for no worker.

---

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| A regular file whose read parks its task | Not provided | The read holds the carrier. `spawn` one task per file (see [Files are different](#files-are-different)) |
| An `https://` request that parks its task | Not provided | It holds the carrier. Give a long exchange its own `Thread` |
| Stopping a spawned call from outside | Not provided | `.timeout(ms)` stops the wait only. Set the deadline on the socket or the request |
| Waits made by workers | 256 at once | Past that, later calls queue, a write that would unblock a peer included. Serve each connection in a spawned function that needs no stack |

## See also

- [Tasks and threads](./tasks-and-threads.md): how to pick between a call, a task and a thread
- [Futures and `await`](./futures.md): the handle, its one verb, and `.timeout(ms)`
- [How a task waits without a stack](./coroutines.md): what a waiting task keeps
- [Concurrency primitives](./concurrency-primitives.md): locks and channels
- [Concurrency recipes](../recipes/concurrency.md): short programs for the common jobs
- [Stdlib overview](../stdlib/overview.md): the `std::net`, `std::io` and `std::dns` surface
- [Files and I/O](../recipes/io-files.md): reading and writing files
