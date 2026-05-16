# `std/net` + `std/net/dns`

## `class Socket implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(host, port)` | `(string, i32)` | — |
| `connect` | `() : void` | `IOException` |
| `getInputStream` / `getOutputStream` | `() : i32` | `IOException` |
| `isConnected` | `() : boolean` | — |
| `getInetAddress` | `() : string` | — |
| `getPort` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

## `class ServerSocket implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(port)` | `(i32)` | — |
| `bind` | `() : void` | `IOException` |
| `accept` | `() : Socket` | `IOException` |
| `getLocalPort` | `() : i32` | — |
| `close` | `() : void` | `IOException` |

## `class HttpClient`

| Method | Signature | Throws |
|---|---|---|
| `get(url)` / `delete(url)` | `(string) : string` | `IOException` |
| `post(url, body)` / `put(url, body)` | `(string, string) : string` | `IOException` |
| `send(request)` | `(HttpRequest) : HttpResponse` | `IOException` |

## `class HttpRequest`

| Method | Signature |
|---|---|
| `constructor(url)` | `(string)` |
| `setMethod(method)` / `setBody(body)` | `(string) : HttpRequest` |
| `addHeader(name, value)` | `(string, string) : HttpRequest` |
| `setTimeoutMillis(millis)` | `(i32) : HttpRequest` |
| `getUrl` / `getMethod` / `getBody` | `() : string` |

## `class HttpResponse`

| Method | Signature |
|---|---|
| `statusCode` | `() : i32` |
| `body` | `() : string` |
| `header(name)` | `(string) : string` |
| `isSuccess` | `() : boolean` |

## `class InetAddress`

| Method | Signature | Notes |
|---|---|---|
| `getByName(host)` | `(string) : InetAddress` | handle 0 on failure |
| `getLocalHost()` | `() : InetAddress` | handle 0 on failure |
| `getHostName` / `getHostAddress` | `() : string` | |
| `isReachable(timeoutMillis)` | `(i32) : boolean` | TCP probe of port 7/80/443 |

> ❌ Missing: `enum HttpMethod` (gated on enums-with-data).

## `std/net/dns`

| fn | sig | throws |
|---|---|---|
| `dnsResolve(host)` | `(string) : string` | `IOException` |
| `dnsResolveAny(host)` | `(string) : boolean` | — |
| `isReachable(host, port, timeoutMs)` | `(string, i32, i32) : boolean` | — |
| `isIpv4Literal(s)` / `isIpv6Literal(s)` / `isLoopback(host)` | `(string) : boolean` | — |
