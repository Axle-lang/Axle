//! `std/net` group — networking (sockets, DNS, HTTP).
//!
//! Split into per-class submodules (audit V2 phase 1 #7):
//! * [`socket`] — `Socket` (TCP client) + `ServerSocket` (TCP listener)
//! * [`http`]   — `HttpClient`, `HttpRequest`, `HttpResponse`
//! * [`inet`]   — `InetAddress`
//! * [`dns`]    — DNS resolution helpers (pre-existing)

pub mod dns;
pub mod http;
pub mod inet;
pub mod socket;
pub mod timeout;
