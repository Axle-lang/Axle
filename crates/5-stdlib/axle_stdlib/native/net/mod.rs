//! `std/net` group — networking (sockets, DNS, HTTP).
//!
//! # Pipeline role
//!
//! The Rust half of the group. It carries exactly what the Axle side cannot:
//! the socket seam, and the registry-backed objects a parked wait is attached
//! to. Everything that is arithmetic over bytes — reading an
//! address literal, framing an HTTP message, decoding text — is written in
//! Axle instead, where it needs no shim at all.
//!
//! * [`sys`]           — the socket seam; the only place an OS is named
//! * [`addr`]          — addresses as octets, and their canonical text
//! * [`socket`]        — `Socket` (TCP client)
//! * [`server_socket`] — `ServerSocket` (TCP listener)
//! * [`stream`]        — the byte streams over a connected socket
//! * [`stream_wait`]   — how a read or a write on them waits
//! * [`inet`]          — `InetAddress`
//! * [`dns`]           — the resolver-backed DNS verbs
//! * [`timeout`]       — the deadline every lookup is held to
//! * [`socket_wait`]   — how `Socket.read` and `Socket.write` wait
//! * [`connect`]       — reaching a peer, on a stack or without one
//! * [`blocking`]      — routing a blocking socket call off the carrier
//! * [`refusal`]       — the one wording of a refused socket operation
//!
//! HTTP is not here: `HttpClient` and its message parsing are written in
//! Axle, over the byte stream this group exposes — `axle/net/http.axle`
//! for the surface, `httpreq` / `httpxchg` for a request and its exchange,
//! and `httphead` / `httpbody` / `httpline` / `httpbytes` for the framing.
//! The IP-literal predicates are Axle too, in `axle/net/dns.axle`.
//!
//! # Entry / exit invariants
//!
//! Entry: every module below speaks in [`addr`]'s types and [`sys`]'s
//! `Sock`; none of them names an operating-system type.
//!
//! Exit: a socket is owned by exactly one `Sock`, closed once when it drops.
//! Errors are typed and carry the platform's own wording; nothing here
//! panics.

pub mod addr;
pub mod blocking;
pub mod connect;
pub mod dns;
pub mod inet;
#[cfg(test)]
mod loopback;
pub mod refusal;
pub mod server_socket;
pub mod socket;
mod socket_wait;
pub mod stream;
mod stream_wait;
pub mod sys;
pub mod timeout;
