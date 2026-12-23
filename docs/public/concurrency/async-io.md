---
title: "Async I/O"
description: "Waiting on sockets, DNS and HTTP in Axle: the ordinary blocking verb parks only its task, a spawned function hands back a Future<T>, and an epoll / kqueue / IOCP reactor serves the socket waits on one thread."
tags: ["futures", "io", "networking", "sockets"]
---

# Async I/O

Every verb of `std::net` and `std::dns` that waits is written as an ordinary
call. It parks its task while it waits, and in a function run by `spawn` it
waits without a stack. To start several waits at once, `spawn` the functions
that make them: each `spawn` answers a `Future<T>` you `await`, handle with
`try` / `catch`, and compose with other handles.

> **What this page covers:** the socket, DNS and HTTP verbs that wait · what
> backs each wait · timeouts and error handling across an `await` · what the
> reactor cannot do (regular files) · the runtime mechanism under both.

## Two backings, neither blocks a thread

A wait made in a spawned function is served by one of two mechanisms. Both let
the task park while the work is pending, and neither parks an OS thread of the
pool on a single operation.

```text
  a socket wait                        a name lookup
  ─────────────                        ─────────────
  fd set non-blocking                  no fd exists the reactor can watch
        │                                      │
        ▼                                      ▼
  registered with the OS queue         job queued to the offload pool
  (epoll / kqueue / IOCP)              (a worker runs the blocking call)
        │                                      │
        ▼                                      ▼
  event loop wakes the task            event loop wakes the task
  when the fd is reported ready        when the job publishes its result
```

- **Reactor I/O** (sockets). The socket is put in non-blocking mode and its
  fd is registered with the OS event queue: epoll on Linux, kqueue on
  macOS and the BSDs, IOCP on Windows. The event loop wakes the task
  the moment that fd is reported ready.
- **Offload workers** (DNS, a connect to a hostname or under
  `connectWithin`, and a read or write on a socket with `setTimeoutMillis`).
  The blocking call is queued to a pool of OS worker threads. The event loop
  wakes the task when the job publishes its result.

The difference matters for scale. Reactor I/O handles thousands of
simultaneous connections with no extra threads and no parked thread. Offload
work runs on a pool that keeps a few workers and grows past them on demand,
so a burst of DNS lookups drains in waves, each wave a worker, rather than
one lookup at a time.

A wait made on a stack (in `main`, or in a task whose body keeps one) goes to a
worker too.

File I/O never goes to the reactor. A regular file has no readiness to report,
so there is no fd to watch. Hand file work to a spawned task and
`await` the result. See [Files](#files-use-a-task-not-the-reactor).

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

// Nobody awaits the task of a client, so whatever it raises would be lost: it catches its own failures and declares nothing.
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

`accept`, `read` and `write` are served by the event loop's reactor, which
watches the server socket's fd and every client socket's fd at once. The moment
any of them is ready, the matching task advances. No thread is blocked. Every
client is its own task, and a waiting client
[costs one small heap block](./coroutines.md).

### Socket methods

| Method | Returns | Throws | Notes |
|---|---|---|---|
| `connect()` | `void` | `IOException` | TCP handshake; waits until connected. A **hostname** resolves and connects on an offload worker |
| `read(max)` | `string` | `IOException`, `IllegalArgumentException` | Reads up to `max` bytes (1 MiB at most); `""` means the peer closed. Received bytes holding a NUL are refused with `IllegalArgumentException` rather than copied; use `readBytes` for binary data |
| `write(data)` | `void` | `IOException` | Writes all bytes; waits until the send buffer took them |
| `ServerSocket.accept()` | `Socket` | `IOException` | Accepts the next incoming connection |

A `close()` from another task ends a waiting call with an `IOException`. A
socket that was never connected raises it at once. The rest of the surface
(streams, timeouts) is documented in the
[stdlib overview](../stdlib/overview.md).

`Socket.close()` can itself raise `IOException`. Its signature is
`void ! IOException`.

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

A session spends its life waiting, and
[needs no stack](./coroutines.md#which-bodies-need-no-stack) to do it: the task
of a silent client holds only what the body keeps.

---

## Files: use a task, not the reactor

A `File` wait is not served by the reactor. A regular file is not a socket. It has no
readiness to report, so there is no fd the reactor could watch. File work
therefore runs in tasks: `spawn` one per file and `await` the results.

**Three file reads.** The read blocks in the kernel, and it is made on the
carrier. The task that made it holds that carrier thread until the read
returns. Two such tasks that share a carrier read one after the other. Tasks
the pool spreads over several carriers read side by side. `spawn` gives each
read a task of its own while it waits, but overlap is a property of the
pool's placement, not a promise. Overlap for sockets comes from the reactor,
which has an fd to watch.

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

// `spawn`ing a throwing function carries its error set to the caller,
// so `main` re-declares `! IOException, FileNotFoundException`.
fn main() : i32 ! IOException, FileNotFoundException {
    let paths : string[3] = ["a.txt", "b.txt", "c.txt"];
    var jobs : Future<i32>[3];
    for (i of 0..3) { jobs[i] = spawn loadLines(paths[i]); }   // three tasks filed

    var total : i32 = 0;
    for (j of 0..3) { total = total + await jobs[j]; }
    return total;
}
```

The point of this shape is where the work happens, not how fast it runs.
Each `loadLines` runs in a frame that the caller's locals do not have to
survive, and the awaits report one number per file.

> **Note**: `reader.readLine()` answers `""` at end of file, but it also
> answers `""` for a blank line. Loop on `hasMoreLines()`, as above, and not
> on the length of the line. A check such as `while (!line.isEmpty())` would
> stop at the first blank line.

See [Files and I/O](../recipes/io-files.md) for the synchronous file surface,
and [Tasks](./tasks.md).

---

## DNS

A name lookup blocks for as long as the resolver takes, and it has no fd the
reactor could watch. It therefore runs on the offload pool. `spawn` it to have
several lookups in flight:

```axle
use std::dns::dnsResolve;

fn main() : i32 ! IOException {
    let hosts : string[] = [
        "api.example.com",
        "cdn.example.com",
        "db.example.com",
    ];
    // Array sizes are integer literals in Axle, so size the handle array
    // to the host count.
    var lookups : Future<string>[3];
    for (i of 0..3) {
        lookups[i] = spawn dnsResolve(hosts[i]);   // all lookups queued now
    }
    for (j of 0..3) {
        let ip : string = await lookups[j];        // first IP, or "" on none
        println(ip);
    }
    return 0;
}
```

All three lookups are submitted before the first is awaited. They drain as
the pool's workers free up. The pool keeps four workers for good and starts
another when a job arrives while every worker is busy. The lookups therefore
overlap up to the pool's ceiling rather than four at a time. The driving
loop is parked, not spinning, the whole time.

| Function | Returns | Throws | Notes |
|---|---|---|---|
| `dnsResolve(host)` | `string` | `IOException` | First IP address, or `""` when the lookup has no result. `spawn` answers a `Future<string>` and failures raise at the `await` |
| `dnsResolveAny(host)` | `bool` | none | Whether the name resolves at all |

---

## HTTP

The HTTP verbs are ordinary calls that answer an `HttpResponse`. To run several
requests at once, `spawn` a function that makes one:

```axle
use std::net::HttpClient;

fn fetch(url : string) : string ! IOException {
    return new HttpClient().get(url).body();
}

// `! IOException`: spawning a throwing function carries its error set to the
// caller. The per-request error at the `await` is handled by the `try`.
fn main() : i32 ! IOException {
    let urls : string[] = [
        "https://api.service-a.com/data",
        "https://api.service-b.com/data",
        "https://api.service-c.com/data",
    ];
    var pending : Future<string>[3];
    for (i of 0..3) {
        pending[i] = spawn fetch(urls[i]);   // all three filed as tasks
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

The task answers the body as text. The response owns its buffer, so it is read
and released inside the task that made the request.

**Three requests.** Each blocking step of an exchange (the connect, the reads,
the writes) parks the task while the kernel works. The three round-trips
therefore overlap: while one task waits on the kernel, its carrier runs
whatever else it holds.

The overlap is not a guarantee of one core per request. The three are handed
to the carrier pool and taken by whichever carriers are free. On a machine
with spare cores each may parse on a thread of its own.

A program whose wall-clock time is dominated by HTTP *processing*, rather
than round-trips, wants a thread it does not share. Put each exchange on its
own platform thread with `Thread::run(f, args...)`, `.join()` the handles,
and hand each result back through a channel or a `Shared<T>`. A `Thread`
returns no value. See [Tasks and threads](./tasks-and-threads.md#a-thread).

**TLS.** Both `http://` and `https://` are served. TLS verifies the server
against a trust store compiled into the runtime (`webpki-roots`), not the
operating system's store. A program that connects on one machine therefore
connects on all of them. A certificate the store does not vouch for raises
`IOException` with the reason.

---

## Timeouts

`.timeout(ms)` works on every `Future<T>`. On the handle of a spawned call it
bounds the **wait**, not the work: the caller stops waiting, and the call runs
on to its own end with its result dropped. To end the work itself, set the
deadline where the work is:

| Wait | Deadline |
|---|---|
| Connect | `socket.connectWithin(ms)` |
| Read and write | `socket.setTimeoutMillis(ms)`, set after connecting |
| Accept | `close()` the listener from another task |
| HTTP request | `HttpRequest.timeoutMillis(ms)` |

```axle
use std::net::HttpClient;
use std::dns::dnsResolve;

fn reliableResolve(host : string) : string {
    try {
        let lookup : Future<string> = spawn dnsResolve(host);
        // `.timeout(ms)` gives the `await` its deadline.
        return await lookup.timeout(5000);
    } catch e : TimeoutException {
        return "";
    } catch e : IOException {
        return "";            // the lookup itself can fail, too
    }
}

// HTTP carries its own deadline, set on the request. It ends the exchange
// itself, and bounds a peer that accepts and then says nothing.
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

When the deadline of a `.timeout(ms)` hits, `TimeoutException` is thrown and the
handle is spent. A request deadline surfaces as `IOException`.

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

You can also let the error propagate by declaring it in the `!` set of the
function.

---

## Under the hood

### Reactor I/O (sockets)

Non-blocking sockets use the platform's event notification: epoll on Linux,
kqueue on macOS and the BSDs, IOCP on Windows.

- **Unix**: the fd is set non-blocking and registered with the event queue.
  A connect that would block reports `EINPROGRESS`, and the fd is then
  watched for writability.
- **Windows**: the same handle-based registration, against the platform's
  completion queue. From the caller's side the `Future<T>` is identical.
  Only the platform seam differs.

The fd is registered with the OS event queue **once, as a oneshot**, keyed by
the handle. A round of the event loop then attempts only the handles the
kernel reported ready. It does not rescan every pending operation.

An attempt that returns `WouldBlock` re-arms its oneshot. An attempt that completes
releases the key it was waiting on. A handle's registration goes with its
last key. Several futures may wait on one handle, and a ready handle names
all of them.

The event queue holds the interest set inside the kernel. It sleeps the OS
thread until **any** registered fd becomes ready, then returns just the ready
ones. One wait watches a thousand sockets.

The thread uses no CPU while
nothing is happening, then wakes and resumes exactly the tasks whose fds
fired.

```text
  event loop (one OS thread)                   kernel interest set
  ──────────────────────────                   ───────────────────
  attempt the fds reported ready ──► none left
  wait(timeout)             ── sleeps ──►      fd4 : socket, no data yet
        (thread parked, no CPU burned)         fd7 : socket, no data yet
                                               fd9 : socket, bytes arrive!
  kernel returns: [handle9]     ◄──────────────┘
  attempt handle9: complete, disarm fd9
  resume task T9 from its saved state
  loop again ──► wait(timeout)
```

The wait is bounded by the nearest pending timer deadline and, failing
that, by a short ceiling. A timer therefore never oversleeps. A
passively-ready dependency (a task await, a queued offload job) is re-checked
promptly, even though no fd will ever fire for it.

Compare a thousand blocking reads. Each one holds a worker of the offload pool
for as long as it waits, and past the ceiling the others queue behind it. Here it
is one thread, one kernel wait and a thousand small frames.

Each carrier has its **own** event queue and its own
task table, so two loops never contend.

### Offload workers

A pool of OS worker threads drains a shared job queue. A worker runs the
blocking call and publishes the result (a success value, or an exception
class and message) into the job's slot. The event loop polls that slot.

| Parameter | Value | Meaning |
|---|---|---|
| Core workers | 4 | kept for the life of the process |
| Ceiling | 256 | a worker is added when a job arrives and every worker is busy, up to this bound |
| Idle retirement | 10 s | a worker beyond the core count that stays idle this long leaves |

A worker is reused across jobs; it is not one thread per operation. A call
past the ceiling waits its turn.

The calling task parks the instant
the job is submitted and resumes once the slot is filled. Errors from the
worker are raised on the consuming thread, in the frame that waits, so
`try` / `catch` around the call works as usual.

Socket calls made on a stack share this pool. A `connect`, `accept`, read or
write made from such a frame is queued to it, and parks the task while it runs,
which keeps the carrier free to run the tasks that share its thread.

The stdlib's own blocking submits are what reach this pool: the lookups, the
socket waits listed above and `Process.waitFor`. An ordinary blocking call in
your own Axle code (a file read or write, a call into C) is not submitted. It
holds the carrier it was made on.

The pool starts on the first offload and is never torn down. A program that
never offloads pays for no worker at all.

---

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| Reactor wait on a regular file | Not provided | A file has no readiness to watch. Use `spawn` and `await` (see [Files](#files-use-a-task-not-the-reactor)) |
| `.timeout(ms)` on a spawned call | Stops the wait, not the work | A task cannot be cancelled from outside. Set the deadline on the socket or the request |
| Socket waits made on a stack | Hold an offload worker for as long as they wait | The pool holds at most 256 workers. Past that, later blocking calls (a write that would unblock a peer included) queue behind waits that may never end. Give each connection a spawned function that needs no stack, whose waits hold no worker |

## See also

- [Tasks and threads](./tasks-and-threads.md): how to pick between a call, a task and a thread
- [Futures and `await`](./futures.md): the handle, its one verb, and `.timeout(ms)`
- [How a task waits without a stack](./coroutines.md): why a waiting socket costs a heap frame
- [Concurrency primitives](./concurrency-primitives.md): locks and channels
- [Concurrency recipes](../recipes/concurrency.md): short programs for the common jobs
- [Stdlib overview](../stdlib/overview.md): the `std::net`, `std::io` and `std::dns` surface
- [Files and I/O](../recipes/io-files.md): the synchronous file recipes
