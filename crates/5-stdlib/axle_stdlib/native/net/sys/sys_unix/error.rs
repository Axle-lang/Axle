//! What a unix socket error code means, and which ones a caller acts on.
//!
//! # Pipeline role
//!
//! The seam's classification of `errno`. Four predicates and one wording
//! table, single-sourced here so a code cannot be read as "retry" in one
//! caller and as "give up" in another.
//!
//! # Entry / exit invariants
//!
//! Entry: `code` is an `errno` a call in this seam left behind.
//!
//! Exit: the predicates are total. [`describe`] is not, deliberately — a code
//! it does not name is reported as its number by the caller, which is better
//! than a wrong name.

/// The code a write to a peer that is gone reports.
///
/// The direction matters: this is what a zero-length blocking send is turned
/// into, so a caller reads a vanished peer as a connection failure rather
/// than looping on a write that will never make progress.
pub(in crate::native::net::sys) const CONNECTION_RESET: i32 = libc::EPIPE;

/// Whether the operation would have blocked — what a non-blocking socket
/// answers when it has nothing to do yet.
pub(in crate::native::net::sys) fn is_would_block(code: i32) -> bool {
    code == libc::EAGAIN || code == libc::EWOULDBLOCK
}

/// Whether a connect is under way rather than failed.
pub(in crate::native::net::sys) fn is_in_progress(code: i32) -> bool {
    code == libc::EINPROGRESS
}

/// Whether a signal cut the call short, leaving it to be retried.
pub(in crate::native::net::sys) fn is_interrupted(code: i32) -> bool {
    code == libc::EINTR
}

/// Whether the socket has no peer yet — how an in-flight handshake answers a
/// question about the other end.
pub(in crate::native::net::sys) fn is_not_connected(code: i32) -> bool {
    code == libc::ENOTCONN
}

/// The wording for the codes a network program acts on.
pub(in crate::native::net::sys) fn describe(code: i32) -> Option<&'static str> {
    let text = match code {
        libc::ECONNREFUSED => "connection refused",
        libc::ETIMEDOUT => "connection timed out",
        libc::EHOSTUNREACH => "no route to host",
        libc::ENETUNREACH => "network is unreachable",
        libc::ECONNRESET => "connection reset by peer",
        libc::ECONNABORTED => "connection aborted",
        libc::EPIPE => "the peer closed the connection",
        libc::EADDRINUSE => "address already in use",
        libc::EADDRNOTAVAIL => "address not available",
        libc::EACCES => "permission denied",
        libc::EAGAIN => "the operation would block",
        libc::EINPROGRESS => "the operation is in progress",
        libc::ENOTCONN => "the socket is not connected",
        libc::EAFNOSUPPORT => "address family not supported",
        libc::EMFILE => "too many open files",
        libc::EINVAL => "invalid argument",
        _ => return None,
    };
    Some(text)
}
