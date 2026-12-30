# `axle_tls`

TLS for `https://` — the encrypted byte stream `std::net`'s HTTP client
asks for when the scheme is secure. rustls with the `ring` provider,
verified against the compiled-in `webpki-roots` trust anchors.

## Why it is a crate and not a module

A Rust `staticlib` fuses a crate's codegen units into **one object**, and
the linker's unit of inclusion is the object. Anything that shares an
object with a symbol a program needs is linked whether the program uses it
or not.

So this lives apart. `axle_tls.lib` is passed on every link line and
pulled by nothing but a program that names an `__axle_tls_*` symbol. A
`hello, world` links the same bytes with it on the line as without —
measured, not assumed.

## The surface

Five entry points, all handle-based, declared on the Axle side in
`axle/net/tls.axle` with `@link(symbol = …)`:

| symbol | answers |
|---|---|
| `__axle_tls_connect(host, port, timeout_millis)` | a handle, or `0` |
| `__axle_tls_read(handle, buf, max)` | bytes read, `0` once the peer ended the stream, `-1` on failure, a connection cut without close-notify included |
| `__axle_tls_write(handle, buf, len)` | bytes taken, or `-1` |
| `__axle_tls_close(handle)` | — |
| `__axle_tls_last_error(buf, max)` | the length of this thread's last error |

**Nothing here raises.** Every entry point answers a code and parks a
message; the Axle side reads both and throws. That is what keeps this
crate free of `axle_runtime` — it depends on rustls and libc, and on
nothing of Axle's.

**The connection is owned end to end.** This crate opens its own TCP
socket rather than borrowing one from `axle_stdlib`'s registry, so the two
never have to agree on who closes what.

**It goes last on the link line.** A Rust `staticlib` carries its own
`__rust_alloc` shim, and this crate declares no `#[global_allocator]`, so
its shim routes to std's default heap. The linker takes the first
definition it meets: with `libaxle_stdlib` and `libaxle_runtime` ahead of
it, that is the libc allocator `axle_runtime` installs, and this crate's
shim is never pulled. `axle_link::linker` states the same
invariant where the order is actually decided.

**The error slot holds a fixed byte array, not a `String`.** A thread-local
whose value has a destructor makes the compiler emit a TLS teardown
callback; the PE's TLS directory references it, which makes it a linker
root that `/OPT:REF` cannot drop, and it reaches std's panic printer. The
measurement is in [`perf.md`](/.claude/roadmap/perf.md) §6.9.

## Trust

`webpki-roots`, compiled in, rather than the platform store. The same
roots everywhere means a program that connects on one host connects on
all of them — which is what a cross-platform language owes its users, and
what a platform store cannot promise.

## License

Part of the Axle Runtime Library: `AGPL-3.0-only WITH AdditionRef-Axle-Runtime-Exception`. A program the Axle compiler builds
may be released under any license; see
[`LICENSE-RUNTIME-EXCEPTION`](/LICENSE-RUNTIME-EXCEPTION).
