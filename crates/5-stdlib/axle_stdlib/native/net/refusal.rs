//! The wording of a refused socket operation — one table for the `net`
//! group's socket verbs, its byte streams and the seam's close errors.
//!
//! # Pipeline role
//!
//! A refusal reads `<subject>: <reason>`. The subject is what the program
//! wrote — the verb it called, or the stream class it called it on — and the
//! reason is a [`Refusal`]. Every site builds its message through
//! [`message`], [`network_refusal`] or [`raise`], so a reason is worded once whichever verb meets
//! it; [`super::sys::SysError`] renders its two close errors through the same
//! table, since they reach the program as the reason of a `Failed` refusal.
//!
//! # Entry / exit invariants
//!
//! Entry: a refusal its caller already decided; nothing here inspects a socket.
//!
//! Exit: a message string, that message as a network error
//! ([`network_refusal`]), or raised as an `IOException` by [`raise`] or
//! [`raise_failure`].

use core::fmt;

use axle_common::lang::exception_name;

use axle_runtime::marshal::AxleException;

use super::addr::PortOutOfRange;
use crate::native::class_names::{SOCKET_INPUT_STREAM, SOCKET_OUTPUT_STREAM};
use crate::native::errors::AxleError;

/// What a refusal names as the operation that refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Subject {
    /// `Socket.connect()` / `connectWithin(ms)`, the blocking verbs.
    Connect,
    /// `ServerSocket.accept()`.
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
    /// `Socket.read(max)`.
    Read,
    /// `Socket.write(data)`.
    Write,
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
            Subject::Accept => "accept",
            Subject::Bind => "bind",
            Subject::SetTimeout => "setTimeoutMillis",
            Subject::GetInputStream => "getInputStream",
            Subject::GetOutputStream => "getOutputStream",
            Subject::Flush => "flush",
            Subject::DnsResolve => "dnsResolve",
            Subject::Read => "read",
            Subject::Write => "write",
            Subject::InputStream => SOCKET_INPUT_STREAM,
            Subject::OutputStream => SOCKET_OUTPUT_STREAM,
        }
    }
}

/// Why an operation was refused.
pub(crate) enum Refusal<'a> {
    /// A `close()` took the socket out from under a pending operation.
    SocketClosed,
    /// The socket was closed while a blocking call waited on it.
    ClosedWhileWaiting,
    /// The socket was already closed when the call reached it.
    AlreadyClosed,
    /// The socket holds no connection: never connected, or closed since.
    /// One reason, because the shared slot reads empty either way.
    ClosedOrNotConnected,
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
            Refusal::SocketClosed => f.write_str("the socket was closed"),
            Refusal::ClosedWhileWaiting => {
                f.write_str("the socket was closed while the call waited on it")
            }
            Refusal::AlreadyClosed => f.write_str("the socket is closed"),
            Refusal::ClosedOrNotConnected => f.write_str("the socket is closed or not connected"),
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

/// Raise `reason` as the `IOException` the caller catches.
pub(crate) fn raise(subject: Subject, reason: Refusal<'_>) {
    AxleException::io_exception(&message(subject, reason));
}

/// Raise `failure` in the class the socket verbs declare. A worker's own raise
/// is already armed and stays.
pub(crate) fn raise_failure(failure: &AxleError) {
    if !matches!(failure, AxleError::AlreadyRaised) {
        AxleException::raise(exception_name::IO_EXCEPTION, &failure.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_opens_with_the_subject_then_the_reason() {
        let text = message(Subject::Read, Refusal::SocketClosed);
        let expected = format!("{}: {}", Subject::Read.name(), Refusal::SocketClosed);
        assert_eq!(text, expected);
        assert!(text.starts_with("read: "), "{text}");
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
            message(Subject::Write, Refusal::Failed(&cause)),
            format!("{}: {}", Subject::Write.name(), cause)
        );
    }
}
