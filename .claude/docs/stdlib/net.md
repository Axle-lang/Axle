# `std/net` + `std/net/dns`

## `class Socket : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(host, port)` | `(string, i32)` | — |
| `connect` | `() : void` | `IOException` |
| `getInputStream` | `() : InputStream` | `IOException` |
| `getOutputStream` | `() : OutputStream` | `IOException` |
| `isConnected` | `() : bool` | — |
| `getInetAddress` | `() : string` | — |
| `getPort` | `() : i32` | — |
| `close` | `() : void` | `IOException` |
| `connectAsync` | `() : Future<void>` | `IOException` |
| `readAsync(max)` | `(i32) : Future<string>` | `IOException` |
| `writeAsync(data)` | `(string) : Future<void>` | `IOException` |

`connectAsync` / `readAsync` / `writeAsync` are the readiness-driven async verbs (libuv-style): the socket is put in non-blocking mode and its fd is armed on the thread's OS event queue (`io_poller`: epoll / kqueue / event ports / IOCP) while the awaiting machine is parked — IO never blocks the loop's thread. Impl in `axle_stdlib/native/net/async_io.rs` (shared verbatim) over the `async_io_sys.rs` platform seam (unix: `socket+SOCK_NONBLOCK+EINPROGRESS` reactor future; non-unix: bounded blocking connect on an offload worker, identical `Future` semantics). See [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md) §"IO as futures".

## `class InputStream : Closeable` / `class OutputStream : Closeable`

The blocking socket byte streams, obtained from `Socket.getInputStream()`
/ `getOutputStream()` (distinct from the same-named polymorphic `trait`s
in `std/io`). Each carries a single `handle : i64`.

| Class | Method | Signature | Throws |
|---|---|---|---|
| `InputStream` | `read(max)` | `(i32) : string` (empty string = peer closed / EOF; `max` clamped to 65536) | `IOException` |
| `InputStream` | `close` | `() : void` (shuts the read side) | `IOException` |
| `OutputStream` | `write(data)` | `(string) : void` (blocks until the OS accepts every byte) | `IOException` |
| `OutputStream` | `flush` | `() : void` (no-op at the Rust layer for TCP; still surfaces pending socket errors) | `IOException` |
| `OutputStream` | `close` | `() : void` (shuts the write side) | `IOException` |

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

| Method | Signature | Throws |
|---|---|---|
| `get(url)` / `delete(url)` | `(string) : string` | `IOException` |
| `post(url, body)` / `put(url, body)` | `(string, string) : string` | `IOException` |
| `send(request)` | `(HttpRequest) : HttpResponse` | `IOException` |
| `static getAsync(url)` | `(string) : Future<string>` | `IOException` |
| `static postAsync(url, body)` | `(string, string) : Future<string>` | `IOException` |

`getAsync` / `postAsync` run the blocking HTTP request on an `Offload` worker thread (no readiness fd); the error outcome is raised on the consuming thread at the `await`. The string payload crosses the i64 future ABI via `AxleString::into_raw_i64`.

## `class HttpRequest`

| Method | Signature | Throws |
|---|---|---|
| `constructor(url)` | `(string)` | — |
| `setMethod(method)` | `(string) : HttpRequest` | `IllegalArgumentException` (unknown verb) |
| `setBody(body)` | `(string) : HttpRequest` | — |
| `addHeader(name, value)` | `(string, string) : HttpRequest` | — |
| `setTimeoutMillis(millis)` | `(i32) : HttpRequest` | — |
| `getUrl` / `getMethod` / `getBody` | `() : string` | — |

## `class HttpResponse`

| Method | Signature |
|---|---|
| `statusCode` | `() : i32` |
| `body` | `() : string` |
| `header(name)` | `(string) : string` |
| `isSuccess` | `() : bool` |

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
