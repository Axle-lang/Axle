# `std/net` — sockets, HTTP and TLS, + `std/net/dns`

## `class Socket : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(host, port)` | `(string, i32)` | — |
| `connect` | `() : void` | `IOException` |
| `getInputStream` | `() : SocketInputStream` | `IOException` |
| `getOutputStream` | `() : SocketOutputStream` | `IOException` |
| `isConnected` | `() : bool` | — |
| `getInetAddress` | `() : string` | — |
| `getPort` | `() : i32` | — |
| `setTimeoutMillis(millis)` | `(i32) : void` — bounds every later blocking read and write; `0` restores the OS default | `IOException` |
| `connectWithin(millis)` | `(i32) : void` — connect under a deadline covering the name resolution **and** the connect; `0` keeps the default network deadline | `IOException` |
| `close` | `() : void` | `IOException` |
| `connectAsync` | `() : Future<void>` | `IOException` |
| `readAsync(max)` | `(i32) : Future<string>` | `IOException` |
| `writeAsync(data)` | `(string) : Future<void>` | `IOException` |

`connectAsync` / `readAsync` / `writeAsync` are the readiness-driven async
verbs (libuv-style): the socket is put in non-blocking mode and its handle is
armed on the thread's OS event queue (`io_poller`: epoll / kqueue / event
ports / IOCP) while the awaiting machine is parked — IO never blocks the
loop's thread. Impl in `axle_stdlib/native/net/async_io.rs`, with the pending
connect in `connect.rs`: **one strategy on every platform** — the connect is
started non-blocking and watched writable, and the verdict is the socket's own
`SO_ERROR`, never the readiness alone. A `connectAsync` on a *hostname* still
resolves and connects on an offload worker, because a name lookup must not run
on the event-loop thread. See
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
§"IO as futures".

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
| `native/net/sys/mod.rs` | `Sock` — an owned handle closed once, on `Drop` — and the operations above the seam |
| `native/net/addr.rs` | addresses as octets, and their canonical RFC 5952 text |
| `axle/net/dns.axle` | reading an address *out of* text — arithmetic over bytes, so it needs no native shim at all |

`check_platform_cross.sh` holds the line: a unix-only call outside the seam
breaks Windows silently, and a Windows-only one breaks unix just as silently.

The two properties a socket is given at creation, rather than assumed: it is
close-on-exec / non-inheritable, so a spawned child does not keep a connection
alive after the program that opened it is gone; and a write to a closed peer
reports an error instead of raising `SIGPIPE`, whose default disposition ends
the process.

## `class SocketInputStream : Closeable` / `class SocketOutputStream : Closeable`

The blocking socket byte streams, obtained from `Socket.getInputStream()`
/ `getOutputStream()`. Each carries a single `handle : i64`.

They carry `std/io`'s `InputStream` / `OutputStream` method shapes exactly
but do not declare conformance: **a handle-backed class cannot implement a
trait**, because trait dispatch hands the receiver as a pointer while a
handle class's methods take the `i64`. Matching the shapes makes the
conformance a one-word change once that seam is fixed, and stops a second
byte-stream contract from being invented here meanwhile.

The native boundary is `readInto` / `writeFrom` — `ptr` + count, so a payload
crosses it as the bytes it is. The `string` forms are Axle wrappers over that
boundary and are the only place bytes are read as text: a text read is lossy
by construction (a byte >= 0x80 that is not valid UTF-8 becomes U+FFFD), which
is why it is a named verb a caller asks for rather than what a read does.

| Class | Method | Signature | Throws |
|---|---|---|---|
| `SocketInputStream` | `readInto(buf, max)` | `(ptr, i32) : i32` — native; count read, `0` = EOF, `-1` after a raise. `max` clamped to 65536 | `IOException` |
| `SocketInputStream` | `read()` | `() : i32` — next byte 0..255, `-1` at EOF | `IOException` |
| `SocketInputStream` | `readBytes(buf, offset, len)` | `(i8[], i64, i64) : i64` — count read, `-1` at EOF | `IOException` |
| `SocketInputStream` | `skip(n)` | `(i64) : i64` — reads and discards; a socket cannot seek | `IOException` |
| `SocketInputStream` | `available()` | `() : i64` — always `0`, the honest lower bound (no `FIONREAD` at the boundary) | — |
| `SocketInputStream` | `readString(max)` | `(i32) : string` — UTF-8 view, lossy by construction; `""` at EOF | `IOException` |
| `SocketInputStream` | `close` | `() : void` (shuts the read side) | `IOException` |
| `SocketOutputStream` | `writeFrom(buf, len)` | `(ptr, i32) : void` — native; blocks until the OS accepts every byte | `IOException` |
| `SocketOutputStream` | `write(b)` | `(i32) : void` — low 8 bits as one byte | `IOException` |
| `SocketOutputStream` | `writeBytes(buf, offset, len)` | `(i8[], i64, i64) : void`; a `len` past `i32` is refused, not wrapped | `IOException` |
| `SocketOutputStream` | `writeString(data)` | `(string) : void` — the text convenience; a length past `i32` is refused, not wrapped | `IOException` |
| `SocketOutputStream` | `flush` | `() : void` — the kernel owns the send buffer, so there is nothing to drain; what it does is surface a socket error the last write left pending | `IOException` |
| `SocketOutputStream` | `close` | `() : void` (shuts the write side) | `IOException` |

## `class ServerSocket : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(port)` | `(i32)` | — |
| `bind` | `() : void` | `IOException` |
| `accept` | `() : Socket` | `IOException` |
| `acceptAsync` | `() : Future<Socket>` | `IOException` |
| `getLocalPort` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

`bind()` with port 0 reports the real ephemeral port through `getLocalPort()` (the standard bind(0)+connect pattern).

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
| `static getAsync(url)` | `(string) : Task<string>` | `IOException` |
| `static getAsync(url, opts)` | `(string, RequestOptions) : Task<string>` | `IOException` |
| `static postAsync(url, body)` | `(string, string) : Task<string>` | `IOException` |
| `static postAsync(url, body, opts)` | `(string, string, RequestOptions) : Task<string>` | `IOException` |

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

The two forms refuse a splitting value at different moments, and the
difference is visible to a caller. On the chain, `header()` refuses CR, LF or
NUL where the header is *set*, as an `IllegalArgumentException`. Through the
record there is no such moment: the refusal is the request's, at the point it
would go out, and it is an `IOException` — the one the verb already declares.
That is the whole point of the one-call form: one `catch`, not two.

The setters mutate and answer the client, so a caller writes
`new HttpClient().timeoutMillis(3000).get(url)` rather than three statements
over a binding that exists only to be configured. The receiver is a
reference, so what comes back *is* this client and not a copy — the shape
`StringBuilder::append` already uses — and dropping the returned value is
not a lost configuration.

A message that declares its length twice is refused: `Transfer-Encoding`
beside `Content-Length`, or two `Content-Length` values that disagree, is
what RFC 9112 §6.3 names as the shape of request smuggling, and the reader
raises `IOException` rather than picking a framing. A URL whose target or
authority carries a space or a tab is refused before a connection is opened,
for the same reason CR and LF are: they delimit the request line, so one
inside a target moves the bytes after it into another part of the line.

`getAsync` / `postAsync` `spawn` the exchange onto a worker thread; the
error outcome is raised on the consuming thread at `join()`. They answer a
`Task<string>`, not a `Future<string>`: a `Future` is minted by calling an
`async fn`, and the stdlib metadata carries no coroutine frame across the
library boundary — so the joinable form is the one that exists. Inside an
`async fn`, `join()` is a suspension point like any other.

**`https://` works**, over `axle_tls` — rustls with the `ring` provider and
the compiled-in `webpki-roots` trust anchors. The same roots on every
platform, deliberately: a program that connects on one host connects on
all of them. A redirect may cross schemes in either direction, which is
the ordinary shape of the web and the reason the client is one class
rather than two.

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

**What TLS costs.** `axle_tls` is a staticlib of its own, on every link
line and pulled by nothing but a program that names one of its symbols —
the linker's unit of inclusion is the object. So a program that never
touches `HttpClient` pays zero. A program that does links the TLS stack
whole, because `Wire` names both transports and there is no way to
reference one without the other. Making that opt-in is
`.claude/roadmap/perf.md`'s open item.

What the client holds against a hostile server, each bounded by a named
constant in `httpbytes.axle`: the status line's length, the header block's
size and count, the body's size, and a chunk length that is refused unless
it is hexadecimal. A response is read by `Content-Length`, by
`Transfer-Encoding: chunked`, or to EOF. Redirects are followed up to
`maxRedirects()`, and a 301, 302 or 303 answering anything but a `HEAD` drops
the body and becomes a `GET` — mandatory for 303, and what deployed clients
have always done for the other two. A 307 or 308 keeps both the method and the
body.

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
spell. `HttpClient.header` refuses CR, LF and NUL in either half, at the point the
caller supplies them: one line later the injected bytes are lines in a
block that is lines, and the difference no longer exists. The URL's own
request-target and authority are the same class of input for the request
*line*, and `exchange` refuses them before it opens a socket — a request
that cannot be written costs no connection, and no peer sees the head it
would have spelled.
`tests/samples/compile_pass/net/http_request_splitting_refused.axle` is the
guard.

**Where a read leaves the stream.** A chunked body's terminating chunk may be
followed by a trailer section — field lines, then an empty line — and
`readChunkedBody` consumes it, bounded by the same `maxHeaderCount()` that
bounds a head. It tolerates a close there and only there: a server that writes
the terminating chunk and hangs up has delivered a complete body, and real
servers do exactly that. Inside a message a close is still an `IOException`,
named for where it happened. What makes both readings possible from one line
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
between two requests — and the parser no longer blocks it.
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
that same allocation would be a second owner of it.

## `class InetAddress`

| Method | Signature | Notes |
|---|---|---|
| `getByName(host)` | `(string) : InetAddress` | handle 0 on failure |
| `getLocalHost()` | `() : InetAddress` | handle 0 on failure |
| `getHostName` / `getHostAddress` | `() : string` | |
| `isReachable(timeoutMillis)` | `(i32) : bool` | TCP probe of port 7/80/443 |

## `std/net/dns`

| fn | sig | throws |
|---|---|---|
| `dnsResolve(host)` | `(string) : string` | `IOException` |
| `dnsResolveAsync(host)` | `(string) : Future<string>` | `IOException` (async twin; lookup runs on an `Offload` worker) |
| `dnsResolveAny(host)` | `(string) : bool` | — |
| `isReachable(host, port, timeoutMs)` | `(string, i32, i32) : bool` | — |
| `isIpv4Literal(s)` / `isIpv6Literal(s)` / `isLoopback(host)` | `(string) : bool` | — |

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
