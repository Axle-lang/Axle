//! Connecting a `Socket` to a peer, on a stack or without one.
//!
//! # Pipeline role
//!
//! | The caller | The host | The wait |
//! |---|---|---|
//! | has a stack | any | a worker resolves, walks the addresses and waits out the handshake |
//! | is a machine | an address literal | the event loop watches the handshake for writability |
//! | is a machine | a name, or any host under `connectWithin` | the same worker |
//!
//! A lookup may not run on the event-loop thread, which is why a name takes the
//! worker. Starting a connect and reading its verdict are [`super::sys`]'s.
//!
//! # Entry / exit invariants
//!
//! Entry: the target is owned, so no lock is held across the wait.
//!
//! Exit: a connection lands in the socket's table, or a refusal worded by
//! [`connect_error`] is raised — the same words from every door. The socket is
//! owned by the pending operation until it lands, so an abandoned connect closes
//! its own descriptor. Writability alone is never read as success: a refused
//! connection reports through the same readiness, so the verdict is the socket's
//! own pending error.

use core::fmt;
use core::time::Duration;
use std::time::Instant;

use axle_runtime::blocker::BlockingCall;
use axle_runtime::coro::{register_io_eager, IoPollable, PollInterest};
use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::addr::{PortOutOfRange, SocketAddr};
use super::refusal::{self, network_refusal, Refusal, Subject};
use super::socket::{install_into, ConnectTarget, Connected, LockedSocket};
use super::sys::{self, Lookup, Sock, SysError};
use super::timeout;
use crate::native::class_names::SOCKET;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// The word a `Future<void>` settles with.
const VOID: i64 = 0;

/// Start the handshake with `addr` and answer the `Future<void>` the event loop
/// settles.
fn register_connect(target: ConnectTarget, addr: SocketAddr) -> i64 {
    match Sock::begin_connect(&addr) {
        Ok(pending) => register_io_eager(Box::new(ConnectOp {
            target,
            pending: Some(pending),
        })),
        Err(e) => {
            refusal::raise_failure(&target.refused(e));
            VOID
        }
    }
}

impl ConnectTarget {
    /// A handshake with this target that did not land.
    fn refused(&self, cause: SysError) -> AxleError {
        connect_error(&self.host, self.port, &ConnectFailure::Connect(cause))
    }

    /// The address the host spells, `None` for a name that owes a lookup.
    fn literal_address(&self) -> Option<SocketAddr> {
        // The numeric-only lookup never reaches the network, so it may run on
        // the event-loop thread.
        let found = sys::resolve(&self.host, self.port, Lookup::NumericOnly).ok()?;
        found.first().copied()
    }

    /// The `Future<void>` of a connect a worker makes under `deadline`.
    fn on_worker(self, deadline: Duration) -> i64 {
        let BlockingCall { work, finish } = self.connecting(deadline);
        let raising = BlockingCall {
            work,
            finish: move |answered: Option<Connected>| raise_if_refused(finish(answered)),
        };
        raising.future()
    }
}

/// In-flight non-blocking connect: watched writable, then the socket's own
/// pending error decides whether the handshake landed.
struct ConnectOp {
    target: ConnectTarget,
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
        let landed = match sock.take_error() {
            Ok(None) => sock.is_connected(),
            Ok(Some(code)) => Err(SysError::Os(code)),
            Err(e) => Err(e),
        };
        match landed {
            // Still in flight — come back on the next readiness.
            Ok(false) => None,
            Ok(true) => {
                let sock = self.pending.take()?;
                install_into(&self.target.stream, sock);
                Some(VOID)
            }
            Err(e) => {
                self.pending = None;
                refusal::raise_failure(&self.target.refused(e));
                Some(VOID)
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

/// Resolve `host:port` under `timeout` and connect to the first address that
/// answers — the whole blocking body of a connect, free on its arguments so a
/// carrier can hand it to a worker. The one deadline bounds both phases.
pub(in crate::native::net) fn connect_now(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<Sock, ConnectFailure> {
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

// ============================================================================
// FFI — Socket.connect / connectWithin
// ============================================================================

/// Raise what a connect was refused for.
fn raise_if_refused(connected: AxleResult<()>) {
    if let Err(refused) = connected {
        refusal::raise_failure(&refused);
    }
}

/// The connect of the socket behind `handle`, `None` with the refusal raised
/// when the handle or its port names no target.
///
/// The target is taken under the lock, which is let go before the wait (see
/// `blocking::offload`); the connection lands in the socket's shared table,
/// never through the handle the owner may release meanwhile.
fn target_of(handle: i64) -> Option<ConnectTarget> {
    handles::with_or_raise::<LockedSocket, _, PortOutOfRange>(
        handle,
        handles::HandleRaise::io(SOCKET),
        None,
        |s| s.lock().connect_target().map(Some),
    )
}

/// The deadline `connectWithin` asks for: `0`, and anything below, keeps the
/// default, so the Axle side needs no branch.
fn deadline_of(millis: i32) -> Duration {
    match u64::try_from(millis) {
        Ok(millis @ 1..) => Duration::from_millis(millis),
        Ok(0) | Err(_) => timeout::default_timeout(),
    }
}

#[axle_native]
fn __axle_stdlib_net_Socket_connect(handle: i64, _err: *mut AxleException) {
    if let Some(target) = target_of(handle) {
        raise_if_refused(target.connecting(timeout::default_timeout()).wait());
    }
}

/// `connect`'s suspend form. A target refused here has raised already, and the
/// caller polls for it before it awaits anything.
#[axle_native]
fn __axle_stdlib_net_Socket___pollConnect(handle: i64, _err: *mut AxleException) -> i64 {
    match target_of(handle) {
        Some(target) => match target.literal_address() {
            Some(addr) => register_connect(target, addr),
            None => target.on_worker(timeout::default_timeout()),
        },
        None => VOID,
    }
}

/// `connect()` under a caller's deadline.
#[axle_native]
fn __axle_stdlib_net_Socket_connectWithin(handle: i64, millis: i32, _err: *mut AxleException) {
    if let Some(target) = target_of(handle) {
        raise_if_refused(target.connecting(deadline_of(millis)).wait());
    }
}

/// `connectWithin`'s suspend form, refused as `connect`'s is.
#[axle_native]
fn __axle_stdlib_net_Socket___pollConnectWithin(
    handle: i64,
    millis: i32,
    _err: *mut AxleException,
) -> i64 {
    match target_of(handle) {
        Some(target) => target.on_worker(deadline_of(millis)),
        None => VOID,
    }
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

    /// A connect's failure reads under the verb's name and against the
    /// `host:port` it aimed at.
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
