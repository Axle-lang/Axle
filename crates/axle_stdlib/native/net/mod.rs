//! `std/net` group — networking (sockets, DNS, HTTP).
//!
//! Split into per-class submodules:
//! * [`socket`] — `Socket` (TCP client) + `ServerSocket` (TCP listener)
//! * [`http`]   — `HttpClient`, `HttpRequest`, `HttpResponse`
//! * [`inet`]   — `InetAddress`
//! * [`dns`]    — DNS resolution helpers (pre-existing)

pub mod async_io;
pub mod async_io_sys;
pub mod dns;
// `http` pulls reqwest + hyper + rustls + h2 (~70 s of compile
// time). Gated behind the `net` feature so `axle_lsp` (which only
// needs `STDLIB_METADATA`) can compile axle_stdlib without the
// HTTP stack. Default-on for end-user binary builds.
#[cfg(feature = "net")]
pub mod http;
pub mod inet;
pub mod socket;
pub mod timeout;
