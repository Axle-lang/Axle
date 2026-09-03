# `std/net` + `std/net/dns`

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
verbs (libuv-style): the socket is put in non-blocking mode and its fd is
armed on the thread's OS event queue (`io_poller`: epoll / kqueue / event
ports / IOCP) while the awaiting machine is parked — IO never blocks the
loop's thread. Impl in `axle_stdlib/native/net/async_io.rs` (shared
verbatim) over the `async_io_sys.rs` platform seam (unix:
`socket+SOCK_NONBLOCK+EINPROGRESS` reactor future; non-unix: bounded blocking
connect on an offload worker, identical `Future` semantics). See
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
§"IO as futures".

## `class SocketInputStream : Closeable` / `class SocketOutputStream : Closeable`

The blocking socket byte streams, obtained from `Socket.getInputStream()`
/ `getOutputStream()`. Each carries a single `handle : i64`.

They carry `std/io`'s `InputStream` / `OutputStream` method shapes exactly
but do not declare conformance: **a handle-backed class cannot implement a
trait**, because trait dispatch hands the receiver as a pointer while a
handle class's methods take the `i64`. Matching the shapes makes the
conformance a one-word change once that seam is fixed, and stops a second
byte-stream contract from being invented here meanwhile.

The native boundary is `readInto` / `writeFrom` — `ptr` + count. It used
to be `read(max) : string`, built with `String::from_utf8_lossy`, so every
byte >= 0x80 became U+FFFD and a binary payload was destroyed before its
caller saw it. The `string` forms are Axle wrappers now, and are the only
place bytes are read as text.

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
| `SocketOutputStream` | `flush` | `() : void` (no-op at the Rust layer for TCP; still surfaces pending socket errors) | `IOException` |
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
wrote. Seven modules, split by what each one is responsible for:

| Module | Holds |
|---|---|
| `axle/net/http.axle` | `HttpClient` and the redirect policy — the surface |
| `axle/net/httpreq.axle` | `HttpResponse`, and rendering a head from values |
| `axle/net/httpxchg.axle` | one exchange over one connection, on either transport |
| `axle/net/httphead.axle` | `HttpHead`, reading a head, looking a field up |
| `axle/net/httpbody.axle` | `HttpBody` and the three body framings |
| `axle/net/httpline.axle` | `LineRead` — one CRLF-terminated line, and where it left the stream |
| `axle/net/httpbytes.axle` | the byte primitives and every named bound |

| Method | Signature | Throws |
|---|---|---|
| `constructor()` | `()` | — |
| `timeoutMillis(millis)` | `(i32) : HttpClient` — the client, so configuration chains | — |
| `header(name, value)` | `(string, string) : HttpClient` | `IllegalArgumentException` (CR, LF or NUL in either half) |
| `get` / `head` / `delete` / `options` | `(string) : HttpResponse` | `IOException` |
| `get` / `head` / `delete` / `options` | `(string, i32) : HttpResponse` — the same verb, bounded by a deadline for **this** request only | `IOException` |
| `post` / `put` / `patch` | `(string, string) : HttpResponse` | `IOException` |
| `post` / `put` / `patch` | `(string, string, i32) : HttpResponse` — bounded | `IOException` |
| `static getAsync(url)` | `(string) : Task<string>` | `IOException` |
| `static postAsync(url, body)` | `(string, string) : Task<string>` | `IOException` |

The verb is the method you call, and the two things a caller configures live
on the **client**, set once and inherited by every request it makes:

```axle
let body : string = HttpClient::get(url).body();
let bounded : string = HttpClient::get(url, 5000).body();

let res : HttpResponse = HttpClient::get(url, 5000);
if (res.status == 200) { print(res.body()); }

// An instance is for a configuration several requests share.
let client : HttpClient = new HttpClient();
client.timeoutMillis(5000);
client.header("Accept", "application/json");
let first : HttpResponse = client.get(url);
let second : HttpResponse = client.get(otherUrl);
```

A per-request options bag is what this is not, and the reason is the
language: a struct literal must name every field (E0743), so
`client.get(url, Options { timeoutMillis: 5000 })` would spell the whole
struct at every call site. Field defaults would fix that, and the day they
land this surface gains an overload rather than changing.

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
`maxRedirects()`, and a 301/302 drops the body and becomes a `GET`.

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

**What the client refuses to send.** A `

` in a header value is not a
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

> Note: `method` is a free-form `string` (any HTTP verb passes through).
> A tag-only `enum HttpMethod` is expressible today; the string is kept so
> non-standard / future methods need no stdlib change.

## `std/net/dns`

| fn | sig | throws |
|---|---|---|
| `dnsResolve(host)` | `(string) : string` | `IOException` |
| `dnsResolveAsync(host)` | `(string) : Future<string>` | `IOException` (async twin; lookup runs on an `Offload` worker) |
| `dnsResolveAny(host)` | `(string) : bool` | — |
| `isReachable(host, port, timeoutMs)` | `(string, i32, i32) : bool` | — |
| `isIpv4Literal(s)` / `isIpv6Literal(s)` / `isLoopback(host)` | `(string) : bool` | — |
