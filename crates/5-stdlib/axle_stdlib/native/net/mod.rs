//! `std/net` group — networking (sockets, DNS, HTTP).
//!
//! Split into per-class submodules:
//! * [`socket`]     — `Socket` (TCP client)
//! * [`server_socket`] — `ServerSocket` (TCP listener)
//! * [`stream`]     — `SocketInputStream` / `SocketOutputStream` over a connected socket
//! * [`inet`]       — `InetAddress`
//! * [`dns`]        — DNS resolution helpers
//!
//! HTTP is not here: `HttpClient` and its message parsing are written in
//! Axle, over the byte stream this group exposes — `axle/net/http.axle`
//! for the surface, `httpreq` / `httpxchg` for a request and its exchange,
//! and `httphead` / `httpbody` / `httpline` / `httpbytes` for the framing.

pub mod async_io;
pub mod async_io_sys;
pub mod dns;
pub mod inet;
pub mod server_socket;
pub mod socket;
pub mod stream;
pub mod timeout;
