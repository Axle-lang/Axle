//! `std/net` group — networking (sockets, DNS, HTTP).
//!
//! Split into per-class submodules:
//! * [`socket`]     — `Socket` (TCP client) + `ServerSocket` (TCP listener)
//! * [`stream`]     — `InputStream` / `OutputStream` over a connected socket
//! * [`http`]       — `HttpClient`, `HttpRequest`, `HttpResponse` (sync)
//! * [`http_async`] — `HttpClient.getAsync` / `postAsync` (offloaded futures)
//! * [`inet`]       — `InetAddress`
//! * [`dns`]        — DNS resolution helpers

pub mod async_io;
pub mod async_io_sys;
pub mod dns;
// `http` and `http_async` pull reqwest + hyper + rustls + h2 (~70 s of
// compile time). Gated behind the `net` feature so `axle_lsp` (which only
// needs `STDLIB_METADATA`) can compile axle_stdlib without the HTTP stack.
// Default-on for end-user binary builds.
#[cfg(feature = "net")]
pub mod http;
#[cfg(feature = "net")]
pub mod http_async;
pub mod inet;
pub mod socket;
pub mod stream;
pub mod timeout;
