//! Connecting a `Socket` to a peer — the two ways Axle reaches one.
//!
//! # Pipeline role
//!
//! The blocking way resolves the name, walks the addresses and waits out the
//! handshake, all off the carrier through [`super::blocking`]. The async way
//! starts the connect non-blocking and becomes a reactor future watched for
//! writability — the readiness protocol accept, read and write already ride.
//! Starting the connect and reading its verdict are both [`super::sys`]'s.
//!
//! # Entry / exit invariants
//!
//! Entry: the blocking path is given a host to resolve and one deadline for
//! the pair, and it holds no lock across the park. The async path is given a
//! numeric `addr`, its caller having established that no name lookup is owed —
//! a lookup may not run on the event-loop thread.
//!
//! Exit: the blocking path returns a connected [`Sock`] or a
//! [`ConnectFailure`] naming the step that failed, never both. The future
//! settles exactly once, and the socket is owned by the pending operation
//! until it lands in the socket's table — an abandoned connect closes its own
//! descriptor. Writability alone is never read as success: a refused
//! connection reports through the same readiness, so the verdict is always
//! the socket's own pending error.

use core::fmt;
use core::time::Duration;
use std::time::Instant;

use axle_runtime::coro::{register_io_eager, IoPollable, PollInterest};
use axle_runtime::marshal::AxleException;

use super::addr::SocketAddr;
use super::blocking;
use super::refusal::{self, network_refusal, Refusal, Subject};
use super::socket::{install_into, SharedStream};
use super::sys::{Sock, SysError};
use super::timeout;
use crate::native::errors::{AxleError, AxleResult};

/// Start the connect and register the reactor future; the connection lands in
/// `stream`, the table of the socket the connect is for.
pub(in crate::native::net) fn register_connect(stream: SharedStream, addr: SocketAddr) -> i64 {
    match Sock::begin_connect(&addr) {
        Ok(pending) => register_io_eager(Box::new(ConnectOp {
            stream,
            pending: Some(pending),
        })),
        Err(e) => {
            AxleException::io_exception(&failure(&e));
            0
        }
    }
}

/// One wording for a connect that did not land, so the three sites below
/// cannot describe the same failure two ways.
fn failure(e: &SysError) -> String {
    refusal::message(Subject::ConnectAsync, Refusal::Failed(e))
}

/// In-flight non-blocking connect: watched writable, then the socket's own
/// pending error decides whether the handshake landed.
struct ConnectOp {
    stream: SharedStream,
    pending: Option<Sock>,
}

impl IoPollable for ConnectOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.pending.as_ref().map(|s| s.raw()).unwrap_or_default(),
            write: true,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        let sock = self.pending.as_ref()?;
        match sock.take_error() {
            Ok(None) => {}
            Ok(Some(code)) => {
                AxleException::io_exception(&failure(&SysError::Os(code)));
                self.pending = None;
                return Some(0);
            }
            Err(e) => {
                AxleException::io_exception(&failure(&e));
                self.pending = None;
                return Some(0);
            }
        }
        match sock.is_connected() {
            // Still in flight — come back on the next readiness.
            Ok(false) => None,
            Ok(true) => {
                let sock = self.pending.take()?;
                install_into(&self.stream, sock);
                Some(0)
            }
            Err(e) => {
                AxleException::io_exception(&failure(&e));
                self.pending = None;
                Some(0)
            }
        }
    }
}

// ============================================================================
// The blocking path — resolve, walk the addresses, wait off the carrier
// ============================================================================

/// Why a blocking connect did not land — the refusal [`connect_error`] words.
#[derive(Debug)]
pub(in crate::native::net) enum ConnectFailure {
    /// The name did not resolve within the deadline.
    Resolve(SysError),
    /// The name resolved to no address.
    NoAddress,
    /// No resolved address accepted the connection; the last one's error.
    Connect(SysError),
}

/// A connect that did not land, worded by the `net` group's refusal table
/// against the `host:port` it aimed at.
pub(in crate::native::net) fn connect_error(
    host: &str,
    port: u16,
    failure: &ConnectFailure,
) -> AxleError {
    let target = SocketTarget { host, port }.to_string();
    let reason = match failure {
        ConnectFailure::Resolve(cause) => Refusal::Resolve {
            host: &target,
            cause,
        },
        ConnectFailure::NoAddress => Refusal::NoAddress { host: &target },
        ConnectFailure::Connect(cause) => Refusal::Connect {
            host: &target,
            cause,
        },
    };
    network_refusal(Subject::Connect, reason)
}

/// `host:port`, the way a refusal names the peer a connect aimed at.
struct SocketTarget<'a> {
    host: &'a str,
    port: u16,
}

impl fmt::Display for SocketTarget<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

/// The connect's wait, off the carrier — free on its target so no lock and no
/// handle is held across the park it takes.
pub(in crate::native::net) fn offload_connect(
    host: &str,
    port: u16,
    timeout: Duration,
) -> AxleResult<Result<Sock, ConnectFailure>> {
    let host = host.to_string();
    blocking::offload(move || connect_now(&host, port, timeout))
}

/// Resolve `host:port` under `timeout` and connect to the first address that
/// answers — the whole blocking body of a connect, free on its arguments so a
/// carrier can hand it to a worker. The one deadline bounds both phases.
fn connect_now(host: &str, port: u16, timeout: Duration) -> Result<Sock, ConnectFailure> {
    let started = Instant::now();
    let addrs =
        timeout::resolve_with_timeout(host, port, timeout).map_err(ConnectFailure::Resolve)?;
    // An IPv6 and an IPv4 address may resolve with only one reachable: try
    // each, report the last failure. Each attempt gets what the resolution and
    // the earlier attempts left of the one deadline, so N addresses cannot
    // cost N deadlines.
    let mut last: Option<SysError> = None;
    for addr in addrs {
        let Some(remaining) = deadline_left(timeout, started.elapsed()) else {
            last = Some(SysError::TimedOut);
            break;
        };
        match Sock::connect_timeout(&addr, remaining) {
            Ok(sock) => return Ok(sock),
            Err(e) => last = Some(e),
        }
    }
    Err(last.map_or(ConnectFailure::NoAddress, ConnectFailure::Connect))
}

/// What is left of `timeout` after `spent`, or `None` once it is used up.
fn deadline_left(timeout: Duration, spent: Duration) -> Option<Duration> {
    let remaining = timeout.saturating_sub(spent);
    (!remaining.is_zero()).then_some(remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The attempts after the first share what the earlier ones left.
    #[test]
    fn test_deadline_left_counts_the_time_already_spent() {
        let left = deadline_left(Duration::from_secs(3), Duration::from_secs(2));
        assert_eq!(left, Some(Duration::from_secs(1)));
    }

    /// A used-up budget refuses the next attempt instead of granting a fresh one.
    #[test]
    fn test_deadline_left_used_up_budget_answers_none() {
        let exact = deadline_left(Duration::from_secs(3), Duration::from_secs(3));
        let over = deadline_left(Duration::from_secs(3), Duration::from_secs(9));
        assert_eq!((exact, over), (None, None));
    }

    /// A blocking connect's failure reads as the async verb's does, under the
    /// blocking verb's name and against the `host:port` it aimed at.
    #[test]
    fn test_connect_error_names_the_target_and_the_cause() {
        let error = connect_error(
            "example.invalid",
            80,
            &ConnectFailure::Resolve(SysError::TimedOut),
        );
        assert_eq!(
            error.to_string(),
            format!(
                "Network error: connect: resolve example.invalid:80: {}",
                SysError::TimedOut
            )
        );
        let none = connect_error("example.invalid", 80, &ConnectFailure::NoAddress);
        assert!(none
            .to_string()
            .ends_with("resolve example.invalid:80: no address"));
    }
}
