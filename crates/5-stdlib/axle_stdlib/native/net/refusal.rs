//! The wording of a refused socket operation — one table for the `net`
//! group's async verbs, its byte streams and the seam's close errors.
//!
//! # Pipeline role
//!
//! A refusal reads `<subject>: <reason>`. The subject is what the program
//! wrote — the async verb it called, or the stream class it called it on —
//! and the reason is a [`Refusal`]. Every site builds its message through
//! [`message`] or [`raise`], so a reason is worded once whichever verb meets
//! it; [`super::sys::SysError`] renders its two close errors through the same
//! table, since they reach the program as the reason of a `Failed` refusal.
//!
//! # Entry / exit invariants
//!
//! Entry: a refusal its caller already decided; nothing here inspects a socket.
//!
//! Exit: a message string, that message as a network error
//! ([`network_refusal`]), or raised as an `IOException` by [`raise`] — the one
//! raise this module makes.

use core::fmt;

use axle_runtime::marshal::AxleException;

use super::addr::PortOutOfRange;
use crate::native::class_names::{SOCKET_INPUT_STREAM, SOCKET_OUTPUT_STREAM};
use crate::native::diagnostics;
use crate::native::errors::AxleError;

/// What a refusal names as the operation that refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Subject {
    /// `Socket.connect()` / `connectWithin(ms)`, the blocking verbs.
    Connect,
    /// `Socket.connectAsync()`.
    ConnectAsync,
    /// `ServerSocket.acceptAsync()`.
    AcceptAsync,
    /// `ServerSocket.accept()`, the blocking verb.
    Accept,
    /// `ServerSocket.bind()`.
    Bind,
    /// `Socket.setTimeoutMillis(ms)`.
    SetTimeout,
    /// `Socket.getInputStream()`.
    GetInputStream,
    /// `Socket.getOutputStream()`.
    GetOutputStream,
    /// `SocketOutputStream.flush()`.
    Flush,
    /// `dnsResolve(host)`.
    DnsResolve,
    /// `dnsResolveAsync(host)`.
    DnsResolveAsync,
    /// `Socket.readAsync(max)`.
    ReadAsync,
    /// `Socket.writeAsync(data)`.
    WriteAsync,
    /// A read on a `SocketInputStream`.
    InputStream,
    /// A write or a flush on a `SocketOutputStream`.
    OutputStream,
}

impl Subject {
    /// The name the message opens with — spelled as the `.axle` surface
    /// declares it, so the program's author recognises the call.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Subject::Connect => "connect",
            Subject::ConnectAsync => "connectAsync",
            Subject::AcceptAsync => "acceptAsync",
            Subject::Accept => "accept",
            Subject::Bind => "bind",
            Subject::SetTimeout => "setTimeoutMillis",
            Subject::GetInputStream => "getInputStream",
            Subject::GetOutputStream => "getOutputStream",
            Subject::Flush => "flush",
            Subject::DnsResolve => "dnsResolve",
            Subject::DnsResolveAsync => "dnsResolveAsync",
            Subject::ReadAsync => "readAsync",
            Subject::WriteAsync => "writeAsync",
            Subject::InputStream => SOCKET_INPUT_STREAM,
            Subject::OutputStream => SOCKET_OUTPUT_STREAM,
        }
    }
}

/// Why an operation was refused.
pub(crate) enum Refusal<'a> {
    /// The handle names no live object of the class carried.
    InvalidHandle(&'static str),
    /// A `close()` took the socket out from under a pending operation.
    SocketClosed,
    /// The socket was closed while a blocking call waited on it.
    ClosedWhileWaiting,
    /// The socket was already closed when the call reached it.
    AlreadyClosed,
    /// A `close()` took the listener out from under a pending accept.
    ServerSocketClosed,
    /// The socket holds no connection: never connected, or closed since.
    /// One reason, because the shared slot reads empty either way.
    ClosedOrNotConnected,
    /// The peer accepted no byte of a write: its side is gone.
    PeerClosed,
    /// The name did not resolve; `cause` is the resolver's wording.
    Resolve {
        /// The name the program asked for.
        host: &'a str,
        /// Why the lookup failed.
        cause: &'a dyn fmt::Display,
    },
    /// The name resolved to no address at all.
    NoAddress {
        /// The name the program asked for.
        host: &'a str,
    },
    /// Every resolved address refused the connection; `cause` is the last one's.
    Connect {
        /// The name the program asked for.
        host: &'a str,
        /// Why the last address refused.
        cause: &'a dyn fmt::Display,
    },
    /// The listener could not be set up on `port`.
    Bind {
        /// The port the program asked for.
        port: u16,
        /// Why the bind failed.
        cause: &'a dyn fmt::Display,
    },
    /// The requested port is not addressable — its own type carries the
    /// wording, so the range is stated once.
    Port {
        /// The refusal `checked_port` answered.
        refusal: PortOutOfRange,
    },
    /// The operation failed, worded by the layer that met the failure.
    Failed(&'a dyn fmt::Display),
}

impl fmt::Display for Refusal<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::InvalidHandle(class) => f.write_str(&diagnostics::invalid_handle_for(class)),
            Refusal::SocketClosed => f.write_str("the socket was closed"),
            Refusal::ClosedWhileWaiting => {
                f.write_str("the socket was closed while the call waited on it")
            }
            Refusal::AlreadyClosed => f.write_str("the socket is closed"),
            Refusal::ServerSocketClosed => f.write_str("the server socket was closed"),
            Refusal::ClosedOrNotConnected => f.write_str("the socket is closed or not connected"),
            Refusal::PeerClosed => f.write_str("the peer closed the connection"),
            Refusal::Resolve { host, cause } => write!(f, "resolve {}: {}", host, cause),
            Refusal::NoAddress { host } => write!(f, "resolve {}: no address", host),
            Refusal::Connect { host, cause } => write!(f, "connect {}: {}", host, cause),
            Refusal::Bind { port, cause } => write!(f, "port {}: {}", port, cause),
            Refusal::Port { refusal } => write!(f, "{}", refusal),
            Refusal::Failed(cause) => write!(f, "{}", cause),
        }
    }
}

/// The message `subject` refused with, for `reason`.
pub(crate) fn message(subject: Subject, reason: Refusal<'_>) -> String {
    format!("{}: {}", subject.name(), reason)
}

/// `reason` as the network error a blocking method answers.
pub(crate) fn network_refusal(subject: Subject, reason: Refusal<'_>) -> AxleError {
    AxleError::Network(message(subject, reason))
}

/// Raise `reason` as the `IOException` the awaiting caller catches.
pub(crate) fn raise(subject: Subject, reason: Refusal<'_>) {
    AxleException::io_exception(&message(subject, reason));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::class_names::SOCKET;

    #[test]
    fn test_message_opens_with_the_subject_then_the_reason() {
        let text = message(Subject::ReadAsync, Refusal::SocketClosed);
        let expected = format!("{}: {}", Subject::ReadAsync.name(), Refusal::SocketClosed);
        assert_eq!(text, expected);
        assert!(text.starts_with("readAsync: "), "{text}");
    }

    /// A stream's refusal is reported under the class the program holds.
    #[test]
    fn test_stream_subjects_are_their_class_names() {
        assert_eq!(Subject::InputStream.name(), SOCKET_INPUT_STREAM);
        assert_eq!(Subject::OutputStream.name(), SOCKET_OUTPUT_STREAM);
    }

    /// The host, the port and the cause all survive into the message.
    #[test]
    fn test_lookup_bind_and_connect_reasons_keep_host_port_and_cause() {
        let cause = "timed out";
        let resolve = Refusal::Resolve {
            host: "example.test",
            cause: &cause,
        };
        assert_eq!(resolve.to_string(), "resolve example.test: timed out");
        let bind = Refusal::Bind {
            port: 8080,
            cause: &cause,
        };
        assert_eq!(
            message(Subject::Bind, bind),
            "bind: port 8080: timed out".to_string()
        );
        let connect = Refusal::Connect {
            host: "example.test",
            cause: &cause,
        };
        assert_eq!(connect.to_string(), "connect example.test: timed out");
        let none = Refusal::NoAddress {
            host: "example.test",
        };
        assert_eq!(none.to_string(), "resolve example.test: no address");
    }

    /// A failure keeps the wording of the layer that met it, unaltered.
    #[test]
    fn test_failed_carries_the_cause_verbatim() {
        let cause = "connection reset";
        assert_eq!(
            message(Subject::WriteAsync, Refusal::Failed(&cause)),
            format!("{}: {}", Subject::WriteAsync.name(), cause)
        );
    }

    /// An invalid handle reads as every other shim's invalid handle does.
    #[test]
    fn test_invalid_handle_is_the_shared_handle_diagnostic() {
        assert_eq!(
            Refusal::InvalidHandle(SOCKET).to_string(),
            diagnostics::invalid_handle_for(SOCKET)
        );
    }
}
