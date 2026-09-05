//! What a Winsock error code means, and which ones a caller acts on.
//!
//! # Pipeline role
//!
//! The seam's classification of the Winsock error numbering. Four predicates
//! and one wording table, single-sourced here so a code cannot be read as
//! "retry" in one caller and as "give up" in another.
//!
//! # Entry / exit invariants
//!
//! Entry: `code` is what `WSAGetLastError` left after a call in this seam.
//!
//! Exit: the predicates are total. [`describe`] is not, deliberately — a code
//! it does not name is reported as its number by the caller, which is better
//! than a wrong name.

use super::ffi;

/// The code a write to a peer that is gone reports.
///
/// The direction matters: this is what a zero-length blocking send is turned
/// into, so a caller reads a vanished peer as a connection failure rather
/// than looping on a write that will never make progress.
pub(in crate::native::net::sys) const CONNECTION_RESET: i32 = ffi::WSAECONNRESET;

/// Whether the operation would have blocked — what a non-blocking socket
/// answers when it has nothing to do yet.
pub(in crate::native::net::sys) fn is_would_block(code: i32) -> bool {
    code == ffi::WSAEWOULDBLOCK
}

/// Whether a connect is under way rather than failed.
///
/// A non-blocking connect reports `WSAEWOULDBLOCK` the first time and
/// `WSAEALREADY` on a repeat; `WSAEINPROGRESS` is Winsock's own "a blocking
/// call is running on this thread", which a caller must also wait out.
pub(in crate::native::net::sys) fn is_in_progress(code: i32) -> bool {
    code == ffi::WSAEINPROGRESS || code == ffi::WSAEALREADY
}

/// Whether the call was cut short and is to be retried.
pub(in crate::native::net::sys) fn is_interrupted(code: i32) -> bool {
    code == ffi::WSAEINTR
}

/// Whether the socket has no peer yet — how an in-flight handshake answers a
/// question about the other end. Winsock reports the un-connected socket as
/// `WSAEINVAL` on some paths and `WSAENOTCONN` on others, and both mean the
/// handshake has not landed rather than that the socket is broken.
pub(in crate::native::net::sys) fn is_not_connected(code: i32) -> bool {
    code == ffi::WSAENOTCONN || code == ffi::WSAEINVAL
}

/// The wording for the codes a network program acts on.
pub(in crate::native::net::sys) fn describe(code: i32) -> Option<&'static str> {
    let text = match code {
        ffi::WSAECONNREFUSED => "connection refused",
        ffi::WSAETIMEDOUT => "connection timed out",
        ffi::WSAEHOSTUNREACH => "no route to host",
        ffi::WSAENETUNREACH => "network is unreachable",
        ffi::WSAECONNRESET => "connection reset by peer",
        ffi::WSAECONNABORTED => "connection aborted",
        ffi::WSAESHUTDOWN => "the connection is shut down in this direction",
        ffi::WSAEADDRINUSE => "address already in use",
        ffi::WSAEADDRNOTAVAIL => "address not available",
        ffi::WSAEACCES => "permission denied",
        ffi::WSAEWOULDBLOCK => "the operation would block",
        ffi::WSAEINPROGRESS => "the operation is in progress",
        ffi::WSAENOTCONN => "the socket is not connected",
        ffi::WSAEAFNOSUPPORT => "address family not supported",
        ffi::WSAEMFILE => "too many open sockets",
        ffi::WSAEINVAL => "invalid argument",
        ffi::WSAHOST_NOT_FOUND => "the host is not known",
        _ => return None,
    };
    Some(text)
}
