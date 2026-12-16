# `std/net` — sockets, HTTP and TLS, + `std/net/dns`

**What it is.** Sockets, HTTP, TLS and DNS. **Why it matters.** Each network operation either returns or throws `IOException`, so a failed connection is visible at its call site. **How to use it.** Start from the socket or HTTP class you need, and read the note on its async verbs.

A socket reaches the network through a small stack of layers. Each layer
answers one question, and the layer above it never sees the one below.

```text
  HttpClient / HttpRequest          HTTP framing, redirects, headers     axle/net/http*.axle
        │
  Wire (handle + secure?)           one read or write surface            axle/net/net.axle
        │
  SocketInputStream / Output        byte streams over a Socket           axle/net/net.axle
        │
  Socket / ServerSocket             the connection and its table         native/net/
        │
  sys_unix · sys_windows            BSD sockets / Winsock                native/net/sys/
```

A small blocking client looks like this:

```axle
use std::net::Socket;
use std::net::SocketInputStream;

fn firstByte(host : string) : i32 ! IOException {
    let sock : Socket = new Socket(host, 80);
    sock.connect();
    sock.getOutputStream().writeString("GET / HTTP/1.0\r\n\r\n");
    let inp : SocketInputStream = sock.getInputStream();
    let first : i32 = inp.read();    // -1 at end of stream
    sock.close();
    return first;
}
```

## `class Socket : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(host, port)` | `(string, i32)` | — |
| `connect` | `() : void` | `IOException` (including a port outside `0..=65535`) |
| `getInputStream` | `() : SocketInputStream` | `IOException` |
| `getOutputStream` | `() : SocketOutputStream` | `IOException` |
| `isConnected` | `() : bool` | — |
| `getInetAddress` | `() : string` — the peer's address as the connection reached it (`getpeername`), whatever name the connect was given; the host as written before a connection lands | — |
| `getPort` | `() : i32` | — |
| `setTimeoutMillis(millis)` | `(i32) : void` — bounds every later blocking read and write; `0` restores the OS default | `IOException` |
| `connectWithin(millis)` | `(i32) : void` — connect under a deadline covering the name resolution **and** the connect; `0` keeps the default network deadline | `IOException` |
| `close` | `() : void` | `IOException` |
| `connectAsync` | `() : Future<void>` | `IOException` |
| `readAsync(max)` | `(i32) : Future<string>` | `IOException`, `IllegalArgumentException` |
| `writeAsync(data)` | `(string) : Future<void>` | `IOException` |

`connectAsync` / `readAsync` / `writeAsync` are the readiness-driven async
verbs (libuv-style): the socket is put in non-blocking mode and its handle is
armed on the thread's OS event queue (`io_poller`: epoll / kqueue / event
ports / IOCP) while the awaiting machine is parked — IO never blocks the
loop's thread. Impl in `axle_stdlib/native/net/async_io.rs`, with the pending
connect in `connect.rs`.

- **One connect strategy on every platform.** The connect is started
  non-blocking and watched writable, and the verdict is the socket's own
  `SO_ERROR`, never the readiness alone.
- **A hostname is resolved on an offload worker.** A `connectAsync` on a
  *hostname* resolves and connects there, because a name lookup must not run
  on the event-loop thread — under the same network deadline the blocking
  verbs use (`timeout::resolve_with_timeout`), as `dnsResolveAsync` is.
- **A NUL in the payload is `IllegalArgumentException`, not EOF.** The chunk
  goes through the validating byte bridge, which refuses an interior NUL: the
  payload is also read as a C string at the libc boundary (`Console::print`
  stops there). `readAsync` declares the class beside `IOException`, so a
  caller that catches only the transport failure does not run on over it.
  Binary payloads belong on `SocketInputStream.readBytes`, which moves bytes
  unchanged.

See the "IO as futures" section of [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md).

**A socket's connection is its table.** A `Socket` holds the connection in a
shared slot: connected means the slot holds a `Sock`, and a connect — blocking
or async, by address or by name — installs into that slot when it lands, never
through the handle it started from, so a program that releases the handle
while the connect is in flight leaves the connect nothing to write through.
Whether the descriptor is non-blocking is the `Sock`'s own fact, not its
holder's. A pending async op holds its own `Arc<Sock>` rather than reading the
handle on every attempt.

**`close()` ends a parked async op.** A `Socket.close()` or
`ServerSocket.close()` that finds the descriptor still shared — a `readAsync`
or an `acceptAsync` parked on it, on any carrier — tells the runtime
(`Sock::abandon` → `axle_io_abandon_socket`): every carrier that armed the
socket attempts its futures again, they find it closed and settle with an
`IOException`, and the last of them to drop the `Sock` closes the descriptor.
The reactor registration is always released on the thread whose queue holds
it, since the last owner of a socket a pending future holds is that future,
dropped by the carrier that settles it
([`../concurrency/io-reactor.md`](../concurrency/io-reactor.md)).

**A refusal is worded once.** Every refusal a socket verb or a byte stream
raises reads `<subject>: <reason>` — the subject the verb (`connect`,
`readAsync`, `bind`, `accept`, `flush`, `dnsResolve`) or the stream class
(`SocketOutputStream`) the program called, the reason one entry of the
`Refusal` table in `axle_stdlib/native/net/refusal.rs`: the socket was closed,
it is closed or not connected, the peer closed the connection, an invalid
handle, a lookup, connect or bind failure carrying the host or port, or a
failure carrying the layer's own wording. The blocking `connect()` and the
async `connectAsync()` word a lookup or a connect failure through the same
entries, the blocking one against `host:port`. The class names a refusal or an
invalid-handle message carries are the table in
`axle_stdlib/native/class_names.rs`. `SysError`'s two close errors render
through the same table, so "the socket was closed" is spelled in one place
whichever path meets it.

## Where the operating system is, and where it is not

The group speaks TCP through its own seam — raw sockets on `libc` (unix) and
Winsock 2 (Windows) — and names no `std::net` type. That is a link-edge
decision rather than a style one: the object carrying the stdlib's `extern
"C"` entry points names every `std` symbol it reaches, and the linker follows
one such edge into `std`'s codegen unit — panic hook, DWARF backtrace reader,
symbol demangler — in **every** compiled Axle program, whether or not it opens
a socket.

| Where | Holds |
|---|---|
| `native/net/sys/sys_unix/` | every unix socket call, `sockaddr` layout, `getaddrinfo`, `errno` wording |
| `native/net/sys/sys_windows/` | the same for Winsock, plus `WSAStartup` |
| `native/net/sys/mod.rs` | the operations above the seam, and `SysError` |
| `native/net/sys/sock.rs` | `Sock` — an owned handle closed once, carrying its close marks |
| `crates/5-stdlib/axle_stdlib/native/net/sys/sock_shared.rs` | the per-direction close marks, and the `Lease` that keeps a descriptor open for a worker |
| `native/net/sys/blocking_wait.rs` | `BlockingWait` — the sliced readiness wait a worker runs |
| `native/net/blocking.rs` | routing the blocking calls — the four socket verbs, name lookups, reachability probes, `Process.waitFor` — off the carrier |
| `native/net/addr.rs` | addresses as octets, and their canonical RFC 5952 text |
| `axle/net/dns.axle` | reading an address *out of* text — arithmetic over bytes, so it needs no native shim at all |

`check_platform_cross.sh` holds the line: a unix-only call outside the seam
breaks Windows silently, and a Windows-only one breaks unix just as silently.

The two properties a socket is given at creation, rather than assumed: it is
close-on-exec / non-inheritable, so a spawned child does not keep a connection
alive after the program that opened it is gone; and a write to a closed peer
reports an error instead of raising `SIGPIPE`, whose default disposition ends
the process.

## Blocking calls leave the carrier

Four verbs block in the kernel: `Socket.connect` / `connectWithin` (a name
lookup, then the handshake), `SocketInputStream.readInto` and everything above
it, `SocketOutputStream.writeFrom` and everything above it, and
`ServerSocket.accept`. On a **carrier** the calling thread runs several tasks,
so a call made in place starves every sibling until the kernel answers — the
client task of a loopback server never reaches its `connect`.

Each of the four is handed to the runtime's worker pool through
`axle_runtime::blocker::hand_off_blocking`: the submitting task parks and the
carrier keeps running its other tasks.

- The routing lives in `native/net/blocking.rs` and nowhere else, so a new
  blocking verb cannot route differently by accident.
- The connect's body — resolve, walk the addresses, wait out the handshake —
  sits in `native/net/connect.rs` beside the in-flight one, so that a reader
  who follows the verb finds both.
- A thread with nothing else filed — a synchronous `main`, a unit test — makes
  the call in place.

The `…Async` verbs are deliberately **not** routed: they drive the reactor on an
already non-blocking descriptor, and handing each readiness poll to a worker
would spend a worker per tick.

**A blocking wait holds its worker for as long as it waits.** The sliced wait
below keeps the worker between slices, so an `accept()` with no client or a
read from a silent peer occupies one for as long as the peer takes. Past
`OFFLOAD_POOL_MAX` such waits every later blocking call queues behind them — a
write included, so a blocking-socket server holding more idle connections than
the ceiling stalls with the bytes that would wake its readers still queued.
The `…Async` verbs hold no worker, which is the shape a server with that many
connections needs. Parking a blocking verb's task on reactor readiness instead
of a worker is open work.

**A non-blocking descriptor is tried in place first.** A socket an async verb
switched to non-blocking may be read or written through the streams too, and
there `readInto` / `writeFrom` attempt the call on the carrier before anything
else: what has already arrived, or what the send buffer takes now, needs no
worker and no copy, and only a would-block leaves the carrier.

**On the worker, every blocking read and write waits in slices**, whatever the
descriptor's mode (`sys::BlockingWait`, `native/net/sys/blocking_wait.rs`). It
waits for readiness for at most `POLL_SLICE_MILLIS` at a time — `select` on
Windows, `poll` on unix — and enters `recv` or `send` only once the descriptor
reports ready, so no call sits in the kernel where a close cannot reach it:
Winsock's `shutdown` does not wake a `recv` already blocked in another thread.
A "would block" after readiness — another reader took the bytes — waits again.

A blocking write is made non-blocking first: `SocketOutputStream.writeFrom`
switches the descriptor to non-blocking (the mode `Sock` tracks) before it
sends, so the kernel takes what fits and the rest waits in the sliced loop. A
blocking `send` of more than the send buffer holds would sleep inside the
kernel until the peer drained it, out of reach of the close mark.

- **The close marks, one per direction.** `Socket.close()` raises both
  (`Sock::mark_closed`) before it shuts the descriptor down, and the last
  owner's `Drop` raises both too. `SocketInputStream.close()` raises the read
  mark alone and `SocketOutputStream.close()` the write mark alone, each with
  its `shutdown` — the write mark because Winsock's `shutdown(Send)` does not
  wake a write parked on a peer that never reads, and a closed output stream is
  owed the end of the writes under it. The worker reads its direction's mark
  between slices and again just before the syscall: a read it reaches ends as
  **end of stream (`0`)**, a write with an error (`SysError::Closed`, an
  `IOException` at the surface — `SysError::AlreadyClosed`, worded "the socket
  is closed", when the mark was up before the write began, so a call made on a
  socket already given up is not reported as a close that interrupted a wait).
  A read error the read mark explains is end of stream as well — Winsock
  answers a shut-down socket with `WSAESHUTDOWN` rather than `0`, and the
  answer must not depend on whether `select` reports a locally shut-down socket
  as readable.
- **The timeout.** The bound `setTimeoutMillis` sets is counted by the worker's
  loop, not left to the kernel, because a readiness wait does not honour
  `SO_RCVTIMEO` / `SO_SNDTIMEO`. Expiry is `SysError::TimedOut`; a write's bound
  restarts after each partial send, as the kernel's own send deadline does — a
  peer draining slowly is not a peer that stopped.

### What crosses to the worker

The closure, a lease on the descriptor (which also reads the close marks) and
the bound — never the `Sock`: the last owner's drop releases the reactor
registrations of the thread it runs on, and a worker armed none.

- **A lease keeps the descriptor open without owning it.** `Sock::blocking_wait`
  takes one from the state `Sock` shares with its workers (`SockShared`).
  When the last `Sock` part drops under a worker — its task torn down mid-wait —
  `Drop` still raises the marks and releases the reactor registration on its own
  thread, but leaves `close(2)` to the last lease. Without that, the handle
  number returned to the system while the worker could still pass it to a `recv`
  or a `send`, and a concurrent open that reused it had a stranger read or write
  its socket. The owner bit and the lease count are one atomic word, so the
  owner's release and the last lease's drop decide on a single read-modify-write
  which of them closes, once.

- **The descriptor's owner stays in the task's frame.** The shared owner — an
  `Arc<Sock>` — is cloned out of the stream's table under the lock, and the
  **lock is released before the park**. The clone lives in the task's own
  frame, which survives the parking, so the descriptor cannot be freed while a
  worker is inside its `recv` or `send`.
- **The lock is held for the pointer copy only.** The exclusion with a sibling
  `close()` never spans the wait: a sibling that wants the same socket runs on
  the thread the park stopped, and that same thread is the one whose round
  would settle the call — so a lock held across the park is a lock no one left
  can release.
- **`close(2)` happens when the last holder goes**: the reactor disarm with the
  last `Sock` part (the plain `Socket.close()` when no call is in flight, the
  parked call's own frame when one is), the descriptor's close with the last
  lease when a worker is still inside its wait.
- **Only the count comes back.** The handle is the scalar a `Sock` answers
  with, never the `Sock` itself, so the worker hands nothing back but the
  count.
- **The buffer is copied.** A borrowed buffer cannot cross a `'static` closure,
  so a read or a write owns a copy of it — one allocation and one copy per
  call, against the syscall it wraps.

## `class SocketInputStream : Closeable` / `class SocketOutputStream : Closeable`

The blocking socket byte streams, obtained from `Socket.getInputStream()`
/ `getOutputStream()`. Each carries a single `handle : i64`.

They carry `std/io`'s `InputStream` / `OutputStream` method shapes exactly
but do not declare conformance: **a handle-backed class cannot implement a
trait**, because trait dispatch hands the receiver as a pointer while a
handle class's methods take the `i64`. Matching the shapes keeps conformance a
one-word change when handle classes can implement a trait, and stops a second
byte-stream contract from being invented here.

The native boundary is two free functions taking the stream's handle,
`streamReadInto(handle, buf, max)` and `streamWriteFrom(handle, buf, len)` —
`ptr` + count, so a payload crosses it as the bytes it is. Both are
`@wait(parks)`. They are free rather than methods because `Wire` reads and
writes through the same two symbols by handle; `readInto` / `writeFrom` are
Axle methods that delegate to them through `rawHandle()`, so one read has one
FFI symbol. The `string` forms are Axle wrappers too, and the only place bytes
are read as text: a text read is lossy by construction (a byte >= 0x80 that is
not valid UTF-8 becomes U+FFFD), which is why it is a named verb a caller asks
for rather than what a read does.

**One transfer bound serves both directions.** A native read carries at most
65536 bytes (`MAX_READ_BYTES` in `native/net/stream.rs`), and the Axle side
narrows a wider window to it rather than sending a count the `i32` parameter
could not hold. The write direction has no native clamp, so the Axle wrappers
split a larger buffer into the same 65536-byte calls — `writeBytes` and
`writeString` on `SocketOutputStream`, and `Wire.writeString` on both
transports. A read and a write therefore agree on what one call carries, and no
count above the FFI's width is ever narrowed silently.

| Class | Method | Signature | Throws |
|---|---|---|---|
| both | `rawHandle()` | `() : i64` — native; the stream's own handle, which a method body cannot otherwise name | — |
| `SocketInputStream` | `readInto(buf, max)` | `(ptr, i32) : i32` — count read, `0` = EOF, `-1` after a raise. `max` clamped to 65536 | `IOException` |
| `SocketInputStream` | `read()` | `() : i32` — next byte 0..255, `-1` at EOF | `IOException` |
| `SocketInputStream` | `readBytes(buf, offset, len)` | `(i8[], i64, i64) : i64` — count read, `-1` at EOF; a window above 65536 is served a transfer's worth | `IOException` |
| `SocketInputStream` | `skip(n)` | `(i64) : i64` — reads and discards; a socket cannot seek | `IOException` |
| `SocketInputStream` | `available()` | `() : i64` — always `0`, the honest lower bound (no `FIONREAD` at the boundary) | — |
| `SocketInputStream` | `readString(max)` | `(i32) : string` — UTF-8 view, lossy by construction; `""` at EOF | `IOException` |
| `SocketInputStream` | `close` | `() : void` (shuts the read side) | `IOException` |
| `SocketOutputStream` | `writeFrom(buf, len)` | `(ptr, i32) : void` — blocks until the OS accepts every byte | `IOException` |
| `SocketOutputStream` | `write(b)` | `(i32) : void` — low 8 bits as one byte | `IOException` |
| `SocketOutputStream` | `writeBytes(buf, offset, len)` | `(i8[], i64, i64) : void` — split into 65536-byte native calls, so no count wraps | `IOException` |
| `SocketOutputStream` | `writeString(data)` | `(string) : void` — the text convenience, split the same way | `IOException` |
| `SocketOutputStream` | `flush` | `() : void` — the kernel owns the send buffer, so there is nothing to drain; what it does is surface a socket error the last write left pending | `IOException` |
| `SocketOutputStream` | `close` | `() : void` (shuts the write side) | `IOException` |

## `class ServerSocket : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(port)` | `(i32)` | — |
| `bind` | `() : void` | `IOException` (including a port outside `0..=65535`) |
| `accept` | `() : Socket` | `IOException` |
| `acceptAsync` | `() : Future<Socket>` | `IOException` |
| `getLocalPort` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

`bind()` with port 0 reports the real ephemeral port through `getLocalPort()` (the standard bind(0)+connect pattern). A listener binds once: a second `bind()`, or one after `close()`, raises `IOException` (`is already bound` / `is closed`).

**A port is checked once, at the operation that can report it.** The surface
writes a port as an `i32`, and narrowing that with a bare `as u16` wraps: `-1`
becomes 65535 and `65536` becomes 0 (the ephemeral request). Both reach the
wrong endpoint silently. `Socket.connect()` and `ServerSocket.bind()` therefore
refuse a port outside `0..=65535` with an `IOException` naming it, through the
one `checked_port` helper in `native/net/addr.rs`. `axle_tls` is a leaf over
`rustls` with no workspace dependency, so its connect carries the same predicate
in its own file, documented as the deliberate twin.

**The listen backlog is the platform's ceiling** (`sys::LISTEN_BACKLOG_MAX`):
every platform reads a backlog above its maximum as that maximum — Winsock's
`SOMAXCONN` is the value itself, and a unix kernel clamps it to
`net.core.somaxconn` / `kern.ipc.somaxconn` — so a burst of clients is
absorbed as far as the machine is configured to, instead of being refused past
a fixed small queue while the program is between two `accept()` calls.

**The listener is non-blocking from `bind()` on**, whichever verb accepts on
it, and every accepted connection is handed up blocking — the seam's `accept`
states the mode on both platforms rather than letting Winsock copy the
listener's. Readiness wakes every accept waiting on a listener and only one
takes the connection; on a blocking listener the others would enter
`accept(2)` and sleep in the kernel, where neither `close()` nor the close flag
reaches them — holding the port and taking the next client after the close. A
blocking `accept()` therefore waits like a blocking read
(`sys::accept_until_closed`): readiness in `POLL_SLICE_MILLIS` slices, the
close flag read between them, and a lost race answered "would block" and sent
back to the wait. `close()` reaches every waiting accept within one slice, and
the descriptor — so the port — goes with the last of them.

**An accept on a listener that is not there names why.** `accept()` and
`acceptAsync()` on a socket never bound say to call `bind()`; on one the
program closed, that it is closed (`server_socket::NotAccepting`).

## `class HttpClient`

Written in Axle over the byte stream `Socket` exposes. No native shim, and
no HTTP library underneath: what goes on the wire is what `renderHead`
wrote. Eight modules, split by what each one is responsible for:

| Module | Holds |
|---|---|
| `axle/net/http.axle` | `HttpClient` — the surface |
| `axle/net/httpcall.axle` | `HttpRequest`, `RequestOptions`, and the redirect policy |
| `axle/net/httpreq.axle` | `HttpResponse`, and rendering a head from values |
| `axle/net/httpxchg.axle` | one exchange over one connection, on either transport |
| `axle/net/httphead.axle` | `HttpHead`, reading a head, looking a field up |
| `axle/net/httpbody.axle` | `HttpBody` and the three body framings |
| `axle/net/httpline.axle` | `LineRead` — one CRLF-terminated line, and where it left the stream |
| `axle/net/httpbytes.axle` | the byte primitives and every named bound |

| Method | Signature | Throws |
|---|---|---|
| `constructor()` | `()` | — |
| `request(url)` | `(string) : HttpRequest` — the entry point of the chain | — |
| `timeoutMillis(millis)` | `(i32) : HttpClient` — the client, so configuration chains | — |
| `header(name, value)` | `(string, string) : HttpClient` — **replaces** a field of the same name | `IllegalArgumentException` (CR, LF or NUL in either half) |
| `get` / `head` / `delete` / `options` | `(string) : HttpResponse` — the short form, for a request that configures nothing | `IOException` |
| `post` / `put` / `patch` | `(string, string) : HttpResponse` | `IOException` |
| `get` / `head` / `delete` / `options` | `(string, RequestOptions) : HttpResponse` — the same, under what the record sets for this call | `IOException` |
| `post` / `put` / `patch` | `(string, string, RequestOptions) : HttpResponse` | `IOException` |
| `static getAsync(url)` | `(string) : Future<string>` | `IOException` |
| `static getAsync(url, opts)` | `(string, RequestOptions) : Future<string>` | `IOException` |
| `static postAsync(url, body)` | `(string, string) : Future<string>` | `IOException` |
| `static postAsync(url, body, opts)` | `(string, string, RequestOptions) : Future<string>` | `IOException` |

The four statics are on the **client** and take no receiver, so they read
nothing an instance configures: a deadline for one of them is written into the
record it takes.

The verb is a method and not a value, so an unknown one is not writable and no
run-time check against a closed set of seven exists. `exchange` does take the
verb as a `string`, and that parameter is internal to the modules above: a
verb outside the seven is reachable only by adding a method here.

## `class HttpRequest`

One request, built and sent. Every setter answers the request, and the verb
closes it — so a call reads in the order it happens, and what is set here
belongs to this request rather than to the client that made it.

| Method | Signature | Throws |
|---|---|---|
| `header(name, value)` | `(string, string) : HttpRequest` — replaces the client's field of that name | `IllegalArgumentException` |
| `query(name, value)` | `(string, string) : HttpRequest` — appended to the URL, form-encoded | — |
| `timeoutMillis(millis)` | `(i32) : HttpRequest` — this request's deadline | — |
| `applying(opts)` | `(RequestOptions) : HttpRequest` — a chain step, so the record and the setters are one surface | `IOException` |
| `get` / `head` / `delete` / `options` | `() : HttpResponse` | `IOException` |
| `post` / `put` / `patch` | `(string) : HttpResponse` | `IOException` |
| `postJson` / `putJson` / `patchJson` | `(string) : HttpResponse` — the same send, declaring `Content-Type: application/json` | `IOException` |

The verb is the method you call, and the two things a caller configures live
on the **client**, set once and inherited by every request it makes:

```axle
// Nothing to configure: the verb is the whole call.
let body : string = HttpClient::get(url).body();

// Something to configure: `request` names it, the verb closes it, and
// everything set here belongs to this request alone.
let res : HttpResponse = HttpClient::request(url)
    .header("Accept", "application/json")
    .query("page", "2")
    .timeoutMillis(5000)
    .postJson(payload);
if (res.status == 200) { print(res.body()); }

// A client is for what several requests share.
let client : HttpClient = new HttpClient();
client.timeoutMillis(5000);
client.header("Accept", "application/json");
let first : HttpResponse = client.get(url);
let second : HttpResponse = client.request(otherUrl)
    .header("X-Trace", id)
    .get();
```

## `struct RequestOptions`

What one call sets beside the URL and the body, for a caller who wants the
whole request to stay one expression. Declared in `axle/net/httpcall.axle`,
imported as `use std::net::RequestOptions;` — the module-below rule reaches it
from the group's name, the way every other `std::net` symbol is written — and
taken as a trailing argument by every client verb and by the two `…Async`
statics. On the chain it is `applying(opts)` rather than an argument, since
there the verb takes only what it sends.

| Field | Type | Default | Means |
|---|---|---|---|
| `timeoutMillis` | `i32` | `0` | bounds resolving the name, the connect and the exchange; `0` leaves the client's own deadline in place |
| `contentType` | `string` | `""` | declared as `Content-Type`, replacing whatever the client set; `""` declares nothing |

```axle
let res : HttpResponse = client.get(url, RequestOptions { timeoutMillis: 3000 });
```

A field the literal omits takes the default the declaration gives it, so a
caller names only what they mean. Both defaults say *change nothing*, which
is what `0` and `""` already mean to the client they configure.

**Headers are not in the record, deliberately.** They are repeated key-value
pairs and the language has no dictionary literal, so a `headers` field would
hand the caller a list to build by hand. They belong to the chain, which is
made for what repeats.

The record reaches **every** send path, not only the short verb: the two
`…Async` statics take it, and `applying(opts)` is a chain step, so a caller
never has to choose between a record and a setter. The two write the same
block, so the later word wins between them exactly as it does between two
`header` calls:

```axle
HttpClient::request(url)
    .applying(opts)
    .header("X-Trace", id)
    .get();
```

### The record and the chain refuse at different moments

The two forms refuse a splitting value at different moments, and the
difference is visible to a caller. On the chain, `header()` refuses CR, LF or
NUL where the header is *set*, as an `IllegalArgumentException`. Through the
record there is no such moment: the refusal is the request's, at the point it
would go out, and it is an `IOException` — the one the verb already declares.
That is the whole point of the one-call form: one `catch`, not two.

### The client's setters answer the client

The setters mutate and answer the client, so a caller writes
`new HttpClient().timeoutMillis(3000).get(url)` rather than three statements
over a binding that exists only to be configured. The receiver is a
reference, so what comes back *is* this client and not a copy — the shape
`StringBuilder::append` already uses — and dropping the returned value is
not a lost configuration.

### What the client refuses to read or send

A message that declares its length twice is refused: `Transfer-Encoding`
beside `Content-Length`, or two `Content-Length` values that disagree, is
what RFC 9112 §6.3 names as the shape of request smuggling, and the reader
raises `IOException` rather than picking a framing. A URL whose target or
authority carries a space or a tab is refused before a connection is opened,
for the same reason CR and LF are: they delimit the request line, so one
inside a target moves the bytes after it into another part of the line.

### The async statics, and the transport

`getAsync` / `postAsync` `spawn` the exchange as a task; the
error outcome is raised at the `await` that consumes the handle. They answer a
`Future<string>`, the one handle type an `async fn` call and a `spawn` both
mint. Inside an `async fn`, `await`ing one is a suspension point like any
other.

**`https://` works**, over `axle_tls` — rustls with the `ring` provider and
the compiled-in `webpki-roots` trust anchors. The same roots on every
platform, deliberately: a program that connects on one host connects on
all of them. A redirect may go from `http` to `https`, the ordinary shape of
the web and the reason the client is one class rather than two; one from
`https` to `http` is refused, since it would send the request in clear text.

The transport is a `Wire`: two scalars, a handle and whether it is
secure, owning nothing. The connection's lifetime stays where it was
opened. That type exists so the switch happens once instead of at each of
the parser's ten read sites. It is importable from `std::net` and its two
verbs are `pub`, so `readBytes` measures its `(offset, len)` window with
`spanFits` exactly as the four stream classes do — a caller-supplied window
past the buffer is an `IOException`, never a write past the end.

| `Wire` member | Signature | Throws |
|---|---|---|
| `constructor(handle, secure)` | `(i64, bool)` — a stream handle, or a TLS connection handle when `secure` | — |
| `readBytes(buf, offset, len)` | `(i8[], i64, i64) : i64` — `0` at end of stream; a window wider than one native call carries is served a call's worth at a time | `IOException` |
| `writeString(data)` | `(string) : void` — all of it | `IOException` |

**What TLS costs.** The secure branch of `Wire` calls the TLS natives declared in `axle/net/tls.axle` (`tlsConnect`, `tlsRead`, `tlsWrite`, `tlsClose`, `tlsLastErrorInto`); they are not public. `axle_tls` is a staticlib of its own, on every link
line and pulled by nothing but a program that names one of its symbols —
the linker's unit of inclusion is the object. So a program that never
touches `HttpClient` pays zero. A program that does links the TLS stack
whole, because `Wire` names both transports and there is no way to
reference one without the other. Making that opt-in is an open
limitation.

### Reading a response

What the client holds against a hostile server, each bounded by a named
constant in `httpbytes.axle`: the status line's length, the header block's
size and count, the body's size, and a chunk length that is refused unless
it is hexadecimal. A response is read by `Content-Length`, by
`Transfer-Encoding: chunked`, or to EOF. Redirects are followed up to
`maxRedirects()`, and a 301, 302 or 303 answering anything but a `HEAD` drops
the body and becomes a `GET` — mandatory for 303, and what deployed clients
have always done for the other two. A 307 or 308 keeps both the method and the
body on the same origin.

A hop to **another origin** forwards only `Accept`, `Accept-Charset`,
`Accept-Encoding`, `Accept-Language` and `User-Agent`: an allow-list, because a
deny-list of credential names misses every header a caller invented
(`X-Api-Key`). A 307 or 308 that would replay a body to another origin is not
followed; its response is returned.

A `1xx` is **not** an answer. RFC 9110 has the client discard an interim
response and read the next head, and `103 Early Hints` is sent unsolicited
by deployed CDNs — so `listen` loops past every status below 200, carrying
each one's leftover bytes into the next `readHead`, up to `maxInterim()`.
Taking the first status line as the answer instead reports `103` and hands
back the real response as *its* body: nothing fails, and only the two
numbers a caller reads are wrong.
`tests/samples/compile_pass/net/http_loopback_interim_response.axle` holds
both halves — the discard, and the refusal of a peer that only ever sends
interim responses.

**What the client refuses to send.** A CR or an LF in a header value is not a
malformed request, it is a *well-formed* one the caller never wrote,
carrying whatever further fields — and whatever second request — the bytes
spell.

`HttpClient.header` refuses CR, LF and NUL in either half, at the point the
caller supplies them: one line later the injected bytes are lines in a
block that is lines, so the two are indistinguishable.

The URL's own
request-target and authority are the same class of input for the request
*line*, and `exchange` refuses them before it opens a socket — a request
that cannot be written costs no connection, and no peer sees the head it
would have spelled.

`tests/samples/compile_pass/net/http_request_splitting_refused.axle` is the
guard.

**Where a read leaves the stream.** A chunked body's terminating chunk may be
followed by a trailer section — field lines, then an empty line — and
`readChunkedBody` consumes it, bounded by the same `maxHeaderCount()` that
bounds a head.

It tolerates a close there and only there: a server that writes
the terminating chunk and hangs up has delivered a complete body, and real
servers do exactly that. Inside a message a close is still an `IOException`,
named for where it happened.

What makes both readings possible from one line
reader is that `LineRead` **reports** the end of the stream (`atEof`) rather
than deciding what it means — the caller knows where it is, the reader does
not.

RFC 9112 puts a bare CRLF after a chunk's declared bytes and nothing else, and
`readChunkedBody` refuses anything else there. Swallowing those bytes would
accept a body framed differently from how the peer declared it — a message
nobody wrote, assembled without a word.

A count crossing the native write boundary is an `i32`. A larger one does not
fail, it wraps, and both landings are silent: negative writes nothing and
reports success, positive writes a prefix and reports success. `Wire` and both
`SocketOutputStream` write verbs refuse above the bound instead.

Every reader also hands back what it read **past** its message, on
`HttpBody.spill`, and `readHead(inp, spill, have)` takes it as the next head's
first bytes. A reader pulls in bites, not in messages, so the read that
finished a body routinely carries the head of the next one; those bytes are
off the socket and cannot be read a second time, which is why handing them
forward is the whole of what lets one connection serve two messages.
`readHead` scans the spill **before** its first read for the same reason: a
peer that sent both messages in one segment has already delivered the second
head, and a reader that asked the socket first would block on bytes it holds.
A connection opening on a message passes `noSpill()` and `0`.

`HttpClient` passes the empty spill: it sends `Connection: close` and opens one
connection per exchange, so nothing precedes a response on its wire. Reuse is a
separate subject — connection lifetime, `Keep-Alive`, a peer that closes
between two requests — and nothing in the parser stands in its way.
`tests/samples/compile_pass/net/http_loopback_pipelined_two_messages.axle`
drives two complete messages off one connection, through both readers.

## `class HttpResponse`

| Member | Signature |
|---|---|
| `status` | `i32` — field |
| `length` | `i64` — field, the body's byte count |
| `body()` | `() : string` |
| `bytes()` | `() : i8[]` — a copy of the octets |
| `json()` | `() : Json ! ParseException` |
| `header(name)` | `(string) : string` |

`status` and `length` are read directly because they are what the response
*holds*; `body()` decodes the octets and `header()` searches the block, so
both are calls. There is no `isSuccess()`: `res.status == 200` says which
code it accepts, where a predicate hides the range it chose.

The constructor **copies** the body it is handed. The parser owns the
buffer it filled and frees it at its own scope exit; a response holding
that same allocation would be a second owner of it. The constructor
allocates `len + 1` bytes and copies `len` octets into them
(`axle/net/httpreq.axle`).

## `class InetAddress`

| Method | Signature | Notes |
|---|---|---|
| `getByName(host)` | `(string) : InetAddress` | declared with a receiver (`self`), so it is called on an instance. A failed lookup answers a zero handle, whose `getHostAddress()` is `""` |
| `getLocalHost()` | `() : InetAddress` | handle 0 on failure |
| `getHostName` / `getHostAddress` | `() : string` | |
| `isReachable(timeoutMillis)` | `(i32) : bool` | TCP probe of port 7/80/443 |

## `std/net/dns`

| fn | sig | throws |
|---|---|---|
| `dnsResolve(host)` | `(string) : string` | `IOException` |
| `dnsResolveAsync(host)` | `(string) : Future<string>` | `IOException` (async twin; lookup runs on an `Offload` worker, under the same deadline as the blocking verbs) |
| `dnsResolveAny(host)` | `(string) : bool` | — |
| `isReachable(host, port, timeoutMs)` | `(string, i32, i32) : bool` | — |
| `isIpv4Literal(s)` / `isIpv6Literal(s)` / `isLoopback(host)` | `(string) : bool` | — |

The blocking lookups leave the carrier through `native/net/blocking.rs`. What
happens when the worker produced no value depends on the surface:

| The surface | Example | On a raise |
|---|---|---|
| declares a raise | `dnsResolve` | propagates the armed exception |
| declares none | `dnsResolveAny`, `isReachable`, the `InetAddress` factories | answers its fallback and takes the armed raise off the thread's slot, so no later unrelated call polls it as its own |

The three classifiers are **written in Axle**, in `axle/net/dns.axle`, over
`byteAt`: reading an address out of text is arithmetic on bytes and asks the
system nothing, so it needs no native shim. They share one parser, because the
literal test and the loopback test asking the same text twice would be two
chances to disagree about what an address is. What they refuse is as load-
bearing as what they accept — a leading zero (`010.0.0.1` is octal to some
resolvers and decimal to others), a `::` that stands for no group, and a
dotted-quad anywhere but last — and
`tests/samples/compile_pass/net/ip_literal_classification.axle` is the guard
that holds each one.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A blocking verb holds its worker while it waits | Past `OFFLOAD_POOL_MAX` waiting calls, every later blocking call queues, a write included. Parking a blocking verb's task on reactor readiness is open work. | `native/net/blocking.rs` and the offload pool in `axle_runtime`'s `concurrency/coro/offload/pool.rs`. |
| TLS on every `Wire` | Any program that reaches `HttpClient` links `axle_tls` whole, because `Wire` names both transports. Making TLS opt-in is open. | The `Wire` transport in `axle/net/net.axle`, and the link line for `axle_tls`. |
| Stream classes do not declare `InputStream` or `OutputStream` | A handle-backed class cannot implement a trait, so `SocketInputStream` and `SocketOutputStream` match the method shapes only. | Trait conformance for handle classes, in sema. |
| Connection reuse | `HttpClient` sends `Connection: close` and opens one connection per exchange. The parser can already serve two messages on one connection. | The exchange in `axle/net/httpxchg.axle`, with the connection's lifetime kept by the client. |
| Reverse coherence of native shims | A `#[axle_native]` function with no `.axle` declaration is not rejected. | See the stdlib tree page, which holds the cross-check. |

